use crate::{direct::Controls, engine::Process, safe_filename};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::error::Error;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub const OUTPUT_RECORD: &str = "completed.jsonl";
pub const COLLECTION_COMPLETE: &str = "collection.complete";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Selection {
    pub title: String,
    pub format: Format,
    #[serde(default)]
    pub collection: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum Format {
    Best,
    Video { id: String, add_audio: bool },
    Audio,
    Mp3,
}

pub struct Preview {
    pub title: String,
    pub collection: bool,
    pub entry_count: usize,
    pub formats: Vec<(Format, String)>,
}

pub fn is_known_host(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    [
        "youtube.com",
        "youtu.be",
        "instagram.com",
        "tiktok.com",
        "twitter.com",
        "x.com",
        "facebook.com",
        "fb.watch",
        "pinterest.com",
        "pin.it",
        "vimeo.com",
        "dailymotion.com",
        "reddit.com",
        "threads.net",
        "soundcloud.com",
        "twitch.tv",
    ]
    .iter()
    .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

pub fn is_collection_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    match host {
        "youtube.com" | "www.youtube.com" | "music.youtube.com" => {
            url.path() == "/playlist" || url.query_pairs().any(|(key, _)| key == "list")
        }
        "soundcloud.com" | "www.soundcloud.com" => url
            .path_segments()
            .is_some_and(|mut segments| segments.any(|part| part == "sets")),
        "vimeo.com" | "www.vimeo.com" => url.path().contains("/showcase/"),
        _ => false,
    }
}

fn command(proxy: Option<&Url>) -> Command {
    let mut command = Command::new("yt-dlp");
    command.args([
        "--ignore-config",
        "--no-cache-dir",
        "--socket-timeout",
        "15",
        "--batch-file",
        "-",
    ]);
    if let Some(proxy) = proxy {
        command.args(["--proxy", proxy.as_str()]);
    }
    command
}

fn run(
    command: &mut Command,
    source: &Url,
    check: impl Fn() -> Result<()>,
    mut line: impl FnMut(&str),
) -> Result<()> {
    let mut child = Process::start(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        "yt-dlp",
    )?;
    let mut stdin = child.stdin().expect("piped yt-dlp input");
    writeln!(stdin, "{}", source.as_str())?;
    drop(stdin);
    let (sender, receiver) = mpsc::sync_channel(32);
    read_lines(
        child.stdout().expect("piped yt-dlp output"),
        sender.clone(),
        false,
    );
    read_lines(child.stderr().expect("piped yt-dlp errors"), sender, true);
    let mut diagnostic = None;
    loop {
        check()?;
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok((output, false)) => line(&output),
            Ok((output, true)) => diagnostic = explain_error(&output).or(diagnostic),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => match child.status()? {
                Some(status) if status.success() => return Ok(()),
                Some(status) => return Err(diagnostic.map_or_else(|| format!(
                    "yt-dlp failed ({status}). Check whether the source is available and FFmpeg is installed"
                ), str::to_owned).into()),
                None => std::thread::sleep(Duration::from_millis(50)),
            },
        }
    }
}

fn read_lines(
    output: impl Read + Send + 'static,
    sender: mpsc::SyncSender<(String, bool)>,
    diagnostic: bool,
) {
    std::thread::spawn(move || {
        for output in BufReader::new(output)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if sender.send((output, diagnostic)).is_err() {
                break;
            }
        }
    });
}

fn explain_error(line: &str) -> Option<&'static str> {
    let message = line.to_ascii_lowercase();
    if message.contains("unsupported url") {
        Some("yt-dlp does not support this media URL")
    } else if message.contains("ffmpeg not found")
        || message.contains("ffprobe and ffmpeg not found")
    {
        Some("Install FFmpeg and ffprobe to process media")
    } else if message.contains("requested format is not available") {
        Some("The selected media format is no longer available")
    } else if message.contains("http error 403") {
        Some("The server denied access to this media")
    } else if message.contains("http error 404") || message.contains("video unavailable") {
        Some("The media is no longer available at this URL")
    } else {
        None
    }
}

