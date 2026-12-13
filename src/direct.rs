use crate::{download_name, media, request_once, safe_filename, torrent, Update};
use reqwest::blocking::Response;
use reqwest::header::{
    HeaderMap, HeaderValue, ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_RANGE, ETAG, IF_RANGE,
    LAST_MODIFIED, RANGE,
};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Condvar, Mutex,
};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const CHECKPOINT: u64 = 4 * 1024 * 1024;
pub const MAX_CONNECTIONS: u8 = 16;

#[derive(Debug)]
pub struct TorrentRedirect(pub String);

impl std::fmt::Display for TorrentRedirect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The server returned a torrent file")
    }
}

impl Error for TorrentRedirect {}

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    id: String,
    source: String,
    stage: Option<String>,
    pub directory: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temporary: Option<PathBuf>,
    pub needs_headers: bool,
    pub parallel: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connections: Option<u8>,
    transfer: Option<Transfer>,
    publication: Option<Publication>,
    pub failure: Option<Failure>,
    #[serde(default)]
    pub queue_state: QueueState,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media: Option<media::Selection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_collection_output: Option<MediaCollectionOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    torrent: Option<torrent::Selection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    torrent_output: Option<TorrentOutput>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Recipe {
    source: String,
    directory: PathBuf,
    needs_headers: bool,
    parallel: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connections: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media: Option<media::Selection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    torrent: Option<torrent::Selection>,
}

impl Recipe {
    pub fn kind_label(&self) -> &'static str {
        kind_label(&self.source, self.media.is_some(), self.torrent.is_some())
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn fresh_job(&self) -> io::Result<Job> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid download source or destination",
            )
        };
        let url = Url::parse(&self.source).map_err(|_| invalid())?;
        if !valid_source(&url, self.torrent.as_ref()) || !self.directory.is_absolute() {
            return Err(invalid());
        }
        let mut job = Job::new(
            &url,
            self.directory.clone(),
            self.needs_headers,
            self.parallel,
        );
        job.media.clone_from(&self.media);
        job.torrent.clone_from(&self.torrent);
        job.connections = self.connections;
        Ok(job)
    }
}

fn valid_source(url: &Url, torrent: Option<&torrent::Selection>) -> bool {
    torrent.map_or_else(
        || matches!(url.scheme(), "http" | "https"),
        |torrent| torrent.accepts(url),
    )
}

fn kind_label(source: &str, media: bool, torrent: bool) -> &'static str {
    if torrent {
        "Torrent"
    } else if media {
        "Video y audio"
    } else if Url::parse(source).is_ok_and(|url| crate::mediafire::share(&url).is_some()) {
        "MediaFire"
    } else {
        "Descarga directa"
    }
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum QueueState {
    Waiting,
    Paused,
    #[default]
    Interrupted,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Failure {
    message: String,
    pub conflict: bool,
    cancelled: bool,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub requires_browser: bool,
}

impl Failure {
    pub fn new(error: &(dyn Error + 'static), cancelled: bool) -> Self {
        Self {
            message: error_message(error),
            conflict: error.is::<Conflict>(),
            cancelled,
            retryable: !cancelled && retryable_error(error),
            requires_browser: !cancelled && error.is::<BrowserRequired>(),
        }
    }

    pub fn cancelled() -> Self {
        Self::new(&io::Error::other("Download cancelled"), true)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn status(&self) -> String {
        if self.cancelled {
            "Cancelled · use Retry to try again".into()
        } else {
            format!("Failed: {}", self.message)
        }
    }
}

#[derive(Debug)]
struct BrowserRequired;

impl std::fmt::Display for BrowserRequired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("El servidor devolvió una página HTML. Puede ser necesario iniciar sesión en el navegador.")
    }
}

impl Error for BrowserRequired {}

fn retryable_error(error: &(dyn Error + 'static)) -> bool {
    error.is::<NetworkInterrupted>()
        || error
            .downcast_ref::<crate::HttpStatus>()
            .is_some_and(|status| crate::retryable_http_status(status.0))
        || error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| error.is_connect() || error.is_timeout() || error.is_body())
}

#[derive(Clone, Serialize, Deserialize)]
struct Transfer {
    url: String,
    name: String,
    total: Option<u64>,
    #[serde(default, alias = "validator")]
    etag: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
    committed: u64,
    device: u64,
    inode: u64,
}

impl Transfer {
    fn validator(&self) -> Option<&str> {
        self.etag.as_deref().or(self.last_modified.as_deref())
    }

    fn parallel_validator(&self) -> Option<&str> {
        self.etag.as_deref().filter(|value| is_strong_etag(value))
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Publication {
    name: String,
    length: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct TorrentOutput {
    original_name: String,
    name: String,
    bytes: u64,
    device: u64,
    inode: u64,
    directory: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct MediaCollectionOutput {
    original_name: String,
    name: String,
    bytes: u64,
    device: u64,
    inode: u64,
}

impl MediaCollectionOutput {
    fn matches(&self, meta: &fs::Metadata) -> bool {
        meta.is_dir() && meta.dev() == self.device && meta.ino() == self.inode
    }
}

impl TorrentOutput {
    fn matches(&self, meta: &fs::Metadata) -> bool {
        (if self.directory {
            meta.is_dir()
        } else {
            meta.is_file() && meta.len() == self.bytes
        }) && meta.dev() == self.device
            && meta.ino() == self.inode
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OwnedFile {
    path: PathBuf,
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    #[serde(default)]
    directory: bool,
}

impl OwnedFile {
    fn capture(
        path: PathBuf,
        transfer: &Transfer,
        expected_length: Option<u64>,
    ) -> io::Result<Option<Self>> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !meta.is_file()
            || meta.dev() != transfer.device
            || meta.ino() != transfer.inode
            || expected_length.is_some_and(|length| meta.len() != length)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The download file was changed or replaced; it was kept",
            ));
        }
        Ok(Some(Self {
            path,
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            directory: false,
        }))
    }

    fn capture_directory(
        path: PathBuf,
        output: &MediaCollectionOutput,
    ) -> io::Result<Option<Self>> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !output.matches(&meta) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The downloaded collection was changed or replaced; it was kept",
            ));
        }
        Ok(Some(Self {
            path,
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            directory: true,
        }))
    }

    pub fn trash(&self) -> io::Result<()> {
        use gtk::gio::{self, prelude::FileExt};
        self.remove_with(|path| {
            gio::File::for_path(path)
                .trash(gio::Cancellable::NONE)
                .map_err(io::Error::other)
        })
    }

    fn remove_with(&self, remove: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        if !self.path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid download path",
            ));
        }
        match self.path.symlink_metadata() {
            Ok(meta)
                if (if self.directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                }) && meta.dev() == self.device
                    && meta.ino() == self.inode
                    && meta.len() == self.length
                    && (meta.mtime(), meta.mtime_nsec()) == self.modified =>
            {
                remove(&self.path)
            }
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The download file was changed or replaced; it was kept",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

