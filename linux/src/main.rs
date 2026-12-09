use adw::prelude::*;
mod history;
use gtk::glib;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant};

const APP_ID: &str = "co.hapy.Harbor.Linux";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}

fn build_ui(app: &adw::Application) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("folder-download-symbolic")
        .title("No Downloads")
        .description("Add a link to start a download.")
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .build();
    stack.add_named(&scroll, Some("downloads"));
    stack.set_visible_child_name("empty");
    match history::HistoryStore::new(history::default_path()).load() {
        Ok(entries) => {
            if !entries.is_empty() {
                stack.set_visible_child_name("downloads");
            }
            for entry in entries {
                let row = adw::ActionRow::builder()
                    .title(&entry.name)
                    .subtitle(&entry.status)
                    .build();
                if let Some(path) = entry.status.strip_prefix("Saved to ") {
                    add_open_button(&row, PathBuf::from(path));
                }
                row.set_widget_name("shelter-history");
                add_remove_button(&row, entry);
                list.append(&row);
            }
        }
        Err(error) => {
            empty.set_description(Some(&format!("Could not read download history: {error}")))
        }
    }

    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add Download")
        .build();
    let header = adw::HeaderBar::new();
    header.pack_start(&add);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search downloads")
        .hexpand(true)
        .build();
    search.set_margin_start(12);
    search.set_margin_end(12);
    search.set_margin_top(12);
    search.set_margin_bottom(12);
    let search_filter = search.clone();
    let filters = gtk::DropDown::from_strings(&[
        "All downloads",
        "Active",
        "Completed",
        "Failed or cancelled",
    ]);
    filters.set_tooltip_text(Some("Filter downloads by status"));
    filters.set_margin_start(12);
    filters.set_margin_end(12);
    filters.set_margin_bottom(12);
    let selected_filter = filters.clone();
    list.set_filter_func(move |row| {
        let query = search_filter.text().to_lowercase();
        row.downcast_ref::<adw::ActionRow>().is_some_and(|item| {
            let status = item
                .subtitle()
                .map(|text| text.to_string())
                .unwrap_or_default();
            let matches_status = match selected_filter.selected() {
                1 => item.widget_name() != "shelter-history",
                2 => status.starts_with("Saved to "),
                3 => status.starts_with("Failed:") || status.starts_with("Cancelled"),
                _ => true,
            };
            matches_status && item.title().to_lowercase().contains(&query)
        })
    });
    filters.connect_selected_notify(glib::clone!(
        #[weak]
        list,
        move |_| list.invalidate_filter()
    ));
    search.connect_search_changed(glib::clone!(
        #[weak]
        list,
        move |_| {
            list.invalidate_filter();
        }
    ));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&header);
    content.append(&search);
    content.append(&filters);
    content.append(&stack);
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Shelter")
        .default_width(900)
        .default_height(600)
        .content(&content)
        .build();
    list.connect_row_activated(glib::clone!(
        #[weak]
        window,
        move |_, row| {
            if let Some(item) = row.downcast_ref::<adw::ActionRow>() {
                let dialog = gtk::Dialog::builder()
                    .title("Download Details")
                    .transient_for(&window)
                    .modal(true)
                    .default_width(480)
                    .build();
                dialog.add_button("Close", gtk::ResponseType::Close);
                let details = gtk::Box::new(gtk::Orientation::Vertical, 12);
                details.set_margin_top(18);
                details.set_margin_bottom(18);
                details.set_margin_start(18);
                details.set_margin_end(18);
                let name = gtk::Label::new(Some(&item.title()));
                name.set_xalign(0.0);
                name.set_wrap(true);
                name.set_selectable(true);
                name.add_css_class("heading");
                let status = gtk::Label::new(item.subtitle().as_deref());
                status.set_xalign(0.0);
                status.set_wrap(true);
                status.set_selectable(true);
                details.append(&name);
                details.append(&status);
                dialog.content_area().append(&details);
                dialog.connect_response(|dialog, _| dialog.close());
                dialog.present();
            }
        }
    ));
    let clear = gtk::Button::builder()
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text("Clear download history")
        .build();
    header.pack_end(&clear);
    clear.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        list,
        #[weak]
        stack,
        move |_| {
            match history::HistoryStore::new(history::default_path()).clear() {
                Ok(()) => {
                    let mut child = list.first_child();
                    while let Some(row) = child {
                        child = row.next_sibling();
                        if row.widget_name() == "shelter-history" {
                            list.remove(&row);
                        }
                    }
                    if list.first_child().is_none() {
                        stack.set_visible_child_name("empty");
                    }
                }
                Err(error) => {
                    let dialog = gtk::MessageDialog::builder()
                        .transient_for(&window)
                        .modal(true)
                        .message_type(gtk::MessageType::Error)
                        .buttons(gtk::ButtonsType::Close)
                        .text("Could not clear download history")
                        .secondary_text(error.to_string())
                        .build();
                    dialog.connect_response(|dialog, _| dialog.close());
                    dialog.present();
                }
            }
        }
    ));

    add.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        list,
        #[weak]
        stack,
        move |_| {
            let dialog = gtk::Dialog::builder()
                .title("Add Download")
                .transient_for(&window)
                .modal(true)
                .build();
            dialog.add_button("Cancel", gtk::ResponseType::Cancel);
            dialog.add_button("Download", gtk::ResponseType::Accept);
            let entry = gtk::Entry::builder()
                .placeholder_text("https://example.com/file.zip")
                .activates_default(true)
                .build();
            entry.set_margin_top(18);
            entry.set_margin_bottom(18);
            entry.set_margin_start(18);
            entry.set_margin_end(18);
            dialog.content_area().append(&entry);
            let headers = gtk::TextView::builder()
                .height_request(80)
                .monospace(true)
                .build();
            let headers_section = gtk::Expander::builder()
                .label("Request headers (optional)")
                .child(&headers)
                .build();
            headers_section.set_margin_start(18);
            headers_section.set_margin_end(18);
            headers_section.set_margin_bottom(12);
            dialog.content_area().append(&headers_section);
            let validation = gtk::Label::new(None);
            validation.add_css_class("error");
            validation.set_margin_start(18);
            validation.set_margin_end(18);
            validation.set_margin_bottom(12);
            validation.set_xalign(0.0);
            validation.set_wrap(true);
            dialog.content_area().append(&validation);
            dialog.set_default_response(gtk::ResponseType::Accept);
            dialog.connect_response(glib::clone!(
                #[weak]
                window,
                #[weak]
                list,
                #[weak]
                stack,
                move |dialog, response| {
                    if response == gtk::ResponseType::Accept {
                        let text = entry.text().to_string();
                        match url::Url::parse(&text) {
                            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                                let buffer = headers.buffer();
                                let text =
                                    buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                                let parsed_headers = match parse_request_headers(&text) {
                                    Ok(headers) => headers,
                                    Err(error) => {
                                        validation.set_text(&error);
                                        return;
                                    }
                                };
                                let chooser = gtk::FileChooserNative::new(
                                    Some("Choose Download Folder"),
                                    Some(&window),
                                    gtk::FileChooserAction::SelectFolder,
                                    Some("Select"),
                                    Some("Cancel"),
                                );
                                if let Some(folder) =
                                    glib::user_special_dir(glib::UserDirectory::Downloads)
                                {
                                    let _ = chooser.set_current_folder(Some(
                                        &gtk::gio::File::for_path(folder),
                                    ));
                                }
                                chooser.connect_response(glib::clone!(
                                    #[weak]
                                    list,
                                    #[weak]
                                    stack,
                                    move |chooser, response| {
                                        if response == gtk::ResponseType::Accept {
                                            if let Some(folder) =
                                                chooser.file().and_then(|file| file.path())
                                            {
                                                start_download(
                                                    url.clone(),
                                                    folder,
                                                    parsed_headers.clone(),
                                                    &list,
                                                );
                                                stack.set_visible_child_name("downloads");
                                            }
                                        }
                                        chooser.destroy();
                                    }
                                ));
                                chooser.show();
                            }
                            _ => {
                                entry.add_css_class("error");
                                validation.set_text("Enter a valid HTTP or HTTPS URL.");
                                return;
                            }
                        }
                    }
                    dialog.close();
                }
            ));
            dialog.present();
        }
    ));
    window.present();
}