pub fn preview(
    url: &Url,
    cancelled: &std::sync::atomic::AtomicBool,
    proxy: Option<&Url>,
) -> Result<Preview> {
    let mut command = command(proxy);
    command.args(["--dump-single-json", "--flat-playlist"]);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut metadata = None;
    run(
        &mut command,
        url,
        || {
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("Media lookup cancelled".into());
            }
            if Instant::now() > deadline {
                return Err("Media lookup timed out".into());
            }
            Ok(())
        },
        |line| {
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                metadata = Some(value);
            }
        },
    )?;
    parse_preview(&metadata.ok_or("yt-dlp returned no media information")?)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() < 100
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn parse_preview(metadata: &Value) -> Result<Preview> {
    let title = metadata["title"]
        .as_str()
        .ok_or("This URL contains no single media item")?;
    let mut formats = vec![
        (Format::Best, "Best available video".into()),
        (
            Format::Audio,
            "Best available audio (original format)".into(),
        ),
        (Format::Mp3, "Audio · MP3".into()),
    ];
    if let Some(entries) = metadata["formats"].as_array() {
        for format in entries.iter().rev() {
            let Some(id) = format["format_id"].as_str().filter(|id| valid_id(id)) else {
                continue;
            };
            let video = format["vcodec"]
                .as_str()
                .is_some_and(|codec| codec != "none");
            let audio = format["acodec"]
                .as_str()
                .is_some_and(|codec| codec != "none");
            if !video && !audio {
                continue;
            }
            let resolution =
                format["resolution"]
                    .as_str()
                    .unwrap_or(if video { "Video" } else { "Audio" });
            let extension = format["ext"].as_str().unwrap_or("?");
            formats.push((
                Format::Video {
                    id: id.into(),
                    add_audio: video && !audio,
                },
                format!("{resolution} · {extension} · {id}"),
            ));
        }
    }
    let entry_count = metadata["entries"].as_array().map_or(1, |entries| {
        entries.iter().filter(|entry| !entry.is_null()).count()
    });
    let collection =
        matches!(metadata["_type"].as_str(), Some("playlist" | "multi_video")) || entry_count > 1;
    Ok(Preview {
        title: title.into(),
        collection,
        entry_count,
        formats,
    })
}

pub fn download(
    source: &str,
    selection: &Selection,
    directory: &Path,
    controls: &Controls<'_>,
) -> Result<Vec<String>> {
    match DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && directory.symlink_metadata()?.is_dir() => {}
        Err(error) => return Err(error.into()),
    }
    let record = directory.join(OUTPUT_RECORD);
    let source = Url::parse(source)?;
    let complete = directory.join(COLLECTION_COMPLETE);
    let mut progress = MediaProgress::default();
    loop {
        if selection.collection && complete.is_file() {
            let outputs = recorded_outputs(&record)?;
            if !outputs.is_empty() {
                return Ok(outputs);
            }
            fs::remove_file(&complete)?;
        }
        let outputs = recorded_outputs(&record)?;
        if !selection.collection && !outputs.is_empty() {
            return Ok(outputs);
        }
        let rate = || {
            controls
                .traffic
                .map_or(0, crate::traffic::Meter::external_rate)
        };
        let current = rate();
        let mut command = download_command(selection, directory, controls.proxy)?;
        if current > 0 {
            command.arg(format!("--limit-rate={current}"));
        }
        let result = run(
            &mut command,
            &source,
            || {
                controls.check_stream()?;
                if rate() != current {
                    return Err(RateChanged.into());
                }
                Ok(())
            },
            |line| progress.update(line, controls),
        );
        if result
            .as_ref()
            .is_err_and(|error| error.is::<RateChanged>())
        {
            continue;
        }
        result?;
        let outputs = recorded_outputs(&record)?;
        if selection.collection && !outputs.is_empty() {
            let marker = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&complete)?;
            marker.sync_all()?;
            File::open(directory)?.sync_all()?;
            return Ok(outputs);
        }
        return if outputs.is_empty() {
            Err("yt-dlp did not report a completed file".into())
        } else {
            Ok(outputs)
        };
    }
}

#[derive(Debug)]
struct RateChanged;

impl std::fmt::Display for RateChanged {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Download limit changed")
    }
}

impl Error for RateChanged {}

#[derive(Default)]
struct MediaProgress(std::collections::BTreeMap<String, u64>);

