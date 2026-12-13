use crate::{
    direct, estimate_remaining, history, network, parse_request_headers, preferences, report_error,
    tags, torrent, traffic, ui, Update,
};
use adw::prelude::*;
use gtk::{gio, glib};
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant};

mod automation;

const MAX_LIMIT: u32 = 16;
const TRAFFIC_OPTIONS: [(traffic::Mode, &str); 4] = [
    (traffic::Mode::Unlimited, "Sin límite"),
    (traffic::Mode::Balanced, "Equilibrado · 25 MiB/s"),
    (traffic::Mode::Quiet, "Silencioso · 5 MiB/s"),
    (traffic::Mode::Custom, "Personalizado…"),
];

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    limit: u32,
    auto_start: bool,
    auto_clear: bool,
    traffic_mode: traffic::Mode,
    custom_traffic_kib: u32,
    connections: u8,
    media_format: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limit: 3,
            auto_start: true,
            auto_clear: false,
            traffic_mode: traffic::Mode::Unlimited,
            custom_traffic_kib: 1024,
            connections: 1,
            media_format: 0,
        }
    }
}

impl Settings {
    fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(data) => {
                let mut settings: Self = serde_json::from_slice(&data).map_err(io::Error::other)?;
                settings.limit = settings.limit.clamp(1, MAX_LIMIT);
                settings.connections = settings.connections.clamp(1, direct::MAX_CONNECTIONS);
                settings.media_format = settings.media_format.min(2);
                Ok(settings)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().expect("a settings directory");
        fs::create_dir_all(parent)?;
        let temporary = path.with_extension("tmp");
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, self).map_err(io::Error::other)?;
        file.sync_all()?;
        fs::rename(temporary, path)?;
        File::open(parent)?.sync_all()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Waiting,
    Active,
    Pausing,
    Paused,
    Cancelling,
    Cancelled,
    Failed,
}

impl Status {
    fn presentation(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Waiting => ("En espera", "shelter-waiting-symbolic", "dim-label"),
            Self::Active => ("Descargando", "shelter-active-symbolic", "accent"),
            Self::Pausing => ("Pausando", "shelter-paused-symbolic", "warning"),
            Self::Paused => ("Pausado", "shelter-paused-symbolic", "warning"),
            Self::Cancelling => ("Cancelando", "shelter-cancelled-symbolic", "dim-label"),
            Self::Cancelled => ("Cancelado", "shelter-cancelled-symbolic", "dim-label"),
            Self::Failed => ("Fallido", "shelter-failed-symbolic", "error"),
        }
    }

    fn holds_slot(self) -> bool {
        matches!(self, Self::Active | Self::Pausing | Self::Cancelling)
    }

    fn can_start(self) -> bool {
        matches!(self, Self::Paused | Self::Failed | Self::Cancelled)
    }
}

fn status_for(job: &direct::Job, headers_available: bool) -> Status {
    match (&job.failure, job.queue_state) {
        (Some(failure), _) if failure.is_cancelled() => Status::Cancelled,
        (Some(_), _) => Status::Failed,
        (None, direct::QueueState::Waiting) if !job.needs_headers || headers_available => {
            Status::Waiting
        }
        (None, _) => Status::Paused,
    }
}

fn next_waiting(statuses: &[(Status, bool)], limit: u32) -> Option<usize> {
    let running = statuses
        .iter()
        .filter(|(status, _)| status.holds_slot())
        .count();
    (running < limit as usize)
        .then(|| {
            statuses
                .iter()
                .position(|(status, retry_pending)| *status == Status::Waiting && !retry_pending)
        })
        .flatten()
}

const RETRY_DELAYS: [u64; 5] = [2, 5, 15, 30, 60];

fn retry_delay(attempts: usize) -> Option<Duration> {
    RETRY_DELAYS.get(attempts).copied().map(Duration::from_secs)
}

struct Worker {
    torrent_port: u16,
    cancelled: Arc<AtomicBool>,
    paused: Arc<(Mutex<bool>, Condvar)>,
    reannounce: Arc<AtomicBool>,
}

struct Entry {
    row: adw::ActionRow,
    columns: ui::RowColumns,
    metrics: Cell<Option<Metrics>>,
    torrent_activity: RefCell<torrent::Activity>,
    torrent_files: RefCell<Vec<torrent::TorrentFile>>,
    primary: gtk::Button,
    cancel: gtk::Button,
    job: RefCell<direct::Job>,
    headers: RefCell<Option<HeaderMap>>,
    keep_both: Cell<bool>,
    status: Cell<Status>,
    worker: RefCell<Option<Worker>>,
    pending_removal: Cell<Option<bool>>,
    retry_attempts: Cell<usize>,
    retry_generation: Cell<u64>,
    retry_pending: Cell<bool>,
}

impl Entry {
    fn display(&self, status: Status, message: &str) {
        self.status.set(status);
        let (css, icon, label) = match status {
            Status::Waiting => (
                "shelter-waiting",
                "media-playback-pause-symbolic",
                "Pause download",
            ),
            Status::Active => (
                "shelter-active",
                "media-playback-pause-symbolic",
                "Pause download",
            ),
            Status::Pausing => (
                "shelter-active",
                "media-playback-pause-symbolic",
                "Pausing download",
            ),
            Status::Paused => (
                "shelter-paused",
                "media-playback-start-symbolic",
                "Resume download",
            ),
            Status::Cancelling => (
                "shelter-active",
                "shelter-cancelled-symbolic",
                "Cancelling download",
            ),
            Status::Cancelled => (
                "shelter-cancelled",
                "view-refresh-symbolic",
                "Retry download",
            ),
            Status::Failed => ("shelter-failed", "view-refresh-symbolic", "Retry download"),
        };
        self.row.set_widget_name(css);
        self.row.set_subtitle(message);
        self.primary.set_icon_name(icon);
        self.primary.set_tooltip_text(Some(label));
        ui::accessible_label(&self.primary, label);
        self.primary
            .set_sensitive(!matches!(status, Status::Pausing | Status::Cancelling));
        self.cancel.set_visible(matches!(
            status,
            Status::Waiting | Status::Active | Status::Paused
        ));
        let (label, glyph, tone) = status.presentation();
        self.columns.set_state(label, glyph, tone);
        if status != Status::Active {
            let amount = self
                .metrics
                .get()
                .map_or_else(|| glib::format_size(0).to_string(), Metrics::amount);
            self.columns.set_transfer(&amount, "—", "");
            if let Some(metrics) = self.metrics.get() {
                self.columns.progress.set_fraction(
                    metrics
                        .total
                        .filter(|total| *total > 0)
                        .map_or(0.0, |total| (metrics.bytes as f64 / total as f64).min(1.0)),
                );
            }
        } else {
            self.columns.set_transfer("—", "—", "");
        }
    }
}

#[derive(Clone)]
struct HistoryRow {
    row: adw::ActionRow,
    entry: history::HistoryEntry,
}

type RowAction = Box<dyn Fn(&Rc<Queue>, &adw::ActionRow)>;

pub struct Queue {
    list: glib::WeakRef<gtk::ListBox>,
    stack: glib::WeakRef<gtk::Stack>,
    table_metadata: gtk::Box,
    traffic_selector: glib::WeakRef<gtk::MenuButton>,
    traffic_mode: gio::SimpleAction,
    details_split: glib::WeakRef<adw::OverlaySplitView>,
    details: Rc<ui::DetailsPane>,
    settings_path: PathBuf,
    settings: Cell<Settings>,
    desktop_path: PathBuf,
    desktop: RefCell<preferences::Settings>,
    #[cfg(target_os = "linux")]
    inhibitor: Cell<u32>,
    network_path: PathBuf,
    network: RefCell<Result<network::Settings, String>>,
    torrent_watch: RefCell<Option<gtk::gio::FileMonitor>>,
    closing: Cell<bool>,
    traffic: Arc<traffic::Meter>,
    torrent_uploads: Arc<traffic::Meter>,
    entries: RefCell<Vec<Rc<Entry>>>,
    history: RefCell<Vec<HistoryRow>>,
    tag_book: RefCell<tags::Book>,
    tag_filter: gio::SimpleAction,
    tag_selector: glib::WeakRef<gtk::MenuButton>,
    row_ids: RefCell<HashMap<adw::ActionRow, String>>,
    recent: RefCell<VecDeque<serde_json::Value>>,
}

impl Queue {
    pub fn new(library: &ui::Library) -> Rc<Self> {
        let settings_path = glib::user_config_dir().join("shelter").join("queue.json");
        let network_path = settings_path.with_file_name("network.json");
        let desktop_path = settings_path.with_file_name("desktop.json");
        let desktop = preferences::Settings::load(&desktop_path).unwrap_or_else(|error| {
            eprintln!("Could not read desktop preferences: {error}");
            preferences::Settings::default()
        });
        desktop.appearance.apply();
        let network = network::Settings::load(&network_path).map_err(|error| error.to_string());
        let settings = Settings::load(&settings_path).unwrap_or_else(|error| {
            eprintln!("Could not load Shelter queue preferences: {error}");
            Settings::default()
        });
        let torrent_upload_kib = network
            .as_ref()
            .map_or(0, |settings| settings.torrent_upload_kib);
        let traffic = Arc::new(traffic::Meter::new(0));
        traffic.set_limits(
            settings.traffic_mode.rate(settings.custom_traffic_kib),
            settings.traffic_mode.download_cap(),
        );
        let torrent_uploads = Arc::new(traffic::Meter::new(0));
        let (rate, cap) = settings.traffic_mode.upload_limits(torrent_upload_kib);
        torrent_uploads.set_limits(rate, cap);
        Rc::new(Self {
            list: library.list.downgrade(),
            stack: library.stack.downgrade(),
            table_metadata: library.table_metadata.clone(),
            traffic_selector: library.traffic.downgrade(),
            traffic_mode: gio::SimpleAction::new_stateful(
                "mode",
                Some(glib::VariantTy::UINT32),
                &0_u32.to_variant(),
            ),
            details_split: library.details_split.downgrade(),
            details: library.details.clone(),
            settings_path,
            settings: Cell::new(settings),
            desktop_path,
            desktop: RefCell::new(desktop),
            #[cfg(target_os = "linux")]
            inhibitor: Cell::new(0),
            network_path,
            network: RefCell::new(network),
            torrent_watch: RefCell::default(),
            closing: Cell::new(false),
            traffic,
            torrent_uploads,
            entries: RefCell::default(),
            history: RefCell::default(),
            tag_book: RefCell::default(),
            tag_filter: gio::SimpleAction::new_stateful(
                "tag-filter",
                Some(glib::VariantTy::STRING),
                &"".to_variant(),
            ),
            tag_selector: library.tags.downgrade(),
            row_ids: RefCell::default(),
            recent: RefCell::default(),
        })
    }

    pub fn restore(self: &Rc<Self>) {
        let mut completed = std::collections::HashSet::new();
        match history::HistoryStore::new(history::default_path()).load_with_ids() {
            Ok(entries) => {
                for entry in entries {
                    if let Some(id) = &entry.id {
                        completed.insert(id.clone());
                    }
                    let row = adw::ActionRow::builder()
                        .use_markup(false)
                        .title(&entry.name)
                        .build();
                    if let (Some(list), Some(stack)) = (self.list.upgrade(), self.stack.upgrade()) {
                        self.attach_context_menu(&row);
                        let columns = self.make_columns(&row);
                        self.attach_history(&row, entry, &columns);
                        list.prepend(&row);
                        stack.set_visible_child_name("downloads");
                    }
                }
            }
            Err(error) => self.error("Could not read the download history", &error),
        }
        let store = direct::store_path();
        let mut jobs = match direct::Job::load_all(&store) {
            Ok(jobs) => jobs
                .into_iter()
                .filter_map(|job| match job {
                    Ok(job) => Some(job),
                    Err(error) => {
                        self.error("Could not read a download recovery record", &error);
                        None
                    }
                })
                .collect::<Vec<_>>(),
            Err(error) => {
                self.error("Could not load the download queue", &error);
                return;
            }
        };
        jobs.sort_by(|left, right| {
            (left.created_at, left.id()).cmp(&(right.created_at, right.id()))
        });
        for job in jobs {
            if completed.contains(job.id()) {
                if let Err(error) = job.forget(&store) {
                    self.error("Could not finish saving download history", &error);
                }
            } else {
                let headers_path = store.join(format!("{}.headers", job.id()));
                let headers = if job.needs_headers {
                    match crate::request_headers::load(&headers_path) {
                        Ok(headers) if headers.as_ref().is_some_and(|value| !value.is_empty()) => {
                            headers
                        }
                        Ok(_) => None,
                        Err(error) => {
                            self.error("Could not restore private request headers", &error);
                            None
                        }
                    }
                } else {
                    None
                };
                self.insert(job, headers);
            }
        }
        self.pump();
    }