pub struct Conflict(pub String);

impl std::fmt::Debug for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "A file named {} already exists", self.0)
    }
}
impl Error for Conflict {}

impl Job {
    pub fn new(url: &Url, directory: PathBuf, needs_headers: bool, parallel: bool) -> Self {
        Self {
            id: gtk::glib::uuid_string_random().to_string(),
            source: url.to_string(),
            stage: None,
            directory,
            temporary: None,
            needs_headers,
            parallel,
            connections: None,
            transfer: None,
            publication: None,
            failure: None,
            queue_state: QueueState::Interrupted,
            created_at: gtk::glib::real_time().max(0) as u64,
            started_at: None,
            media: None,
            media_output: None,
            media_collection_output: None,
            torrent: None,
            torrent_output: None,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn with_media(mut self, selection: media::Selection) -> Self {
        self.media = Some(selection);
        self
    }

    pub fn with_connections(mut self, count: u8) -> Self {
        self.connections = Some(count.clamp(1, MAX_CONNECTIONS));
        self
    }

    fn connections(&self) -> u8 {
        self.connections
            .unwrap_or(if self.parallel { 2 } else { 1 })
            .clamp(1, MAX_CONNECTIONS)
    }

    pub fn kind_label(&self) -> &'static str {
        kind_label(&self.source, self.media.is_some(), self.is_torrent())
    }

    pub fn with_torrent(mut self, selection: torrent::Selection) -> Self {
        self.torrent = Some(selection);
        self
    }

    pub fn is_torrent(&self) -> bool {
        self.torrent.is_some()
    }

    pub fn torrent_selection(&self) -> Option<&torrent::Selection> {
        self.torrent.as_ref()
    }

    pub fn set_torrent_trackers(&mut self, added: Vec<String>, excluded: Vec<String>) {
        if let Some(torrent) = &mut self.torrent {
            torrent.added_trackers = added;
            torrent.excluded_trackers = excluded;
        }
    }

    pub fn set_torrent_files(&mut self, files: Vec<u32>) -> bool {
        if let Some(torrent) = &mut self.torrent {
            if self.torrent_output.is_none() {
                torrent.files = files;
                return true;
            }
        }
        false
    }

    pub fn uses_external_engine(&self) -> bool {
        self.is_torrent() || self.media.is_some()
    }

    pub fn recipe(&self) -> Recipe {
        Recipe {
            source: self.source.clone(),
            directory: self.directory.clone(),
            needs_headers: self.needs_headers,
            parallel: self.parallel,
            connections: self.connections,
            media: self.media.clone(),
            torrent: self.torrent.clone(),
        }
    }

    pub fn name(&self) -> String {
        self.transfer
            .as_ref()
            .map(|transfer| transfer.name.clone())
            .or_else(|| self.media.as_ref().map(|media| media.title.clone()))
            .or_else(|| self.torrent.as_ref().map(|torrent| torrent.title.clone()))
            .unwrap_or_else(|| {
                download_name(&Url::parse(&self.source).expect("validated source"), None)
            })
    }

    pub fn progress(&self) -> Option<(u64, Option<u64>)> {
        if let Some(output) = &self.torrent_output {
            return Some((output.bytes, Some(output.bytes)));
        }
        let transfer = self.transfer.as_ref()?;
        (transfer.committed > 0).then_some((transfer.committed, transfer.total))
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn use_id(&mut self, id: String) {
        self.id = id;
    }

    pub fn set_temporary_folder(&mut self, path: &Path) -> io::Result<()> {
        if !path.as_os_str().is_empty() {
            let path = path.canonicalize()?;
            if !path.is_dir() || path.metadata()?.dev() != self.directory.metadata()?.dev() {
                return Err(io::Error::other(
                    "The temporary folder must be on the same filesystem as the destination",
                ));
            }
            self.temporary = Some(path);
        }
        Ok(())
    }

    fn staging_folder(&self) -> &Path {
        self.temporary.as_deref().unwrap_or(&self.directory)
    }

    fn partial(&self) -> PathBuf {
        if self.media_collection_output.is_some() {
            return self.media_directory();
        }
        if let Some(name) = &self.media_output {
            return self.media_directory().join(name);
        }
        self.staging_folder().join(format!(
            ".shelter-{}.part",
            self.stage.as_deref().unwrap_or(&self.id)
        ))
    }

    fn media_directory(&self) -> PathBuf {
        self.staging_folder()
            .join(format!(".shelter-media-{}", self.id))
    }

    fn torrent_directory(&self) -> PathBuf {
        self.staging_folder()
            .join(format!(".shelter-torrent-{}", self.id))
    }

    fn record(&self, store: &Path) -> PathBuf {
        store.join(format!("{}.json", self.id))
    }

    pub fn save(&self, store: &Path) -> io::Result<()> {
        fs::create_dir_all(store)?;
        let record = self.record(store);
        let temporary = record.with_extension("tmp");
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, self).map_err(io::Error::other)?;
        file.sync_all()?;
        fs::rename(temporary, record)?;
        File::open(store)?.sync_all()
    }

    fn lock(&self, store: &Path) -> io::Result<File> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.record(store).with_extension("lock"))?;
        // Closing the descriptor releases the lock, including after process termination.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(lock)
    }

    pub fn completed_file(&self, path: &Path) -> Option<OwnedFile> {
        if let Some(output) = &self.torrent_output {
            let meta = path.symlink_metadata().ok()?;
            if output.directory
                || path != self.directory.join(&output.name)
                || !output.matches(&meta)
            {
                return None;
            }
            return Some(OwnedFile {
                path: path.to_owned(),
                device: meta.dev(),
                inode: meta.ino(),
                length: meta.len(),
                modified: (meta.mtime(), meta.mtime_nsec()),
                directory: false,
            });
        }
        if let Some(output) = &self.media_collection_output {
            if path != self.directory.join(&output.name) {
                return None;
            }
            return OwnedFile::capture_directory(path.to_owned(), output)
                .ok()
                .flatten();
        }
        let publication = self.publication.as_ref()?;
        if path != self.directory.join(&publication.name) {
            return None;
        }
        OwnedFile::capture(
            path.to_owned(),
            self.transfer.as_ref()?,
            Some(publication.length),
        )
        .ok()
        .flatten()
    }

    pub fn forget(&self, store: &Path) -> io::Result<()> {
        self.remove(store, false)
    }

    pub fn remove(&self, store: &Path, trash_data: bool) -> io::Result<()> {
        let _lock = self.lock(store)?;
        if trash_data {
            let record = Self::load(&self.record(store))?;
            record.trash_payload()?;
            if record.media.is_some() {
                trash_staging(&record.media_directory())?;
            }
            if record.torrent.is_some() {
                trash_staging(&record.torrent_directory())?;
            }
        }
        crate::request_headers::remove(&store.join(format!("{}.headers", self.id)))?;
        fs::remove_file(self.record(store))?;
        fs::remove_file(self.record(store).with_extension("lock"))?;
        File::open(store)?.sync_all()
    }

    fn trash_payload(&self) -> io::Result<()> {
        if let Some(output) = &self.media_collection_output {
            let partial = OwnedFile::capture_directory(self.media_directory(), output)?;
            let final_file =
                match OwnedFile::capture_directory(self.directory.join(&output.name), output) {
                    Err(error)
                        if partial.is_some() && error.kind() == io::ErrorKind::InvalidData =>
                    {
                        None
                    }
                    other => other?,
                };
            for file in [partial, final_file].into_iter().flatten() {
                file.trash()?;
            }
            return Ok(());
        }
        let Some(transfer) = &self.transfer else {
            return Ok(());
        };
        let partial = OwnedFile::capture(self.partial(), transfer, None)?;
        let final_file = if let Some(publication) = &self.publication {
            let path = self.directory.join(&publication.name);
            match OwnedFile::capture(path, transfer, Some(publication.length)) {
                // If a destination blocked publication, it is unrelated to this job.
                Err(error) if partial.is_some() && error.kind() == io::ErrorKind::InvalidData => {
                    None
                }
                other => other?,
            }
        } else {
            None
        };
        for file in [partial, final_file].into_iter().flatten() {
            file.trash()?;
        }
        Ok(())
    }

    pub fn load_all(store: &Path) -> io::Result<Vec<io::Result<Self>>> {
        let entries = match fs::read_dir(store) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut jobs = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                jobs.push(Self::load(&path));
            }
        }
        Ok(jobs)
    }

    fn load(path: &Path) -> io::Result<Self> {
        let job: Self = serde_json::from_reader(File::open(path)?).map_err(io::Error::other)?;
        if !gtk::glib::uuid_string_is_valid(&job.id)
            || job
                .stage
                .as_ref()
                .is_some_and(|stage| !gtk::glib::uuid_string_is_valid(stage))
            || path.file_stem().and_then(|name| name.to_str()) != Some(job.id())
            || !job.directory.is_absolute()
            || job
                .temporary
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
            || job.media_output.as_ref().is_some_and(|name| {
                !safe_filename(name) || job.media.is_none() || job.publication.is_none()
            })
            || job.media_collection_output.as_ref().is_some_and(|output| {
                !safe_filename(&output.original_name)
                    || !safe_filename(&output.name)
                    || job
                        .media
                        .as_ref()
                        .is_none_or(|selection| !selection.collection)
                    || job.publication.is_none()
                    || job.transfer.as_ref().is_none_or(|transfer| {
                        transfer.device != output.device || transfer.inode != output.inode
                    })
            })
            || !Url::parse(&job.source).is_ok_and(|url| valid_source(&url, job.torrent.as_ref()))
            || job.torrent_output.as_ref().is_some_and(|output| {
                job.torrent.is_none()
                    || !safe_filename(&output.original_name)
                    || !safe_filename(&output.name)
            })
            || job
                .transfer
                .as_ref()
                .is_some_and(|transfer| !safe_filename(&transfer.name))
            || job.publication.as_ref().is_some_and(|publication| {
                !safe_filename(&publication.name)
                    || (job.transfer.is_none() && job.media_collection_output.is_none())
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid download recovery record",
            ));
        }
        Ok(job)
    }

    fn checkpoint(&mut self, store: &Path, file: &File, bytes: u64) -> Result<()> {
        file.sync_all()?;
        self.transfer.as_mut().unwrap().committed = bytes;
        self.save(store)?;
        Ok(())
    }
}

