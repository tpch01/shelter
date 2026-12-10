use crate::{direct::Controls, engine::Process, safe_filename};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::error::Error;
use std::fs::{self, DirBuilder};
use std::io::{self, BufRead, BufReader};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub const OUTPUT_RECORD: &str = "completed.jsonl";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Selection {
    pub title: String,
    pub format: Format,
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
    pub formats: Vec<(Format, String)>,
}

fn command() -> Command {
    let mut command = Command::new("yt-dlp");
    command.args([
        "--ignore-config",
        "--no-playlist",
        "--no-cache-dir",
        "--socket-timeout",
        "15",
    ]);
    command
}

fn run(
    command: &mut Command,
    check: impl Fn() -> Result<()>,
    mut line: impl FnMut(&str),
) -> Result<()> {
    let mut child = Process::start(command.stdout(Stdio::piped()), "yt-dlp")?;
    let output = child.stdout().expect("piped yt-dlp output");
    let (sender, receiver) = mpsc::sync_channel(32);
    std::thread::spawn(move || {
        for output in BufReader::new(output)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if sender.send(output).is_err() {
                break;
            }
        }
    });
    loop {
        check()?;
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(output) => line(&output),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => match child.status()? {
                Some(status) if status.success() => return Ok(()),
                Some(status) => {
                    return Err(format!(
                        "yt-dlp failed ({status}). Check whether the source is available and FFmpeg is installed"
                    )
                    .into())
                }
                None => std::thread::sleep(Duration::from_millis(50)),
            },
        }
    }
}

pub fn preview(url: &Url, cancelled: &std::sync::atomic::AtomicBool) -> Result<Preview> {
    let mut command = command();
    command.args(["--dump-single-json", "--", url.as_str()]);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut metadata = None;
    run(
        &mut command,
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
    Ok(Preview {
        title: title.into(),
        formats,
    })
}

pub fn download(
    source: &str,
    selection: &Selection,
    directory: &Path,
    controls: &Controls<'_>,
) -> Result<String> {
    match DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && directory.symlink_metadata()?.is_dir() => {}
        Err(error) => return Err(error.into()),
    }
    let record = directory.join(OUTPUT_RECORD);
    if let Some(name) = recorded_output(&record)? {
        return Ok(name);
    }
    let mut command = command();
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
    command.args(["--", source]);
    run(
        &mut command,
        || controls.check_stream(),
        |line| {
            if let Some(progress) = line
                .strip_prefix("SHELTER_PROGRESS ")
                .and_then(|json| serde_json::from_str::<Value>(json).ok())
            {
                if let Some(bytes) = progress["downloaded_bytes"].as_u64() {
                    let total = progress["total_bytes"]
                        .as_u64()
                        .or_else(|| progress["total_bytes_estimate"].as_u64());
                    controls.progress(bytes, total);
                }
            }
        },
    )?;
    recorded_output(&record)?.ok_or_else(|| "yt-dlp did not report a completed file".into())
}

fn recorded_output(record: &Path) -> Result<Option<String>> {
    let content = match fs::read_to_string(record) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for line in content.lines().rev() {
        if let Ok(path) = serde_json::from_str::<String>(line) {
            let name = Path::new(&path)
                .strip_prefix(".")
                .ok()
                .and_then(Path::to_str)
                .unwrap_or(&path);
            if safe_filename(name)
                && record
                    .with_file_name(name)
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file())
            {
                return Ok(Some(name.into()));
            }
        }
    }
    Ok(None)
}