    pub fn starts_automatically(&self) -> bool {
        self.settings.get().auto_start
    }

    pub fn add(self: &Rc<Self>, job: direct::Job, headers: HeaderMap, start_paused: bool) {
        if let Err(error) = self.enqueue(job, Some(headers), start_paused) {
            self.error("Could not save the new download", &error);
        }
    }

    fn enqueue(
        self: &Rc<Self>,
        mut job: direct::Job,
        headers: Option<HeaderMap>,
        start_paused: bool,
    ) -> io::Result<String> {
        let headers = headers.filter(|headers| !headers.is_empty());
        if headers.is_some() {
            job.needs_headers = true;
        }
        job.set_temporary_folder(&self.desktop.borrow().temporary)?;
        job.queue_state = if start_paused || (job.needs_headers && headers.is_none()) {
            direct::QueueState::Paused
        } else {
            direct::QueueState::Waiting
        };
        let store = direct::store_path();
        job.save(&store)?;
        if let Some(headers) = &headers {
            let path = store.join(format!("{}.headers", job.id()));
            if let Err(error) = crate::request_headers::save(&path, headers) {
                let _ = job.remove(&store, false);
                return Err(error);
            }
        }
        let id = job.id().to_owned();
        self.insert(job, headers);
        self.pump();
        Ok(id)
    }

    fn insert(self: &Rc<Self>, job: direct::Job, headers: Option<HeaderMap>) {
        let (Some(list), Some(stack)) = (self.list.upgrade(), self.stack.upgrade()) else {
            return;
        };
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(job.name())
            .title_lines(1)
            .subtitle_lines(2)
            .build();
        let columns = self.make_columns(&row);
        columns.set_source(Some(job.source()), job.created_at, job.kind_label());
        let primary = gtk::Button::builder()
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let cancel = ui::icon_button("shelter-cancelled-symbolic", "Cancel download");
        cancel.set_valign(gtk::Align::Center);
        cancel.add_css_class("flat");
        columns.actions.prepend(&cancel);
        columns.actions.prepend(&primary);
        let status = status_for(&job, headers.is_some());
        let mut message = match status {
            Status::Waiting => "Waiting in queue".into(),
            Status::Paused if job.needs_headers && headers.is_none() => {
                "Paused · request headers required".into()
            }
            Status::Paused if job.queue_state == direct::QueueState::Interrupted => {
                "Paused · interrupted on last run".into()
            }
            Status::Paused => "Paused".into(),
            Status::Cancelled | Status::Failed => job.failure.as_ref().unwrap().status(),
            _ => unreachable!("only persisted states are restored"),
        };
        if let Some((bytes, total)) = job.progress() {
            let downloaded = bytes as f64 / 1_000_000.0;
            let amount = match total {
                Some(total) => format!(
                    "{downloaded:.1} of {:.1} MB saved",
                    total as f64 / 1_000_000.0
                ),
                None => format!("{downloaded:.1} MB saved"),
            };
            message.push_str(&format!(" · {amount}"));
        }
        let entry = Rc::new(Entry {
            row,
            columns,
            metrics: Cell::new(job.progress().map(|(bytes, total)| Metrics {
                bytes,
                total,
                speed: None,
                eta: None,
            })),
            torrent_activity: RefCell::default(),
            torrent_files: RefCell::default(),
            primary,
            cancel,
            job: RefCell::new(job),
            headers: RefCell::new(headers),
            keep_both: Cell::new(false),
            status: Cell::new(status),
            worker: RefCell::default(),
            pending_removal: Cell::new(None),
            retry_attempts: Cell::new(0),
            retry_generation: Cell::new(0),
            retry_pending: Cell::new(false),
        });
        entry.display(status, &message);
        self.attach_context_menu(&entry.row);
        let weak_queue = Rc::downgrade(self);
        let weak_entry = Rc::downgrade(&entry);
        entry.primary.connect_clicked(move |_| {
            if let (Some(queue), Some(entry)) = (weak_queue.upgrade(), weak_entry.upgrade()) {
                match entry.status.get() {
                    Status::Waiting | Status::Active => queue.pause(&entry),
                    status if status.can_start() => queue.resume(&entry),
                    _ => {}
                }
            }
        });
        let weak_queue = Rc::downgrade(self);
        let weak_entry = Rc::downgrade(&entry);
        entry.cancel.connect_clicked(move |_| {
            if let (Some(queue), Some(entry)) = (weak_queue.upgrade(), weak_entry.upgrade()) {
                queue.cancel(&entry);
                queue.pump();
            }
        });
        self.row_ids
            .borrow_mut()
            .insert(entry.row.clone(), entry.job.borrow().id().to_owned());
        list.prepend(&entry.row);
        stack.set_visible_child_name("downloads");
        self.entries.borrow_mut().push(entry);
    }

    fn pump(self: &Rc<Self>) {
        self.update_inhibitor();
        if self.closing.get() {
            return;
        }
        loop {
            let entries = self.entries.borrow();
            let states = entries
                .iter()
                .map(|entry| (entry.status.get(), entry.retry_pending.get()))
                .collect::<Vec<_>>();
            let Some(index) = next_waiting(&states, self.settings.get().limit) else {
                return;
            };
            let entry = entries[index].clone();
            drop(entries);
            self.start(&entry);
            self.update_inhibitor();
        }
    }

    fn start(self: &Rc<Self>, entry: &Rc<Entry>) {
        let (proxy, mut torrent_policy) = match self.network().and_then(|settings| {
            let proxy = settings.proxy_url()?;
            let policy = torrent::Policy::from_settings(&settings, proxy.clone());
            Ok((proxy, policy))
        }) {
            Ok(settings) => settings,
            Err(error) => {
                self.display(
                    entry,
                    Status::Paused,
                    &format!("Could not load network preferences: {error}"),
                );
                return;
            }
        };
        let mut job = entry.job.borrow().clone();
        if job.is_torrent() {
            torrent_policy.upload_budget = Some(self.torrent_uploads.clone());
            if self.entries.borrow().iter().any(|entry| {
                entry
                    .worker
                    .borrow()
                    .as_ref()
                    .is_some_and(|worker| worker.torrent_port == torrent_policy.port)
            }) {
                torrent_policy.port = 0;
            }
        }
        job.queue_state = direct::QueueState::Interrupted;
        job.started_at
            .get_or_insert_with(|| glib::real_time().max(0) as u64);
        if let Err(error) = job.save(&direct::store_path()) {
            self.display(
                entry,
                Status::Paused,
                &format!("Paused · could not save download state: {error}"),
            );
            return;
        }
        *entry.job.borrow_mut() = job.clone();
        self.display(entry, Status::Active, "Starting…");
        entry.columns.progress.set_fraction(0.0);
        let headers = entry.headers.borrow().clone().unwrap_or_default();
        let cancelled = Arc::new(AtomicBool::new(false));
        let paused = Arc::new((Mutex::new(false), Condvar::new()));
        let reannounce = Arc::new(AtomicBool::new(false));
        *entry.worker.borrow_mut() = Some(Worker {
            torrent_port: if job.is_torrent() {
                torrent_policy.port
            } else {
                0
            },
            cancelled: cancelled.clone(),
            paused: paused.clone(),
            reannounce: reannounce.clone(),
        });
        let keep_both = entry.keep_both.get();
        let (sender, receiver) = mpsc::channel();
        let traffic = self.traffic.clone();
        std::thread::spawn(move || {
            let _transfer = traffic.register(job.uses_external_engine());
            let transfer_traffic = traffic::Meter::new(0);
            let controls = direct::Controls {
                updates: &sender,
                cancelled: &cancelled,
                paused: &paused,
                yield_when_paused: true,
                traffic: Some(&traffic),
                transfer_traffic: Some(&transfer_traffic),
                torrent: Some((&torrent_policy, &reannounce)),
                proxy: proxy.as_ref(),
            };
            let result = direct::download(
                &mut job,
                &direct::store_path(),
                &headers,
                keep_both,
                &controls,
            );
            let finish = match result {
                Ok(path) => Finished::Completed(path),
                Err(error) if direct::paused_error(error.as_ref()) => Finished::Paused,
                Err(error) if error.is::<direct::TorrentRedirect>() => {
                    let source = error
                        .downcast::<direct::TorrentRedirect>()
                        .expect("checked torrent redirect")
                        .0;
                    Finished::TorrentRedirect(source)
                }
                Err(error) => Finished::Failed(direct::Failure::new(
                    error.as_ref(),
                    cancelled.load(Ordering::Relaxed),
                )),
            };
            let _ = sender.send(Update::Finished(Box::new(job), finish));
        });
        let weak_queue = Rc::downgrade(self);
        let weak_entry = Rc::downgrade(entry);
        let started = Instant::now();
        let mut initial_bytes = None;
        glib::timeout_add_local(Duration::from_millis(150), move || {
            let (Some(queue), Some(entry)) = (weak_queue.upgrade(), weak_entry.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            loop {
                match receiver.try_recv() {
                    Ok(Update::Name(name)) => entry.row.set_title(&name),
                    Ok(Update::Progress(bytes, total)) if entry.status.get() == Status::Active => {
                        let base = initial_bytes.get_or_insert(bytes);
                        if bytes < *base {
                            *base = bytes;
                        }
                        show_progress(&entry, bytes, total, bytes - *base, started.elapsed());
                    }
                    Ok(Update::Progress(..)) => {}
                    Ok(Update::Torrent(activity)) => {
                        if entry.status.get() == Status::Active {
                            let speed = format!("{}/s", glib::format_size(activity.download_rate));
                            entry.columns.set_transfer(
                                &entry
                                    .metrics
                                    .get()
                                    .map_or_else(|| "—".into(), Metrics::amount),
                                &speed,
                                &format!("{} pares", activity.peers),
                            );
                            if activity.seeding {
                                entry.columns.set_state(
                                    "Compartiendo",
                                    "shelter-completed-symbolic",
                                    "success",
                                );
                            }
                        }
                        *entry.torrent_activity.borrow_mut() = activity;
                    }
                    Ok(Update::TorrentFiles(files)) => *entry.torrent_files.borrow_mut() = files,
                    Ok(Update::Finished(job, finish)) => {
                        queue.finish(&entry, *job, finish);
                        return glib::ControlFlow::Break;
                    }
                    Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        entry.worker.borrow_mut().take();
                        let removed = entry
                            .pending_removal
                            .take()
                            .is_some_and(|trash_data| queue.remove_transfer(&entry, trash_data));
                        if !removed {
                            queue.display(
                                &entry,
                                Status::Paused,
                                "Paused · download process stopped",
                            );
                        }
                        queue.pump();
                        return glib::ControlFlow::Break;
                    }
                }
            }
        });
    }

