use crate::{direct, estimate_remaining, history, parse_request_headers, report_error, Update};
use adw::prelude::*;
use gtk::glib;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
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

const MAX_LIMIT: u32 = 16;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    limit: u32,
    auto_start: bool,
    auto_clear: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limit: 3,
            auto_start: true,
            auto_clear: false,
        }
    }
}

impl Settings {
    fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(data) => {
                let mut settings: Self = serde_json::from_slice(&data).map_err(io::Error::other)?;
                settings.limit = settings.limit.clamp(1, MAX_LIMIT);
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

fn next_waiting(statuses: &[Status], limit: u32) -> Option<usize> {
    let running = statuses.iter().filter(|status| status.holds_slot()).count();
    (running < limit as usize)
        .then(|| {
            statuses
                .iter()
                .position(|status| *status == Status::Waiting)
        })
        .flatten()
}

struct Worker {
    cancelled: Arc<AtomicBool>,
    paused: Arc<(Mutex<bool>, Condvar)>,
}

struct Entry {
    row: adw::ActionRow,
    progress: gtk::ProgressBar,
    primary: gtk::Button,
    cancel: gtk::Button,
    job: RefCell<direct::Job>,
    headers: RefCell<Option<HeaderMap>>,
    keep_both: Cell<bool>,
    status: Cell<Status>,
    worker: RefCell<Option<Worker>>,
    pending_removal: Cell<Option<bool>>,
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
                "process-stop-symbolic",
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
        self.primary
            .set_sensitive(!matches!(status, Status::Pausing | Status::Cancelling));
        self.cancel.set_visible(matches!(
            status,
            Status::Waiting | Status::Active | Status::Paused
        ));
        self.progress.set_visible(status.holds_slot());
    }
}

#[derive(Clone)]
struct HistoryRow {
    row: adw::ActionRow,
    entry: history::HistoryEntry,
}

pub struct Queue {
    list: glib::WeakRef<gtk::ListBox>,
    stack: glib::WeakRef<gtk::Stack>,
    settings_path: PathBuf,
    settings: Cell<Settings>,
    entries: RefCell<Vec<Rc<Entry>>>,
    history: RefCell<Vec<HistoryRow>>,
}

impl Queue {
    pub fn new(list: &gtk::ListBox, stack: &gtk::Stack) -> Rc<Self> {
        let settings_path = glib::user_config_dir().join("shelter").join("queue.json");
        let settings = Settings::load(&settings_path).unwrap_or_else(|error| {
            eprintln!("Could not load Shelter queue preferences: {error}");
            Settings::default()
        });
        Rc::new(Self {
            list: list.downgrade(),
            stack: stack.downgrade(),
            settings_path,
            settings: Cell::new(settings),
            entries: RefCell::default(),
            history: RefCell::default(),
        })
    }

    pub fn restore(self: &Rc<Self>) {
        let mut completed = std::collections::HashSet::new();
        match history::HistoryStore::new(history::default_path()).load() {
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
                        self.attach_history(&row, entry);
                        list.append(&row);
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
                self.insert(job, None);
            }
        }
        self.pump();
    }

    pub fn starts_automatically(&self) -> bool {
        self.settings.get().auto_start
    }

    pub fn add(self: &Rc<Self>, job: direct::Job, headers: HeaderMap, start_paused: bool) {
        self.enqueue(job, Some(headers), start_paused);
    }

    fn enqueue(
        self: &Rc<Self>,
        mut job: direct::Job,
        headers: Option<HeaderMap>,
        start_paused: bool,
    ) {
        job.queue_state = if start_paused || (job.needs_headers && headers.is_none()) {
            direct::QueueState::Paused
        } else {
            direct::QueueState::Waiting
        };
        if let Err(error) = job.save(&direct::store_path()) {
            self.error("Could not save the new download", &error);
            return;
        }
        self.insert(job, headers);
        self.pump();
    }

