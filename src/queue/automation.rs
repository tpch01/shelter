use super::{BatchAction, Entry, Queue, Settings, Status};
use crate::{direct, history, media, network, parse_request_headers, preferences, tags, torrent};
use adw::prelude::*;
use gtk::glib;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use shelter::local::{self, Add, Control, Kind, Pending, Reply, Request};
use std::fs;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use url::Url;

#[derive(Deserialize, Serialize)]
struct Receipt {
    signature: String,
    queued: bool,
}

impl Receipt {
    fn replay(&self, signature: &str, present: bool) -> Result<(), String> {
        if self.signature != signature {
            return Err("Request ID already belongs to a different download request".into());
        }
        if self.queued || present {
            return Ok(());
        }
        Err("outcome_unknown: This add request was interrupted. Inspect the list before creating another request.".into())
    }
}

impl Queue {
    pub fn attach_automation(self: &Rc<Self>) {
        let (server, inbox) = match local::Server::start(local::endpoint()) {
            Ok(server) => server,
            Err(error) => {
                eprintln!("Shelter local control unavailable: {error}");
                return;
            }
        };
        let queue = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(60), move || {
            let _server = &server;
            let Some(queue) = queue.upgrade() else {
                return glib::ControlFlow::Break;
            };
            for request in inbox.try_iter().take(12) {
                queue.automation(request);
            }
            glib::ControlFlow::Continue
        });
    }

    fn automation(self: &Rc<Self>, pending: Pending) {
        if self.closing.get() {
            let _ = pending.reply.send(Reply::Failure {
                error: "Shelter is closing".into(),
            });
            return;
        }
        let result = match pending.request {
            Request::PreviewTorrent { source } => {
                self.preview_for_client(source, None, vec![], pending.reply);
                return;
            }
            Request::TorrentFiles { id, select } => {
                self.files_for_client(&id, select, pending.reply);
                return;
            }
            Request::PreviewMedia { source } => {
                self.preview_media_for_client(source, pending.reply);
                return;
            }
            Request::Add { item }
                if item
                    .media_format
                    .as_deref()
                    .is_some_and(|format| !matches!(format, "best" | "audio" | "mp3")) =>
            {
                self.add_media_for_client(item, pending.reply);
                return;
            }
            Request::Add { item } => self.add_for_client(item),
            Request::ImportLinks {
                text,
                destination,
                paused,
            } => crate::import::parse_batch(&text).map(|(links, invalid)| {
                let mut added = Vec::new();
                let mut failed = Vec::new();
                let destination = destination.unwrap_or_else(|| {
                    self.desktop_settings()
                        .destination(links.iter().all(crate::import::is_torrent))
                });
                for (index, source) in links.into_iter().enumerate() {
                    match self.add_for_client(Add {
                        source: source.into(),
                        destination: Some(destination.clone()),
                        paused,
                        ..Add::default()
                    }) {
                        Ok(item) => added.push(item),
                        Err(error) => failed.push(json!({"index": index + 1, "error": error})),
                    }
                }
                json!({"added": added, "failed": failed, "invalid_lines": invalid})
            }),
            Request::List => Ok(json!(self
                .entries
                .borrow()
                .iter()
                .map(|entry| snapshot(entry))
                .chain(
                    self.history
                        .borrow()
                        .iter()
                        .map(|row| history_json(&row.entry))
                )
                .collect::<Vec<_>>())),
            Request::Inspect { id } => self.inspect(&id),
            Request::Control {
                id,
                action,
                keep_both,
                headers,
            } => self.control(&id, action, keep_both, headers.as_deref()),
            Request::Tags { id, add, remove } => {
                self.edit_client_tags(id.as_deref(), &add, &remove)
            }
            Request::RenameTag { name, replacement } => {
                tag_name(&replacement).and_then(|replacement| {
                    self.update_tags(|book| book.rename(&name, &replacement))
                        .then(|| json!({"tags": self.tag_book.borrow().names()}))
                        .ok_or_else(|| "Could not update tags".into())
                })
            }
            Request::RemoveTag { name } => self
                .update_tags(|book| book.remove_name(&name))
                .then(|| json!({"tags": self.tag_book.borrow().names()}))
                .ok_or_else(|| "Could not update tags".into()),
            Request::Settings { section, patch } => self.client_settings(&section, patch),
        };
        let _ = pending.reply.send(Reply::from_result(result));
    }

    pub fn add_for_client(self: &Rc<Self>, item: Add) -> Result<Value, String> {
        self.add_for_client_resolved(item, None)
    }

    fn add_for_client_resolved(
        self: &Rc<Self>,
        mut item: Add,
        selected_media: Option<media::Selection>,
    ) -> Result<Value, String> {
        let source = Url::parse(item.source.trim()).map_err(|_| "Invalid download source")?;
        let id = if let Some(id) = item.request_id.take() {
            if !glib::uuid_string_is_valid(&id) {
                return Err("Request ID must be a UUID".into());
            }
            id.to_ascii_lowercase()
        } else {
            glib::uuid_string_random().to_string()
        };
        item.source = source.as_str().into();
        let bytes = serde_json::to_vec(&item).map_err(display)?;
        let signature = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &bytes)
            .expect("SHA-256 available")
            .to_string();
        let receipt = glib::user_data_dir()
            .join("shelter")
            .join("requests")
            .join(format!("{id}.json"));
        match fs::read(&receipt) {
            Ok(bytes) => {
                let receipt: Receipt = serde_json::from_slice(&bytes).map_err(display)?;
                receipt.replay(&signature, self.inspect(&id).is_ok())?;
                return Ok(json!({"id": id, "reused": true}));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if self.inspect(&id).is_ok() {
                    return Err("Request ID already matches an existing download".into());
                }
            }
            Err(error) => return Err(display(error)),
        }
        let torrent_options =
            !item.files.is_empty() || item.sequential || item.seed_ratio.is_some();
        let kind = match item.kind {
            Kind::Auto
                if torrent::is_magnet(&source)
                    || source.scheme() == "file"
                    || looks_like_torrent(&source) =>
            {
                Kind::Torrent
            }
            Kind::Auto if item.media_format.is_some() => Kind::Media,
            Kind::Auto => Kind::Direct,
            kind => kind,
        };
        if !matches!(kind, Kind::Direct) && item.headers.is_some() {
            return Err("Request headers are supported for direct HTTP downloads".into());
        }
        if torrent_options && !matches!(kind, Kind::Torrent)
            || item.media_format.is_some() && !matches!(kind, Kind::Media)
        {
            return Err("Download options do not match the download kind".into());
        }
        let paused = item.paused.unwrap_or(!self.starts_automatically());
        let folder = item.destination.clone().unwrap_or_else(|| {
            self.desktop_settings()
                .destination(matches!(kind, Kind::Torrent))
        });
        let headers = item
            .headers
            .as_deref()
            .map(parse_request_headers)
            .transpose()?
            .unwrap_or_default();
        let http = matches!(source.scheme(), "http" | "https") && source.host_str().is_some();
        let mut job = direct::Job::new(&source, folder.clone(), !headers.is_empty(), false);
        match kind {
            Kind::Direct if http => {
                if matches!(
                    crate::mediafire::share(&source),
                    Some(crate::mediafire::Share::Folder(_))
                ) {
                    return Err("Use Shelter’s MediaFire folder picker for folder links".into());
                }
                if !headers.is_empty() && crate::mediafire::share(&source).is_some() {
                    return Err("Use a direct file URL to send custom request headers".into());
                }
                job = job.with_connections(self.download_connections());
            }
            Kind::Media if http => {
                let format = match item.media_format.as_deref() {
                    Some("best") => media::Format::Best,
                    Some("audio") => media::Format::Audio,
                    Some("mp3") => media::Format::Mp3,
                    Some(_) => selected_media
                        .as_ref()
                        .ok_or("Preview the media format before adding it")?
                        .format
                        .clone(),
                    None => match self.media_format() {
                        1 => media::Format::Audio,
                        2 => media::Format::Mp3,
                        _ => media::Format::Best,
                    },
                };
                let (title, collection) = selected_media.map_or_else(
                    || (crate::download_name(&source, None), media::is_collection_url(&source)),
                    |selection| (selection.title, selection.collection),
                );
                job = job.with_media(media::Selection {
                    title,
                    format,
                    collection,
                });
            }
            Kind::Torrent
                if http || source.to_file_path().is_ok() || torrent::is_magnet(&source) =>
            {
                validate_indexes(&item.files)?;
                if item
                    .seed_ratio
                    .is_some_and(|ratio| !(0.1..=100.0).contains(&ratio))
                {
                    return Err("Seed ratio must be between 0.1 and 100".into());
                }
                if item.seed_ratio.is_some() && !self.network().map_err(display)?.torrent_uploads {
                    return Err("Enable torrent uploads before setting a seed ratio".into());
                }
                let title = source
                    .query_pairs()
                    .find(|(key, _)| key == "dn")
                    .map_or_else(
                        || {
                            if source.scheme() == "magnet" {
                                "Magnet download".into()
                            } else {
                                crate::download_name(&source, None)
                            }
                        },
                        |(_, title)| title.into_owned(),
                    );
                job = job.with_torrent(torrent::Selection {
                    title,
                    metadata: source
                        .to_file_path()
                        .ok()
                        .map(|path| torrent::load_local_metadata(&path))
                        .transpose()
                        .map_err(display)?,
                    files: item.files.clone(),
                    sequential: item.sequential,
                    seed_ratio: item.seed_ratio,
                    added_trackers: vec![],
                    excluded_trackers: vec![],
                    tracker_urls: vec![],
                });
            }
            _ => return Err("The source is invalid for the selected download kind".into()),
        }
        if !folder.is_absolute() || !folder.is_dir() {
            return Err("Choose an existing local destination directory".into());
        }
        job.use_id(id.clone());
        write_receipt(&receipt, &signature, false)?;
        self.enqueue(job, Some(headers), paused).map_err(display)?;
        write_receipt(&receipt, &signature, true)?;
        Ok(json!({"id": id, "reused": false}))
    }

    fn find_id(&self, id: &str) -> Option<Rc<Entry>> {
        self.entries
            .borrow()
            .iter()
            .find(|entry| entry.job.borrow().id() == id)
            .cloned()
    }

    fn inspect(&self, id: &str) -> Result<Value, String> {
        if let Some(entry) = self.find_id(id) {
            let mut item = snapshot(&entry);
            item["tags"] = json!(self.tag_book.borrow().for_download(id));
            return Ok(item);
        }
        if let Some(row) = self
            .history
            .borrow()
            .iter()
            .find(|row| row.entry.id.as_deref() == Some(id))
        {
            let mut item = history_json(&row.entry);
            item["tags"] = json!(self.tag_book.borrow().for_download(id));
            return Ok(item);
        }
        self.recent
            .borrow()
            .iter()
            .find(|item| item["id"].as_str() == Some(id))
            .cloned()
            .ok_or_else(|| "Download ID not found".into())
    }

    pub(super) fn record_completion(&self, entry: &Entry, path: &Path) {
        let mut recent = self.recent.borrow_mut();
        let mut item = snapshot(entry);
        item["state"] = json!("completed");
        item["file"] = json!(path);
        item["bytes"] = json!(entry.job.borrow().progress().map(|(bytes, _)| bytes));
        item.as_object_mut().unwrap().remove("source");
        recent.push_back(item);
        if recent.len() > 128 {
            recent.pop_front();
        }
    }

    fn control(
        self: &Rc<Self>,
        id: &str,
        action: Control,
        keep_both: bool,
        headers: Option<&str>,
    ) -> Result<Value, String> {
        let entry = self.find_id(id).ok_or("Download ID is not in the queue")?;
        let status = entry.status.get();
        match action {
            Control::Pause if BatchAction::Pause.applies(status) => self.pause(&entry),
            Control::Cancel if BatchAction::Cancel.applies(status) => {
                self.cancel(&entry);
                self.pump();
            }
            Control::Resume | Control::Retry if status.can_start() => {
                let job = entry.job.borrow();
                let supplied = headers.map(parse_request_headers).transpose()?;
                if job.failure.as_ref().is_some_and(|failure| failure.conflict) && !keep_both {
                    return Err("Use --keep-both to retry a destination conflict".into());
                }
                if job.needs_headers
                    && entry.headers.borrow().is_none()
                    && supplied.as_ref().is_none_or(|headers| headers.is_empty())
                {
                    return Err("This download requires --headers-file".into());
                }
                if supplied.is_some() && !job.needs_headers {
                    return Err("This download was queued without custom headers".into());
                }
                drop(job);
                self.schedule(&entry, supplied, keep_both);
                if entry.status.get() == status {
                    return Err("Could not schedule the download".into());
                }
            }
            _ => return Err("The requested action does not apply to this download state".into()),
        }
        self.inspect(id)
    }

    fn edit_client_tags(
        &self,
        id: Option<&str>,
        add: &[String],
        remove: &[String],
    ) -> Result<Value, String> {
        let Some(id) = id else {
            if !add.is_empty() || !remove.is_empty() {
                return Err("A download ID is required to edit tags".into());
            }
            return Ok(json!({"tags": self.tag_book.borrow().names()}));
        };
        self.inspect(id)?;
        let add = add
            .iter()
            .map(|tag| tag_name(tag))
            .collect::<Result<Vec<_>, _>>()?;
        let remove = remove
            .iter()
            .map(|tag| tag_name(tag))
            .collect::<Result<Vec<_>, _>>()?;
        if !add.is_empty() || !remove.is_empty() {
            let ids = [id.to_owned()];
            if !self.update_tags(|book| {
                book.edit(&ids, &add, tags::Edit::Add);
                book.edit(&ids, &remove, tags::Edit::Remove);
            }) {
                return Err("Could not update tags".into());
            }
        }
        Ok(json!({"id": id, "tags": self.tag_book.borrow().for_download(id)}))
    }

    fn client_settings(
        self: &Rc<Self>,
        section: &str,
        update: Option<Value>,
    ) -> Result<Value, String> {
        match (section, update) {
            ("queue", Some(update)) => {
                let settings: Settings = patch(self.settings.get(), update)?;
                if !(1..=super::MAX_LIMIT).contains(&settings.limit)
                    || !(1..=direct::MAX_CONNECTIONS).contains(&settings.connections)
                    || settings.media_format > 2
                    || settings.custom_traffic_kib == 0
                {
                    return Err("One or more queue settings are out of range".into());
                }
                settings.save(&self.settings_path).map_err(display)?;
                self.settings.set(settings);
                self.apply_traffic_limits();
                if let Some(selector) = self.traffic_selector.upgrade() {
                    self.refresh_traffic_label(&selector);
                }
                self.pump();
                Ok(json!(settings))
            }
            ("desktop", Some(update)) => {
                let settings = patch(self.desktop_settings(), update)?;
                self.save_desktop_settings(settings).map_err(display)?;
                Ok(json!(self.desktop_settings()))
            }
            ("network", Some(update)) => {
                let settings: network::Settings = patch(self.network().map_err(display)?, update)?;
                self.save_network(settings).map_err(display)?;
                Ok(json!(self.network().map_err(display)?))
            }
            ("queue", None) => Ok(json!(self.settings.get())),
            ("desktop", None) => Ok(json!(self.desktop_settings())),
            ("network", None) => Ok(json!(self.network().map_err(display)?)),
            ("all", None) => Ok(
                json!({"queue": self.settings.get(), "desktop": self.desktop_settings(), "network": self.network().map_err(display)?}),
            ),
            _ => Err("Choose queue, desktop or network to update settings".into()),
        }
    }

    fn files_for_client(
        self: &Rc<Self>,
        id: &str,
        change: Option<Vec<u32>>,
        reply: std::sync::mpsc::SyncSender<Reply>,
    ) {
        let Some(entry) = self.find_id(id) else {
            let _ = reply.send(Reply::Failure {
                error: "Torrent ID is not in the queue".into(),
            });
            return;
        };
        let mut job = entry.job.borrow().clone();
        if !job.is_torrent() {
            let _ = reply.send(Reply::Failure {
                error: "The download is not a torrent".into(),
            });
            return;
        }
        if let Some(change) = change {
            let result = if entry.status.get().holds_slot() {
                Err("Pause the torrent before changing its file selection".into())
            } else {
                validate_indexes(&change).and_then(|()| {
                    if !job.set_torrent_files(change) || !self.save_job(&entry, job.clone()) {
                        return Err("Could not save torrent file selection".into());
                    }
                    Ok(())
                })
            };
            if let Err(error) = result {
                let _ = reply.send(Reply::Failure { error });
                return;
            }
        }
        let selection = job.torrent_selection().expect("torrent job");
        let files = entry.torrent_files.borrow();
        if files.is_empty() {
            self.preview_for_client(
                job.source().into(),
                selection.metadata.clone(),
                selection.files.clone(),
                reply,
            );
        } else {
            let _ = reply.send(Reply::Success {
                result: json!({"files": &*files, "selected": selection.files}),
            });
        }
    }

    fn preview_for_client(
        &self,
        source: String,
        metadata: Option<String>,
        selected: Vec<u32>,
        reply: std::sync::mpsc::SyncSender<Reply>,
    ) {
        let options = Url::parse(&source).map_err(display).and_then(|source| {
            let settings = self.network().map_err(display)?;
            let policy =
                torrent::Policy::from_settings(&settings, settings.proxy_url().map_err(display)?);
            Ok((source, policy))
        });
        std::thread::spawn(move || {
            let result = options.and_then(|(source, policy)| {
                let preview = torrent::preview_with_metadata(&source, metadata, &policy, &AtomicBool::new(false)).map_err(display)?;
                Ok(json!({"title": preview.title, "files": preview.files, "trackers": preview.trackers, "selected": selected}))
            });
            let _ = reply.send(Reply::from_result(result));
        });
    }

    fn preview_media_for_client(&self, source: String, reply: std::sync::mpsc::SyncSender<Reply>) {
        let options = Url::parse(&source).map_err(display).and_then(|source| {
            let proxy = self
                .network()
                .and_then(|settings| settings.proxy_url())
                .map_err(display)?;
            Ok((source, proxy))
        });
        std::thread::spawn(move || {
            let result = options.and_then(|(source, proxy)| {
                let preview = media::preview(&source, &AtomicBool::new(false), proxy.as_ref())
                    .map_err(display)?;
                let formats = preview
                    .formats
                    .into_iter()
                    .filter_map(|(format, label)| match format {
                        media::Format::Video { id, add_audio } => {
                            Some(json!({"id": id, "label": label, "add_audio": add_audio}))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                Ok(json!({"title": preview.title, "formats": formats}))
            });
            let _ = reply.send(Reply::from_result(result));
        });
    }

    fn add_media_for_client(self: &Rc<Self>, item: Add, reply: std::sync::mpsc::SyncSender<Reply>) {
        if let Some(request_id) = &item.request_id {
            let replay = (|| -> Result<Option<Value>, String> {
                if !glib::uuid_string_is_valid(request_id) {
                    return Err("Request ID must be a UUID".into());
                }
                let id = request_id.to_ascii_lowercase();
                let mut normalized = item.clone();
                normalized.request_id = None;
                normalized.source = Url::parse(normalized.source.trim())
                    .map_err(display)?
                    .to_string();
                let bytes = serde_json::to_vec(&normalized).map_err(display)?;
                let signature = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &bytes)
                    .expect("SHA-256 available")
                    .to_string();
                let path = glib::user_data_dir()
                    .join("shelter")
                    .join("requests")
                    .join(format!("{id}.json"));
                match fs::read(path) {
                    Ok(bytes) => {
                        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(display)?;
                        receipt.replay(&signature, self.inspect(&id).is_ok())?;
                        Ok(Some(json!({"id": id, "reused": true})))
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(display(error)),
                }
            })();
            match replay {
                Ok(Some(value)) => {
                    let _ = reply.send(Reply::Success { result: value });
                    return;
                }
                Err(error) => {
                    let _ = reply.send(Reply::Failure { error });
                    return;
                }
                Ok(None) => {}
            }
        }
        let options = Url::parse(&item.source)
            .map_err(display)
            .and_then(|source| {
                if !matches!(source.scheme(), "http" | "https") {
                    return Err("Media source must be an HTTP URL".into());
                }
                let proxy = self
                    .network()
                    .and_then(|settings| settings.proxy_url())
                    .map_err(display)?;
                Ok((source, proxy))
            });
        let format_id = item.media_format.clone().expect("format ID");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = options.and_then(|(source, proxy)| {
                let preview = media::preview(&source, &AtomicBool::new(false), proxy.as_ref())
                    .map_err(display)?;
                media_selection(preview, &format_id)
            });
            let _ = sender.send(result);
        });
        let queue = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(50), move || {
            match receiver.try_recv() {
                Ok(result) => {
                    let result = result.and_then(|selection| {
                        let queue = queue
                            .upgrade()
                            .ok_or_else(|| "Shelter is closing".to_string())?;
                        if queue.closing.get() {
                            return Err("Shelter is closing".into());
                        }
                        queue.add_for_client_resolved(item.clone(), Some(selection))
                    });
                    let _ = reply.send(Reply::from_result(result));
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let _ = reply.send(Reply::Failure {
                        error: "Media preview stopped unexpectedly".into(),
                    });
                    glib::ControlFlow::Break
                }
            }
        });
    }
}