    fn finish(self: &Rc<Self>, entry: &Rc<Entry>, job: direct::Job, finish: Finished) {
        entry.worker.borrow_mut().take();
        *entry.torrent_activity.borrow_mut() = torrent::Activity::default();
        *entry.job.borrow_mut() = job;
        if let Some(trash_data) = entry.pending_removal.take() {
            if self.remove_transfer(entry, trash_data) {
                self.pump();
                return;
            }
        }
        match finish {
            Finished::Paused => self.display(entry, Status::Paused, "Paused"),
            Finished::TorrentRedirect(source) => {
                if self.remove_transfer(entry, false) {
                    crate::torrent_dialog::show(self, Some(&source));
                    self.pump();
                }
            }
            Finished::Failed(error) => {
                if entry.status.get() == Status::Pausing {
                    let mut job = entry.job.borrow().clone();
                    job.failure = None;
                    job.queue_state = direct::QueueState::Paused;
                    if self.save_job(entry, job) {
                        self.display(entry, Status::Paused, "Paused");
                        self.pump();
                        return;
                    }
                }
                let direct = {
                    let job = entry.job.borrow();
                    !job.is_torrent() && !job.uses_external_engine()
                };
                if direct && error.retryable {
                    if let Some(delay) = retry_delay(entry.retry_attempts.get()) {
                        let mut job = entry.job.borrow().clone();
                        job.failure = None;
                        job.queue_state = direct::QueueState::Waiting;
                        if self.save_job(entry, job) {
                            entry.retry_attempts.set(entry.retry_attempts.get() + 1);
                            let generation = entry.retry_generation.get().wrapping_add(1);
                            entry.retry_generation.set(generation);
                            entry.retry_pending.set(true);
                            self.display(
                                entry,
                                Status::Waiting,
                                &format!(
                                    "Retrying in {} seconds ({} of {})",
                                    delay.as_secs(),
                                    entry.retry_attempts.get(),
                                    RETRY_DELAYS.len()
                                ),
                            );
                            let weak_queue = Rc::downgrade(self);
                            let weak_entry = Rc::downgrade(entry);
                            glib::timeout_add_local_once(delay, move || {
                                if let (Some(queue), Some(entry)) =
                                    (weak_queue.upgrade(), weak_entry.upgrade())
                                {
                                    if entry.retry_pending.get()
                                        && entry.retry_generation.get() == generation
                                        && entry.status.get() == Status::Waiting
                                    {
                                        entry.retry_pending.set(false);
                                        queue.pump();
                                    }
                                }
                            });
                            self.pump();
                            return;
                        }
                    }
                }
                let status = if error.is_cancelled() {
                    Status::Cancelled
                } else {
                    Status::Failed
                };
                entry.job.borrow_mut().failure = Some(error.clone());
                self.display(entry, status, &error.status());
                if status == Status::Failed {
                    self.notify(entry, "Download failed");
                }
            }
            Finished::Completed(path) => {
                self.record_completion(entry, &path);
                self.notify(entry, "Download completed");
                self.entries
                    .borrow_mut()
                    .retain(|candidate| !Rc::ptr_eq(candidate, entry));
                let job = entry.job.borrow();
                let store = direct::store_path();
                if self.settings.get().auto_clear {
                    match job.forget(&store) {
                        Ok(()) => {
                            self.remove_tags(&[job.id().to_owned()]);
                            self.remove_row(&entry.row);
                            self.pump();
                            return;
                        }
                        Err(error) => {
                            self.error("Could not automatically remove the completed entry", &error)
                        }
                    }
                }
                entry.columns.actions.remove(&entry.primary);
                entry.columns.actions.remove(&entry.cancel);
                let history = history::HistoryEntry {
                    id: Some(job.id().into()),
                    name: entry.row.title().to_string(),
                    status: format!("Saved to {}", path.display()),
                    recipe: self
                        .network()
                        .ok()
                        .filter(|settings| !settings.omit_history_sources)
                        .map(|_| job.recipe()),
                    size: job.progress().map(|(bytes, _)| bytes).or(Some(0)),
                    created_at: job.created_at,
                    started_at: job.started_at,
                    completed_at: Some(glib::real_time().max(0) as u64),
                    owned_file: job.completed_file(&path),
                    path: Some(path),
                };
                let history_store = history::HistoryStore::new(history::default_path());
                match history_store.append(history.clone()) {
                    Ok(()) => {
                        if let Err(error) = job.forget(&store) {
                            self.error("Could not finish saving download history", &error);
                        }
                        self.attach_history(&entry.row, history, &entry.columns);
                    }
                    Err(error) => {
                        entry.row.set_widget_name("shelter-completed");
                        entry.row.set_subtitle(&format!(
                            "{} · Could not save history: {error}",
                            history.status
                        ));
                        entry.columns.set_state(
                            "Completado",
                            "shelter-completed-symbolic",
                            "success",
                        );
                        entry.columns.progress.set_fraction(1.0);
                        self.attach_open(&entry.columns, &history);
                    }
                }
                self.invalidate();
            }
        }
        self.pump();
    }

    pub fn load_tags(&self) {
        match tags::Store::user().load() {
            Ok(book) => *self.tag_book.borrow_mut() = book,
            Err(error) => self.error("Could not load tags", &error),
        }
    }