fn trash_staging(path: &Path) -> io::Result<()> {
    use gtk::gio::{self, prelude::FileExt};
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => gio::File::for_path(path)
            .trash(gio::Cancellable::NONE)
            .map_err(io::Error::other),
        Ok(_) => Err(io::Error::other(
            "The staging directory was replaced; it was kept",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn store_path() -> PathBuf {
    gtk::glib::user_data_dir().join("shelter").join("transfers")
}

pub struct Controls<'a> {
    pub cancelled: &'a AtomicBool,
    pub paused: &'a (Mutex<bool>, Condvar),
    pub updates: &'a Sender<Update>,
    pub yield_when_paused: bool,
    pub traffic: Option<&'a crate::traffic::Meter>,
    pub transfer_traffic: Option<&'a crate::traffic::Meter>,
    pub torrent: Option<(&'a torrent::Policy, &'a AtomicBool)>,
    pub proxy: Option<&'a Url>,
}

impl Controls<'_> {
    fn wait(&self) -> Result<()> {
        let (lock, wake) = self.paused;
        let mut paused = lock.lock().unwrap();
        while *paused && !self.cancelled.load(Ordering::Relaxed) {
            if self.yield_when_paused {
                return Err(StreamPaused.into());
            }
            paused = wake.wait(paused).unwrap();
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        Ok(())
    }

    pub(crate) fn check_stream(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        if *self.paused.0.lock().unwrap() {
            return Err(StreamPaused.into());
        }
        Ok(())
    }

    fn account(&self, bytes: usize) -> Result<()> {
        if let Some(traffic) = self.traffic {
            if let Some(transfer) = self.transfer_traffic {
                transfer.set_rate(traffic.transfer_cap());
                transfer.account(bytes, || self.check_stream())?;
            }
            traffic.account(bytes, || self.check_stream())?;
        }
        Ok(())
    }

    pub(crate) fn progress(&self, bytes: u64, total: Option<u64>) {
        let _ = self.updates.send(Update::Progress(bytes, total));
    }
}

pub fn download(
    job: &mut Job,
    store: &Path,
    headers: &HeaderMap,
    keep_both: bool,
    controls: &Controls<'_>,
) -> Result<PathBuf> {
    let _lock = job.lock(store)?;
    *job = Job::load(&job.record(store))?;
    if job.failure.take().is_some() {
        job.save(store)?;
    }
    let result = if let Some(selection) = job.torrent.clone() {
        download_torrent(job, store, keep_both, controls, &selection)
    } else if let Some(selection) = job.media.clone() {
        download_media(job, store, keep_both, controls, &selection)
    } else {
        loop {
            match download_attempt(job, store, headers, keep_both, controls) {
                Err(error) if error.is::<StreamPaused>() && !controls.yield_when_paused => {
                    controls.wait()?;
                }
                result => break result,
            }
        }
    };
    if let Err(error) = &result {
        if paused_error(error.as_ref()) {
            job.queue_state = QueueState::Paused;
            job.save(store)?;
        } else {
            let mut failure = Failure::new(
                error.as_ref(),
                controls.cancelled.load(Ordering::Relaxed),
            );
            if !failure.is_cancelled()
                && job.transfer.is_some()
                && error
                    .downcast_ref::<crate::HttpStatus>()
                    .is_some_and(|status| expired_share(status.0))
                && Url::parse(&job.source).is_ok_and(|url| {
                    matches!(
                        crate::mediafire::share(&url),
                        Some(crate::mediafire::Share::File)
                    )
                })
            {
                failure.retryable = true;
            }
            job.failure = Some(failure);
            // The preceding checkpoint remains valid if status metadata cannot be saved.
            let _ = job.save(store);
        }
    }
    result
}

fn download_torrent(
    job: &mut Job,
    store: &Path,
    keep_both: bool,
    controls: &Controls<'_>,
    selection: &torrent::Selection,
) -> Result<PathBuf> {
    controls.check_stream()?;
    let root = job.torrent_directory();
    let assembled = root.join("ready");
    if job.torrent_output.is_none() {
        let (policy, requests) = controls
            .torrent
            .ok_or("Torrent engine settings unavailable")?;
        let gid: String = job
            .id
            .chars()
            .filter(|character| *character != '-')
            .take(16)
            .collect();
        let source = Url::parse(&job.source)?;
        let mut selection = selection.clone();
        if selection.metadata.is_none() {
            selection.metadata =
                torrent::load_source_metadata(&source, policy, controls.cancelled)?;
            if selection.metadata.is_some() {
                job.torrent = Some(selection.clone());
                job.save(store)?;
            }
        }
        let result =
            torrent::download(&source, &selection, &root, &gid, controls, policy, requests)?;
        let payload = root.join("payload");
        let directory = result.files.len() > 1;
        let first = &result.files[0].path;
        let shared_root = directory
            .then(|| first.iter().next().unwrap())
            .filter(|component| {
                result.files.iter().all(|file| {
                    file.path.components().count() > 1 && file.path.starts_with(component)
                })
            });
        let name = if let Some(component) = shared_root {
            component.to_str().unwrap()
        } else if directory {
            if safe_filename(&selection.title) {
                &selection.title
            } else {
                "Torrent"
            }
        } else {
            first.file_name().unwrap().to_str().unwrap()
        };
        if directory {
            torrent::private_directory(&assembled)?;
        }
        for file in &result.files {
            let source = payload.join(&file.path);
            if source.canonicalize()? != payload.canonicalize()?.join(&file.path) {
                return Err("Torrent file points outside its staging directory".into());
            }
            let meta = source.symlink_metadata()?;
            if !meta.is_file() || meta.len() != file.size {
                return Err("A selected torrent file is missing or incomplete".into());
            }
            let target = if directory {
                assembled.join(
                    shared_root
                        .and_then(|component| file.path.strip_prefix(component).ok())
                        .unwrap_or(&file.path),
                )
            } else {
                assembled.clone()
            };
            fs::create_dir_all(target.parent().unwrap())?;
            match fs::hard_link(&source, &target) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && target.symlink_metadata().is_ok_and(|target| {
                            target.dev() == meta.dev() && target.ino() == meta.ino()
                        }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let meta = assembled.symlink_metadata()?;
        job.torrent_output = Some(TorrentOutput {
            original_name: name.into(),
            name: name.into(),
            bytes: result.bytes,
            device: meta.dev(),
            inode: meta.ino(),
            directory,
        });
        job.save(store)?;
    }
    let output = job.torrent_output.clone().unwrap();
    let recorded = job.directory.join(&output.name);
    if recorded
        .symlink_metadata()
        .is_ok_and(|meta| output.matches(&meta))
    {
        let _ = fs::remove_dir_all(&root);
        return Ok(recorded);
    }
    if !assembled
        .symlink_metadata()
        .is_ok_and(|meta| output.matches(&meta))
    {
        return Err("The completed torrent was changed before publication".into());
    }
    for number in 0.. {
        let name = if number == 0 {
            output.original_name.clone()
        } else {
            numbered_name(&output.original_name, number)
        };
        let destination = job.directory.join(&name);
        job.torrent_output.as_mut().unwrap().name.clone_from(&name);
        job.save(store)?;
        match move_exclusive(&assembled, &destination) {
            Ok(()) => {
                File::open(&job.directory)?.sync_all()?;
                let _ = fs::remove_dir_all(&root);
                return Ok(destination);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !keep_both {
                    return Err(Conflict(name).into());
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}

fn download_media(
    job: &mut Job,
    store: &Path,
    keep_both: bool,
    controls: &Controls<'_>,
    selection: &media::Selection,
) -> Result<PathBuf> {
    controls.check_stream()?;
    let directory = job.media_directory();
    if let Some(output) = job.media_collection_output.clone() {
        return publish_media_collection(job, store, keep_both, &output);
    }
    if job.publication.is_none() {
        let names = media::download(&job.source, selection, &directory, controls)?;
        if selection.collection {
            if names.is_empty() {
                return Err("The media collection contains no completed files".into());
            }
            let mut bytes = 0_u64;
            for name in names {
                let path = directory.join(&name);
                let meta = path.symlink_metadata()?;
                if !meta.is_file() {
                    return Err("The media engine produced an invalid collection file".into());
                }
                bytes = bytes.saturating_add(meta.len());
                File::open(path)?.sync_all()?;
            }
            fs::remove_file(directory.join(media::OUTPUT_RECORD))?;
            fs::remove_file(directory.join(media::COLLECTION_COMPLETE))?;
            File::open(&directory)?.sync_all()?;
            let meta = directory.symlink_metadata()?;
            let name = if safe_filename(&selection.title) {
                selection.title.clone()
            } else {
                "Media collection".into()
            };
            let output = MediaCollectionOutput {
                original_name: name.clone(),
                name: name.clone(),
                bytes,
                device: meta.dev(),
                inode: meta.ino(),
            };
            job.transfer = Some(Transfer {
                url: job.source.clone(),
                name: name.clone(),
                total: Some(bytes),
                etag: None,
                last_modified: None,
                committed: bytes,
                device: meta.dev(),
                inode: meta.ino(),
            });
            job.publication = Some(Publication {
                name: name.clone(),
                length: bytes,
            });
            job.media_collection_output = Some(output.clone());
            job.save(store)?;
            return publish_media_collection(job, store, keep_both, &output);
        }
        let name = names
            .into_iter()
            .last()
            .ok_or("yt-dlp did not report a completed file")?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(directory.join(&name))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err("The media engine did not produce a regular file".into());
        }
        file.sync_all()?;
        File::open(&directory)?.sync_all()?;
        job.transfer = Some(Transfer {
            url: job.source.clone(),
            name: name.clone(),
            total: Some(meta.len()),
            etag: None,
            last_modified: None,
            committed: meta.len(),
            device: meta.dev(),
            inode: meta.ino(),
        });
        job.media_output = Some(name.clone());
        job.publication = Some(Publication {
            name,
            length: meta.len(),
        });
        job.save(store)?;
    }
    let path = publish(job, store, keep_both)?;
    if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
        let _ = controls.updates.send(Update::Name(name.into()));
    }
    let _ = fs::remove_file(directory.join(media::OUTPUT_RECORD));
    let _ = fs::remove_dir(directory);
    Ok(path)
}

fn publish_media_collection(
    job: &mut Job,
    store: &Path,
    keep_both: bool,
    output: &MediaCollectionOutput,
) -> Result<PathBuf> {
    let staging = job.media_directory();
    let original_destination = job.directory.join(&output.name);
    if original_destination
        .symlink_metadata()
        .is_ok_and(|meta| output.matches(&meta))
    {
        return Ok(original_destination);
    }
    if !staging
        .symlink_metadata()
        .is_ok_and(|meta| output.matches(&meta))
    {
        return Err("The downloaded media collection changed before it could be saved".into());
    }
    for number in 0.. {
        let name = if number == 0 {
            output.original_name.clone()
        } else {
            numbered_name(&output.original_name, number)
        };
        let destination = job.directory.join(&name);
        job.media_collection_output
            .as_mut()
            .unwrap()
            .name
            .clone_from(&name);
        job.publication.as_mut().unwrap().name = name;
        job.save(store)?;
        match move_exclusive(&staging, &destination) {
            Ok(()) => {
                File::open(&job.directory)?.sync_all()?;
                if let Some(parent) = staging.parent() {
                    File::open(parent)?.sync_all()?;
                }
                return Ok(destination);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !keep_both {
                    return Err(Conflict(output.original_name.clone()).into());
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}

fn expired_share(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 401 | 403 | 404 | 410)
}

fn download_attempt(
    job: &mut Job,
    store: &Path,
    headers: &HeaderMap,
    keep_both: bool,
    controls: &Controls<'_>,
) -> Result<PathBuf> {
    if controls.yield_when_paused {
        controls.check_stream()?;
    } else if controls.cancelled.load(Ordering::Relaxed) {
        return Err("Download cancelled".into());
    }
    if job.publication.is_some() {
        return publish(job, store, keep_both);
    }
    let source = Url::parse(&job.source)?;
    let is_mediafire = matches!(
        crate::mediafire::share(&source),
        Some(crate::mediafire::Share::File)
    );
    let partial = job.partial();
    let mut existing = match &job.transfer {
        Some(transfer) => Some(open_partial(&partial, transfer)?),
        None => None,
    };
    let mut bytes = job
        .transfer
        .as_ref()
        .map_or(0, |transfer| transfer.committed);
    let resumed = match &job.transfer {
        Some(transfer) => match (transfer.total, transfer.validator()) {
            (Some(total), Some(validator)) if bytes > 0 && bytes < total => {
                match range_response(
                    &Url::parse(&transfer.url)?,
                    headers,
                    controls,
                    validator,
                    bytes,
                    total - 1,
                    total,
                ) {
                    Err(error)
                        if is_mediafire
                            && error.downcast_ref::<crate::HttpStatus>().is_some_and(
                                |status| expired_share(status.0),
                            ) =>
                    {
                        None
                    }
                    other => other?,
                }
            }
            _ => None,
        },
        None => None,
    };
    let (response, mut file) = if let Some(response) = resumed {
        let file = existing.take().unwrap();
        check_destination(job, &job.transfer.as_ref().unwrap().name, keep_both)?;
        file.set_len(bytes)?;
        controls.progress(bytes, job.transfer.as_ref().unwrap().total);
        (response, file)
    } else {
        let (resolved, mediafire_name) = if is_mediafire {
            crate::mediafire::resolve_file(&source, controls.cancelled, controls.proxy)?
        } else {
            (source.clone(), None)
        };
        let response = request_once(&resolved, headers, controls.cancelled, controls.proxy, None)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(format!(
                "Unexpected HTTP status for a full download: {}",
                response.status()
            )
            .into());
        }
        let name = mediafire_name.unwrap_or_else(|| {
            download_name(
                response.url(),
                response
                    .headers()
                    .get(CONTENT_DISPOSITION)
                    .and_then(|value| value.to_str().ok()),
            )
        });
        if is_torrent_response(&response, &name) {
            return Err(Box::new(TorrentRedirect(response.url().to_string())));
        }
        if response_is_html(&response) && !allows_html_download(&source, Some(&name)) {
            return Err(BrowserRequired.into());
        }
        let _ = controls.updates.send(Update::Name(name.clone()));
        check_destination(job, &name, keep_both)?;
        let file = match existing {
            Some(file) => file,
            None => {
                let file = match OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&partial)
                {
                    Ok(file) => file,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        // A close before the first checkpoint can leave an unclaimed empty stage file.
                        // Keep it intact and reserve another pathname.
                        job.stage = Some(gtk::glib::uuid_string_random().to_string());
                        job.save(store)?;
                        OpenOptions::new()
                            .create_new(true)
                            .write(true)
                            .mode(0o600)
                            .open(job.partial())?
                    }
                    Err(error) => return Err(error.into()),
                };
                File::open(job.staging_folder())?.sync_all()?;
                file
            }
        };
        let info = file.metadata()?;
        job.transfer = Some(Transfer {
            url: response.url().to_string(),
            name,
            total: response.content_length(),
            etag: strong_etag(&response),
            last_modified: last_modified(&response),
            committed: 0,
            device: info.dev(),
            inode: info.ino(),
        });
        job.save(store)?;
        file.set_len(0)?;
        bytes = 0;
        (response, file)
    };
    let transfer = job.transfer.clone().unwrap();
    let _ = controls.updates.send(Update::Name(transfer.name.clone()));
    file.seek(SeekFrom::Start(bytes))?;
    let result = if job.connections() > 1 && supports_parallel(&response, &transfer, bytes) {
        drop(response);
        parallel_stream(
            job, store, &transfer, headers, controls, &mut file, &mut bytes,
        )
    } else {
        stream(job, store, controls, response, &mut file, &mut bytes)
    };
    // Record only bytes from completed writes. Uncheckpointed bytes are discarded on recovery.
    job.checkpoint(store, &file, bytes)?;
    result?;
    let source = Url::parse(&job.source)?;
    if !allows_html_download(&source, Some(&transfer.name)) {
        let mut sample = [0; 1024];
        let mut input = File::open(job.partial())?;
        let count = input.read(&mut sample)?;
        let text = String::from_utf8_lossy(&sample[..count]);
        let text = text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .to_ascii_lowercase();
        if text.starts_with("<!doctype html") || text.starts_with("<html") {
            return Err(BrowserRequired.into());
        }
    }
    job.publication = Some(Publication {
        name: transfer.name,
        length: bytes,
    });
    job.save(store)?;
    controls.wait()?;
    publish(job, store, keep_both)
}

fn open_partial(path: &Path, transfer: &Transfer) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let info = file.metadata()?;
    if !info.is_file()
        || info.dev() != transfer.device
        || info.ino() != transfer.inode
        || info.len() < transfer.committed
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The partial file was changed or replaced",
        ));
    }
    Ok(file)
}

fn supports_parallel(response: &Response, transfer: &Transfer, bytes: u64) -> bool {
    transfer.parallel_validator().is_some()
        && transfer
            .total
            .is_some_and(|total| total - bytes >= CHECKPOINT * 2)
        && (response.status() == reqwest::StatusCode::PARTIAL_CONTENT
            || response
                .headers()
                .get(ACCEPT_RANGES)
                .is_some_and(|header| header.as_bytes().eq_ignore_ascii_case(b"bytes")))
}

fn parallel_stream(
    job: &mut Job,
    store: &Path,
    transfer: &Transfer,
    headers: &HeaderMap,
    controls: &Controls<'_>,
    file: &mut File,
    bytes: &mut u64,
) -> Result<()> {
    let total = transfer.total.unwrap();
    let etag = transfer.parallel_validator().unwrap();
    let url = Url::parse(&transfer.url)?;
    while *bytes < total {
        controls.wait()?;
        let start = *bytes;
        let end = start
            .saturating_add(CHECKPOINT * u64::from(job.connections()))
            .min(total);
        let read_chunk = |start: u64, end: u64| -> Result<Vec<u8>> {
            let response = range_response(&url, headers, controls, etag, start, end - 1, total)?
                .ok_or("Server did not return the requested segment")?;
            let mut data = Vec::with_capacity((end - start) as usize);
            let mut response = response.take(end - start + 1);
            let mut buffer = [0; 64 * 1024];
            loop {
                controls.check_stream()?;
                let count = response.read(&mut buffer).map_err(|error| {
                    NetworkInterrupted(format!("Could not read a download segment: {error}"))
                })?;
                if count == 0 {
                    break;
                }
                controls.account(count)?;
                data.extend_from_slice(&buffer[..count]);
            }
            if data.len() as u64 != end - start {
                return Err("Server sent an incomplete or oversized segment".into());
            }
            Ok(data)
        };
        // Keep memory bounded and only checkpoint contiguous batches.
        let chunks = std::thread::scope(|scope| {
            let workers: Vec<_> = (start..end)
                .step_by(CHECKPOINT as usize)
                .map(|offset| {
                    let next = offset.saturating_add(CHECKPOINT).min(end);
                    let read_chunk = &read_chunk;
                    scope.spawn(move || read_chunk(offset, next).ok())
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().ok().flatten())
                .collect::<Option<Vec<_>>>()
        });
        let Some(chunks) = chunks else {
            controls.wait()?;
            let response = if start == 0 {
                let response =
                    request_once(&url, headers, controls.cancelled, controls.proxy, None)?;
                if response.url() != &url
                    || response.status() != reqwest::StatusCode::OK
                    || strong_etag(&response).as_deref() != Some(etag)
                    || response.content_length() != Some(total)
                {
                    return Err("The remote file changed while downloading".into());
                }
                response
            } else {
                range_response(&url, headers, controls, etag, start, total - 1, total)?
                    .ok_or("Server did not provide a safe matching range after a segment failed")?
            };
            return stream(job, store, controls, response, file, bytes);
        };
        controls.wait()?;
        for chunk in chunks {
            file.write_all(&chunk)?;
        }
        *bytes = end;
        job.checkpoint(store, file, *bytes)?;
        controls.progress(*bytes, Some(total));
    }
    Ok(())
}

#[derive(Debug)]
struct NetworkInterrupted(String);

impl std::fmt::Display for NetworkInterrupted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for NetworkInterrupted {}

#[derive(Debug)]
struct StreamPaused;

impl std::fmt::Display for StreamPaused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Download paused")
    }
}

impl Error for StreamPaused {}

pub fn paused_error(error: &(dyn Error + 'static)) -> bool {
    error.is::<StreamPaused>()
}

fn interrupted(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof
    ) {
        return true;
    }
    let mut source = error.get_ref().map(|error| error as &dyn Error);
    while let Some(cause) = source {
        if cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| error.is_timeout() || error.is_body())
            || cause
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::ConnectionReset)
        {
            return true;
        }
        source = cause.source();
    }
    false
}

