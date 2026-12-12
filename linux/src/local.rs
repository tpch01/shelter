use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_FRAME: usize = 1024 * 1024;
const MAX_CLIENTS: usize = 12;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(70);

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Auto,
    Direct,
    Media,
    Torrent,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Add {
    pub source: String,
    pub destination: Option<PathBuf>,
    pub kind: Kind,
    pub paused: Option<bool>,
    pub request_id: Option<String>,
    pub headers: Option<String>,
    pub media_format: Option<String>,
    pub files: Vec<u32>,
    pub sequential: bool,
    pub seed_ratio: Option<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Pause,
    Resume,
    Cancel,
    Retry,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Add {
        item: Add,
    },
    List,
    Inspect {
        id: String,
    },
    Control {
        id: String,
        action: Control,
        keep_both: bool,
        headers: Option<String>,
    },
    Tags {
        id: Option<String>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    RenameTag {
        name: String,
        replacement: String,
    },
    RemoveTag {
        name: String,
    },
    Settings {
        section: String,
        patch: Option<Value>,
    },
    TorrentFiles {
        id: String,
        select: Option<Vec<u32>>,
    },
    PreviewTorrent {
        source: String,
    },
    PreviewMedia {
        source: String,
    },
    ImportLinks {
        text: String,
        destination: Option<PathBuf>,
        paused: Option<bool>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Reply {
    #[serde(rename = "ok")]
    Success { result: Value },
    #[serde(rename = "error")]
    Failure { error: String },
}

impl Reply {
    pub fn from_result(result: Result<Value, String>) -> Self {
        match result {
            Ok(result) => Self::Success { result },
            Err(error) => Self::Failure { error },
        }
    }

    pub fn into_result(self) -> Result<Value, String> {
        match self {
            Self::Success { result } => Ok(result),
            Self::Failure { error } => Err(error),
        }
    }
}

pub struct Pending {
    pub request: Request,
    pub reply: mpsc::SyncSender<Reply>,
}

pub fn endpoint() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    let private = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|directory| directory.is_absolute() && is_private(directory))
        .map_or_else(
            || PathBuf::from(format!("/tmp/shelter-{uid}")),
            |path| path.join("shelter"),
        );
    private.join("control.sock")
}

fn is_private(directory: &Path) -> bool {
    let uid = unsafe { libc::geteuid() };
    directory
        .symlink_metadata()
        .is_ok_and(|stat| stat.is_dir() && stat.uid() == uid && stat.mode() & 0o077 == 0)
}

fn private_directory(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !is_private(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Shelter’s control directory is not private",
        ));
    }
    Ok(())
}

pub struct Server {
    stop: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(path: PathBuf) -> io::Result<(Self, mpsc::Receiver<Pending>)> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Invalid control socket path"))?;
        private_directory(parent)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path.with_extension("lock"))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::other(
                "Another Shelter instance owns the control socket",
            ));
        }
        match path.symlink_metadata() {
            Ok(stat) if stat.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "The control socket path is occupied",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let (sender, receiver) = mpsc::sync_channel(MAX_CLIENTS);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = thread::spawn(move || {
            let _lock = lock;
            accept(listener, sender, &stopped);
            let _ = fs::remove_file(path);
        });
        Ok((
            Self {
                stop,
                listener: Some(worker),
            },
            receiver,
        ))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

fn accept(listener: UnixListener, sender: mpsc::SyncSender<Pending>, stopped: &AtomicBool) {
    let active = Arc::new(AtomicUsize::new(0));
    while !stopped.load(Ordering::Relaxed) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(30));
                continue;
            }
            Err(_) => return,
        };
        if !same_user(&stream) || active.load(Ordering::Relaxed) >= MAX_CLIENTS {
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);
        let active = active.clone();
        let sender = sender.clone();
        thread::spawn(move || {
            let _ = serve(stream, sender);
            active.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

fn serve(mut stream: UnixStream, sender: mpsc::SyncSender<Pending>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let reply = match read_frame::<Request>(&mut stream) {
        Ok(request) => {
            let (reply, receiver) = mpsc::sync_channel(1);
            if sender.try_send(Pending { request, reply }).is_err() {
                Reply::Failure {
                    error: "Shelter is busy or closing".into(),
                }
            } else {
                receiver
                    .recv_timeout(REQUEST_TIMEOUT)
                    .unwrap_or_else(|_| Reply::Failure {
                        error: "Shelter did not respond".into(),
                    })
            }
        }
        Err(error) => Reply::Failure {
            error: format!("Invalid local request: {}", error.kind()),
        },
    };
    write_frame(&mut stream, &reply)
}

pub fn call(path: &Path, request: &Request) -> io::Result<Reply> {
    let mut stream = UnixStream::connect(path)?;
    if !same_user(&stream) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unexpected Shelter control socket owner",
        ));
    }
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    write_frame(&mut stream, request)?;
    read_frame(&mut stream)
}

pub fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut length = [0u8; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid message size",
        ));
    }
    let mut data = vec![0; length];
    input.read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(io::Error::other)
}

pub fn write_frame(output: &mut impl Write, data: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
    if bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Message is too large",
        ));
    }
    output.write_all(&(bytes.len() as u32).to_ne_bytes())?;
    output.write_all(&bytes)?;
    output.flush()
}

fn same_user(socket: &UnixStream) -> bool {
    let expected = unsafe { libc::geteuid() };
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut length = std::mem::size_of_val(&cred) as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut length,
            )
        };
        result == 0 && cred.uid == expected
    }
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0, 0);
        let result = unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) };
        result == 0 && uid == expected
    }
}

pub fn current_executable_sibling(name: &str) -> io::Result<PathBuf> {
    let executable = std::env::current_exe()?;
    Ok(executable.with_file_name(name))
}

pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing data directory"))?;
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(temporary, path)?;
    File::open(parent)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn control_socket_round_trips_and_releases_its_endpoint() {
        let name = gtk::glib::uuid_string_random();
        let root = PathBuf::from(format!("/tmp/shelter-test-{name}"));
        let path = root.join("local.sock");
        let (server, requests) = Server::start(path.clone()).unwrap();
        assert!(Server::start(path.clone()).is_err());
        thread::scope(|scope| {
            let client = scope.spawn(|| {
                let mut socket = UnixStream::connect(&path).unwrap();
                assert!(same_user(&socket));
                thread::sleep(Duration::from_millis(100));
                write_frame(&mut socket, &Request::List).unwrap();
                read_frame::<Reply>(&mut socket).unwrap()
            });
            let pending = requests.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(matches!(pending.request, Request::List));
            pending
                .reply
                .send(Reply::Success { result: json!([]) })
                .unwrap();
            assert_eq!(client.join().unwrap().into_result().unwrap(), json!([]));
        });
        drop(server);
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_oversized_messages_before_reading_the_body() {
        let header = ((MAX_FRAME + 1) as u32).to_ne_bytes();
        let error = read_frame::<Request>(&mut &header[..]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
