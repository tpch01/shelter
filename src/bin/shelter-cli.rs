use serde_json::{json, Value};
use shelter::local::{self, Add, Control, Kind, Reply, Request};
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP: &str = "Shelter command-line client

  shelter-cli add SOURCE [--destination DIR] [--paused|--start]
                       [--kind direct|media|torrent] [--request-id UUID]
                       [--headers-file FILE] [--format best|audio|mp3|FORMAT_ID]
                       [--files 1,2] [--sequential] [--seed-ratio RATIO]
  shelter-cli list
  shelter-cli inspect ID
  shelter-cli pause|resume|cancel|retry ID [--keep-both] [--headers-file FILE]
  shelter-cli wait ID [--timeout SECONDS]
  shelter-cli tags [ID] [--add TAGS] [--remove TAGS]
  shelter-cli rename-tag OLD NEW
  shelter-cli remove-tag NAME
  shelter-cli settings [queue|desktop|network] [--set JSON]
  shelter-cli limits [unlimited|balanced|quiet|custom KIB_PER_SECOND]
  shelter-cli torrent-preview SOURCE
  shelter-cli torrent-files ID [--select 1,2]
  shelter-cli media-preview URL
  shelter-cli import-links FILE [--destination DIR] [--paused|--start]

Run Shelter before using the CLI. Each command returns JSON.";

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] || args == ["help"] {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = if args[0] == "wait" {
        wait(&args[1..])
    } else {
        parse(&args)
            .and_then(|request| call(&request))
            .map(|result| {
                let code = u8::from(["failed", "invalid_lines"].iter().any(|key| {
                    result[*key]
                        .as_array()
                        .is_some_and(|items| !items.is_empty())
                }));
                (result, code)
            })
    };
    let (reply, code) = match result {
        Ok((result, code)) => (Reply::Success { result }, code),
        Err(error) => (Reply::Failure { error }, 1),
    };
    println!("{}", serde_json::to_string(&reply).expect("JSON reply"));
    ExitCode::from(code)
}

fn call(request: &Request) -> Result<Value, String> {
    local::call(&local::endpoint(), request)
        .map_err(|error| {
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) {
                "Open Shelter to use the command-line interface".into()
            } else {
                error.to_string()
            }
        })?
        .into_result()
}

fn take<'a>(args: &mut impl Iterator<Item = &'a str>, name: &str) -> Result<&'a str, String> {
    args.next().ok_or_else(|| format!("Missing {name}"))
}

fn fail(argument: &str) -> String {
    format!("Unexpected argument {argument}")
}

fn absolute(path: &str) -> Result<PathBuf, String> {
    env::current_dir()
        .map(|current| current.join(path))
        .map_err(|error| error.to_string())
}

fn source(value: &str) -> Result<String, String> {
    if url::Url::parse(value).is_ok() {
        return Ok(value.into());
    }
    let path = absolute(value)?;
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("torrent"))
    {
        return url::Url::from_file_path(path)
            .map(|url| url.into())
            .map_err(|_| "Invalid torrent file path".into());
    }
    Err("Enter a URL, magnet or local .torrent path".into())
}

fn headers(path: &str) -> Result<String, String> {
    let input: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(Path::new(path)).map_err(|error| error.to_string())?)
    };
    let mut text = String::new();
    input
        .take(65_537)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    if text.len() > 65_536 {
        return Err("Request headers exceed 64 KiB".into());
    }
    Ok(text)
}

fn indexes(input: &str) -> Result<Vec<u32>, String> {
    input
        .split(',')
        .map(|number| {
            number
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|index| *index > 0)
                .ok_or_else(|| "File indexes must be positive integers".into())
        })
        .collect()
}