    pub fn attach_tag_filter(self: &Rc<Self>, library: &ui::Library) {
        self.tag_filter.connect_activate(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            move |action, target| {
                if let Some(target) = target {
                    action.set_state(target);
                    queue.refresh_tag_label();
                    queue.refresh_tag_results();
                }
            }
        ));
        library.window.add_action(&self.tag_filter);
        ui::action(
            &library.window,
            "manage-tags",
            &[],
            glib::clone!(
                #[weak(rename_to = queue)]
                self,
                move || {
                    if let Some(parent) = queue.parent() {
                        queue.manage_tags(&parent);
                    }
                }
            ),
        );
        library.attach_filter(self);
        self.refresh_tag_menu();
    }

    fn refresh_tag_menu(&self) {
        let Some(button) = self.tag_selector.upgrade() else {
            return;
        };
        let names = self.tag_book.borrow().names();
        let current = self.tag_filter.state().unwrap();
        if !names.iter().any(|name| current.str() == Some(name)) {
            self.tag_filter.set_state(&"".to_variant());
        }
        let filter = gio::Menu::new();
        for (label, value) in std::iter::once(("Todas las etiquetas", ""))
            .chain(names.iter().map(|name| (name.as_str(), name.as_str())))
        {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some("win.tag-filter"), Some(&value.to_variant()));
            filter.append_item(&item);
        }
        let menu = gio::Menu::new();
        menu.append_section(None, &filter);
        let actions = gio::Menu::new();
        actions.append(Some("Gestionar etiquetas…"), Some("win.manage-tags"));
        menu.append_section(None, &actions);
        button.set_menu_model(Some(&menu));
        self.refresh_tag_label();
    }

    fn refresh_tag_results(&self) {
        self.invalidate();
        if let Some(list) = self.list.upgrade() {
            for row in list.selected_rows() {
                if !row.is_child_visible() {
                    list.unselect_row(&row);
                }
            }
        }
        self.update_details();
    }

    fn refresh_tag_label(&self) {
        if let Some(button) = self.tag_selector.upgrade() {
            let state = self.tag_filter.state().unwrap();
            let tag = state.str().unwrap();
            let label = if tag.is_empty() {
                "Etiquetas".into()
            } else if tag.chars().count() > 16 {
                format!("{}…", tag.chars().take(15).collect::<String>())
            } else {
                tag.to_owned()
            };
            button.set_label(&label);
            let description = if tag.is_empty() {
                "Filtrar por etiquetas".to_owned()
            } else {
                format!("Filtrar por etiquetas · {tag}")
            };
            button.set_tooltip_text(Some(&description));
            ui::accessible_label(&button, &description);
        }
    }

    pub fn matches_tag(&self, row: &adw::ActionRow) -> bool {
        let state = self.tag_filter.state().unwrap();
        let tag = state.str().unwrap();
        tag.is_empty()
            || self.row_ids.borrow().get(row).is_some_and(|id| {
                self.tag_book
                    .borrow()
                    .for_download(id)
                    .iter()
                    .any(|name| name == tag)
            })
    }

    fn tag_id(&self, row: &adw::ActionRow) -> Option<String> {
        self.row_ids.borrow().get(row).cloned()
    }

    fn tags_for_id(&self, id: Option<&str>) -> Vec<String> {
        id.map_or_else(Vec::new, |id| {
            self.tag_book.borrow().for_download(id).to_vec()
        })
    }

    fn update_tags(&self, operation: impl FnOnce(&mut tags::Book)) -> bool {
        match tags::Store::user().update(operation) {
            Ok(book) => {
                *self.tag_book.borrow_mut() = book;
                self.refresh_tag_menu();
                self.refresh_tag_results();
                true
            }
            Err(error) => {
                self.error("Could not save tags", &error);
                false
            }
        }
    }

    fn remove_tags(&self, ids: &[String]) {
        if ids
            .iter()
            .any(|id| !self.tag_book.borrow().for_download(id).is_empty())
        {
            self.update_tags(|book| book.remove_downloads(ids));
        }
    }

    fn selected_actions(&self) -> Vec<adw::ActionRow> {
        self.selected_rows()
            .into_iter()
            .filter_map(|row| row.downcast::<adw::ActionRow>().ok())
            .collect()
    }

    fn edit_tags(self: &Rc<Self>, rows: Vec<adw::ActionRow>) {
        let ids = rows
            .iter()
            .filter_map(|row| self.tag_id(row))
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return;
        }
        let Some(parent) = self.parent() else {
            return;
        };
        let dialog = gtk::Dialog::builder()
            .transient_for(&parent)
            .modal(true)
            .title("Edit Tags")
            .build();
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        let save = dialog.add_button("Save", gtk::ResponseType::Accept);
        save.add_css_class("suggested-action");
        dialog.set_default_response(gtk::ResponseType::Accept);
        let area = dialog.content_area();
        area.set_spacing(10);
        area.set_margin_start(18);
        area.set_margin_end(18);
        area.set_margin_top(12);
        area.set_margin_bottom(12);
        let operation = gtk::DropDown::from_strings(&["Add Tags", "Remove Tags"]);
        ui::accessible_label(&operation, "Tag operation");
        if ids.len() > 1 {
            area.append(&operation);
        }
        let input = gtk::Entry::builder()
            .width_chars(30)
            .activates_default(true)
            .placeholder_text("Work, Archive")
            .build();
        if ids.len() == 1 {
            input.set_text(&self.tag_book.borrow().for_download(&ids[0]).join(", "));
        }
        let help = gtk::Label::builder()
            .label("Separate tags with commas.")
            .xalign(0.0)
            .build();
        ui::accessible_label(&input, "Tags separated by commas");
        area.append(&help);
        area.append(&input);
        let validation = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["error"])
            .build();
        area.append(&validation);
        let queue = self.clone();
        dialog.connect_response(glib::clone!(
            #[weak]
            input,
            #[weak]
            validation,
            move |dialog, response| {
                if response == gtk::ResponseType::Accept {
                    let labels = match tags::parse(&input.text()) {
                        Ok(labels) => labels,
                        Err(error) => {
                            validation.set_text(&error);
                            input.grab_focus();
                            return;
                        }
                    };
                    let edit = if ids.len() == 1 {
                        tags::Edit::Replace
                    } else if operation.selected() == 0 {
                        tags::Edit::Add
                    } else {
                        tags::Edit::Remove
                    };
                    if !queue.update_tags(|book| book.edit(&ids, &labels, edit)) {
                        return;
                    }
                }
                dialog.close();
            }
        ));
        dialog.present();
        input.grab_focus();
    }

    fn manage_tags(self: &Rc<Self>, parent: &gtk::Window) {
        let names = self.tag_book.borrow().names();
        if names.is_empty() {
            report_error(
                parent,
                "No hay etiquetas",
                "Selecciona una descarga y usa «Editar etiquetas» para crear una.",
            );
            return;
        }
        let values = names.iter().map(String::as_str).collect::<Vec<_>>();
        let dialog = gtk::Dialog::builder()
            .transient_for(parent)
            .modal(true)
            .title("Gestionar etiquetas")
            .build();
        dialog.add_button("Cancelar", gtk::ResponseType::Cancel);
        let delete =
            dialog.add_button("Quitar de todas las descargas", gtk::ResponseType::Other(1));
        delete.add_css_class("destructive-action");
        dialog.add_button("Renombrar", gtk::ResponseType::Accept);
        let area = dialog.content_area();
        area.set_spacing(10);
        area.set_margin_start(18);
        area.set_margin_end(18);
        area.set_margin_top(12);
        area.set_margin_bottom(12);
        let select = gtk::DropDown::from_strings(&values);
        ui::accessible_label(&select, "Etiqueta existente");
        let input = gtk::Entry::builder()
            .placeholder_text("Nuevo nombre")
            .build();
        ui::accessible_label(&input, "Nuevo nombre");
        let validation = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["error"])
            .build();
        area.append(&select);
        area.append(&input);
        area.append(&validation);
        let queue = self.clone();
        dialog.connect_response(glib::clone!(
            #[weak]
            select,
            #[weak]
            input,
            #[weak]
            validation,
            move |dialog, response| {
                if let Some(current) = dropdown_text(&select) {
                    let saved = match response {
                        gtk::ResponseType::Accept => {
                            let Ok(labels) = tags::parse(&input.text()) else {
                                validation.set_text("Enter a name of up to 40 characters.");
                                input.grab_focus();
                                return;
                            };
                            if labels.len() != 1 {
                                validation.set_text("Enter one tag name.");
                                input.grab_focus();
                                return;
                            }
                            queue.update_tags(|book| book.rename(&current, &labels[0]))
                        }
                        gtk::ResponseType::Other(1) => {
                            queue.update_tags(|book| book.remove_name(&current))
                        }
                        _ => true,
                    };
                    if !saved {
                        return;
                    }
                }
                dialog.close();
            }
        ));
        dialog.present();
        select.grab_focus();
    }

    fn make_columns(self: &Rc<Self>, row: &adw::ActionRow) -> ui::RowColumns {
        let more = ui::icon_button("view-more-symbolic", "Más acciones de la descarga");
        more.add_css_class("flat");
        let queue = Rc::downgrade(self);
        more.connect_clicked(glib::clone!(
            #[weak]
            row,
            move |button| {
                if let Some(queue) = queue.upgrade() {
                    queue.context_menu(&row, button.upcast_ref(), None);
                }
            }
        ));
        ui::RowColumns::new(row, &self.table_metadata, &more)
    }

    fn attach_open(self: &Rc<Self>, columns: &ui::RowColumns, entry: &history::HistoryEntry) {
        if let Some(path) = entry.downloaded_path() {
            let button = ui::icon_button("document-open-symbolic", "Open downloaded file");
            button.set_valign(gtk::Align::Center);
            button.add_css_class("flat");
            let queue = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(queue) = queue.upgrade() {
                    queue.open_path(&path);
                }
            });
            columns.actions.prepend(&button);
        }
    }

    fn open_path(&self, path: &Path) {
        if !path.exists() {
            self.error(
                "Could not open the downloaded file",
                &io::Error::other("The file no longer exists."),
            );
            return;
        }
        ui::open_file(path, self.parent().as_ref());
    }

    fn find_transfer(&self, row: &adw::ActionRow) -> Option<Rc<Entry>> {
        self.entries
            .borrow()
            .iter()
            .find(|entry| &entry.row == row)
            .cloned()
    }

    fn find_history(&self, row: &adw::ActionRow) -> Option<history::HistoryEntry> {
        self.history
            .borrow()
            .iter()
            .find(|entry| &entry.row == row)
            .map(|entry| entry.entry.clone())
    }

    fn detail_for(&self, row: &adw::ActionRow) -> Option<ui::Detail> {
        let name = row.title().to_string();
        if let Some(transfer) = self.find_transfer(row) {
            let job = transfer.job.borrow();
            let status = transfer.status.get();
            let metrics = transfer.metrics.get();
            let progress = metrics.and_then(|metrics| {
                metrics
                    .total
                    .filter(|total| *total > 0)
                    .map(|total| (metrics.bytes as f64 / total as f64).min(1.0))
            });
            let (state, icon, tone) = status.presentation();
            return Some(ui::Detail {
                name,
                state,
                icon,
                tone,
                source: Some(job.source().into()),
                destination: Some(job.directory.clone()),
                kind: job.kind_label(),
                amount: Some(
                    metrics.map_or_else(|| glib::format_size(0).to_string(), Metrics::amount),
                ),
                progress,
                indeterminate: status == Status::Active && progress.is_none(),
                speed: metrics
                    .filter(|metrics| status == Status::Active && metrics.speed.is_some())
                    .map(Metrics::speed_text),
                eta: metrics
                    .filter(|_| status == Status::Active)
                    .and_then(|metrics| metrics.eta.map(duration_label)),
                message: if status == Status::Active && job.is_torrent() {
                    let activity = transfer.torrent_activity.borrow();
                    Some(format!(
                        "{} pares · ↑ {}/s",
                        activity.peers,
                        glib::format_size(activity.upload_rate)
                    ))
                } else {
                    row.subtitle()
                        .map(|status| status.to_string())
                        .filter(|_| status != Status::Active)
                },
                tags: self.tags_for_id(Some(job.id())),
                file: None,
                created_at: job.created_at,
                started_at: job.started_at,
                completed_at: None,
            });
        }
        let item = self.find_history(row)?;
        let file = item.downloaded_path();
        let destination = file
            .as_ref()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .or_else(|| {
                item.recipe
                    .as_ref()
                    .map(|recipe| recipe.directory().to_owned())
            });
        let source = item
            .recipe
            .as_ref()
            .map(|recipe| recipe.source().to_owned());
        let kind = item
            .recipe
            .as_ref()
            .map_or("Descarga", direct::Recipe::kind_label);
        let outcome = item.outcome();
        let (state, icon, tone) = match outcome {
            history::Outcome::Completed => ("Completado", "shelter-completed-symbolic", "success"),
            history::Outcome::Failed => Status::Failed.presentation(),
            history::Outcome::Cancelled => Status::Cancelled.presentation(),
        };
        Some(ui::Detail {
            name,
            state,
            icon,
            tone,
            source,
            destination,
            kind,
            file,
            amount: item.size.map(|bytes| glib::format_size(bytes).to_string()),
            progress: (outcome == history::Outcome::Completed).then_some(1.0),
            indeterminate: false,
            speed: None,
            eta: None,
            tags: self.tags_for_id(item.id.as_deref()),
            message: (outcome != history::Outcome::Completed).then_some(item.status),
            created_at: item.created_at,
            started_at: item.started_at,
            completed_at: item.completed_at,
        })
    }

    pub fn attach_details(self: &Rc<Self>, library: &ui::Library) {
        let split = &library.details_split;
        library.list.connect_selected_rows_changed(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            move |_| {
                queue.update_details();
                queue.details.reset_scroll();
            }
        ));
        self.details.close.connect_clicked(glib::clone!(
            #[weak]
            split,
            move |_| split.set_show_sidebar(false)
        ));
        let list = &library.list;
        split.connect_show_sidebar_notify(glib::clone!(
            #[weak]
            list,
            #[weak(rename_to = queue)]
            self,
            move |split| {
                if !split.shows_sidebar() && queue.single_selected().is_some() {
                    list.unselect_all();
                }
            }
        ));
        self.details.primary.connect_clicked(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            move |_| {
                if let Some(row) = queue.single_selected() {
                    if let Some(entry) = queue.find_transfer(&row) {
                        entry.primary.emit_clicked();
                    } else {
                        queue.file_action(&row, FileAction::Open);
                    }
                }
            }
        ));
        self.details.more.connect_clicked(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            move |button| {
                if let Some(row) = queue.single_selected() {
                    queue.context_menu(&row, button.upcast_ref(), None);
                }
            }
        ));
        self.details.copy_source.connect_clicked(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            move |_| {
                if let Some(row) = queue.single_selected() {
                    queue.file_action(&row, FileAction::Copy);
                    queue.details.source_copied();
                }
            }
        ));
        self.details.edit_tags.connect_clicked(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            move |_| {
                if let Some(row) = queue.single_selected() {
                    queue.edit_tags(vec![row]);
                }
            }
        ));
    }

    fn single_selected(&self) -> Option<adw::ActionRow> {
        match self.selected_actions().as_slice() {
            [row] => Some(row.clone()),
            _ => None,
        }
    }

    fn update_details(&self) {
        let Some(split) = self.details_split.upgrade() else {
            return;
        };
        let data = self
            .single_selected()
            .and_then(|row| self.detail_for(&row).map(|detail| (row, detail)));
        let Some((row, detail)) = data else {
            split.set_show_sidebar(false);
            return;
        };
        let primary = if detail.file.is_some() {
            Some(("Abrir", "document-open-symbolic"))
        } else {
            self.find_transfer(&row)
                .and_then(|entry| match entry.status.get() {
                    Status::Waiting | Status::Active => {
                        Some(("Pausar", "media-playback-pause-symbolic"))
                    }
                    Status::Paused => Some(("Reanudar", "media-playback-start-symbolic")),
                    Status::Failed | Status::Cancelled => {
                        Some(("Reintentar", "view-refresh-symbolic"))
                    }
                    Status::Pausing | Status::Cancelling => None,
                })
        };
        self.details.update(&detail, primary);
        split.set_show_sidebar(true);
    }

    pub fn show_row_details(&self, row: &adw::ActionRow) {
        if let Some(list) = self.list.upgrade() {
            if self.single_selected().as_ref() != Some(row) {
                list.unselect_all();
                list.select_row(Some(row));
            } else {
                self.update_details();
            }
        }
    }

    pub fn show_selected_details(self: &Rc<Self>) {
        let rows = self.selected_actions();
        match rows.as_slice() {
            [] => (),
            [_] => self.update_details(),
            _ => self.show_batch_details(rows),
        }
    }

    fn show_batch_details(self: &Rc<Self>, rows: Vec<adw::ActionRow>) {
        let Some(parent) = self.parent() else {
            return;
        };
        let inspector = ui::BatchInspector::new(&parent);
        let update = {
            let queue = Rc::downgrade(self);
            let rows = rows.clone();
            move || {
                queue.upgrade().map(|queue| {
                    rows.iter()
                        .filter_map(|row| queue.detail_for(row))
                        .collect::<Vec<_>>()
                })
            }
        };
        inspector.bind(update);
        for (label, action) in [
            ("Pause", BatchAction::Pause),
            ("Resume", BatchAction::Resume),
            ("Cancel", BatchAction::Cancel),
            ("Retry", BatchAction::Retry),
        ] {
            let queue = Rc::downgrade(self);
            let rows = rows.clone();
            let button = gtk::Button::with_label(label);
            inspector.add_action(&button);
            let action_queue = queue.clone();
            let action_rows = rows.clone();
            button.connect_clicked(move |_| {
                if let Some(queue) = action_queue.upgrade() {
                    let entries = action_rows
                        .iter()
                        .filter_map(|row| queue.find_transfer(row))
                        .filter(|entry| action.applies(entry.status.get()))
                        .collect();
                    queue.apply_targets(action, entries);
                }
            });
            inspector.when_updated(move |_| {
                button.set_sensitive(queue.upgrade().is_some_and(|queue| {
                    rows.iter()
                        .filter_map(|row| queue.find_transfer(row))
                        .any(|entry| action.applies(entry.status.get()))
                }));
            });
        }
        let edit = gtk::Button::with_label("Edit Tags…");
        inspector.add_action(&edit);
        let queue = Rc::downgrade(self);
        edit.connect_clicked(move |_| {
            if let Some(queue) = queue.upgrade() {
                queue.edit_tags(rows.clone());
            }
        });
        inspector.present();
    }

    fn file_action(&self, row: &adw::ActionRow, action: FileAction) {
        let Some(detail) = self.detail_for(row) else {
            return;
        };
        match (action, detail.file, detail.source) {
            (FileAction::Open, Some(path), _) => self.open_path(&path),
            (FileAction::Reveal, Some(path), _) => ui::reveal_file(path, self.parent()),
            (FileAction::Copy, _, Some(source)) => row.clipboard().set_text(&source),
            _ => {}
        }
    }

    fn attach_context_menu(self: &Rc<Self>, row: &adw::ActionRow) {
        let click = gtk::GestureClick::builder().button(3).build();
        let queue = Rc::downgrade(self);
        click.connect_pressed(glib::clone!(
            #[weak]
            row,
            move |click, _, x, y| {
                if let Some(queue) = queue.upgrade() {
                    click.set_state(gtk::EventSequenceState::Claimed);
                    queue.context_menu(&row, row.upcast_ref(), Some((x as i32, y as i32)));
                }
            }
        ));
        row.add_controller(click);
        let key = gtk::EventControllerKey::new();
        let queue = Rc::downgrade(self);
        key.connect_key_pressed(glib::clone!(
            #[weak]
            row,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| {
                if key == gtk::gdk::Key::Menu
                    || (key == gtk::gdk::Key::F10
                        && modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK))
                {
                    if let Some(queue) = queue.upgrade() {
                        queue.context_menu(&row, row.upcast_ref(), None);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            }
        ));
        row.add_controller(key);
    }

    fn context_menu(
        self: &Rc<Self>,
        row: &adw::ActionRow,
        anchor: &gtk::Widget,
        location: Option<(i32, i32)>,
    ) {
        let Some(detail) = self.detail_for(row) else {
            return;
        };
        let menu = gio::Menu::new();
        let general = gio::Menu::new();
        let files = gio::Menu::new();
        let transfer = gio::Menu::new();
        let removal = gio::Menu::new();
        let actions = gio::SimpleActionGroup::new();
        let queue = Rc::downgrade(self);
        let mut index = 0;
        let mut add = |section: &gio::Menu, label: &str, handler: RowAction| {
            let name = format!("item-{index}");
            index += 1;
            let action = gio::SimpleAction::new(&name, None);
            let queue = queue.clone();
            action.connect_activate(glib::clone!(
                #[weak]
                row,
                move |_, _| {
                    if let Some(queue) = queue.upgrade() {
                        handler(&queue, &row);
                    }
                }
            ));
            section.append(Some(label), Some(&format!("row.{name}")));
            actions.add_action(&action);
        };
        add(
            &general,
            "Detalles",
            Box::new(|queue, row| queue.show_row_details(row)),
        );
        add(
            &general,
            "Editar etiquetas…",
            Box::new(|queue, row| queue.edit_tags(vec![row.clone()])),
        );
        if self.find_transfer(row).is_some_and(|entry| {
            entry
                .job
                .borrow()
                .failure
                .as_ref()
                .is_some_and(|failure| failure.requires_browser)
        }) {
            add(
                &general,
                "Abrir origen en el navegador",
                Box::new(|queue, row| {
                    if let Some(entry) = queue.find_transfer(row) {
                        let job = entry.job.borrow();
                        if let Err(error) = gio::AppInfo::launch_default_for_uri(
                            job.source(),
                            gio::AppLaunchContext::NONE,
                        ) {
                            if let Some(parent) = queue.parent() {
                                report_error(
                                    &parent,
                                    "No se pudo abrir el navegador",
                                    &error.to_string(),
                                );
                            }
                        }
                    }
                }),
            );
        }
        if self.find_transfer(row).is_some_and(|entry| {
            entry.job.borrow().is_torrent() && entry.status.get() == Status::Active
        }) {
            add(
                &general,
                "Rastreadores del torrent…",
                Box::new(|queue, row| {
                    let (Some(entry), Some(parent)) = (queue.find_transfer(row), queue.parent())
                    else {
                        return;
                    };
                    crate::torrent_dialog::trackers(
                        &parent,
                        &entry.torrent_activity.borrow().trackers,
                    );
                }),
            );
            add(
                &general,
                "Volver a anunciar el torrent",
                Box::new(|queue, row| {
                    if let Some(entry) = queue.find_transfer(row) {
                        if let Some(worker) = entry.worker.borrow().as_ref() {
                            worker.reannounce.store(true, Ordering::Relaxed);
                        }
                    }
                }),
            );
        }
        if self
            .find_transfer(row)
            .is_some_and(|entry| entry.job.borrow().is_torrent() && entry.status.get().can_start())
        {
            add(
                &general,
                "Editar rastreadores…",
                Box::new(|queue, row| {
                    let (Some(entry), Some(parent)) = (queue.find_transfer(row), queue.parent())
                    else {
                        return;
                    };
                    let job = entry.job.borrow();
                    let Some(selection) = job.torrent_selection() else {
                        return;
                    };
                    let entry = Rc::downgrade(&entry);
                    crate::torrent_dialog::edit_trackers(
                        &parent,
                        selection,
                        glib::clone!(
                            #[weak]
                            queue,
                            #[upgrade_or]
                            false,
                            move |added, excluded| {
                                let Some(entry) = entry.upgrade() else {
                                    return false;
                                };
                                let mut updated = entry.job.borrow().clone();
                                updated.set_torrent_trackers(added, excluded);
                                queue.save_job(&entry, updated)
                            }
                        ),
                    );
                }),
            );
        }
        for (label, action) in [
            ("Abrir archivo", FileAction::Open),
            ("Mostrar en la carpeta", FileAction::Reveal),
            ("Copiar enlace de origen", FileAction::Copy),
        ] {
            if action.available(&detail) {
                add(
                    &files,
                    label,
                    Box::new(move |queue, row| queue.file_action(row, action)),
                );
            }
        }
        if let Some(entry) = self.find_transfer(row) {
            for (label, action) in [
                ("Pausar", BatchAction::Pause),
                ("Reanudar", BatchAction::Resume),
                ("Cancelar", BatchAction::Cancel),
                ("Reintentar", BatchAction::Retry),
            ] {
                if action.applies(entry.status.get()) {
                    add(
                        &transfer,
                        label,
                        Box::new(move |queue, row| {
                            if let Some(entry) = queue.find_transfer(row) {
                                queue.apply_targets(action, VecDeque::from([entry]));
                            }
                        }),
                    );
                }
            }
            add(
                &removal,
                "Quitar entrada",
                Box::new(|queue, row| {
                    if let Some(entry) = queue.find_transfer(row) {
                        queue.remove_transfers(vec![entry], false);
                    }
                }),
            );
            if entry.pending_removal.get().is_none() {
                add(
                    &removal,
                    "Mover archivo a la papelera…",
                    Box::new(|queue, row| {
                        if let Some(entry) = queue
                            .find_transfer(row)
                            .filter(|entry| entry.pending_removal.get().is_none())
                        {
                            queue.confirm_trash(vec![entry], vec![]);
                        }
                    }),
                );
            }
        } else if let Some(item) = self.find_history(row) {
            if let Some(recipe) = item.recipe {
                add(
                    &transfer,
                    "Volver a descargar",
                    Box::new(move |queue, _| queue.redownload(&recipe)),
                );
            }
            add(
                &removal,
                "Quitar del historial",
                Box::new(|queue, row| queue.remove_history(row)),
            );
            if item.owned_file.is_some() {
                add(
                    &removal,
                    "Mover archivo a la papelera…",
                    Box::new(|queue, row| {
                        let item = queue
                            .history
                            .borrow()
                            .iter()
                            .find(|item| &item.row == row && item.entry.owned_file.is_some())
                            .cloned();
                        if let Some(item) = item {
                            queue.confirm_trash(vec![], vec![item]);
                        }
                    }),
                );
            }
        }
        for section in [&general, &files, &transfer, &removal] {
            if section.n_items() > 0 {
                menu.append_section(None, section);
            }
        }
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(anchor);
        popover.insert_action_group("row", Some(&actions));
        popover.connect_closed(|popover| popover.unparent());
        if let Some((x, y)) = location {
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x, y, 1, 1)));
        }
        popover.popup();
    }

    fn redownload(self: &Rc<Self>, recipe: &direct::Recipe) {
        match recipe.fresh_job() {
            Ok(job) => {
                if let Err(error) = self.enqueue(job, None, !self.starts_automatically()) {
                    self.error("Could not save the new download", &error);
                }
            }
            Err(error) => self.error("Could not retry the download", &error),
        }
    }

    fn attach_history(
        self: &Rc<Self>,
        row: &adw::ActionRow,
        entry: history::HistoryEntry,
        columns: &ui::RowColumns,
    ) {
        let outcome = entry.outcome();
        let (key, label, icon, tone) = match outcome {
            history::Outcome::Completed => (
                "shelter-completed",
                "Completado",
                "shelter-completed-symbolic",
                "success",
            ),
            history::Outcome::Failed => (
                "shelter-failed",
                "Fallido",
                "shelter-failed-symbolic",
                "error",
            ),
            history::Outcome::Cancelled => (
                "shelter-cancelled",
                "Cancelado",
                "shelter-cancelled-symbolic",
                "dim-label",
            ),
        };
        row.set_widget_name(key);
        row.set_subtitle(&entry.status);
        row.set_title_lines(1);
        row.set_subtitle_lines(1);
        columns.set_state(label, icon, tone);
        columns.set_source(
            entry.recipe.as_ref().map(direct::Recipe::source),
            entry.created_at,
            entry.recipe.as_ref().map_or("", direct::Recipe::kind_label),
        );
        columns
            .progress
            .set_fraction(if outcome == history::Outcome::Completed {
                1.0
            } else {
                0.0
            });
        let amount = entry
            .size
            .map_or_else(|| "—".into(), |bytes| glib::format_size(bytes).to_string());
        columns.set_transfer(&amount, "—", "");
        self.attach_open(columns, &entry);
        if let Some(id) = &entry.id {
            self.row_ids.borrow_mut().insert(row.clone(), id.clone());
        }
        self.history.borrow_mut().push(HistoryRow {
            row: row.clone(),
            entry,
        });
    }

    fn remove_history(&self, row: &adw::ActionRow) {
        let selected = self
            .history
            .borrow()
            .iter()
            .filter(|item| &item.row == row)
            .cloned()
            .collect();
        self.remove_history_entries(selected, false);
    }

    fn remove_history_entries(&self, items: Vec<HistoryRow>, trash_data: bool) {
        let items = items
            .into_iter()
            .filter(|item| {
                if trash_data {
                    let Some(file) = &item.entry.owned_file else {
                        return false;
                    };
                    if let Err(error) = file.trash() {
                        self.error("Could not move a downloaded file to Trash", &error);
                        return false;
                    }
                }
                true
            })
            .collect::<Vec<_>>();
        if items.is_empty() {
            return;
        }
        let records = items
            .iter()
            .map(|item| item.entry.clone())
            .collect::<Vec<_>>();
        match history::HistoryStore::new(history::default_path()).remove_entries(&records) {
            Ok(()) => {
                self.history
                    .borrow_mut()
                    .retain(|candidate| !items.iter().any(|item| item.row == candidate.row));
                let ids = items
                    .iter()
                    .filter_map(|item| item.entry.id.clone())
                    .collect::<Vec<_>>();
                self.remove_tags(&ids);
                for item in items {
                    self.remove_row(&item.row);
                }
            }
            Err(error) => self.error("Could not remove download history entries", &error),
        }
    }

    fn remove_transfer(&self, entry: &Rc<Entry>, trash_data: bool) -> bool {
        match entry.job.borrow().remove(&direct::store_path(), trash_data) {
            Ok(()) => {
                self.entries
                    .borrow_mut()
                    .retain(|candidate| !Rc::ptr_eq(candidate, entry));
                self.remove_tags(&[entry.job.borrow().id().to_owned()]);
                self.remove_row(&entry.row);
                true
            }
            Err(error) => {
                self.error("Could not remove the download", &error);
                false
            }
        }
    }

    fn remove_transfers(self: &Rc<Self>, entries: Vec<Rc<Entry>>, trash_data: bool) {
        for entry in entries {
            if entry.status.get().holds_slot() {
                entry.pending_removal.set(Some(trash_data));
                self.cancel(&entry);
                self.display(&entry, Status::Cancelling, "Stopping before removal…");
            } else {
                self.remove_transfer(&entry, trash_data);
            }
        }
        self.pump();
    }

    fn remove_row(&self, row: &adw::ActionRow) {
        self.row_ids.borrow_mut().remove(row);
        if let Some(list) = self.list.upgrade() {
            list.remove(row);
            if list.first_child().is_none() {
                if let Some(stack) = self.stack.upgrade() {
                    stack.set_visible_child_name("empty");
                }
            }
        }
    }

    fn display(&self, entry: &Entry, status: Status, text: &str) {
        entry.display(status, text);
        self.invalidate();
    }

    fn invalidate(&self) {
        if let Some(list) = self.list.upgrade() {
            list.invalidate_filter();
        }
    }

    pub fn parent(&self) -> Option<gtk::Window> {
        self.list.upgrade()?.root().and_downcast()
    }

    fn error(&self, title: &str, error: &io::Error) {
        if let Some(window) = self.parent() {
            report_error(&window, title, &error.to_string());
        }
    }

    fn save_job(&self, entry: &Entry, job: direct::Job) -> bool {
        match job.save(&direct::store_path()) {
            Ok(()) => {
                *entry.job.borrow_mut() = job;
                true
            }
            Err(error) => {
                self.error("Could not save the download state", &error);
                false
            }
        }
    }

    fn pause(&self, entry: &Entry) {
        match entry.status.get() {
            Status::Waiting => {
                let mut job = entry.job.borrow().clone();
                job.queue_state = direct::QueueState::Paused;
                if self.save_job(entry, job) {
                    entry.retry_pending.set(false);
                    entry
                        .retry_generation
                        .set(entry.retry_generation.get().wrapping_add(1));
                    self.display(entry, Status::Paused, "Paused");
                }
            }
            Status::Active => {
                if let Some(worker) = entry.worker.borrow().as_ref() {
                    *worker.paused.0.lock().unwrap() = true;
                    worker.paused.1.notify_one();
                    self.display(entry, Status::Pausing, "Pausing…");
                }
            }
            _ => {}
        }
    }

    fn cancel(self: &Rc<Self>, entry: &Entry) {
        match entry.status.get() {
            Status::Waiting | Status::Paused => {
                let mut job = entry.job.borrow().clone();
                let failure = direct::Failure::cancelled();
                job.failure = Some(failure.clone());
                if self.save_job(entry, job) {
                    entry.retry_pending.set(false);
                    entry
                        .retry_generation
                        .set(entry.retry_generation.get().wrapping_add(1));
                    self.display(entry, Status::Cancelled, &failure.status());
                }
            }
            Status::Active | Status::Pausing => {
                if let Some(worker) = entry.worker.borrow().as_ref() {
                    let _paused = worker.paused.0.lock().unwrap();
                    worker.cancelled.store(true, Ordering::Relaxed);
                    worker.paused.1.notify_one();
                    self.display(entry, Status::Cancelling, "Cancelling…");
                }
            }
            _ => {}
        }
    }

    fn resume(self: &Rc<Self>, entry: &Rc<Entry>) {
        self.resume_many(VecDeque::from([entry.clone()]));
    }

    fn resume_many(self: &Rc<Self>, mut entries: VecDeque<Rc<Entry>>) {
        while let Some(entry) = entries.pop_front() {
            if !entry.status.get().can_start() {
                continue;
            }
            let job = entry.job.borrow();
            let conflict = job.failure.as_ref().is_some_and(|failure| failure.conflict);
            let needs_headers = job.needs_headers && entry.headers.borrow().is_none();
            drop(job);
            if conflict || needs_headers {
                self.resume_prompt(entry, conflict, needs_headers, entries);
                return;
            }
            self.schedule(&entry, None, false);
        }
    }

    fn resume_prompt(
        self: &Rc<Self>,
        entry: Rc<Entry>,
        conflict: bool,
        needs_headers: bool,
        rest: VecDeque<Rc<Entry>>,
    ) {
        let Some(window) = self.parent() else {
            return;
        };
        let title = if conflict {
            "Keep Both Files?"
        } else {
            "Request Headers"
        };
        let dialog = gtk::Dialog::builder()
            .title(title)
            .transient_for(&window)
            .modal(true)
            .build();
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        dialog.add_button(
            if conflict { "Keep Both" } else { "Resume" },
            gtk::ResponseType::Accept,
        );
        let content = dialog.content_area();
        content.set_spacing(12);
        content.set_margin_start(18);
        content.set_margin_end(18);
        if conflict {
            content.append(&gtk::Label::new(Some(
                "Shelter will save this download under a numbered name.",
            )));
        }
        let headers = gtk::TextView::builder()
            .height_request(80)
            .monospace(true)
            .build();
        if needs_headers {
            content.append(&gtk::Label::new(Some(
                "Re-enter the original request headers.",
            )));
            content.append(&headers);
        }
        let validation = gtk::Label::new(None);
        validation.add_css_class("error");
        content.append(&validation);
        let queue = self.clone();
        let rest = RefCell::new(rest);
        dialog.connect_response(move |dialog, response| {
            if response == gtk::ResponseType::Accept {
                let parsed = if needs_headers {
                    let buffer = headers.buffer();
                    match parse_request_headers(&buffer.text(
                        &buffer.start_iter(),
                        &buffer.end_iter(),
                        false,
                    )) {
                        Ok(headers) if !headers.is_empty() => Some(headers),
                        Ok(_) => {
                            validation
                                .set_text("Enter the request headers used for this download.");
                            return;
                        }
                        Err(error) => {
                            validation.set_text(&error);
                            return;
                        }
                    }
                } else {
                    None
                };
                queue.schedule(&entry, parsed, conflict);
            }
            dialog.close();
            let queue = queue.clone();
            let rest = std::mem::take(&mut *rest.borrow_mut());
            glib::idle_add_local_once(move || queue.resume_many(rest));
        });
        dialog.present();
    }

    fn schedule(self: &Rc<Self>, entry: &Entry, headers: Option<HeaderMap>, keep_both: bool) {
        if !entry.status.get().can_start() {
            return;
        }
        let mut job = entry.job.borrow().clone();
        job.failure = None;
        job.queue_state = direct::QueueState::Waiting;
        if let Some(headers) = headers.as_ref() {
            let path = direct::store_path().join(format!("{}.headers", job.id()));
            if let Err(error) = crate::request_headers::save(&path, headers) {
                self.error("Could not save private request headers", &error);
                return;
            }
        }
        if self.save_job(entry, job) {
            entry.retry_attempts.set(0);
            entry.retry_pending.set(false);
            entry
                .retry_generation
                .set(entry.retry_generation.get().wrapping_add(1));
            if let Some(headers) = headers {
                *entry.headers.borrow_mut() = Some(headers);
            }
            if keep_both {
                entry.keep_both.set(true);
            }
            self.display(entry, Status::Waiting, "Waiting in queue");
            self.pump();
        }
    }

    pub fn attach_header(self: &Rc<Self>, library: &ui::Library) {
        let play = &library.play;
        let clear = &library.clear;
        let clear_failed = &library.clear_failed;
        let refresh_selection = Rc::new(self.attach_selection(library));
        let refresh = refresh_selection.clone();
        library
            .list
            .connect_selected_rows_changed(move |_| refresh());
        let queue = Rc::downgrade(self);
        play.connect_clicked(move |_| {
            if let Some(queue) = queue.upgrade() {
                let action = if queue.targets(BatchAction::Pause, true).is_empty() {
                    BatchAction::Resume
                } else {
                    BatchAction::Pause
                };
                queue.apply(action, true);
            }
        });
        let playback = gtk::gio::Menu::new();
        let mut playback_actions = Vec::new();
        for (name, label, action) in [
            ("pause-all", "_Pausar todas", BatchAction::Pause),
            ("resume-all", "_Reanudar todas", BatchAction::Resume),
        ] {
            playback.append(Some(label), Some(&format!("win.{name}")));
            let command = gtk::gio::SimpleAction::new(name, None);
            command.set_enabled(false);
            let queue = Rc::downgrade(self);
            command.connect_activate(move |_, _| {
                if let Some(queue) = queue.upgrade() {
                    queue.apply(action, true);
                }
            });
            library.window.add_action(&command);
            playback_actions.push(command);
        }
        play.set_menu_model(Some(&playback));
        let queue = Rc::downgrade(self);
        clear.connect_clicked(move |_| {
            if let Some(queue) = queue.upgrade() {
                queue.apply_removal(RemoveAction::Completed);
            }
        });
        let queue = Rc::downgrade(self);
        clear_failed.connect_clicked(move |_| {
            if let Some(queue) = queue.upgrade() {
                queue.apply_removal(RemoveAction::Failed);
            }
        });

        let rates = &library.rates;
        let mut sample_at = Instant::now();
        let mut received = self.traffic.received();
        let mut rates_text = String::new();
        let queue = Rc::downgrade(self);
        glib::timeout_add_local(
            Duration::from_millis(200),
            glib::clone!(
                #[weak]
                play,
                #[weak]
                clear,
                #[weak]
                clear_failed,
                #[weak]
                rates,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let Some(queue) = queue.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    if queue
                        .details_split
                        .upgrade()
                        .is_some_and(|split| split.shows_sidebar())
                    {
                        queue.update_details();
                    }
                    let can_pause = !queue.targets(BatchAction::Pause, true).is_empty();
                    let can_resume = !queue.targets(BatchAction::Resume, true).is_empty();
                    playback_actions[0].set_enabled(can_pause);
                    playback_actions[1].set_enabled(can_resume);
                    let (icon, label) = if can_pause {
                        ("media-playback-pause-symbolic", "Pausar descargas")
                    } else {
                        ("media-playback-start-symbolic", "Reanudar descargas")
                    };
                    if play.icon_name().as_deref() != Some(icon) {
                        play.set_icon_name(icon);
                        play.set_tooltip_text(Some(label));
                        ui::accessible_label(&play, label);
                    }
                    play.set_sensitive(can_pause || can_resume);
                    clear.set_sensitive(
                        queue
                            .history
                            .borrow()
                            .iter()
                            .any(|row| row.entry.outcome() == history::Outcome::Completed),
                    );
                    if clear_failed.is_visible() {
                        clear_failed.set_sensitive(queue.can_remove(RemoveAction::Failed));
                    }
                    refresh_selection();
                    let now = Instant::now();
                    let elapsed = now.duration_since(sample_at);
                    if elapsed >= Duration::from_millis(750) {
                        let total = queue.traffic.received();
                        let bytes_per_second =
                            (total.saturating_sub(received) as f64 / elapsed.as_secs_f64()) as u64;
                        let new_rate = if bytes_per_second == 0 {
                            "0 KB/s".into()
                        } else {
                            format!("{}/s", glib::format_size(bytes_per_second))
                        };
                        let upload = queue
                            .entries
                            .borrow()
                            .iter()
                            .filter(|entry| entry.status.get() == Status::Active)
                            .map(|entry| entry.torrent_activity.borrow().upload_rate)
                            .sum::<u64>();
                        let upload = if upload == 0 {
                            "0 KB/s".into()
                        } else {
                            format!("{}/s", glib::format_size(upload))
                        };
                        let text = format!("↓ {new_rate}     ↑ {upload}");
                        if rates_text != text {
                            rates.set_text(&text);
                            ui::accessible_label(
                                &rates,
                                &format!("Descarga: {new_rate}. Subida: {upload}."),
                            );
                            rates_text = text;
                        }
                        sample_at = now;
                        received = total;
                    }
                    glib::ControlFlow::Continue
                }
            ),
        );
        self.attach_traffic_menu(&library.traffic);
    }

    fn attach_selection(self: &Rc<Self>, library: &ui::Library) -> impl Fn() + 'static {
        let bar = &library.selection_bar;
        let count = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        bar.pack_start(&count);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        bar.pack_end(&controls);
        let queue = Rc::downgrade(self);
        let mut buttons = Vec::new();
        for (action, icon, label) in [
            (
                BatchAction::Pause,
                "media-playback-pause-symbolic",
                "Pausar selección",
            ),
            (
                BatchAction::Resume,
                "media-playback-start-symbolic",
                "Reanudar selección",
            ),
            (
                BatchAction::Cancel,
                "shelter-cancelled-symbolic",
                "Cancelar selección",
            ),
            (
                BatchAction::Retry,
                "view-refresh-symbolic",
                "Reintentar selección",
            ),
        ] {
            let button = ui::icon_button(icon, label);
            button.add_css_class("flat");
            let queue = queue.clone();
            button.connect_clicked(move |_| {
                if let Some(queue) = queue.upgrade() {
                    queue.apply(action, false);
                }
            });
            controls.append(&button);
            buttons.push((button, action));
        }
        let model = gtk::gio::Menu::new();
        model.append(
            Some("_Detalles de la selección"),
            Some("win.download-details"),
        );
        model.append(Some("_Editar etiquetas…"), Some("win.edit-selection-tags"));
        ui::action(
            &library.window,
            "edit-selection-tags",
            &[],
            glib::clone!(
                #[weak(rename_to = queue)]
                self,
                move || queue.edit_tags(queue.selected_actions())
            ),
        );
        let mut removals = Vec::new();
        for (action, name, label) in [
            (
                RemoveAction::Selected,
                "remove-selection",
                "_Quitar entradas",
            ),
            (
                RemoveAction::Trash,
                "trash-selection",
                "_Mover archivos a la papelera…",
            ),
        ] {
            let item = gtk::gio::MenuItem::new(Some(label), Some(&format!("win.{name}")));
            item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            model.append_item(&item);
            let command = gtk::gio::SimpleAction::new(name, None);
            let queue = queue.clone();
            command.connect_activate(move |_, _| {
                if let Some(queue) = queue.upgrade() {
                    queue.apply_removal(action);
                }
            });
            library.window.add_action(&command);
            removals.push((command, action));
        }
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Más acciones para la selección")
            .menu_model(&model)
            .css_classes(["flat"])
            .build();
        ui::accessible_label(&more, "Más acciones para la selección");
        controls.append(&more);
        let bar = bar.downgrade();
        let refresh = move || {
            let (Some(queue), Some(bar)) = (queue.upgrade(), bar.upgrade()) else {
                return;
            };
            let selected = queue.selected_rows().len();
            bar.set_visible(selected > 1);
            if selected > 1 {
                count.set_text(&format!("{selected} seleccionadas"));
                for (button, action) in &buttons {
                    button.set_visible(!queue.targets(*action, false).is_empty());
                }
                for (command, action) in &removals {
                    command.set_enabled(queue.can_remove(*action));
                }
            }
        };
        refresh();
        refresh
    }

    fn attach_traffic_menu(self: &Rc<Self>, menu: &gtk::MenuButton) {
        let model = gio::Menu::new();
        for (index, (_, label)) in TRAFFIC_OPTIONS.iter().enumerate() {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(
                Some("traffic.mode"),
                Some(&(index as u32).to_variant()),
            );
            model.append_item(&item);
        }
        let actions = gio::SimpleActionGroup::new();
        let queue = Rc::downgrade(self);
        self.traffic_mode.connect_activate(glib::clone!(
            #[weak]
            menu,
            move |_, target| {
                let (Some(queue), Some(index)) =
                    (queue.upgrade(), target.and_then(glib::Variant::get::<u32>))
                else {
                    return;
                };
                if let Some(&(mode, _)) = TRAFFIC_OPTIONS.get(index as usize) {
                    if mode == traffic::Mode::Custom {
                        queue.custom_traffic_dialog(&menu);
                    } else {
                        queue.select_traffic(&menu, mode, None);
                    }
                }
            }
        ));
        actions.add_action(&self.traffic_mode);
        menu.insert_action_group("traffic", Some(&actions));
        menu.set_menu_model(Some(&model));
        self.refresh_traffic_label(menu);
    }

    fn select_traffic(&self, menu: &gtk::MenuButton, mode: traffic::Mode, custom: Option<u32>) {
        let mut settings = self.settings.get();
        settings.traffic_mode = mode;
        if let Some(custom) = custom {
            settings.custom_traffic_kib = custom;
        }
        match settings.save(&self.settings_path) {
            Ok(()) => {
                self.settings.set(settings);
                self.apply_traffic_limits();
                self.refresh_traffic_label(menu);
            }
            Err(error) => self.error("No se pudo guardar el modo de tráfico", &error),
        }
    }

    fn apply_traffic_limits(&self) {
        let settings = self.settings.get();
        let mode = settings.traffic_mode;
        self.traffic
            .set_limits(mode.rate(settings.custom_traffic_kib), mode.download_cap());
        let upload_kib = self
            .network()
            .map_or(0, |settings| settings.torrent_upload_kib);
        let (rate, cap) = mode.upload_limits(upload_kib);
        self.torrent_uploads.set_limits(rate, cap);
    }

    fn refresh_traffic_label(&self, menu: &gtk::MenuButton) {
        let settings = self.settings.get();
        let index = TRAFFIC_OPTIONS
            .iter()
            .position(|(mode, _)| *mode == settings.traffic_mode)
            .expect("each traffic mode has a menu entry");
        self.traffic_mode.set_state(&(index as u32).to_variant());
        if settings.traffic_mode == traffic::Mode::Unlimited {
            menu.set_label("∞  Sin límite");
        } else {
            menu.set_label(settings.traffic_mode.label());
        }
        let rate = settings.traffic_mode.rate(settings.custom_traffic_kib);
        let description = if rate > 0 {
            format!(
                "Modo de tráfico: {}. Límite total: {}/s",
                settings.traffic_mode.label(),
                glib::format_size_full(rate, glib::FormatSizeFlags::IEC_UNITS)
            )
        } else {
            "Modo de tráfico: sin límite".into()
        };
        menu.set_tooltip_text(Some(&description));
        ui::accessible_label(menu, &description);
    }

    fn custom_traffic_dialog(self: &Rc<Self>, menu: &gtk::MenuButton) {
        let Some(window) = self.parent() else {
            return;
        };
        let dialog = gtk::Dialog::builder()
            .title("Límite de descarga")
            .transient_for(&window)
            .modal(true)
            .use_header_bar(1)
            .default_width(380)
            .build();
        dialog.add_button("Cancelar", gtk::ResponseType::Cancel);
        dialog
            .add_button("Aplicar", gtk::ResponseType::Accept)
            .add_css_class("suggested-action");
        dialog.set_default_response(gtk::ResponseType::Accept);
        let spin = gtk::SpinButton::with_range(1.0, 1_048_576.0, 1.0);
        spin.set_value(f64::from(self.settings.get().custom_traffic_kib));
        spin.set_numeric(true);
        spin.set_valign(gtk::Align::Center);
        ui::accessible_label(&spin, "Límite total de descarga en KiB por segundo");
        let area = dialog.content_area();
        area.set_margin_top(16);
        area.set_margin_start(16);
        area.set_margin_end(16);
        area.set_margin_bottom(16);
        let limits = adw::PreferencesGroup::new();
        let limit = adw::ActionRow::builder()
            .title("Límite total")
            .subtitle("KiB por segundo")
            .build();
        limit.add_suffix(&spin);
        limits.add(&limit);
        area.append(&limits);
        let queue = self.clone();
        dialog.connect_response(glib::clone!(
            #[weak]
            menu,
            #[weak]
            spin,
            move |dialog, response| {
                if response == gtk::ResponseType::Accept {
                    spin.update();
                    queue.select_traffic(
                        &menu,
                        traffic::Mode::Custom,
                        Some(spin.value_as_int() as u32),
                    );
                }
                dialog.close();
            }
        ));
        dialog.present();
        spin.grab_focus();
    }

    fn removal_targets(&self, action: RemoveAction) -> (Vec<Rc<Entry>>, Vec<HistoryRow>) {
        let selected = self.selected_rows();
        let contains = |row: &adw::ActionRow| {
            selected
                .iter()
                .any(|item| item == row.upcast_ref::<gtk::ListBoxRow>())
        };
        let entries = self
            .entries
            .borrow()
            .iter()
            .filter(|entry| {
                entry.pending_removal.get().is_none()
                    && match action {
                        RemoveAction::Selected | RemoveAction::Trash => contains(&entry.row),
                        RemoveAction::Failed => entry.status.get() == Status::Failed,
                        RemoveAction::Completed => false,
                    }
            })
            .cloned()
            .collect();
        let history = self
            .history
            .borrow()
            .iter()
            .filter(|item| match action {
                RemoveAction::Selected => contains(&item.row),
                RemoveAction::Trash => contains(&item.row) && item.entry.owned_file.is_some(),
                RemoveAction::Completed => item.entry.outcome() == history::Outcome::Completed,
                RemoveAction::Failed => item.entry.outcome() == history::Outcome::Failed,
            })
            .cloned()
            .collect();
        (entries, history)
    }

    fn can_remove(&self, action: RemoveAction) -> bool {
        let (entries, history) = self.removal_targets(action);
        !entries.is_empty() || !history.is_empty()
    }

    fn apply_removal(self: &Rc<Self>, action: RemoveAction) {
        let (entries, history) = self.removal_targets(action);
        if entries.is_empty() && history.is_empty() {
            return;
        }
        if action != RemoveAction::Trash {
            self.remove_history_entries(history, false);
            self.remove_transfers(entries, false);
            return;
        }
        self.confirm_trash(entries, history);
    }

    fn confirm_trash(self: &Rc<Self>, entries: Vec<Rc<Entry>>, history: Vec<HistoryRow>) {
        let Some(parent) = self.parent() else {
            return;
        };
        let dialog = gtk::MessageDialog::builder().transient_for(&parent).modal(true)
            .text("¿Mover los archivos a la papelera?")
            .secondary_text("Shelter detendrá las transferencias elegidas, moverá los archivos y las descargas parciales a la papelera y quitará sus entradas.")
            .build();
        dialog.add_button("Cancelar", gtk::ResponseType::Cancel);
        let trash = dialog.add_button("Mover a la papelera", gtk::ResponseType::Accept);
        trash.add_css_class("destructive-action");
        dialog.set_default_response(gtk::ResponseType::Cancel);
        let queue = self.clone();
        dialog.connect_response(move |dialog, response| {
            if response == gtk::ResponseType::Accept {
                queue.remove_history_entries(history.clone(), true);
                queue.remove_transfers(entries.clone(), true);
            }
            dialog.close();
        });
        dialog.present();
    }

    fn selected_rows(&self) -> Vec<gtk::ListBoxRow> {
        self.list
            .upgrade()
            .map(|list| {
                list.selected_rows()
                    .into_iter()
                    .filter(|row| row.is_child_visible())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn targets(&self, action: BatchAction, all: bool) -> VecDeque<Rc<Entry>> {
        let selected = self.selected_rows();
        self.entries
            .borrow()
            .iter()
            .filter(|entry| {
                (all || selected
                    .iter()
                    .any(|row| row == entry.row.upcast_ref::<gtk::ListBoxRow>()))
                    && action.applies(entry.status.get())
            })
            .cloned()
            .collect()
    }

    fn apply(self: &Rc<Self>, action: BatchAction, all: bool) {
        self.apply_targets(action, self.targets(action, all));
    }

    fn apply_targets(self: &Rc<Self>, action: BatchAction, targets: VecDeque<Rc<Entry>>) {
        match action {
            BatchAction::Pause => {
                for entry in targets {
                    self.pause(&entry);
                }
            }
            BatchAction::Cancel => {
                // Mark all selected waiting jobs before starting any other transfers.
                for entry in targets {
                    self.cancel(&entry);
                }
                self.pump();
            }
            BatchAction::Resume | BatchAction::Retry => self.resume_many(targets),
        }
    }

    pub fn network(&self) -> io::Result<network::Settings> {
        self.network
            .borrow()
            .as_ref()
            .cloned()
            .map_err(|error| io::Error::other(error.clone()))
    }

    pub fn desktop_settings(&self) -> preferences::Settings {
        self.desktop.borrow().clone()
    }

    pub fn save_desktop_settings(&self, settings: preferences::Settings) -> io::Result<()> {
        settings.save(&self.desktop_path, &self.desktop.borrow())?;
        settings.appearance.apply();
        *self.desktop.borrow_mut() = settings;
        self.update_inhibitor();
        Ok(())
    }

    fn update_inhibitor(&self) {
        #[cfg(target_os = "linux")]
        if let Some(window) = self.parent() {
            let Some(app) = window.application() else {
                return;
            };
            let active = self.desktop.borrow().prevent_suspend
                && self
                    .entries
                    .borrow()
                    .iter()
                    .any(|entry| entry.status.get().holds_slot());
            match (active, self.inhibitor.get()) {
                (true, 0) => self.inhibitor.set(app.inhibit(
                    Some(&window),
                    gtk::ApplicationInhibitFlags::SUSPEND,
                    Some("Transfers in progress"),
                )),
                (false, cookie) if cookie != 0 => {
                    app.uninhibit(cookie);
                    self.inhibitor.set(0);
                }
                _ => {}
            }
        }
    }

    fn notify(&self, entry: &Entry, title: &str) {
        if self.desktop.borrow().notifications {
            if let Some(app) = self.parent().and_then(|window| window.application()) {
                let notification = gtk::gio::Notification::new(title);
                notification.set_body(Some(&entry.row.title()));
                notification.set_default_action("app.show");
                app.send_notification(Some(entry.job.borrow().id()), &notification);
            }
        }
    }

    pub fn close_when_idle(self: &Rc<Self>, window: &adw::ApplicationWindow) -> glib::Propagation {
        let busy = self
            .entries
            .borrow()
            .iter()
            .any(|entry| entry.worker.borrow().is_some());
        if !busy {
            return glib::Propagation::Proceed;
        }
        if !self.closing.replace(true) {
            for entry in self.entries.borrow().iter() {
                if entry.status.get() == Status::Active {
                    self.pause(entry);
                }
            }
            glib::timeout_add_local(
                Duration::from_millis(150),
                glib::clone!(
                    #[weak]
                    window,
                    #[weak(rename_to = queue)]
                    self,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move || {
                        if queue
                            .entries
                            .borrow()
                            .iter()
                            .any(|entry| entry.worker.borrow().is_some())
                        {
                            return glib::ControlFlow::Continue;
                        }
                        window.close();
                        glib::ControlFlow::Break
                    }
                ),
            );
        }
        glib::Propagation::Stop
    }

    pub fn download_connections(&self) -> u8 {
        self.settings.get().connections
    }

    pub fn media_format(&self) -> u32 {
        self.settings.get().media_format
    }

    pub fn pause_torrents(self: &Rc<Self>) {
        let active = self
            .entries
            .borrow()
            .iter()
            .filter(|entry| entry.status.get() == Status::Active && entry.job.borrow().is_torrent())
            .cloned()
            .collect::<Vec<_>>();
        for entry in active {
            self.pause(&entry);
        }
    }

    pub fn save_network(self: &Rc<Self>, settings: network::Settings) -> io::Result<bool> {
        let old = self.network().ok();
        settings.save(&self.network_path, old.as_ref())?;
        let route_changed = old.as_ref().is_some_and(|old| old.proxy != settings.proxy);
        let torrent_changed = old.as_ref().is_some_and(|old| {
            old.torrent_interface != settings.torrent_interface
                || old.torrent_vpn != settings.torrent_vpn
                || old.torrent_uploads != settings.torrent_uploads
                || old.torrent_port != settings.torrent_port
                || old.blocklist != settings.blocklist
        });
        let active: Vec<_> = self
            .entries
            .borrow()
            .iter()
            .filter(|entry| {
                entry.status.get() == Status::Active
                    && (route_changed || (torrent_changed && entry.job.borrow().is_torrent()))
            })
            .cloned()
            .collect();
        *self.network.borrow_mut() = Ok(settings);
        self.apply_traffic_limits();
        let paused = !active.is_empty();
        for entry in active {
            self.pause(&entry);
        }
        self.watch_torrents();
        Ok(paused)
    }

    pub fn watch_torrents(self: &Rc<Self>) {
        if let Some(monitor) = self.torrent_watch.borrow_mut().take() {
            monitor.cancel();
        }
        let Ok(settings) = self.network() else {
            return;
        };
        if settings.watch.as_os_str().is_empty() {
            return;
        }
        let monitor = gtk::gio::File::for_path(settings.watch).monitor_directory(
            gtk::gio::FileMonitorFlags::WATCH_MOVES,
            gtk::gio::Cancellable::NONE,
        );
        match monitor {
            Ok(monitor) => {
                monitor.connect_changed(glib::clone!(
                    #[weak(rename_to = queue)]
                    self,
                    move |_, file, _, event| {
                        if matches!(
                            event,
                            gtk::gio::FileMonitorEvent::ChangesDoneHint
                                | gtk::gio::FileMonitorEvent::MovedIn
                        ) && file.path().is_some_and(|path| {
                            path.extension()
                                .is_some_and(|extension| extension.eq_ignore_ascii_case("torrent"))
                                && path.is_file()
                        }) {
                            crate::torrent_dialog::show(&queue, Some(&file.uri()));
                        }
                    }
                ));
                *self.torrent_watch.borrow_mut() = Some(monitor);
            }
            Err(error) => self.error(
                "Could not watch the torrent import folder",
                &io::Error::other(error),
            ),
        }
    }

    pub fn show_preferences(self: &Rc<Self>) {
        let Some(parent) = self.parent() else {
            return;
        };
        let dialog = adw::PreferencesWindow::builder()
            .transient_for(&parent)
            .modal(true)
            .title("Preferencias")
            .default_width(800)
            .search_enabled(true)
            .build();
        preferences::add_general_page(&dialog, self);
        let page = adw::PreferencesPage::new();
        page.set_title("Descargas");
        page.set_icon_name(Some("folder-download-symbolic"));
        let group = adw::PreferencesGroup::builder().title("Cola").build();
        let settings = self.settings.get();
        let limit = adw::SpinRow::with_range(1.0, f64::from(MAX_LIMIT), 1.0);
        limit.set_title("Máximo de descargas activas");
        limit.set_numeric(true);
        limit.set_value(f64::from(settings.limit));
        let auto = adw::SwitchRow::builder()
            .title("Iniciar automáticamente las nuevas descargas")
            .active(settings.auto_start)
            .build();
        let clear = adw::SwitchRow::builder()
            .title("Quitar de la lista las descargas completadas")
            .subtitle("Se conservan los archivos descargados.")
            .active(settings.auto_clear)
            .build();
        let connections = adw::SpinRow::with_range(1.0, f64::from(direct::MAX_CONNECTIONS), 1.0);
        connections.set_title("Conexiones por descarga directa");
        connections.set_numeric(true);
        connections.set_subtitle("Si el servidor permite validar la descarga por partes.");
        connections.set_value(f64::from(settings.connections));
        group.add(&limit);
        group.add(&auto);
        group.add(&connections);
        let media_format = adw::ComboRow::builder()
            .title("Formato multimedia predeterminado")
            .model(&gtk::StringList::new(&[
                "Mejor video disponible",
                "Audio original",
                "Audio MP3",
            ]))
            .selected(settings.media_format)
            .build();
        page.add(&group);
        preferences::add_folders(&dialog, &page, self);
        let media = adw::PreferencesGroup::builder().title("Multimedia").build();
        media.add(&media_format);
        page.add(&media);
        let history = adw::PreferencesGroup::builder()
            .title("Historial y etiquetas")
            .build();
        history.add(&clear);
        let tags = adw::ActionRow::builder()
            .title("Gestionar etiquetas…")
            .activatable(true)
            .build();
        tags.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        tags.connect_activated(glib::clone!(
            #[weak(rename_to = queue)]
            self,
            #[weak]
            dialog,
            move |_| queue.manage_tags(dialog.upcast_ref())
        ));
        history.add(&tags);
        page.add(&history);
        dialog.add(&page);
        crate::network_dialog::add_page(&dialog, self);
        preferences::add_browser_page(&dialog);

        let queue = self;
        limit.connect_value_notify(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            move |row| {
                let saved =
                    queue.save_download_preference(&dialog, row.value() as u32, |settings| {
                        &mut settings.limit
                    });
                row.set_value(f64::from(saved));
            }
        ));
        auto.connect_active_notify(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            move |row| {
                let saved = queue.save_download_preference(&dialog, row.is_active(), |settings| {
                    &mut settings.auto_start
                });
                row.set_active(saved);
            }
        ));
        clear.connect_active_notify(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            move |row| {
                let saved = queue.save_download_preference(&dialog, row.is_active(), |settings| {
                    &mut settings.auto_clear
                });
                row.set_active(saved);
            }
        ));
        connections.connect_value_notify(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            move |row| {
                let saved =
                    queue.save_download_preference(&dialog, row.value() as u8, |settings| {
                        &mut settings.connections
                    });
                row.set_value(f64::from(saved));
            }
        ));
        media_format.connect_selected_notify(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            move |row| {
                let saved = queue.save_download_preference(&dialog, row.selected(), |settings| {
                    &mut settings.media_format
                });
                row.set_selected(saved);
            }
        ));
        dialog.present();
    }

    fn save_download_preference<T: Copy + PartialEq>(
        self: &Rc<Self>,
        dialog: &adw::PreferencesWindow,
        value: T,
        field: impl Fn(&mut Settings) -> &mut T,
    ) -> T {
        let mut settings = self.settings.get();
        let previous = *field(&mut settings);
        if value != previous {
            *field(&mut settings) = value;
            if let Err(error) = settings.save(&self.settings_path) {
                preferences::save_error(dialog, &error);
                return previous;
            }
            self.settings.set(settings);
            self.pump();
        }
        value
    }
}