    fn insert(self: &Rc<Self>, job: direct::Job, headers: Option<HeaderMap>) {
        let (Some(list), Some(stack)) = (self.list.upgrade(), self.stack.upgrade()) else {
            return;
        };
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(job.name())
            .build();
        let progress = gtk::ProgressBar::builder()
            .width_request(160)
            .valign(gtk::Align::Center)
            .build();
        let primary = gtk::Button::builder().valign(gtk::Align::Center).build();
        let cancel = gtk::Button::builder()
            .icon_name("process-stop-symbolic")
            .tooltip_text("Cancel download")
            .valign(gtk::Align::Center)
            .build();
        row.add_suffix(&progress);
        row.add_suffix(&primary);
        row.add_suffix(&cancel);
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
            progress,
            primary,
            cancel,
            job: RefCell::new(job),
            headers: RefCell::new(headers),
            keep_both: Cell::new(false),
            status: Cell::new(status),
            worker: RefCell::default(),
            pending_removal: Cell::new(None),
        });
        entry.display(status, &message);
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
        list.append(&entry.row);
        stack.set_visible_child_name("downloads");
        self.entries.borrow_mut().push(entry);
    }

    fn pump(self: &Rc<Self>) {
        loop {
            let entries = self.entries.borrow();
            let states = entries
                .iter()
                .map(|entry| entry.status.get())
                .collect::<Vec<_>>();
            let Some(index) = next_waiting(&states, self.settings.get().limit) else {
                return;
            };
            let entry = entries[index].clone();
            drop(entries);
            self.start(&entry);
        }
    }

    fn start(self: &Rc<Self>, entry: &Rc<Entry>) {
        let mut job = entry.job.borrow().clone();
        job.queue_state = direct::QueueState::Interrupted;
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
        entry.progress.set_fraction(0.0);
        let headers = entry.headers.borrow().clone().unwrap_or_default();
        let cancelled = Arc::new(AtomicBool::new(false));
        let paused = Arc::new((Mutex::new(false), Condvar::new()));
        *entry.worker.borrow_mut() = Some(Worker {
            cancelled: cancelled.clone(),
            paused: paused.clone(),
        });
        let keep_both = entry.keep_both.get();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let controls = direct::Controls {
                updates: &sender,
                cancelled: &cancelled,
                paused: &paused,
                yield_when_paused: true,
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
        *entry.job.borrow_mut() = job;
        if let Some(trash_data) = entry.pending_removal.take() {
            if self.remove_transfer(entry, trash_data) {
                self.pump();
                return;
            }
        }
        match finish {
            Finished::Paused => self.display(entry, Status::Paused, "Paused"),
            Finished::Failed(error) => {
                let status = if error.is_cancelled() {
                    Status::Cancelled
                } else {
                    Status::Failed
                };
                entry.job.borrow_mut().failure = Some(error.clone());
                self.display(entry, status, &error.status());
            }
            Finished::Completed(path) => {
                self.entries
                    .borrow_mut()
                    .retain(|candidate| !Rc::ptr_eq(candidate, entry));
                let job = entry.job.borrow();
                let store = direct::store_path();
                if self.settings.get().auto_clear {
                    match job.forget(&store) {
                        Ok(()) => {
                            self.remove_row(&entry.row);
                            self.pump();
                            return;
                        }
                        Err(error) => {
                            self.error("Could not automatically remove the completed entry", &error)
                        }
                    }
                }
                entry.row.remove(&entry.primary);
                entry.row.remove(&entry.cancel);
                entry.row.remove(&entry.progress);
                let history = history::HistoryEntry {
                    id: Some(job.id().into()),
                    name: entry.row.title().to_string(),
                    status: format!("Saved to {}", path.display()),
                    recipe: Some(job.recipe()),
                    owned_file: job.completed_file(&path),
                    path: Some(path),
                };
                let history_store = history::HistoryStore::new(history::default_path());
                match history_store.append(history.clone()) {
                    Ok(()) => {
                        if let Err(error) = job.forget(&store) {
                            self.error("Could not finish saving download history", &error);
                        }
                        self.attach_history(&entry.row, history);
                    }
                    Err(error) => {
                        entry.row.set_widget_name("shelter-completed");
                        entry.row.set_subtitle(&format!(
                            "{} · Could not save history: {error}",
                            history.status
                        ));
                        if let Some(path) = history.downloaded_path() {
                            crate::add_open_button(&entry.row, path);
                        }
                    }
                }
                self.invalidate();
            }
        }
        self.pump();
    }

    fn attach_history(self: &Rc<Self>, row: &adw::ActionRow, entry: history::HistoryEntry) {
        row.set_widget_name(match entry.outcome() {
            history::Outcome::Completed => "shelter-completed",
            history::Outcome::Failed => "shelter-failed",
            history::Outcome::Cancelled => "shelter-cancelled",
        });
        row.set_subtitle(&entry.status);
        if let Some(path) = entry.downloaded_path() {
            crate::add_open_button(row, path);
        }
        if let Some(recipe) = entry.recipe.clone() {
            let retry = gtk::Button::builder()
                .icon_name("view-refresh-symbolic")
                .tooltip_text("Download again")
                .valign(gtk::Align::Center)
                .build();
            let queue = Rc::downgrade(self);
            retry.connect_clicked(move |_| {
                let Some(queue) = queue.upgrade() else {
                    return;
                };
                match recipe.fresh_job() {
                    Ok(job) => queue.enqueue(job, None, !queue.starts_automatically()),
                    Err(error) => queue.error("Could not retry the download", &error),
                }
            });
            row.add_suffix(&retry);
        }
        let remove = gtk::Button::builder()
            .icon_name("edit-delete-symbolic")
            .tooltip_text("Remove entry and keep the file")
            .valign(gtk::Align::Center)
            .build();
        let queue = Rc::downgrade(self);
        remove.connect_clicked(glib::clone!(
            #[weak]
            row,
            move |_| {
                if let Some(queue) = queue.upgrade() {
                    queue.remove_history(&row);
                }
            }
        ));
        row.add_suffix(&remove);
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
                    self.display(entry, Status::Paused, "Paused");
                }
            }
            Status::Active => {
                if let Some(worker) = entry.worker.borrow().as_ref() {
                    *worker.paused.0.lock().unwrap() = true;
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
        if self.save_job(entry, job) {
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

    pub fn actions(self: &Rc<Self>) -> gtk::MenuButton {
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Download actions")
            .build();
        let popover = gtk::Popover::new();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 3);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);
        let actions = [
            ("Pause Selected", BatchAction::Pause, false),
            ("Resume Selected", BatchAction::Resume, false),
            ("Cancel Selected", BatchAction::Cancel, false),
            ("Retry Selected", BatchAction::Retry, false),
            ("Pause All", BatchAction::Pause, true),
            ("Resume All", BatchAction::Resume, true),
        ];
        let mut items = Vec::new();
        for (index, (label, action, all)) in actions.into_iter().enumerate() {
            if index == 4 {
                content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            button.set_halign(gtk::Align::Fill);
            let queue = Rc::downgrade(self);
            button.connect_clicked(glib::clone!(
                #[weak]
                popover,
                move |_| {
                    popover.popdown();
                    if let Some(queue) = queue.upgrade() {
                        queue.apply(action, all);
                    }
                }
            ));
            items.push((button.clone(), action, all));
            content.append(&button);
        }
        let queue = Rc::downgrade(self);
        popover.connect_map(move |_| {
            if let Some(queue) = queue.upgrade() {
                for (button, action, all) in &items {
                    button.set_sensitive(!queue.targets(*action, *all).is_empty());
                }
            }
        });
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        self.add_remove_actions(&popover, &content);
        popover.set_child(Some(&content));
        menu.set_popover(Some(&popover));
        menu
    }

    fn add_remove_actions(self: &Rc<Self>, popover: &gtk::Popover, content: &gtk::Box) {
        for (label, action) in [
            ("Remove Selected Entries", RemoveAction::Selected),
            ("Move Selected Files to Trash…", RemoveAction::Trash),
            ("Clear Completed", RemoveAction::Completed),
            ("Clear Failed", RemoveAction::Failed),
        ] {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            let queue = Rc::downgrade(self);
            button.connect_clicked(glib::clone!(
                #[weak]
                popover,
                move |_| {
                    popover.popdown();
                    if let Some(queue) = queue.upgrade() {
                        queue.apply_removal(action);
                    }
                }
            ));
            let queue = Rc::downgrade(self);
            popover.connect_map(glib::clone!(
                #[weak]
                button,
                move |_| {
                    if let Some(queue) = queue.upgrade() {
                        let (entries, history) = queue.removal_targets(action);
                        button.set_sensitive(!entries.is_empty() || !history.is_empty());
                    }
                }
            ));
            content.append(&button);
        }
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
        let Some(parent) = self.parent() else {
            return;
        };
        let dialog = gtk::MessageDialog::builder().transient_for(&parent).modal(true)
            .text("Move selected download files to Trash?")
            .secondary_text("Shelter will stop the selected transfers, move their files and partial files to Trash, and remove their entries.")
            .build();
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        let trash = dialog.add_button("Move to Trash", gtk::ResponseType::Accept);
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
        let targets = self.targets(action, all);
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

    pub fn show_preferences(self: &Rc<Self>) {
        let Some(parent) = self.parent() else {
            return;
        };
        let dialog = adw::PreferencesWindow::builder()
            .transient_for(&parent)
            .modal(true)
            .title("Downloads")
            .build();
        let page = adw::PreferencesPage::new();
        let group = adw::PreferencesGroup::builder()
            .title("Download Queue")
            .build();
        let settings = self.settings.get();
        let limit = gtk::SpinButton::with_range(1.0, f64::from(MAX_LIMIT), 1.0);
        limit.set_value(f64::from(settings.limit));
        let limit_row = adw::ActionRow::builder()
            .title("Maximum active downloads")
            .build();
        limit_row.add_suffix(&limit);
        limit_row.set_activatable_widget(Some(&limit));
        let auto = gtk::Switch::builder()
            .active(settings.auto_start)
            .valign(gtk::Align::Center)
            .build();
        let auto_row = adw::ActionRow::builder()
            .title("Start new downloads automatically")
            .build();
        auto_row.add_suffix(&auto);
        auto_row.set_activatable_widget(Some(&auto));
        let clear = gtk::Switch::builder()
            .active(settings.auto_clear)
            .valign(gtk::Align::Center)
            .build();
        let clear_row = adw::ActionRow::builder()
            .title("Remove newly completed downloads from the list")
            .subtitle("Downloaded files are kept")
            .build();
        clear_row.add_suffix(&clear);
        clear_row.set_activatable_widget(Some(&clear));
        group.add(&limit_row);
        group.add(&auto_row);
        group.add(&clear_row);
        page.add(&group);
        dialog.add(&page);

        let queue = self.clone();
        let changed = Rc::new(glib::clone!(
            #[weak]
            limit,
            #[weak]
            auto,
            #[weak]
            clear,
            move || {
                let updated = Settings {
                    limit: limit.value_as_int() as u32,
                    auto_start: auto.is_active(),
                    auto_clear: clear.is_active(),
                };
                match updated.save(&queue.settings_path) {
                    Ok(()) => {
                        queue.settings.set(updated);
                        queue.pump();
                    }
                    Err(error) => queue.error("Could not save download preferences", &error),
                }
            }
        ));
        let update = changed.clone();
        limit.connect_value_changed(move |_| update());
        let update = changed.clone();
        auto.connect_active_notify(move |_| update());
        clear.connect_active_notify(move |_| changed());
        dialog.present();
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
    Failed(direct::Failure),
}

fn show_progress(
    entry: &Entry,
    bytes: u64,
    total: Option<u64>,
    transferred: u64,
    elapsed: Duration,
) {
    let downloaded = bytes as f64 / 1_000_000.0;
    let elapsed = elapsed.as_secs_f64().max(0.001);
    let speed = transferred as f64 / 1_000_000.0 / elapsed;
    let status = match total {
        Some(total) if total > 0 => {
            let remaining = estimate_remaining(
                transferred,
                total.saturating_sub(bytes) + transferred,
                elapsed,
            )
            .map(|seconds| format!(" · ~{seconds}s remaining"))
            .unwrap_or_default();
            entry
                .progress
                .set_fraction((bytes as f64 / total as f64).min(1.0));
            format!(
                "Downloading · {downloaded:.1} of {:.1} MB · {speed:.1} MB/s{remaining}",
                total as f64 / 1_000_000.0
            )
        }
        _ => {
            entry.progress.pulse();
            format!("Downloading · {downloaded:.1} MB · {speed:.1} MB/s")
        }
    };
    entry.row.set_subtitle(&status);
}

#[cfg(test)]
mod tests {
    use super::*;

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
            next_waiting(&[Status::Active, Status::Waiting, Status::Waiting], 1),
            None
        );
        assert_eq!(next_waiting(&[Status::Pausing, Status::Waiting], 1), None);
        assert_eq!(
            next_waiting(&[Status::Cancelling, Status::Waiting], 1),
            None
        );
        assert_eq!(
            next_waiting(&[Status::Paused, Status::Waiting, Status::Waiting], 1),
            Some(1)
        );
        assert_eq!(
            next_waiting(&[Status::Active, Status::Paused, Status::Waiting], 2),
            Some(2)
        );
    }
}