fn stream(
    job: &mut Job,
    store: &Path,
    controls: &Controls<'_>,
    mut response: Response,
    file: &mut File,
    bytes: &mut u64,
) -> Result<()> {
    let transfer = job.transfer.clone().unwrap();
    let mut last_update = None;
    let mut buffer = [0; 64 * 1024];
    loop {
        controls.check_stream()?;
        let read = response.read(&mut buffer);
        if let Ok(count) = read {
            if count > 0 {
                controls.account(count)?;
            }
        }
        controls.check_stream()?;
        match read {
            Ok(0) if transfer.total.is_none_or(|expected| *bytes == expected) => return Ok(()),
            Ok(count) if count != 0 => {
                if transfer
                    .total
                    .is_some_and(|expected| expected.saturating_sub(*bytes) < count as u64)
                {
                    return Err("Server sent more bytes than declared".into());
                }
                file.write_all(&buffer[..count])?;
                *bytes += count as u64;
                if *bytes - job.transfer.as_ref().unwrap().committed >= CHECKPOINT {
                    job.checkpoint(store, file, *bytes)?;
                }
                if last_update.is_none_or(|last: std::time::Instant| {
                    last.elapsed() >= std::time::Duration::from_millis(100)
                }) {
                    controls.progress(*bytes, transfer.total);
                    last_update = Some(std::time::Instant::now());
                }
                continue;
            }
            _ => {}
        }
        return match read {
            Err(error) if interrupted(&error) => Err(NetworkInterrupted(format!(
                "Network interrupted while reading the file ({bytes} bytes saved): {error}"
            ))
            .into()),
            Err(error) => Err(format!("Incomplete download after {bytes} bytes: {error}").into()),
            Ok(_) => Err(NetworkInterrupted(format!(
                "Incomplete download: received {bytes} of {} bytes",
                transfer.total.unwrap()
            ))
            .into()),
        };
    }
}