impl MediaProgress {
    fn update(&mut self, line: &str, controls: &Controls<'_>) {
        let Some(progress) = line
            .strip_prefix("SHELTER_PROGRESS ")
            .and_then(|json| serde_json::from_str::<Value>(json).ok())
        else {
            return;
        };
        let (Some(bytes), Some(file)) = (
            progress["downloaded_bytes"].as_u64(),
            progress["filename"].as_str(),
        ) else {
            return;
        };
        let before = self.0.insert(file.to_owned(), bytes);
        if let (Some(before), Some(meter)) = (before, controls.traffic) {
            meter.observe_download(bytes.saturating_sub(before));
        }
        let accumulated = self.0.values().sum::<u64>().saturating_sub(bytes);
        let total = progress["total_bytes"]
            .as_u64()
            .or_else(|| progress["total_bytes_estimate"].as_u64());
        controls.progress(accumulated + bytes, total.map(|total| accumulated + total));
    }
}

fn download_command(
    selection: &Selection,
    directory: &Path,
    proxy: Option<&Url>,
) -> Result<Command> {
    let mut command = command(proxy);
    command.current_dir(directory).args([
        "--continue",
        "--no-overwrites",
        "--trim-filenames",
        "200",
        "--newline",
        "--progress",
        "--progress-template",
        "download:SHELTER_PROGRESS %(progress)j",
        "--print-to-file",
        "after_move:%(filepath)j",
        OUTPUT_RECORD,
        "--no-simulate",
        "-o",
        "%(title)s [%(id)s].%(ext)s",
    ]);
    if !selection.collection {
        command.arg("--no-playlist");
    }
    match &selection.format {
        Format::Best => {
            command.args(["-f", "bv*+ba/b"]);
        }
        Format::Video { id, add_audio } if valid_id(id) => {
            let expression = if *add_audio {
                format!("{id}+ba")
            } else {
                id.clone()
            };
            command.args(["-f", &expression]);
        }
        Format::Video { .. } => return Err("Invalid media format".into()),
        Format::Audio => {
            command.args(["-f", "ba/b", "-x"]);
        }
        Format::Mp3 => {
            command.args(["-f", "ba/b", "-x", "--audio-format", "mp3"]);
        }
    }
    Ok(command)
}