enum Update {
    Progress(u64, Option<u64>),
    Finished(Result<String, String>),
    Cancelled,
}

fn start_download(
    url: url::Url,
    directory: PathBuf,
    headers: reqwest::header::HeaderMap,
    list: &gtk::ListBox,
) {
    let name = url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .filter(|name| !name.is_empty())
        .unwrap_or(url.as_str());
    let row = adw::ActionRow::builder()
        .title(name)
        .subtitle("Starting…")
        .build();
    let progress = gtk::ProgressBar::builder()
        .width_request(180)
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&progress);
    let paused = Arc::new((Mutex::new(false), Condvar::new()));
    let pause = gtk::Button::builder()
        .icon_name("media-playback-pause-symbolic")
        .tooltip_text("Pause download")
        .valign(gtk::Align::Center)
        .build();
    let pause_state = paused.clone();
    pause.connect_clicked(glib::clone!(
        #[weak]
        row,
        move |button| {
            let (lock, wake) = &*pause_state;
            let mut is_paused = lock.lock().unwrap();
            *is_paused = !*is_paused;
            if *is_paused {
                button.set_icon_name("media-playback-start-symbolic");
                button.set_tooltip_text(Some("Resume download"));
                row.set_subtitle("Paused");
            } else {
                button.set_icon_name("media-playback-pause-symbolic");
                button.set_tooltip_text(Some("Pause download"));
                row.set_subtitle("Resuming…");
                wake.notify_one();
            }
        }
    ));
    row.add_suffix(&pause);
    let cancel = gtk::Button::builder()
        .icon_name("process-stop-symbolic")
        .tooltip_text("Cancel download")
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&cancel);
    list.append(&row);
    let filter_list = list.downgrade();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_flag = cancelled.clone();
    let cancel_pause = paused.clone();
    cancel.connect_clicked(glib::clone!(
        #[weak]
        row,
        #[weak]
        pause,
        move |button| {
            let _guard = cancel_pause.0.lock().unwrap();
            cancel_flag.store(true, Ordering::Relaxed);
            cancel_pause.1.notify_one();
            button.set_sensitive(false);
            pause.set_sensitive(false);
            row.set_subtitle("Cancelling…");
        }
    ));
    let (sender, receiver) = mpsc::channel();
    let started = Instant::now();
    let worker_paused = paused.clone();
    let worker_cancelled = cancelled.clone();
    std::thread::spawn(move || {
        let result = download(
            &url,
            directory,
            &headers,
            &sender,
            &worker_cancelled,
            &worker_paused,
        )
        .map_err(|error| error.to_string());
        let update = if worker_cancelled.load(Ordering::Relaxed) && result.is_err() {
            Update::Cancelled
        } else {
            Update::Finished(result)
        };
        let _ = sender.send(update);
    });
    glib::timeout_add_local(Duration::from_millis(200), move || {
        while let Ok(update) = receiver.try_recv() {
            match update {
                Update::Progress(bytes, total) => {
                    if cancelled.load(Ordering::Relaxed) || *paused.0.lock().unwrap() {
                        continue;
                    }
                    let downloaded = bytes as f64 / 1_000_000.0;
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    let speed = downloaded / elapsed;
                    let status = match total {
                        Some(total) => {
                            let remaining = estimate_remaining(bytes, total, elapsed)
                                .map(|seconds| format!(" · ~{}s remaining", seconds))
                                .unwrap_or_default();
                            format!(
                                "Downloading · {:.1} of {:.1} MB · {:.1} MB/s average{}",
                                downloaded,
                                total as f64 / 1_000_000.0,
                                speed,
                                remaining
                            )
                        }
                        None => {
                            format!("Downloading · {downloaded:.1} MB · {speed:.1} MB/s average")
                        }
                    };
                    row.set_subtitle(&status);
                    if let Some(total) = total.filter(|total| *total > 0) {
                        progress.set_fraction((bytes as f64 / total as f64).min(1.0));
                    } else {
                        progress.pulse();
                    }
                }
                Update::Finished(result) => {
                    cancel.set_visible(false);
                    pause.set_visible(false);
                    match result {
                        Ok(path) => {
                            progress.set_fraction(1.0);
                            row.set_subtitle(&format!("Saved to {path}"));
                            add_open_button(&row, PathBuf::from(path));
                        }
                        Err(error) => row.set_subtitle(&format!("Failed: {error}")),
                    }
                    record_history(&row);
                    if let Some(list) = filter_list.upgrade() {
                        list.invalidate_filter();
                    }
                    return glib::ControlFlow::Break;
                }
                Update::Cancelled => {
                    cancel.set_visible(false);
                    pause.set_visible(false);
                    row.set_subtitle("Cancelled · a partial file may have been retained");
                    record_history(&row);
                    if let Some(list) = filter_list.upgrade() {
                        list.invalidate_filter();
                    }
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

fn estimate_remaining(bytes: u64, total: u64, elapsed: f64) -> Option<u64> {
    if bytes == 0 || bytes >= total || !elapsed.is_finite() || elapsed <= 0.0 {
        return None;
    }
    Some((((total - bytes) as f64 * elapsed) / bytes as f64).ceil() as u64)
}

fn record_history(row: &adw::ActionRow) {
    row.set_widget_name("shelter-history");
    let status = row
        .subtitle()
        .map(|value| value.to_string())
        .unwrap_or_default();
    let entry = history::HistoryEntry {
        name: row.title().to_string(),
        status: status.clone(),
    };
    match history::HistoryStore::new(history::default_path()).append(entry.clone()) {
        Ok(()) => add_remove_button(row, entry),
        Err(error) => row.set_subtitle(&format!("{status} · Could not save history: {error}")),
    }
}

fn add_remove_button(row: &adw::ActionRow, entry: history::HistoryEntry) {
    let button = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Remove from history (keeps the file)")
        .valign(gtk::Align::Center)
        .build();
    button.connect_clicked(glib::clone!(
        #[weak]
        row,
        move |_| {
            match history::HistoryStore::new(history::default_path()).remove(&entry) {
                Ok(()) => {
                    if let Some(list) = row.parent().and_downcast::<gtk::ListBox>() {
                        list.remove(&row);
                    }
                }
                Err(error) => row.set_subtitle(&format!("Could not remove history entry: {error}")),
            }
        }
    ));
    row.add_suffix(&button);
}

fn add_open_button(row: &adw::ActionRow, path: PathBuf) {
    let button = gtk::Button::builder()
        .icon_name("document-open-symbolic")
        .tooltip_text("Open downloaded file")
        .valign(gtk::Align::Center)
        .build();
    button.connect_clicked(glib::clone!(
        #[weak]
        row,
        move |_| {
            let file = gtk::gio::File::for_path(&path);
            if let Err(error) = gtk::gio::AppInfo::launch_default_for_uri(
                &file.uri(),
                None::<&gtk::gio::AppLaunchContext>,
            ) {
                row.set_subtitle(&format!("Could not open file: {error}"));
            }
        }
    ));
    row.add_suffix(&button);
}

fn download(
    url: &url::Url,
    directory: PathBuf,
    headers: &reqwest::header::HeaderMap,
    sender: &mpsc::Sender<Update>,
    cancelled: &AtomicBool,
    paused: &(Mutex<bool>, Condvar),
) -> Result<String, Box<dyn std::error::Error>> {
    let mut response = request_with_retry(url, headers, cancelled)?;
    if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        return Err("Unexpected partial response for a new download".into());
    }
    let disposition = response
        .headers()
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok());
    let name = download_name(response.url(), disposition);
    let path = directory.join(&name);
    if path.exists() {
        return Err("A file with this name already exists".into());
    }
    let partial = directory.join(format!(".{name}.shelter-part"));
    let total = response.content_length();
    let resolved_url = response.url().clone();
    let validator = response
        .headers()
        .get(reqwest::header::ETAG)
        .cloned()
        .filter(|etag| {
            etag.to_str()
                .is_ok_and(|text| text.starts_with('"') && text.ends_with('"'))
        });
    if cancelled.load(Ordering::Relaxed) {
        return Err("Download cancelled".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)?;
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes = 0;
    let mut recovery_attempts = 0;
    loop {
        let (lock, wake) = paused;
        let mut is_paused = lock.lock().unwrap();
        while *is_paused && !cancelled.load(Ordering::Relaxed) {
            is_paused = wake.wait(is_paused).unwrap();
        }
        drop(is_paused);
        if cancelled.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        let count = match response.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                let (Some(expected), Some(etag)) = (total, validator.as_ref()) else {
                    return Err(error.into());
                };
                if bytes == 0 || bytes >= expected || recovery_attempts >= 2 {
                    return Err(error.into());
                }
                recovery_attempts += 1;
                let mut resume_headers = headers.clone();
                resume_headers.insert(reqwest::header::RANGE, format!("bytes={bytes}-").parse()?);
                resume_headers.insert(reqwest::header::IF_RANGE, etag.clone());
                let resumed = request_with_retry(&resolved_url, &resume_headers, cancelled)?;
                let expected_range = format!("bytes {bytes}-{}/{expected}", expected - 1);
                if resumed.url() != &resolved_url
                    || resumed.status() != reqwest::StatusCode::PARTIAL_CONTENT
                    || resumed
                        .headers()
                        .get(reqwest::header::CONTENT_RANGE)
                        .and_then(|value| value.to_str().ok())
                        != Some(expected_range.as_str())
                    || resumed.headers().get(reqwest::header::ETAG) != Some(etag)
                    || resumed.content_length() != Some(expected - bytes)
                {
                    return Err(
                        "Server did not provide a safe matching range for resumption".into(),
                    );
                }
                response = resumed;
                continue;
            }
        };
        if count == 0 {
            break;
        }
        file.write_all(&buffer[..count])?;
        bytes += count as u64;
        let _ = sender.send(Update::Progress(bytes, total));
    }
    if let Some(expected) = total {
        if bytes != expected {
            return Err(
                format!("Incomplete download: received {bytes} of {expected} bytes").into(),
            );
        }
    }
    file.sync_all()?;
    drop(file);
    std::fs::hard_link(&partial, &path)?;
    std::fs::remove_file(&partial)?;
    Ok(path.display().to_string())
}

fn request_with_retry(
    url: &url::Url,
    headers: &reqwest::header::HeaderMap,
    cancelled: &AtomicBool,
) -> Result<reqwest::blocking::Response, Box<dyn std::error::Error>> {
    let restrict_redirects = !headers.is_empty();
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("Too many redirects");
            }
            if let Some(first) = attempt.previous().first() {
                if restrict_redirects
                    && (first.scheme() != attempt.url().scheme()
                        || first.host_str() != attempt.url().host_str()
                        || first.port_or_known_default() != attempt.url().port_or_known_default())
                {
                    return attempt
                        .error("Redirect to another origin is not allowed with custom headers");
                }
            }
            attempt.follow()
        }))
        .build()?;
    for attempt in 0..3 {
        if cancelled.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        match client.get(url.clone()).headers(headers.clone()).send() {
            Ok(response)
                if attempt < 2
                    && (response.status().is_server_error()
                        || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS) => {}
            Ok(response) if !response.status().is_success() => {
                return Err(format!("Unexpected HTTP status: {}", response.status()).into())
            }
            Ok(response) => return Ok(response),
            Err(error) if attempt == 2 || !(error.is_connect() || error.is_timeout()) => {
                return Err(error.into())
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(250 * (attempt + 1)));
    }
    unreachable!("the last request returns a result")
}