fn tags(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse(args: &[String]) -> Result<Request, String> {
    let mut args = args.iter().map(String::as_str);
    let command = take(&mut args, "command")?;
    let request = match command {
        "add" => {
            let mut item = Add {
                source: source(take(&mut args, "source")?)?,
                ..Add::default()
            };
            while let Some(flag) = args.next() {
                match flag {
                    "--destination" => {
                        item.destination = Some(absolute(take(&mut args, "directory")?)?)
                    }
                    "--kind" => {
                        item.kind = match take(&mut args, "download kind")? {
                            "direct" => Kind::Direct,
                            "media" => Kind::Media,
                            "torrent" => Kind::Torrent,
                            _ => return Err("Kind must be direct, media or torrent".into()),
                        }
                    }
                    "--paused" => item.paused = Some(true),
                    "--start" => item.paused = Some(false),
                    "--request-id" => item.request_id = Some(take(&mut args, "UUID")?.into()),
                    "--headers-file" => {
                        item.headers = Some(headers(take(&mut args, "headers file")?)?)
                    }
                    "--format" => item.media_format = Some(take(&mut args, "media format")?.into()),
                    "--files" => item.files = indexes(take(&mut args, "file indexes")?)?,
                    "--sequential" => item.sequential = true,
                    "--seed-ratio" => {
                        item.seed_ratio = Some(
                            take(&mut args, "seed ratio")?
                                .parse()
                                .map_err(|_| "Invalid seed ratio")?,
                        )
                    }
                    _ => return Err(fail(flag)),
                }
            }
            Request::Add { item }
        }
        "list" => Request::List,
        "inspect" => Request::Inspect {
            id: take(&mut args, "download ID")?.into(),
        },
        "pause" | "resume" | "cancel" | "retry" => {
            let id = take(&mut args, "download ID")?.into();
            let action = match command {
                "pause" => Control::Pause,
                "resume" => Control::Resume,
                "cancel" => Control::Cancel,
                _ => Control::Retry,
            };
            let mut keep_both = false;
            let mut request_headers = None;
            while let Some(flag) = args.next() {
                match flag {
                    "--keep-both" => keep_both = true,
                    "--headers-file" => {
                        request_headers = Some(headers(take(&mut args, "headers file")?)?)
                    }
                    _ => return Err(fail(flag)),
                }
            }
            Request::Control {
                id,
                action,
                keep_both,
                headers: request_headers,
            }
        }
        "tags" => {
            let mut id = None;
            let mut add = Vec::new();
            let mut remove = Vec::new();
            while let Some(value) = args.next() {
                match value {
                    "--add" => add.extend(tags(take(&mut args, "tags")?)),
                    "--remove" => remove.extend(tags(take(&mut args, "tags")?)),
                    _ if id.is_none() && !value.starts_with('-') => id = Some(value.into()),
                    _ => return Err(fail(value)),
                }
            }
            Request::Tags { id, add, remove }
        }
        "rename-tag" => Request::RenameTag {
            name: take(&mut args, "current name")?.into(),
            replacement: take(&mut args, "new name")?.into(),
        },
        "remove-tag" => Request::RemoveTag {
            name: take(&mut args, "tag name")?.into(),
        },
        "settings" => {
            let section = args.next().unwrap_or("all").into();
            let patch = match args.next() {
                Some("--set") => Some(
                    serde_json::from_str(take(&mut args, "JSON settings")?)
                        .map_err(|error| error.to_string())?,
                ),
                Some(flag) => return Err(fail(flag)),
                None => None,
            };
            Request::Settings { section, patch }
        }
        "limits" => {
            let patch = match args.next() {
                Some("unlimited") => Some(json!({"traffic_mode":"Unlimited"})),
                Some("balanced") => Some(json!({"traffic_mode":"Balanced"})),
                Some("quiet") => Some(json!({"traffic_mode":"Quiet"})),
                Some("custom") => {
                    let rate = take(&mut args, "KiB/s")?
                        .parse::<u32>()
                        .ok()
                        .filter(|rate| *rate > 0)
                        .ok_or("Enter a positive KiB/s limit")?;
                    Some(json!({"traffic_mode":"Custom","custom_traffic_kib":rate}))
                }
                Some(value) => return Err(fail(value)),
                None => None,
            };
            Request::Settings {
                section: "queue".into(),
                patch,
            }
        }
        "torrent-preview" => Request::PreviewTorrent {
            source: source(take(&mut args, "torrent source")?)?,
        },
        "media-preview" => Request::PreviewMedia {
            source: source(take(&mut args, "media URL")?)?,
        },
        "import-links" => {
            let file = take(&mut args, "link file")?;
            let input: Box<dyn Read> = if file == "-" {
                Box::new(io::stdin())
            } else {
                Box::new(File::open(file).map_err(|error| error.to_string())?)
            };
            let mut text = String::new();
            input
                .take(256 * 1024 + 1)
                .read_to_string(&mut text)
                .map_err(|error| error.to_string())?;
            if text.len() > 256 * 1024 {
                return Err("The CLI link file exceeds 256 KiB".into());
            }
            let mut destination = None;
            let mut paused = None;
            while let Some(flag) = args.next() {
                match flag {
                    "--destination" => destination = Some(absolute(take(&mut args, "directory")?)?),
                    "--paused" => paused = Some(true),
                    "--start" => paused = Some(false),
                    _ => return Err(fail(flag)),
                }
            }
            Request::ImportLinks {
                text,
                destination,
                paused,
            }
        }
        "torrent-files" => {
            let id = take(&mut args, "download ID")?.into();
            let select = match args.next() {
                Some("--select") => Some(indexes(take(&mut args, "file indexes")?)?),
                Some(flag) => return Err(fail(flag)),
                None => None,
            };
            Request::TorrentFiles { id, select }
        }
        _ => {
            return Err(format!(
                "Unknown command {command}. Run shelter-cli --help."
            ))
        }
    };
    if let Some(extra) = args.next() {
        return Err(fail(extra));
    }
    Ok(request)
}

fn wait(args: &[String]) -> Result<(Value, u8), String> {
    let mut args = args.iter().map(String::as_str);
    let id = take(&mut args, "download ID")?.into();
    let timeout = match args.next() {
        Some("--timeout") => take(&mut args, "seconds")?
            .parse::<u64>()
            .ok()
            .filter(|seconds| (1..=604_800).contains(seconds))
            .ok_or("Timeout must be between 1 and 604800 seconds")?,
        Some(flag) => return Err(fail(flag)),
        None => 300,
    };
    if let Some(extra) = args.next() {
        return Err(fail(extra));
    }
    let request = Request::Inspect { id };
    let deadline = Instant::now() + Duration::from_secs(timeout);
    loop {
        let item = call(&request)?;
        match item["state"].as_str() {
            Some("completed") => return Ok((item, 0)),
            Some("failed" | "cancelled") => return Ok((item, 2)),
            Some("browser_session_required") => return Ok((item, 4)),
            _ if Instant::now() >= deadline => return Ok((item, 3)),
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_preview_and_specific_format_requests() {
        let preview =
            parse(&["media-preview".into(), "https://example.test/video".into()]).unwrap();
        assert!(matches!(preview, Request::PreviewMedia { .. }));
        let add = parse(&[
            "add".into(),
            "https://example.test/video".into(),
            "--kind".into(),
            "media".into(),
            "--format".into(),
            "137".into(),
        ])
        .unwrap();
        assert!(
            matches!(add, Request::Add { item } if item.media_format.as_deref() == Some("137"))
        );
    }
}
