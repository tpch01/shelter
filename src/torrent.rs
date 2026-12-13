use crate::{
    direct::Controls, engine::Process, network, request_with_retry, safe_filename, Update,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::Cell;
use std::error::Error;
use std::fs::{self, DirBuilder};
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MAX_METADATA: usize = 4 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(300);
const METADATA_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Selection {
    pub title: String,
    pub metadata: Option<String>,
    pub files: Vec<u32>,
    pub sequential: bool,
    pub seed_ratio: Option<f64>,
    pub added_trackers: Vec<String>,
    pub excluded_trackers: Vec<String>,
    #[serde(default)]
    pub tracker_urls: Vec<String>,
}

pub struct Preview {
    pub title: String,
    pub metadata: Option<String>,
    pub files: Vec<TorrentFile>,
    pub trackers: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct TorrentFile {
    pub index: u32,
    pub path: PathBuf,
    pub size: u64,
    selected: bool,
}

impl Selection {
    pub fn accepts(&self, url: &Url) -> bool {
        match &self.metadata {
            Some(data) => {
                matches!(url.scheme(), "file" | "http" | "https")
                    && data.len() <= MAX_METADATA.div_ceil(3) * 4
            }
            None => matches!(url.scheme(), "file" | "http" | "https") || is_magnet(url),
        }
    }
}

pub fn is_magnet(url: &Url) -> bool {
    url.scheme() == "magnet"
        && url.query_pairs().any(|(key, value)| {
            key == "xt"
                && value.strip_prefix("urn:btih:").is_some_and(|hash| {
                    (hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
                || (hash.len() == 32 && hash.bytes().all(|byte| {
                    matches!(byte.to_ascii_uppercase(), b'A'..=b'Z' | b'2'..=b'7')
                }))
                })
        })
}

#[derive(Clone, Default)]
pub struct Policy {
    pub uploads: bool,
    pub port: u16,
    pub upload_rate: u64,
    pub upload_budget: Option<Arc<crate::traffic::Meter>>,
    pub proxy: Option<Url>,
    pub interface: Option<String>,
    vpn: Option<String>,
    pub blocklist: PathBuf,
}

impl Policy {
    pub fn from_settings(settings: &network::Settings, proxy: Option<Url>) -> Self {
        Self {
            uploads: settings.torrent_uploads,
            port: settings.torrent_port,
            upload_rate: u64::from(settings.torrent_upload_kib) * 1024,
            upload_budget: None,
            proxy,
            interface: (!settings.torrent_interface.is_empty())
                .then(|| settings.torrent_interface.clone()),
            vpn: settings.torrent_vpn.clone(),
            blocklist: settings.blocklist.clone(),
        }
    }
    fn check_vpn(&self) -> io::Result<()> {
        if let Some(profile) = &self.vpn {
            let interface = self.interface.as_deref().ok_or_else(|| {
                io::Error::other("Indica la interfaz de la VPN en Preferencias → Red.")
            })?;
            crate::vpn::check_device(profile, interface)?;
        }
        Ok(())
    }

    fn upload_limit(&self) -> u64 {
        self.upload_budget
            .as_ref()
            .map_or(self.upload_rate, |budget| budget.external_rate())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Activity {
    pub peers: u64,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub seeding: bool,
    pub trackers: Vec<String>,
}

struct Daemon {
    process: Process,
    client: reqwest::blocking::Client,
    url: String,
    token: String,
    binding: Option<(String, Vec<IpAddr>)>,
    vpn: Option<String>,
    vpn_checked: Cell<Instant>,
}

impl Daemon {
    fn start(
        state: &Path,
        policy: &Policy,
        network: bool,
        preview: bool,
        download_rate: u64,
        check: &impl Fn() -> Result<()>,
    ) -> Result<Self> {
        private_directory(state)?;
        static STARTUP: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _startup = STARTUP.lock().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let peer_listener = if preview || policy.port == 0 || policy.port == port {
            Some(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?)
        } else {
            None
        };
        let peer_port = peer_listener.as_ref().map_or(Ok(policy.port), |listener| {
            listener.local_addr().map(|address| address.port())
        })?;
        let secret = gtk::glib::uuid_string_random();
        let config = state.join("runtime.conf");
        let mut config = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(config)?;
        use std::io::Write;
        writeln!(config, "rpc-secret={secret}")?;
        drop(config);
        let offline_preview = preview && !network;
        let binding = if offline_preview {
            None
        } else {
            policy.check_vpn()?;
            policy
                .interface
                .as_ref()
                .map(|name| {
                    network::interface_addresses(name).map(|addresses| (name.clone(), addresses))
                })
                .transpose()?
        };
        let session = state.join("session");
        let mut command = Command::new("aria2-next");
        command
            .current_dir(state)
            .args([
                "--conf-path=runtime.conf",
                "--enable-rpc=true",
                "--rpc-listen-all=false",
                "--bt-enable-lpd=false",
                "--bt-port-mapping=false",
                "--auto-file-renaming=false",
                "--allow-overwrite=false",
                "--force-save=true",
                "--save-session-interval=5",
                "--detach-share-only=false",
                "--save-session=session",
                "--state-dir=.",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .arg(format!("--rpc-listen-port={port}"))
            .arg(format!("--stop-with-process={}", std::process::id()))
            .arg(format!("--listen-port={peer_port}"))
            .arg(format!("--enable-dht={network}"))
            .arg(format!(
                "--bt-enable-uploads={}",
                policy.uploads && !preview
            ))
            .arg(format!(
                "--max-overall-upload-limit={}",
                policy.upload_limit()
            ))
            .arg(format!("--max-overall-download-limit={download_rate}"));
        if let Some((interface, _)) = &binding {
            command.arg(format!("--bt-interface={interface}"));
            command.arg(format!("--interface={interface}"));
        }
        if let Some(proxy) = &policy.proxy {
            command.arg(format!("--bt-proxy={proxy}"));
            if proxy.scheme() == "http" {
                command.arg(format!("--all-proxy={proxy}"));
            }
        }
        if !policy.blocklist.as_os_str().is_empty() {
            let rules = network::read_blocklist(&policy.blocklist)?;
            let mut blocklist = fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(state.join("peer-blocklist"))?;
            for rule in rules {
                writeln!(blocklist, "{rule}")?;
            }
            command.args([
                "--bt-peer-blocklist=peer-blocklist",
                "--bt-blocklist-scope=all",
            ]);
        }
        if !preview && session.is_file() {
            command.arg("--input-file=session");
        }
        drop(peer_listener);
        drop(listener);
        let mut daemon = Self {
            process: Process::start(&mut command, "aria2-next")?,
            client: reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_millis(800))
                .build()?,
            url: format!("http://127.0.0.1:{port}/jsonrpc"),
            token: format!("token:{secret}"),
            binding,
            vpn: (!offline_preview).then(|| policy.vpn.clone()).flatten(),
            vpn_checked: Cell::new(Instant::now()),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            check()?;
            if daemon.call("aria2.getVersion", vec![]).is_ok() {
                return Ok(daemon);
            }
            if daemon.process.status()?.is_some() || Instant::now() >= deadline {
                return Err(
                    "Could not start aria2-next. Check the engine version and listen port".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn call(&self, method: &str, mut params: Vec<Value>) -> Result<Value> {
        params.insert(0, json!(self.token));
        let body = json!({"jsonrpc": "2.0", "id": "shelter", "method": method, "params": params});
        let response = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body)?)
            .send()
            .map_err(|error| error.without_url())?;
        let result: Value = serde_json::from_reader(response.take(16 * 1024 * 1024))?;
        result.get("result").cloned().ok_or_else(|| {
            format!(
                "Torrent engine rejected {method} (code {})",
                result["error"]["code"]
            )
            .into()
        })
    }

    fn add(&self, source: &Url, metadata: Option<&str>, options: Value) -> Result<String> {
        let result = if let Some(metadata) = metadata {
            self.call(
                "aria2.addTorrent",
                vec![json!(metadata), json!([]), options],
            )?
        } else {
            self.call("aria2.addUri", vec![json!([source.as_str()]), options])?
        };
        Ok(result
            .as_str()
            .ok_or("Torrent engine returned no download ID")?
            .into())
    }

    fn status(&self, gid: &str) -> Result<Value> {
        self.call("aria2.tellStatus", vec![json!(gid)])
    }

    fn check_binding(&self) -> Result<()> {
        if let Some((name, expected)) = &self.binding {
            if network::interface_addresses(name)
                .as_ref()
                .is_ok_and(|addresses| addresses == expected)
            {
                if let Some(profile) = &self.vpn {
                    if self.vpn_checked.get().elapsed() >= Duration::from_secs(1) {
                        crate::vpn::check_device(profile, name)?;
                        self.vpn_checked.set(Instant::now());
                    }
                }
                return Ok(());
            }
            return Err(format!(
                "Torrent stopped because interface {name} changed or disconnected"
            )
            .into());
        }
        Ok(())
    }
}

pub fn private_directory(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && path.symlink_metadata()?.is_dir() =>
        {
            Ok(())
        }
        result => result,
    }
}

pub fn preview(source: &Url, policy: &Policy, cancelled: &AtomicBool) -> Result<Preview> {
    preview_with_metadata(source, None, policy, cancelled)
}

pub fn preview_with_metadata(
    source: &Url,
    metadata: Option<String>,
    policy: &Policy,
    cancelled: &AtomicBool,
) -> Result<Preview> {
    let metadata = match metadata {
        Some(metadata) => Some(metadata),
        None => load_source_metadata(source, policy, cancelled)?,
    };
    let root = std::env::temp_dir().join(format!(
        "shelter-torrent-{}",
        gtk::glib::uuid_string_random()
    ));
    private_directory(&root)?;
    let result = preview_in(source, metadata, policy, cancelled, &root);
    let _ = fs::remove_dir_all(root);
    result
}

pub fn load_source_metadata(
    source: &Url,
    policy: &Policy,
    cancelled: &AtomicBool,
) -> Result<Option<String>> {
    let metadata = if source.scheme() == "file" {
        let path = source
            .to_file_path()
            .map_err(|_| "Choose a local torrent file")?;
        Some(load_local_metadata(&path)?)
    } else if matches!(source.scheme(), "http" | "https") {
        policy.check_vpn()?;
        let binding = policy
            .interface
            .as_deref()
            .map(|name| network::interface_addresses(name).map(|addresses| (name, addresses)))
            .transpose()?;
        let metadata = encode_metadata(request_with_retry(
            source,
            &Default::default(),
            cancelled,
            policy.proxy.as_ref(),
            policy.interface.as_deref(),
        )?)?;
        if let Some((name, expected)) = binding {
            if network::interface_addresses(name)? != expected {
                return Err(
                    "Torrent metadata discarded because the network interface changed".into(),
                );
            }
            policy.check_vpn()?;
        }
        Some(metadata)
    } else if is_magnet(source) {
        None
    } else {
        return Err("Enter a torrent URL or a valid magnet link".into());
    };
    Ok(metadata)
}

pub fn load_local_metadata(path: &Path) -> Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("Choose a regular torrent file".into());
    }
    encode_metadata(file)
}

fn encode_metadata(reader: impl Read) -> Result<String> {
    let mut data = Vec::new();
    reader
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_METADATA || data.first() != Some(&b'd') {
        return Err("Expected a torrent file smaller than 4 MiB".into());
    }
    Ok(STANDARD.encode(data))
}

fn preview_in(
    source: &Url,
    metadata: Option<String>,
    policy: &Policy,
    cancelled: &AtomicBool,
    root: &Path,
) -> Result<Preview> {
    let payload = root.join("payload");
    private_directory(&payload)?;
    let deadline = Instant::now() + METADATA_TIMEOUT;
    let check = || {
        if cancelled.load(Ordering::Relaxed) {
            return Err("Torrent preview cancelled".into());
        }
        if Instant::now() > deadline {
            return Err("Torrent metadata lookup timed out".into());
        }
        Ok(())
    };
    let daemon = Daemon::start(
        &root.join("engine"),
        policy,
        metadata.is_none(),
        true,
        0,
        &check,
    )?;
    let gid = daemon.add(
        source,
        metadata.as_deref(),
        json!({
            "dir": payload,
            "pause": metadata.is_some().to_string(),
            "pause-metadata": "true",
            "seed-time": "0"
        }),
    )?;
    loop {
        check()?;
        daemon.check_binding()?;
        let status = daemon.status(&gid)?;
        if let Some(title) = status["bittorrent"]["info"]["name"].as_str() {
            let files = files(&status, &payload)?;
            if !files.is_empty() {
                return Ok(Preview {
                    title: title.into(),
                    metadata,
                    files,
                    trackers: trackers(&status),
                });
            }
        }
        if matches!(status["status"].as_str(), Some("error" | "removed")) {
            return Err("Could not load torrent metadata".into());
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn number(value: &Value) -> u64 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| value.as_u64())
        .unwrap_or_default()
}

fn files(status: &Value, payload: &Path) -> Result<Vec<TorrentFile>> {
    status["files"].as_array().into_iter().flatten().map(|file| {
        let path = Path::new(file["path"].as_str().ok_or("Invalid torrent file path")?)
            .strip_prefix(payload)?;
        if path.as_os_str().is_empty() || path.components().any(|component| {
            !matches!(component, Component::Normal(name) if name.to_str().is_some_and(safe_filename))
        }) {
            return Err("Unsafe torrent file path".into());
        }
        Ok(TorrentFile {
            index: number(&file["index"]).try_into()?,
            path: path.to_owned(),
            size: number(&file["length"]),
            selected: file["selected"].as_str() == Some("true") || file["selected"].as_bool() == Some(true),
        })
    }).collect()
}

fn trackers(status: &Value) -> Vec<String> {
    status["bittorrent"]["announceList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub fn tracker_url(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https" | "udp")
        && url.host_str().is_some()
        && !text.contains(','))
    .then(|| text.to_owned())
}

pub struct Completed {
    pub files: Vec<TorrentFile>,
    pub bytes: u64,
}

pub fn download(
    source: &Url,
    selection: &Selection,
    root: &Path,
    gid: &str,
    controls: &Controls<'_>,
    policy: &Policy,
    reannounce: &AtomicBool,
) -> Result<Completed> {
    controls.check_stream()?;
    private_directory(root)?;
    let payload = root.join("payload");
    private_directory(&payload)?;
    let _upload = policy
        .upload_budget
        .as_ref()
        .map(|budget| budget.register(true));
    let mut upload_limit = policy.upload_limit();
    let mut rate = controls
        .traffic
        .map_or(0, crate::traffic::Meter::external_rate);
    let daemon = Daemon::start(&root.join("engine"), policy, true, false, rate, &|| {
        controls.check_stream()
    })?;
    let mut existing = daemon.status(gid).ok();
    if existing
        .as_ref()
        .is_some_and(|status| matches!(status["status"].as_str(), Some("removed" | "error")))
    {
        daemon.call("aria2.removeDownloadResult", vec![json!(gid)])?;
        existing = None;
    }
    if existing.is_none() {
        let mut options = json!({
            "dir": payload,
            "gid": gid,
            "pause": (!is_magnet(source) || selection.metadata.is_some()).to_string(),
            "pause-metadata": "true",
            "force-sequential": selection.sequential.to_string(),
            "bt-tracker": selection.added_trackers.join(","),
            "bt-exclude-tracker": selection.excluded_trackers.join(","),
            "check-integrity": "true",
            "seed-time": "0",
        });
        if let Some(ratio) = selection.seed_ratio.filter(|_| policy.uploads) {
            options.as_object_mut().unwrap().remove("seed-time");
            options["seed-ratio"] = json!(ratio.to_string());
        }
        if selection.metadata.is_some() && !selection.files.is_empty() {
            options["select-file"] = json!(indexes(selection));
        }
        daemon.add(source, selection.metadata.as_deref(), options)?;
    }
    let mut previous_bytes = None;
    let mut reported_files = false;
    let mut metadata_deadline = (is_magnet(source) && selection.metadata.is_none())
        .then(|| Instant::now() + METADATA_TIMEOUT);
    loop {
        if let Err(error) = controls.check_stream() {
            let _ = daemon.call("aria2.forcePause", vec![json!(gid)]);
            let _ = daemon.call("aria2.saveSession", vec![]);
            return Err(error);
        }
        daemon.check_binding()?;
        let new_rate = controls
            .traffic
            .map_or(0, crate::traffic::Meter::external_rate);
        let new_upload_limit = policy.upload_limit();
        if rate != new_rate || upload_limit != new_upload_limit {
            daemon.call(
                "aria2.changeGlobalOption",
                vec![json!({
                    "max-overall-download-limit": new_rate.to_string(),
                    "max-overall-upload-limit": new_upload_limit.to_string(),
                })],
            )?;
            rate = new_rate;
            upload_limit = new_upload_limit;
        }
        let status = daemon.status(gid)?;
        if status["bittorrent"]["info"]["name"].is_string() {
            metadata_deadline = None;
        } else if metadata_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err("Torrent metadata lookup timed out".into());
        }
        if !reported_files {
            if let Some(name) = status["bittorrent"]["info"]["name"].as_str() {
                let entries = files(&status, &payload)?;
                if !entries.is_empty() {
                    let _ = controls.updates.send(Update::Name(name.into()));
                    let _ = controls.updates.send(Update::TorrentFiles(entries));
                    reported_files = true;
                }
            }
        }
        if reannounce.swap(false, Ordering::Relaxed) {
            let _ = daemon.call("aria2.forceBtAnnounce", vec![json!(gid)]);
        }
        let bytes = number(&status["completedLength"]);
        let total = number(&status["totalLength"]);
        controls.progress(bytes, (total > 0).then_some(total));
        let _ = controls.updates.send(Update::Torrent(Activity {
            peers: number(&status["connections"]),
            download_rate: number(&status["downloadSpeed"]),
            upload_rate: number(&status["uploadSpeed"]),
            seeding: status["bittorrent"]["state"].as_str() == Some("seeding")
                || status["seeder"].as_str() == Some("true"),
            trackers: trackers(&status),
        }));
        if let (Some(traffic), Some(previous)) = (controls.traffic, previous_bytes) {
            traffic.observe_download(bytes.saturating_sub(previous));
        }
        previous_bytes = Some(bytes);
        match status["status"].as_str() {
            Some("complete") => {
                let selected: Vec<_> = files(&status, &payload)?
                    .into_iter()
                    .filter(|file| file.selected)
                    .collect();
                if selected.is_empty() {
                    return Err("Torrent completed without selected files".into());
                }
                let bytes = selected.iter().map(|file| file.size).sum();
                return Ok(Completed {
                    files: selected,
                    bytes,
                });
            }
            Some("paused") if !status["bittorrent"]["info"]["name"].is_string() => {
                daemon.call("aria2.unpause", vec![json!(gid)])?;
            }
            Some("paused") => {
                let mut options = json!({
                    "bt-tracker": selection.added_trackers.join(","),
                    "bt-exclude-tracker": selection.excluded_trackers.join(","),
                });
                if status["bittorrent"]["info"]["name"].is_string() {
                    options["select-file"] = if selection.files.is_empty() {
                        json!(files(&status, &payload)?
                            .iter()
                            .map(|file| file.index.to_string())
                            .collect::<Vec<_>>()
                            .join(","))
                    } else {
                        json!(indexes(selection))
                    };
                }
                if !policy.uploads {
                    options["seed-time"] = json!("0");
                }
                daemon.call("aria2.changeOption", vec![json!(gid), options])?;
                daemon.call("aria2.unpause", vec![json!(gid)])?;
                daemon.call("aria2.saveSession", vec![])?;
            }
            Some("error" | "removed") => {
                return Err(
                    format!("Torrent transfer failed (code {})", status["errorCode"]).into(),
                );
            }
            _ => {}
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn indexes(selection: &Selection) -> String {
    selection
        .files
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_upload_preference_is_applied_to_the_torrent_policy() {
        let settings = crate::network::Settings::default();
        assert!(Policy::from_settings(&settings, None).uploads);
        let saved: crate::network::Settings =
            serde_json::from_str(r#"{"torrent_uploads":false}"#).unwrap();
        assert!(!Policy::from_settings(&saved, None).uploads);
    }

    #[test]
    #[ignore = "requires the patched aria2-next runtime on PATH"]
    fn starts_torrent_engine_with_socks5_proxy() {
        let root =
            std::env::temp_dir().join(format!("shelter-socks-{}", gtk::glib::uuid_string_random()));
        let policy = Policy {
            proxy: Some(Url::parse("socks5://127.0.0.1:1080").unwrap()),
            ..Policy::default()
        };
        let daemon = Daemon::start(&root, &policy, false, false, 0, &|| Ok(())).unwrap();
        let options = daemon.call("aria2.getGlobalOption", vec![]).unwrap();
        assert_eq!(options["bt-proxy"], "socks5://127.0.0.1:1080");
        drop(daemon);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "requires the patched aria2-next runtime on PATH"]
    fn routes_tracker_and_web_seed_hostnames_through_socks5() {
        use std::io::{BufRead, BufReader};
        let root = std::env::temp_dir().join(format!(
            "shelter-socks-hosts-{}",
            gtk::glib::uuid_string_random()
        ));
        private_directory(&root).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let proxy_url =
            Url::parse(&format!("socks5://{}", listener.local_addr().unwrap())).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let stop_proxy = stop.clone();
        let observed = seen.clone();
        let proxy = std::thread::spawn(move || {
            while !stop_proxy.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut client, _)) => {
                        let observed = observed.clone();
                        std::thread::spawn(move || -> io::Result<()> {
                            client.set_nonblocking(false)?;
                            client.set_read_timeout(Some(Duration::from_secs(3)))?;
                            let mut greeting = [0; 2];
                            client.read_exact(&mut greeting)?;
                            let mut methods = vec![0; greeting[1] as usize];
                            client.read_exact(&mut methods)?;
                            if greeting[0] != 5 || !methods.contains(&0) {
                                return Err(io::Error::other("Unsupported greeting"));
                            }
                            client.write_all(&[5, 0])?;
                            let mut request = [0; 4];
                            client.read_exact(&mut request)?;
                            if request != [5, 1, 0, 3] {
                                return Err(io::Error::other("Expected a SOCKS hostname CONNECT"));
                            }
                            let mut length = [0];
                            client.read_exact(&mut length)?;
                            let mut hostname = vec![0; usize::from(length[0])];
                            client.read_exact(&mut hostname)?;
                            let mut port = [0; 2];
                            client.read_exact(&mut port)?;
                            let hostname = String::from_utf8(hostname).map_err(io::Error::other)?;
                            client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])?;
                            let mut reader = BufReader::new(client.try_clone()?);
                            let mut first = String::new();
                            reader.read_line(&mut first)?;
                            loop {
                                let mut line = String::new();
                                if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                                    break;
                                }
                            }
                            let body: &[u8] = if hostname == "tracker.shelter.invalid"
                                && first.starts_with("GET /announce?")
                            {
                                b"d8:intervali1800e5:peers0:e"
                            } else if hostname == "seed.shelter.invalid"
                                && first.starts_with("GET /file.bin ")
                            {
                                b"proxy web seed fixture"
                            } else {
                                return Err(io::Error::other("Unexpected hostname"));
                            };
                            observed.lock().unwrap().push(hostname);
                            write!(client, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
                            client.write_all(body)?;
                            Ok(())
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(error) => panic!("Proxy fixture failed: {error}"),
                }
            }
        });
        let body = b"proxy web seed fixture";
        let mut checksum = gtk::glib::Checksum::new(gtk::glib::ChecksumType::Sha1).unwrap();
        checksum.update(body);
        let tracker = "http://tracker.shelter.invalid:8080/announce";
        let seed = "http://seed.shelter.invalid:8080/file.bin";
        let mut metainfo = format!("d8:announce{}:{tracker}4:infod6:lengthi{}e4:name8:file.bin12:piece lengthi16384e6:pieces20:", tracker.len(), body.len()).into_bytes();
        metainfo.extend(checksum.digest());
        metainfo.extend(format!("e8:url-list{}:{seed}e", seed.len()).as_bytes());
        let torrent_path = root.join("fixture.torrent");
        fs::write(&torrent_path, &metainfo).unwrap();
        let source = Url::from_file_path(torrent_path).unwrap();
        let policy = Policy {
            proxy: Some(proxy_url),
            ..Policy::default()
        };
        let daemon =
            Daemon::start(&root.join("engine"), &policy, false, false, 0, &|| Ok(())).unwrap();
        let gid = daemon
            .add(
                &source,
                Some(&STANDARD.encode(metainfo)),
                json!({"dir": root.join("payload")}),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(18);
        while Instant::now() < deadline {
            let hosts = seen.lock().unwrap();
            if hosts.iter().any(|h| h == "tracker.shelter.invalid")
                && hosts.iter().any(|h| h == "seed.shelter.invalid")
                && daemon.status(&gid).unwrap()["completedLength"] == body.len().to_string()
            {
                break;
            }
            drop(hosts);
            std::thread::sleep(Duration::from_millis(100));
        }
        let status = daemon.status(&gid).unwrap();
        drop(daemon);
        stop.store(true, Ordering::Relaxed);
        proxy.join().unwrap();
        let hosts = seen.lock().unwrap().clone();
        fs::remove_dir_all(root).unwrap();
        assert!(
            hosts.iter().any(|h| h == "tracker.shelter.invalid"),
            "Tracker hostname not sent through SOCKS: {hosts:?}; status={status}"
        );
        assert!(
            hosts.iter().any(|h| h == "seed.shelter.invalid"),
            "Web seed hostname not sent through SOCKS: {hosts:?}; status={status}"
        );
        assert_eq!(status["completedLength"], body.len().to_string());
    }
    use std::io::Write;
    use std::sync::{mpsc, Condvar, Mutex};

    #[test]
    #[ignore = "requires the patched aria2-next runtime on PATH"]
    fn previews_and_downloads_a_magnet_from_a_local_peer() {
        let root = std::env::temp_dir().join(format!(
            "shelter-magnet-{}",
            gtk::glib::uuid_string_random()
        ));
        private_directory(&root).unwrap();
        let result = local_magnet(&root, None, None);
        fs::remove_dir_all(&root).unwrap();
        result.unwrap();
    }

    #[test]
    #[ignore = "requires the patched aria2-next runtime on PATH"]
    fn downloads_a_magnet_peer_through_socks5() {
        use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpStream};
        use std::sync::atomic::AtomicUsize;
        let root = std::env::temp_dir().join(format!(
            "shelter-socks-peer-{}",
            gtk::glib::uuid_string_random()
        ));
        private_directory(&root).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let proxy_url =
            Url::parse(&format!("socks5://{}", listener.local_addr().unwrap())).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(AtomicUsize::new(0));
        let stop_proxy = stop.clone();
        let seen = connections.clone();
        let proxy = std::thread::spawn(move || {
            while !stop_proxy.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut client, _)) => {
                        let seen = seen.clone();
                        std::thread::spawn(move || -> io::Result<()> {
                            client.set_nonblocking(false)?;
                            client.set_read_timeout(Some(Duration::from_secs(5)))?;
                            let mut greeting = [0; 2];
                            client.read_exact(&mut greeting)?;
                            let mut methods = vec![0; greeting[1] as usize];
                            client.read_exact(&mut methods)?;
                            if greeting[0] != 5 || !methods.contains(&0) {
                                return Err(io::Error::other("Unsupported SOCKS greeting"));
                            }
                            client.write_all(&[5, 0])?;
                            let mut request = [0; 4];
                            client.read_exact(&mut request)?;
                            if request != [5, 1, 0, 1] {
                                return Err(io::Error::other("Expected a SOCKS IPv4 CONNECT"));
                            }
                            let mut target = [0; 6];
                            client.read_exact(&mut target)?;
                            if target[..4] != [127, 0, 0, 1] {
                                return Err(io::Error::other("Expected a local peer"));
                            }
                            let port = u16::from_be_bytes([target[4], target[5]]);
                            let mut peer =
                                TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
                            client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])?;
                            seen.fetch_add(1, Ordering::Relaxed);
                            client.set_read_timeout(None)?;
                            let mut peer_reader = peer.try_clone()?;
                            let mut client_writer = client.try_clone()?;
                            let reverse = std::thread::spawn(move || {
                                let _ = io::copy(&mut peer_reader, &mut client_writer);
                                let _ = client_writer.shutdown(Shutdown::Write);
                            });
                            let _ = io::copy(&mut client, &mut peer);
                            let _ = peer.shutdown(Shutdown::Write);
                            let _ = reverse.join();
                            Ok(())
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(error) => panic!("SOCKS listener failed: {error}"),
                }
            }
        });
        let result = local_magnet(&root, Some(proxy_url), None);
        stop.store(true, Ordering::Relaxed);
        proxy.join().unwrap();
        fs::remove_dir_all(root).unwrap();
        result.unwrap();
        assert!(
            connections.load(Ordering::Relaxed) > 0,
            "The torrent never used the SOCKS proxy"
        );
    }

    #[test]
    #[ignore = "requires the patched aria2-next runtime on PATH"]
    fn rejected_socks5_proxy_does_not_fall_back_to_a_direct_peer() {
        use std::sync::atomic::AtomicUsize;
        let root = std::env::temp_dir().join(format!(
            "shelter-socks-block-{}",
            gtk::glib::uuid_string_random()
        ));
        private_directory(&root).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let proxy_url =
            Url::parse(&format!("socks5://{}", listener.local_addr().unwrap())).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let attempts = Arc::new(AtomicUsize::new(0));
        let stop_proxy = stop.clone();
        let seen = attempts.clone();
        let proxy = std::thread::spawn(move || {
            while !stop_proxy.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut client, _)) => {
                        client.set_nonblocking(false).unwrap();
                        client
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut greeting = [0; 2];
                        if client.read_exact(&mut greeting).is_ok() {
                            let mut methods = vec![0; greeting[1] as usize];
                            if client.read_exact(&mut methods).is_ok() {
                                seen.fetch_add(1, Ordering::Relaxed);
                                let _ = client.write_all(&[5, 0xff]);
                            }
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(error) => panic!("SOCKS listener failed: {error}"),
                }
            }
        });
        let result = local_magnet(&root, Some(proxy_url), Some(Duration::from_secs(8)));
        stop.store(true, Ordering::Relaxed);
        proxy.join().unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            attempts.load(Ordering::Relaxed) > 0,
            "The engine never attempted to use the proxy"
        );
        assert!(
            result.is_err(),
            "The torrent unexpectedly reached the peer directly"
        );
    }

    #[test]
    fn vpn_profile_requires_a_tunnel_interface_before_opening_a_torrent() {
        let policy = Policy {
            vpn: Some("aa1f76bc-a105-474d-b501-889ecf79948a".into()),
            ..Policy::default()
        };
        let error = policy.check_vpn().unwrap_err();
        assert!(error.to_string().contains("interfaz"));
    }

    fn local_magnet(root: &Path, proxy: Option<Url>, cancel_after: Option<Duration>) -> Result<()> {
        let payload = root.join("seed");
        let original = payload.join("magnet-fixture");
        fs::create_dir_all(&original)?;
        let body = b"Shelter magnet fixture";
        let first = [0; 16384];
        fs::write(original.join("a.bin"), first)?;
        fs::write(original.join("b.bin"), body)?;
        let mut info = format!(
            "d5:filesld6:lengthi16384e4:pathl5:a.bineed6:lengthi{}e4:pathl5:b.bineee4:name14:magnet-fixture12:piece lengthi16384e6:pieces40:",
            body.len()
        ).into_bytes();
        for piece in [first.as_slice(), body.as_slice()] {
            let mut checksum = gtk::glib::Checksum::new(gtk::glib::ChecksumType::Sha1).unwrap();
            checksum.update(piece);
            info.extend(checksum.digest());
        }
        info.push(b'e');
        let hash =
            gtk::glib::compute_checksum_for_data(gtk::glib::ChecksumType::Sha1, &info).unwrap();
        let mut metainfo = b"d4:info".to_vec();
        metainfo.extend(info);
        metainfo.push(b'e');
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        #[cfg(target_os = "macos")]
        let interface = "lo0";
        #[cfg(target_os = "linux")]
        let interface = "lo";
        let policy = Policy {
            interface: Some(interface.into()),
            ..Policy::default()
        };
        let seeder = Daemon::start(
            &root.join("seeder"),
            &Policy {
                port,
                uploads: true,
                ..policy.clone()
            },
            false,
            false,
            0,
            &|| Ok(()),
        )?;
        let torrent_file = root.join("fixture.torrent");
        fs::write(&torrent_file, &metainfo)?;
        let source = Url::from_file_path(torrent_file).unwrap();
        let gid = seeder.add(
            &source,
            Some(&STANDARD.encode(metainfo)),
            json!({
                "dir": payload, "check-integrity": "true", "seed-time": "2",
            }),
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while seeder.status(&gid)?["seeder"].as_str() != Some("true") {
            if Instant::now() > deadline {
                return Err("Local seeder did not become available".into());
            }
            std::thread::sleep(POLL_INTERVAL);
        }
        let policy = Policy { proxy, ..policy };
        let source = Url::parse(&format!("magnet:?xt=urn:btih:{hash}&x.pe=127.0.0.1:{port}"))?;
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(delay) = cancel_after {
            let cancelled = cancelled.clone();
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                cancelled.store(true, Ordering::Relaxed);
            });
        }
        let preview = preview(&source, &policy, &cancelled)?;
        assert_eq!(preview.title, "magnet-fixture");
        assert_eq!(preview.files.len(), 2);
        let selected = preview
            .files
            .into_iter()
            .find(|file| file.path.ends_with("b.bin"))
            .unwrap()
            .index;
        let mut job = crate::direct::Job::new(&source, root.to_owned(), false, false).with_torrent(
            Selection {
                title: preview.title,
                metadata: preview.metadata,
                files: vec![selected],
                sequential: false,
                seed_ratio: None,
                added_trackers: vec![],
                excluded_trackers: vec![],
                tracker_urls: preview.trackers,
            },
        );
        let (updates, _receiver) = mpsc::channel();
        let paused = (Mutex::new(false), Condvar::new());
        let store = root.join("records");
        job.save(&store)?;
        let reannounce = AtomicBool::new(false);
        let controls = Controls {
            cancelled: &cancelled,
            paused: &paused,
            updates: &updates,
            yield_when_paused: true,
            traffic: None,
            transfer_traffic: None,
            torrent: Some((&policy, &reannounce)),
            proxy: None,
        };
        let armed = AtomicBool::new(true);
        let path = std::thread::scope(|scope| {
            scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(15);
                while armed.load(Ordering::Relaxed) && Instant::now() < deadline {
                    std::thread::sleep(POLL_INTERVAL);
                }
                if armed.load(Ordering::Relaxed) {
                    cancelled.store(true, Ordering::Relaxed);
                }
            });
            let found =
                crate::direct::download(&mut job, &store, &Default::default(), false, &controls)
                    .map_err(|error| error.to_string());
            armed.store(false, Ordering::Relaxed);
            found
        })?;
        assert_eq!(path.file_name().unwrap(), "b.bin");
        assert_eq!(fs::read(path)?, body);
        assert!(!root.join("a.bin").exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires the patched aria2-next runtime on PATH"]
    fn pauses_recovers_and_publishes_only_selected_torrent_files() {
        let root =
            std::env::temp_dir().join(format!("shelter-test-{}", gtk::glib::uuid_string_random()));
        private_directory(&root).unwrap();
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = server.local_addr().unwrap();
        server.set_nonblocking(true).unwrap();
        let body = b"Shelter torrent fixture";
        let mut unused = gtk::glib::Checksum::new(gtk::glib::ChecksumType::Sha1).unwrap();
        unused.update(&[0; 16384]);
        let mut checksum = gtk::glib::Checksum::new(gtk::glib::ChecksumType::Sha1).unwrap();
        checksum.update(body);
        let hash = checksum.digest();
        let seed = format!("http://{address}/");
        let mut metainfo = format!(
            "d4:infod5:filesld6:lengthi16384e4:pathl5:a.bineed6:lengthi{}e4:pathl5:b.bineee4:name7:fixture12:piece lengthi16384e6:pieces40:",
            body.len()
        )
        .into_bytes();
        metainfo.extend(unused.digest());
        metainfo.extend(hash);
        metainfo.extend(format!("e8:url-list{}:{seed}e", seed.len()).into_bytes());
        let path = root.join("test.torrent");
        fs::write(&path, metainfo).unwrap();
        let source = Url::from_file_path(path).unwrap();
        #[cfg(target_os = "macos")]
        let interface = "lo0";
        #[cfg(target_os = "linux")]
        let interface = "lo";
        let blocklist = root.join("blocked.txt");
        fs::write(&blocklist, "192.0.2.0/24\n2001:db8::/32\n").unwrap();
        let policy = Policy {
            interface: Some(interface.into()),
            blocklist,
            ..Policy::default()
        };
        let (updates, receiver) = mpsc::channel();
        let cancelled = AtomicBool::new(false);
        let paused = (Mutex::new(false), Condvar::new());
        let reannounce = AtomicBool::new(false);
        let resumed = AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let preview = preview(&source, &policy, &cancelled).unwrap();
                assert_eq!(preview.title, "fixture");
                assert_eq!(preview.files.len(), 2);
                let file = preview
                    .files
                    .iter()
                    .find(|file| file.path.ends_with("b.bin"))
                    .unwrap();
                assert_eq!(file.size, body.len() as u64);
                let selected = vec![file.index];
                let mut job = crate::direct::Job::new(&source, root.clone(), false, false)
                    .with_torrent(Selection {
                        title: preview.title,
                        metadata: preview.metadata,
                        files: selected.clone(),
                        sequential: true,
                        seed_ratio: None,
                        added_trackers: vec![],
                        excluded_trackers: vec![],
                        tracker_urls: vec![],
                    });
                let store = root.join("records");
                job.save(&store).unwrap();
                let controls = Controls {
                    cancelled: &cancelled,
                    paused: &paused,
                    updates: &updates,
                    yield_when_paused: true,
                    traffic: None,
                    transfer_traffic: None,
                    torrent: Some((&policy, &reannounce)),
                    proxy: None,
                };
                let error = crate::direct::download(
                    &mut job,
                    &store,
                    &Default::default(),
                    false,
                    &controls,
                )
                .unwrap_err();
                assert!(crate::direct::paused_error(error.as_ref()), "{error}");
                let mut job = crate::direct::Job::load_all(&store)
                    .unwrap()
                    .pop()
                    .unwrap()
                    .unwrap();
                assert_eq!(job.torrent_selection().unwrap().files, selected);
                *paused.0.lock().unwrap() = false;
                resumed.store(true, Ordering::Relaxed);
                let result = crate::direct::download(
                    &mut job,
                    &store,
                    &Default::default(),
                    false,
                    &controls,
                )
                .map_err(|error| error.to_string());
                if let Ok(path) = &result {
                    assert!(job.completed_file(path).is_some());
                    assert_eq!(
                        job.progress(),
                        Some((body.len() as u64, Some(body.len() as u64)))
                    );
                }
                result
            });
            let deadline = Instant::now() + Duration::from_secs(25);
            while !worker.is_finished() && Instant::now() < deadline {
                if !resumed.load(Ordering::Relaxed)
                    && receiver
                        .try_iter()
                        .any(|update| matches!(update, Update::Torrent(_)))
                {
                    *paused.0.lock().unwrap() = true;
                }
                if resumed.load(Ordering::Relaxed) {
                    if let Ok((mut stream, _)) = server.accept() {
                        stream
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut request = [0; 8192];
                        let received = stream.read(&mut request).unwrap_or_default();
                        if received == 0 {
                            continue;
                        }
                        let request =
                            String::from_utf8_lossy(&request[..received]).to_ascii_lowercase();
                        if !request.starts_with("get /fixture/b.bin ") {
                            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            continue;
                        }
                        if request.contains("\r\nrange:") {
                            write!(
                                stream,
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\n",
                                body.len() - 1,
                                body.len()
                            )
                            .unwrap();
                        } else {
                            write!(stream, "HTTP/1.1 200 OK\r\n").unwrap();
                        }
                        write!(
                            stream,
                            "Content-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .unwrap();
                        let _ = stream.write_all(body);
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if !worker.is_finished() {
                cancelled.store(true, Ordering::Relaxed);
            }
            worker.join().unwrap()
        });
        let published = result.unwrap();
        assert_eq!(published, root.join("b.bin"));
        assert_eq!(fs::read(published).unwrap(), body);
        assert!(!root.join("a.bin").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