fn recorded_outputs(record: &Path) -> Result<Vec<String>> {
    let content = match fs::read_to_string(record) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let directory = record
        .parent()
        .expect("media staging directory")
        .canonicalize()?;
    let mut outputs = Vec::new();
    for line in content.lines() {
        if let Ok(path) = serde_json::from_str::<String>(line) {
            let path = directory.join(path);
            if let Some(name) = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| safe_filename(name))
            {
                if path
                    .parent()
                    .and_then(|parent| parent.canonicalize().ok())
                    .as_ref()
                    == Some(&directory)
                    && path.symlink_metadata().is_ok_and(|meta| meta.is_file())
                {
                    if !outputs.iter().any(|output| output == name) {
                        outputs.push(name.into());
                    }
                }
            }
        }
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex};

    #[test]
    #[ignore = "requires yt-dlp and FFmpeg on PATH"]
    fn previews_and_downloads_media_through_socks5() {
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        proxy.set_nonblocking(true).unwrap();
        let proxy_url = Url::parse(&format!("socks5://{}", proxy.local_addr().unwrap())).unwrap();
        // This port has no server: the fixture is only available through the proxy.
        let source = Url::parse("http://127.0.0.1:1/tone.wav").unwrap();
        let cancelled = AtomicBool::new(false);
        let root = std::env::temp_dir().join(format!(
            "shelter-socks-media-{}",
            gtk::glib::uuid_string_random()
        ));
        fs::create_dir(&root).unwrap();
        let paused = (Mutex::new(false), Condvar::new());
        let (updates, _) = mpsc::channel();
        let result = std::thread::scope(|scope| {
            let worker = scope.spawn(|| -> std::result::Result<_, String> {
                let preview =
                    preview(&source, &cancelled, Some(&proxy_url)).map_err(|e| e.to_string())?;
                let selection = Selection {
                    title: preview.title,
                    format: Format::Mp3,
                    collection: preview.collection,
                };
                let mut job = crate::direct::Job::new(&source, root.clone(), false, false)
                    .with_media(selection);
                let store = root.join("records");
                job.save(&store).map_err(|e| e.to_string())?;
                crate::direct::download(
                    &mut job,
                    &store,
                    &Default::default(),
                    false,
                    &Controls {
                        cancelled: &cancelled,
                        paused: &paused,
                        updates: &updates,
                        yield_when_paused: true,
                        traffic: None,
                        transfer_traffic: None,
                        torrent: None,
                        proxy: Some(&proxy_url),
                    },
                )
                .map_err(|e| e.to_string())
            });
            let mut requests = 0;
            let mut body = Vec::from(&b"RIFF\xa4\x3e\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x80\x3e\0\0"[..]);
            body.resize(16_044, 0);
            let deadline = Instant::now() + Duration::from_secs(55);
            while !worker.is_finished() && Instant::now() < deadline {
                match proxy.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(3)))
                            .unwrap();
                        let mut greeting = [0; 2];
                        stream.read_exact(&mut greeting).unwrap();
                        assert_eq!(greeting[0], 5);
                        let mut methods = vec![0; greeting[1] as usize];
                        stream.read_exact(&mut methods).unwrap();
                        assert!(methods.contains(&0));
                        stream.write_all(&[5, 0]).unwrap();
                        let mut connect = [0; 10];
                        stream.read_exact(&mut connect).unwrap();
                        assert_eq!(connect, [5, 1, 0, 1, 127, 0, 0, 1, 0, 1]);
                        stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();
                        let mut request = [0; 8192];
                        let count = stream.read(&mut request).unwrap();
                        assert!(count > 0);
                        requests += 1;
                        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                        if !request.starts_with(b"HEAD ") {
                            let _ = stream.write_all(&body);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(error) => panic!("Proxy fixture failed: {error}"),
                }
            }
            if !worker.is_finished() {
                cancelled.store(true, Ordering::Relaxed);
            }
            assert!(requests > 0, "yt-dlp did not use the SOCKS proxy");
            worker.join().unwrap()
        });
        let output = result.unwrap();
        assert_eq!(output.extension().unwrap(), "mp3");
        assert!(fs::metadata(output).unwrap().len() > 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "requires yt-dlp and FFmpeg on PATH"]
    fn previews_and_extracts_audio_from_a_local_source() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let source =
            Url::parse(&format!("http://{}/tone.wav", server.local_addr().unwrap())).unwrap();
        server.set_nonblocking(true).unwrap();
        let root =
            std::env::temp_dir().join(format!("shelter-audio-{}", gtk::glib::uuid_string_random()));
        fs::create_dir(&root).unwrap();
        let cancelled = AtomicBool::new(false);
        let paused = (Mutex::new(false), Condvar::new());
        let (updates, _receiver) = mpsc::channel();
        let result = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let preview = preview(&source, &cancelled, None).unwrap();
                assert!(!preview.title.is_empty());
                let selection = Selection {
                    title: preview.title,
                    format: Format::Mp3,
                    collection: false,
                };
                let mut job = crate::direct::Job::new(&source, root.clone(), false, false).with_media(selection);
                let store = root.join("records");
                job.save(&store).unwrap();
                let meter = crate::traffic::Meter::new(1024 * 1024);
                let _lease = meter.register(true);
                crate::direct::download(
                    &mut job, &store, &Default::default(), false,
                    &Controls {
                        cancelled: &cancelled,
                        paused: &paused,
                        updates: &updates,
                        yield_when_paused: true,
                        traffic: Some(&meter),
                        transfer_traffic: None,
                        torrent: None,
                        proxy: None,
                    },
                ).map_err(|error| error.to_string())
            });
            let mut body = Vec::from(&b"RIFF\xa4\x3e\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x80\x3e\0\0"[..]);
            body.resize(16_044, 0);
            let deadline = Instant::now() + Duration::from_secs(30);
            while !worker.is_finished() && Instant::now() < deadline {
                if let Ok((mut stream, _)) = server.accept() {
                    stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                    let mut request = [0; 8192];
                    let received = stream.read(&mut request).unwrap();
                    if received > 0 {
                        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                        if !request.starts_with(b"HEAD ") {
                            stream.write_all(&body).unwrap();
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if !worker.is_finished() {
                cancelled.store(true, Ordering::Relaxed);
            }
            worker.join().unwrap()
        }).unwrap();
        assert_eq!(result.extension().unwrap(), "mp3");
        assert!(fs::metadata(result).unwrap().len() > 0);
        fs::remove_dir_all(root).unwrap();
    }
}