fn media_selection(preview: media::Preview, format_id: &str) -> Result<media::Selection, String> {
    let format = preview
        .formats
        .into_iter()
        .find_map(|(format, _)| match &format {
            media::Format::Video { id, .. } if id == format_id => Some(format),
            _ => None,
        })
        .ok_or_else(|| "The selected media format is no longer available".to_string())?;
    Ok(media::Selection {
        title: preview.title,
        format,
        collection: preview.collection,
    })
}

pub(crate) fn looks_like_torrent(source: &Url) -> bool {
    source.path().to_ascii_lowercase().ends_with(".torrent")
}

fn validate_indexes(indexes: &[u32]) -> Result<(), String> {
    if indexes.contains(&0) {
        return Err("File indexes must start at 1".into());
    }
    Ok(())
}

fn tag_name(name: &str) -> Result<String, String> {
    let labels = tags::parse(name)?;
    if labels.len() != 1 {
        return Err("Enter one nonempty tag".into());
    }
    Ok(labels.into_iter().next().unwrap())
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn write_receipt(path: &Path, signature: &str, queued: bool) -> Result<(), String> {
    let receipt = Receipt {
        signature: signature.into(),
        queued,
    };
    preferences::write_private(path, &serde_json::to_vec(&receipt).map_err(display)?)
        .map_err(display)
}

fn patch<T: Serialize + DeserializeOwned>(current: T, changes: Value) -> Result<T, String> {
    let mut current = serde_json::to_value(current).map_err(display)?;
    let fields = changes
        .as_object()
        .ok_or("Settings must be a JSON object")?;
    let values = current.as_object_mut().expect("settings object");
    for (key, value) in fields {
        let field = values
            .get_mut(key)
            .ok_or_else(|| format!("Unknown setting {key}"))?;
        *field = value.clone();
    }
    serde_json::from_value(current).map_err(display)
}

fn snapshot(entry: &Entry) -> Value {
    let job = entry.job.borrow();
    let state = match entry.status.get() {
        Status::Waiting => "waiting",
        Status::Active if entry.torrent_activity.borrow().seeding => "seeding",
        Status::Active => "active",
        Status::Pausing => "pausing",
        Status::Paused => "paused",
        Status::Cancelling => "cancelling",
        Status::Cancelled => "cancelled",
        Status::Failed
            if job
                .failure
                .as_ref()
                .is_some_and(|failure| failure.requires_browser) =>
        {
            "browser_session_required"
        }
        Status::Failed => "failed",
    };
    let metrics = entry.metrics.get();
    json!({
        "id": job.id(), "name": entry.row.title().as_str(), "state": state,
        "source": job.source(), "kind": job.kind_label(), "destination": job.directory,
        "bytes": metrics.map(|metrics| metrics.bytes), "total": metrics.and_then(|metrics| metrics.total),
        "error": job.failure.as_ref().map(direct::Failure::status)
    })
}

fn history_json(entry: &history::HistoryEntry) -> Value {
    let state = match entry.outcome() {
        history::Outcome::Completed => "completed",
        history::Outcome::Failed => "failed",
        history::Outcome::Cancelled => "cancelled",
    };
    json!({"id": entry.id, "name": entry.name, "state": state, "bytes": entry.size,
        "file": entry.downloaded_path(), "source": entry.recipe.as_ref().map(direct::Recipe::source)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_add_is_not_replayed_when_its_result_is_unknown() {
        let pending = Receipt {
            signature: "same".into(),
            queued: false,
        };
        assert!(pending
            .replay("same", false)
            .unwrap_err()
            .contains("outcome_unknown"));
        assert!(pending.replay("same", true).is_ok());
        assert!(pending.replay("different", true).is_err());
        let completed = Receipt {
            signature: "same".into(),
            queued: true,
        };
        assert!(completed.replay("same", false).is_ok());
    }

    #[test]
    fn selects_only_a_previewed_media_format_and_preserves_audio_policy() {
        let preview = media::Preview {
            title: "Example".into(),
            collection: false,
            entry_count: 1,
            formats: vec![(
                media::Format::Video {
                    id: "137".into(),
                    add_audio: true,
                },
                "1080p".into(),
            )],
        };
        let selected = media_selection(preview, "137").unwrap();
        assert_eq!(
            selected.format,
            media::Format::Video {
                id: "137".into(),
                add_audio: true
            }
        );
        let preview = media::Preview {
            title: "Example".into(),
            collection: false,
            entry_count: 1,
            formats: vec![],
        };
        assert!(media_selection(preview, "not-found").is_err());
    }
}