fn strong_etag(response: &Response) -> Option<String> {
    let etag = response.headers().get(ETAG)?.to_str().ok()?;
    is_strong_etag(etag).then(|| etag.to_owned())
}

fn is_strong_etag(value: &str) -> bool {
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .is_some_and(|opaque| !opaque.contains('"'))
}

fn last_modified(response: &Response) -> Option<String> {
    let value = response.headers().get(LAST_MODIFIED)?.to_str().ok()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn range_response(
    url: &Url,
    headers: &HeaderMap,
    controls: &Controls<'_>,
    validator: &str,
    start: u64,
    end: u64,
    total: u64,
) -> Result<Option<Response>> {
    let mut headers = headers.clone();
    headers.insert(RANGE, format!("bytes={start}-{end}").parse()?);
    headers.insert(IF_RANGE, HeaderValue::from_str(validator)?);
    let response = match request_once(url, &headers, controls.cancelled, controls.proxy, None) {
        Err(error)
            if error
                .downcast_ref::<crate::HttpStatus>()
                .is_some_and(|status| status.0 == reqwest::StatusCode::RANGE_NOT_SATISFIABLE) =>
        {
            return Ok(None)
        }
        other => other?,
    };
    let expected_range = format!("bytes {start}-{end}/{total}");
    let valid = response.url() == url
        && response.status() == reqwest::StatusCode::PARTIAL_CONTENT
        && response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            == Some(&expected_range)
        && if validator.starts_with('"') {
            strong_etag(&response).as_deref() == Some(validator)
        } else {
            last_modified(&response).as_deref() == Some(validator)
        }
        && response.content_length() == Some(end - start + 1);
    Ok(valid.then_some(response))
}

fn allows_html_download(source: &Url, suggested_filename: Option<&str>) -> bool {
    let extension_is_html = |value: &str| {
        matches!(
            Path::new(value)
                .extension()
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("html" | "htm")
        )
    };
    source
        .path_segments()
        .and_then(Iterator::last)
        .is_some_and(extension_is_html)
        || suggested_filename.is_some_and(extension_is_html)
}

fn response_is_html(response: &reqwest::blocking::Response) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "text/html" | "application/xhtml+xml"
            )
        })
}