fn safe_filename(name: &str) -> bool {
    !name.trim().is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 240
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn download_name(url: &url::Url, disposition: Option<&str>) -> String {
    let mut plain = None;
    let mut extended = None;
    if let Some(header) = disposition {
        let mut quoted = false;
        let mut escaped = false;
        let parts = header.split(|character| {
            if escaped {
                escaped = false;
            } else if quoted && character == '\\' {
                escaped = true;
            } else if character == '"' {
                quoted = !quoted;
            } else if !quoted && character == ';' {
                return true;
            }
            false
        });
        for (key, value) in parts.skip(1).filter_map(|part| part.trim().split_once('=')) {
            let value = value.trim();
            if key.trim().eq_ignore_ascii_case("filename*") {
                let mut fields = value.splitn(3, '\'');
                if let (Some(charset), Some(_), Some(encoded)) =
                    (fields.next(), fields.next(), fields.next())
                {
                    let decoded = percent_encoding::percent_decode_str(encoded);
                    extended = if charset.eq_ignore_ascii_case("UTF-8") {
                        decoded.decode_utf8().ok().map(|value| value.into_owned())
                    } else if charset.eq_ignore_ascii_case("ISO-8859-1") {
                        Some(decoded.map(char::from).collect())
                    } else {
                        None
                    };
                }
            } else if key.trim().eq_ignore_ascii_case("filename") {
                plain = Some(value.trim_matches('"').to_owned());
            }
        }
    }
    extended
        .filter(|name| safe_filename(name))
        .or_else(|| plain.filter(|name| safe_filename(name)))
        .or_else(|| {
            let segment = url.path_segments()?.next_back()?;
            let name = percent_encoding::percent_decode_str(segment)
                .decode_utf8()
                .ok()?;
            safe_filename(&name).then(|| name.into_owned())
        })
        .unwrap_or_else(|| "download".into())
}

fn parse_request_headers(input: &str) -> Result<reqwest::header::HeaderMap, String> {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
    let mut headers = HeaderMap::new();
    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("Header {} must contain ':'", index + 1))?;
        let name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| format!("Invalid header name on line {}", index + 1))?;
        if matches!(
            name.as_str(),
            "host" | "range" | "if-range" | "content-length" | "transfer-encoding" | "connection"
        ) {
            return Err(format!("Header {} is controlled by Shelter", name));
        }
        let mut value = HeaderValue::from_str(value.trim())
            .map_err(|_| format!("Invalid header value on line {}", index + 1))?;
        value.set_sensitive(true);
        headers.append(name, value);
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicU64;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn estimates_remaining_time_when_progress_is_known() {
        assert_eq!(estimate_remaining(25, 100, 10.0), Some(30));
        assert_eq!(estimate_remaining(0, 100, 10.0), None);
        assert_eq!(estimate_remaining(100, 100, 10.0), None);
        assert_eq!(estimate_remaining(10, 100, 0.0), None);
    }

    #[test]
    fn chooses_safe_download_names() {
        let url = url::Url::parse("https://example.test/folder/hello%20world.zip").unwrap();
        assert_eq!(download_name(&url, None), "hello world.zip");
        assert_eq!(
            download_name(&url, Some("attachment; filename=\"report.pdf\"")),
            "report.pdf"
        );
        assert_eq!(
            download_name(&url, Some("attachment; filename=\"../unsafe\"")),
            "hello world.zip"
        );
        let bad = url::Url::parse("https://example.test/%2F").unwrap();
        assert_eq!(download_name(&bad, None), "download");
        let disposition =
            "attachment; filename=\"fallback; name.txt\"; filename*=UTF-8''caf%C3%A9.txt";
        assert_eq!(download_name(&url, Some(disposition)), "café.txt");
        let root = url::Url::parse("https://example.test/").unwrap();
        assert_eq!(download_name(&root, None), "download");
    }

    #[test]
    fn validates_custom_headers() {
        let parsed = parse_request_headers("Authorization: Bearer example\nX-Test: value").unwrap();
        assert_eq!(parsed.get("x-test").unwrap(), "value");
        assert!(parsed.get("authorization").unwrap().is_sensitive());
        assert!(parse_request_headers("Range: bytes=1-").is_err());
        assert!(parse_request_headers("bad header").is_err());
        assert!(parse_request_headers("Bad Name: value").is_err());
    }

    #[test]
    fn sends_headers_but_blocks_cross_origin_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let count = stream.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..count])
                .to_lowercase()
                .contains("x-secret: example"));
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://example.invalid/file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let url = url::Url::parse(&format!("http://{address}/file")).unwrap();
        let headers = parse_request_headers("X-Secret: example").unwrap();
        assert!(request_with_retry(&url, &headers, &AtomicBool::new(false)).is_err());
        server.join().unwrap();
    }

    fn run_download(
        response: &'static [u8],
        existing: Option<&[u8]>,
    ) -> (Result<String, String>, Vec<u8>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            stream.write_all(response).unwrap();
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("file.txt");
        if let Some(contents) = existing {
            std::fs::write(&path, contents).unwrap();
        }
        let (sender, _) = mpsc::channel();
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let result = download(
            &url,
            directory.clone(),
            &reqwest::header::HeaderMap::new(),
            &sender,
            &AtomicBool::new(false),
            &(Mutex::new(false), Condvar::new()),
        )
        .map_err(|error| error.to_string());
        server.join().unwrap();
        let contents = std::fs::read(&path).unwrap_or_default();
        std::fs::remove_dir_all(directory).unwrap();
        (result, contents)
    }

    #[test]
    fn downloads_complete_response() {
        let (result, contents) = run_download(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            None,
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(contents, b"hello");
    }

    #[test]
    fn rejects_truncated_response() {
        let (result, _) = run_download(
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello",
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn resumes_truncated_body_only_with_matching_validator_and_range() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let _ = first.read(&mut request).unwrap();
            first.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"version1\"\r\nConnection: close\r\n\r\nhello").unwrap();
            drop(first);
            let (mut second, _) = listener.accept().unwrap();
            let count = second.read(&mut request).unwrap();
            let text = String::from_utf8_lossy(&request[..count]).to_lowercase();
            assert!(text.contains("range: bytes=5-"));
            assert!(text.contains("if-range: \"version1\""));
            second.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"version1\"\r\nConnection: close\r\n\r\nworld").unwrap();
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let (sender, _) = mpsc::channel();
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let result = download(
            &url,
            directory.clone(),
            &reqwest::header::HeaderMap::new(),
            &sender,
            &AtomicBool::new(false),
            &(Mutex::new(false), Condvar::new()),
        );
        server.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            std::fs::read(directory.join("file.txt")).unwrap(),
            b"helloworld"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn refuses_resumption_when_resource_validator_changes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for response in [
                b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"old\"\r\nConnection: close\r\n\r\nhello".as_slice(),
                b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"new\"\r\nConnection: close\r\n\r\nworld".as_slice(),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                let _ = stream.read(&mut request).unwrap();
                stream.write_all(response).unwrap();
            }
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let (sender, _) = mpsc::channel();
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let result = download(
            &url,
            directory.clone(),
            &reqwest::header::HeaderMap::new(),
            &sender,
            &AtomicBool::new(false),
            &(Mutex::new(false), Condvar::new()),
        );
        server.join().unwrap();
        assert!(result.is_err());
        assert!(!directory.join("file.txt").exists());
        assert_eq!(
            std::fs::read(directory.join(".file.txt.shelter-part")).unwrap(),
            b"hello"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_unrequested_partial_response() {
        let (result, contents) = run_download(
            b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nConnection: close\r\n\r\nworld",
            None,
        );
        assert!(result.is_err());
        assert!(contents.is_empty());
    }

    #[test]
    fn rejects_http_errors() {
        let (result, contents) = run_download(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            None,
        );
        assert!(result.is_err());
        assert!(contents.is_empty());
    }

    #[test]
    fn retries_temporary_server_errors_before_writing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for response in [
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice(),
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".as_slice(),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                let _ = stream.read(&mut request);
                stream.write_all(response).unwrap();
            }
        });
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let response = request_with_retry(
            &url,
            &reqwest::header::HeaderMap::new(),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        server.join().unwrap();
    }

    #[test]
    fn does_not_overwrite_existing_file() {
        let (result, contents) = run_download(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            Some(b"original"),
        );
        assert!(result.is_err());
        assert_eq!(contents, b"original");
    }

    #[test]
    fn cancelling_a_paused_download_unblocks_the_worker() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                )
                .unwrap();
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join(".file.txt.shelter-part");
        let cancelled = Arc::new(AtomicBool::new(false));
        let paused = Arc::new((Mutex::new(true), Condvar::new()));
        let worker_cancelled = cancelled.clone();
        let worker_paused = paused.clone();
        let worker_directory = directory.clone();
        let (updates, _) = mpsc::channel();
        let (done, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
            let outcome = download(
                &url,
                worker_directory,
                &reqwest::header::HeaderMap::new(),
                &updates,
                &worker_cancelled,
                &worker_paused,
            );
            done.send(outcome.is_err()).unwrap();
        });
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !path.exists() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(path.exists(), "download did not start");
        {
            let _guard = paused.0.lock().unwrap();
            cancelled.store(true, Ordering::Relaxed);
            paused.1.notify_one();
        }
        assert!(result.recv_timeout(Duration::from_secs(3)).unwrap());
        worker.join().unwrap();
        assert!(std::fs::read(&path).unwrap().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