#[derive(Clone, Copy)]
enum FileAction {
    Open,
    Reveal,
    Copy,
}

impl FileAction {
    fn available(self, detail: &ui::Detail) -> bool {
        match self {
            Self::Open | Self::Reveal => detail.file.is_some(),
            Self::Copy => detail.source.is_some(),
        }
    }
}

#[derive(Clone, Copy)]
enum BatchAction {
    Pause,
    Resume,
    Cancel,
    Retry,
}

impl BatchAction {
    fn applies(self, status: Status) -> bool {
        match self {
            Self::Pause => matches!(status, Status::Waiting | Status::Active),
            Self::Resume => status == Status::Paused,
            Self::Cancel => matches!(
                status,
                Status::Waiting | Status::Active | Status::Paused | Status::Pausing
            ),
            Self::Retry => matches!(status, Status::Failed | Status::Cancelled),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RemoveAction {
    Selected,
    Trash,
    Completed,
    Failed,
}

pub enum Finished {
    Completed(PathBuf),
    Paused,
    TorrentRedirect(String),
    Failed(direct::Failure),
}

#[derive(Clone, Copy)]
struct Metrics {
    bytes: u64,
    total: Option<u64>,
    speed: Option<f64>,
    eta: Option<u64>,
}

fn update_progress_bar(progress: &gtk::ProgressBar, metrics: Metrics) {
    if let Some(total) = metrics.total.filter(|total| *total > 0) {
        progress.set_fraction((metrics.bytes as f64 / total as f64).min(1.0));
        progress.set_text(None);
    } else {
        progress.pulse();
        progress.set_text(Some("In progress"));
    }
}

fn show_progress(
    entry: &Entry,
    bytes: u64,
    total: Option<u64>,
    transferred: u64,
    elapsed: Duration,
) {
    let elapsed = elapsed.as_secs_f64().max(0.001);
    let metrics = Metrics {
        bytes,
        total,
        speed: Some(transferred as f64 / elapsed),
        eta: total.and_then(|total| {
            estimate_remaining(
                transferred,
                total.saturating_sub(bytes).saturating_add(transferred),
                elapsed,
            )
        }),
    };
    entry.metrics.set(Some(metrics));
    update_progress_bar(&entry.columns.progress, metrics);
    let eta = metrics
        .eta
        .map_or_else(String::new, |eta| format!("{} left", duration_label(eta)));
    entry
        .columns
        .set_transfer(&metrics.amount(), &metrics.speed_text(), &eta);
    let mut stats = vec![metrics.amount(), metrics.speed_text()];
    if let Some(eta) = metrics.eta {
        stats.push(format!("{} left", duration_label(eta)));
    }
    entry
        .row
        .set_subtitle(&format!("Downloading\n{}", stats.join("   ·   ")));
}

impl Metrics {
    fn amount(self) -> String {
        let bytes = gtk::glib::format_size(self.bytes);
        match self.total {
            Some(total) => format!("{bytes} / {}", gtk::glib::format_size(total)),
            None => bytes.to_string(),
        }
    }

    fn speed_text(self) -> String {
        self.speed.map_or_else(
            || "—".into(),
            |speed| format!("{}/s", gtk::glib::format_size(speed as u64)),
        )
    }
}

fn dropdown_text(dropdown: &gtk::DropDown) -> Option<String> {
    dropdown
        .selected_item()?
        .downcast::<gtk::StringObject>()
        .ok()
        .map(|value| value.string().to_string())
}

fn duration_label(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{} h {} min", seconds / 3600, seconds % 3600 / 60)
    } else if seconds >= 60 {
        format!("{} min {} s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_sixteen_connection_preference() {
        let directory =
            std::env::temp_dir().join(format!("shelter-settings-{}", glib::uuid_string_random()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("queue.json");
        let settings = Settings {
            connections: 16,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap().connections, 16);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pausing_an_attempt_persists_a_pause_without_a_failed_result() {
        let directory =
            std::env::temp_dir().join(format!("shelter-queue-{}", glib::uuid_string_random()));
        let store = directory.join("records");
        let url = url::Url::parse("http://127.0.0.1:1/paused.txt").unwrap();
        let mut job = direct::Job::new(&url, directory.clone(), false, false);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(true), Condvar::new()),
            updates: &updates,
            yield_when_paused: true,
            traffic: None,
            transfer_traffic: None,
            torrent: None,
            proxy: None,
        };
        let error =
            direct::download(&mut job, &store, &HeaderMap::new(), false, &controls).unwrap_err();
        assert!(direct::paused_error(error.as_ref()));
        let recovered = direct::Job::load_all(&store)
            .unwrap()
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(status_for(&recovered, false), Status::Paused);
        assert!(recovered.failure.is_none());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn queue_uses_the_first_waiting_transfer_and_keeps_stopping_workers_in_the_limit() {
        assert_eq!(
            next_waiting(
                &[
                    (Status::Active, false),
                    (Status::Waiting, false),
                    (Status::Waiting, false)
                ],
                1
            ),
            None
        );
        assert_eq!(
            next_waiting(&[(Status::Pausing, false), (Status::Waiting, false)], 1),
            None
        );
        assert_eq!(
            next_waiting(&[(Status::Cancelling, false), (Status::Waiting, false)], 1),
            None
        );
        assert_eq!(
            next_waiting(
                &[
                    (Status::Paused, false),
                    (Status::Waiting, false),
                    (Status::Waiting, false)
                ],
                1
            ),
            Some(1)
        );
        assert_eq!(
            next_waiting(
                &[
                    (Status::Active, false),
                    (Status::Paused, false),
                    (Status::Waiting, false)
                ],
                2
            ),
            Some(2)
        );
        assert_eq!(
            next_waiting(&[(Status::Waiting, true), (Status::Waiting, false)], 1),
            Some(1)
        );
        assert_eq!(
            next_waiting(&[(Status::Waiting, false), (Status::Waiting, false)], 1),
            Some(0)
        );
        assert_eq!(
            (0..6).map(retry_delay).collect::<Vec<_>>(),
            vec![
                Some(Duration::from_secs(2)),
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(15)),
                Some(Duration::from_secs(30)),
                Some(Duration::from_secs(60)),
                None
            ]
        );
    }
}