fn is_torrent_response(response: &Response, filename: &str) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| {
            mime.trim().eq_ignore_ascii_case("application/x-bittorrent")
                || mime.trim().eq_ignore_ascii_case("application/bittorrent")
        })
        || Path::new(filename)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("torrent"))
}

fn check_destination(job: &Job, name: &str, keep_both: bool) -> Result<()> {
    if !keep_both {
        match job.directory.join(name).symlink_metadata() {
            Ok(_) => return Err(Conflict(name.into()).into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn publish(job: &mut Job, store: &Path, keep_both: bool) -> Result<PathBuf> {
    let partial = job.partial();
    let publication = job.publication.clone().unwrap();
    let transfer = job.transfer.as_ref().unwrap();
    let recorded_destination = job.directory.join(&publication.name);
    // Recognize a rename that completed just before Shelter closed.
    if recorded_destination.symlink_metadata().is_ok_and(|meta| {
        meta.is_file()
            && meta.dev() == transfer.device
            && meta.ino() == transfer.inode
            && meta.len() == publication.length
    }) {
        if fs::symlink_metadata(&partial)
            .is_ok_and(|meta| meta.dev() == transfer.device && meta.ino() == transfer.inode)
        {
            fs::remove_file(&partial)?;
        }
        File::open(&job.directory)?.sync_all()?;
        return Ok(recorded_destination);
    }
    if open_partial(&partial, transfer)?.metadata()?.len() != publication.length {
        return Err("The completed partial file changed size before publication".into());
    }
    let original = transfer.name.clone();
    let mut number = 0;
    loop {
        let name = if number == 0 {
            original.clone()
        } else {
            numbered_name(&original, number)
        };
        let destination = job.directory.join(&name);
        job.publication.as_mut().unwrap().name = name.clone();
        job.save(store)?;
        match move_exclusive(&partial, &destination) {
            Ok(()) => {
                File::open(&job.directory)?.sync_all()?;
                if let Some(parent) = partial.parent() {
                    File::open(parent)?.sync_all()?;
                }
                return Ok(destination);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !keep_both {
                    return Err(Conflict(name).into());
                }
                number += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn numbered_name(name: &str, number: u64) -> String {
    let path = Path::new(name);
    let suffix = format!(" ({number})");
    let extension = path
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .and_then(|part| part.to_str())
        .unwrap_or(name);
    let extension = if extension.len() + suffix.len() + 1 < 240 {
        extension
    } else {
        ""
    };
    let max_stem = 240
        - suffix.len()
        - if extension.is_empty() {
            0
        } else {
            extension.len() + 1
        };
    let stem = &stem[..stem.floor_char_boundary(max_stem.min(stem.len()))];
    if extension.is_empty() {
        format!("{stem}{suffix}")
    } else {
        format!("{stem}{suffix}.{extension}")
    }
}

fn move_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let source = CString::new(from.as_os_str().as_bytes())?;
    let destination = CString::new(to.as_os_str().as_bytes())?;
    // Both C strings live for the duration of the system call.
    #[cfg(target_os = "macos")]
    let result =
        unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP)
    ) {
        fs::hard_link(from, to)?;
        fs::remove_file(from)?;
        return Ok(());
    }
    Err(error)
}

pub fn error_message(error: &(dyn Error + 'static)) -> String {
    if let Some(disk) = error.downcast_ref::<io::Error>() {
        return match (disk.kind(), disk.raw_os_error()) {
            (_, Some(libc::ENOSPC | libc::EDQUOT)) => format!("Not enough disk space: {disk}"),
            (io::ErrorKind::PermissionDenied, _) => {
                format!("Permission denied writing download data: {disk}")
            }
            _ => format!("Download storage error: {disk}"),
        };
    }
    error.to_string()
}

#[cfg(test)]
mod removal_tests {
    use super::*;

    #[test]
    fn accepts_up_to_sixteen_connections_and_preserves_them_in_the_recipe() {
        let url = Url::parse("https://example.test/file").unwrap();
        let job = Job::new(&url, PathBuf::from("/tmp"), false, false).with_connections(16);
        assert_eq!(job.connections(), 16);
        assert_eq!(job.recipe().fresh_job().unwrap().connections(), 16);
        assert_eq!(job.with_connections(17).connections(), 16);
    }

    #[test]
    fn classifies_temporary_failures_without_retrying_cancellations() {
        let temporary = crate::HttpStatus(reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let permanent = crate::HttpStatus(reqwest::StatusCode::NOT_FOUND);
        assert!(Failure::new(&temporary, false).retryable);
        assert!(!Failure::new(&temporary, true).retryable);
        assert!(!Failure::new(&permanent, false).retryable);
    }

    #[test]
    fn reads_transfer_records_created_before_last_modified_was_saved() {
        let transfer: Transfer = serde_json::from_str(
            r#"{"url":"https://example.test/file","name":"file","total":10,"etag":"\"old\"","committed":5,"device":1,"inode":2}"#,
        )
        .unwrap();
        assert_eq!(transfer.validator(), Some("\"old\""));
        assert!(transfer.last_modified.is_none());
    }

    #[test]
    fn reads_develop_transfer_validators_without_using_dates_for_parallel_ranges() {
        let record = serde_json::json!({
            "url": "https://example.test/file",
            "name": "file",
            "total": 10,
            "committed": 5,
            "device": 1,
            "inode": 2
        });
        for (validator, expected_parallel) in [
            ("Wed, 21 Oct 2015 07:28:00 GMT", None),
            (r#""current""#, Some(r#""current""#)),
        ] {
            let mut record = record.clone();
            record["validator"] = validator.into();
            let transfer: Transfer = serde_json::from_value(record).unwrap();
            assert_eq!(transfer.validator(), Some(validator));
            assert_eq!(transfer.parallel_validator(), expected_parallel);
        }
    }

    #[test]
    fn keeps_partial_data_when_removing_only_the_record() {
        let directory = std::env::temp_dir().join(format!(
            "shelter-remove-{}",
            gtk::glib::uuid_string_random()
        ));
        let store = directory.join("records");
        let url = Url::parse("https://example.test/file").unwrap();
        let job = Job::new(&url, directory.clone(), false, false);
        job.save(&store).unwrap();
        fs::write(job.partial(), b"partial data").unwrap();
        job.remove(&store, false).unwrap();
        assert!(Job::load_all(&store).unwrap().is_empty());
        assert_eq!(fs::read(job.partial()).unwrap(), b"partial data");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn refuses_to_trash_a_replacement_at_the_same_path() {
        let directory = std::env::temp_dir().join(format!(
            "shelter-replaced-{}",
            gtk::glib::uuid_string_random()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("file.txt");
        fs::write(&path, b"original").unwrap();
        let meta = path.symlink_metadata().unwrap();
        let owned = OwnedFile {
            path: path.clone(),
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            directory: false,
        };
        fs::rename(&path, directory.join("original.txt")).unwrap();
        fs::write(&path, b"replaced").unwrap();
        let result = owned.remove_with(|_| panic!("Trash must not be called for a replacement"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&path).unwrap(), b"replaced");
        fs::remove_dir_all(directory).unwrap();
    }
}
