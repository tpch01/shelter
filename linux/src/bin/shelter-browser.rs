use serde::Deserialize;
use shelter::browser::{self, Browser};
use shelter::local::{self, Add, Reply, Request};
use std::io;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};
use url::Url;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    url: String,
    request_id: String,
    #[serde(default)]
    media_format: Option<String>,
    #[serde(default)]
    headers: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [option, browser] = args.as_slice() {
        if option == "--install" {
            return install(browser);
        }
    }
    let result = if args
        .iter()
        .any(|arg| arg == browser::FIREFOX_ID || arg == browser::CHROMIUM_ORIGIN)
    {
        forward()
    } else {
        Err("Unrecognized browser extension".into())
    };
    let reply = result.unwrap_or_else(|error| Reply::Failure { error });
    match local::write_frame(&mut io::stdout().lock(), &reply) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn install(name: &str) -> ExitCode {
    let result = Browser::parse(name)
        .ok_or_else(|| io::Error::other("Choose firefox, chromium or chrome"))
        .and_then(|browser| browser.install(&std::env::current_exe()?));
    match result {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn forward() -> Result<Reply, String> {
    let message: Link =
        local::read_frame(&mut io::stdin().lock()).map_err(|_| "Invalid browser message")?;
    let source = Url::parse(&message.url).map_err(|_| "Invalid download URL")?;
    if !(source.scheme() == "magnet"
        || (matches!(source.scheme(), "http" | "https")
            && source.host_str().is_some()
            && source.username().is_empty()
            && source.password().is_none()))
    {
        return Err("Choose a web link or a magnet link".into());
    }
    let request = Request::Add {
        item: Add {
            source: source.into(),
            request_id: Some(message.request_id),
            media_format: message.media_format,
            headers: message.headers,
            ..Default::default()
        },
    };
    let socket = local::endpoint();
    match local::call(&socket, &request) {
        Ok(reply) => return Ok(reply),
        Err(error) if unavailable(&error) => {}
        Err(error) => return Err(error.to_string()),
    }
    let app = local::current_executable_sibling("shelter").map_err(|error| error.to_string())?;
    let mut child = Command::new(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not open Shelter: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match local::call(&socket, &request) {
            Ok(reply) => return Ok(reply),
            Err(error) if unavailable(&error) && Instant::now() < deadline => {
                let _ = child.try_wait();
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => {
                return Err(format!(
                    "Shelter did not accept the browser request: {error}"
                ))
            }
        }
    }
}

fn unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}
