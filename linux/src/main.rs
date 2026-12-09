use adw::prelude::*;
mod direct;
mod history;
mod mediafire;
use gtk::glib;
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
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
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
    let mut completed_ids = std::collections::HashSet::new();
    match history::HistoryStore::new(history::default_path()).load() {
        Ok(entries) => {
            if !entries.is_empty() {
                stack.set_visible_child_name("downloads");
            }
            for entry in entries {
                if let Some(id) = &entry.id {
                    completed_ids.insert(id.clone());
                }
                let row = adw::ActionRow::builder()
                    .use_markup(false)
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
                1 => {
                    matches!(
                        item.widget_name().as_str(),
                        "shelter-active" | "shelter-retry"
                    ) && !status.starts_with("Failed:")
                        && !status.starts_with("Cancelled")
                }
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
    match direct::Job::load_all(&direct::store_path()) {
        Ok(jobs) => {
            for job in jobs {
                match job {
                    Ok(job) => {
                        if completed_ids.contains(job.id()) {
                            if let Err(error) = job.forget(&direct::store_path()) {
                                report_error(
                                    window.upcast_ref(),
                                    "Could not finish saving download history",
                                    &error.to_string(),
                                );
                            }
                            continue;
                        }
                        let status = job.failure.as_ref().map_or_else(
                            || "Interrupted · ready to resume".into(),
                            direct::Failure::status,
                        );
                        let conflict = job.failure.as_ref().is_some_and(|failure| failure.conflict);
                        let row = adw::ActionRow::builder()
                            .use_markup(false)
                            .title(job.name())
                            .subtitle(status)
                            .build();
                        row.set_widget_name("shelter-retry");
                        add_retry_button(&row, &list, job, conflict);
                        list.append(&row);
                        stack.set_visible_child_name("downloads");
                    }
                    Err(error) => report_error(
                        window.upcast_ref(),
                        "Could not read a download recovery record",
                        &error.to_string(),
                    ),
                }
            }
        }
        Err(error) => report_error(
            window.upcast_ref(),
            "Could not load interrupted downloads",
            &error.to_string(),
        ),
    }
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
            let connections = gtk::CheckButton::with_label("Use two connections when supported");
            connections.set_margin_start(18);
            connections.set_margin_end(18);
            connections.set_margin_bottom(12);
            dialog.content_area().append(&connections);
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
                                if mediafire::share(&url).is_some() && !parsed_headers.is_empty() {
                                    validation.set_text("Use a direct file URL to send custom headers with a MediaFire download.");
                                    return;
                                }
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
                                let parallel = connections.is_active();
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
                                                if let Some(mediafire::Share::Folder(key)) = mediafire::share(&url) {
                                                    select_mediafire_files(key.to_owned(), folder, parallel, &list, &stack);
                                                } else {
                                                    let job = direct::Job::new(&url, folder, !parsed_headers.is_empty(), parallel);
                                                    queue_download(job, parsed_headers.clone(), &list, &stack);
                                                }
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
    Name(String),
    Progress(u64, Option<u64>),
    Finished(Box<direct::Job>, Result<PathBuf, direct::Failure>),
}

fn select_mediafire_files(
    key: String,
    folder: PathBuf,
    parallel: bool,
    list: &gtk::ListBox,
    stack: &gtk::Stack,
) {
    let Some(window) = list.root().and_downcast::<gtk::Window>() else {
        return;
    };
    let dialog = gtk::Dialog::builder()
        .title("MediaFire Folder")
        .transient_for(&window)
        .modal(true)
        .default_width(480)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    dialog.set_response_sensitive(gtk::ResponseType::Accept, false);
    let status = gtk::Label::new(Some("Loading public files…"));
    status.set_wrap(true);
    let content = dialog.content_area();
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_bottom(12);
    content.append(&status);
    let cancelled = Arc::new(AtomicBool::new(false));
    let dialog_cancelled = cancelled.clone();
    dialog.connect_close_request(move |_| {
        dialog_cancelled.store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    dialog.connect_response(|dialog, response| {
        if response != gtk::ResponseType::Accept {
            dialog.close();
        }
    });
    let (send, receive) = mpsc::channel();
    let worker_cancelled = cancelled.clone();
    std::thread::spawn(move || {
        let _ = send.send(
            mediafire::list_folder(&key, &worker_cancelled).map_err(|error| error.to_string()),
        );
    });
    glib::timeout_add_local(
        Duration::from_millis(150),
        glib::clone!(
            #[weak]
            dialog,
            #[weak]
            list,
            #[weak]
            stack,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                if cancelled.load(Ordering::Relaxed) {
                    return glib::ControlFlow::Break;
                }
                let result = match receive.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err("Could not load MediaFire files".into())
                    }
                };
                match result {
                    Ok(files) => {
                        status.set_text("Choose files to download");
                        let choices = gtk::Box::new(gtk::Orientation::Vertical, 4);
                        let mut files_with_choices = Vec::new();
                        let accept = dialog.add_button("Download", gtk::ResponseType::Accept);
                        let selected = std::rc::Rc::new(std::cell::Cell::new(files.len()));
                        for (name, url) in files {
                            let check = gtk::CheckButton::with_label(&name);
                            check.set_active(true);
                            let count = selected.clone();
                            check.connect_toggled(glib::clone!(
                                #[weak]
                                accept,
                                move |check| {
                                    count.set(if check.is_active() {
                                        count.get() + 1
                                    } else {
                                        count.get() - 1
                                    });
                                    accept.set_sensitive(count.get() > 0);
                                }
                            ));
                            choices.append(&check);
                            files_with_choices.push((check, url));
                        }
                        let scroll = gtk::ScrolledWindow::builder()
                            .min_content_height(300)
                            .child(&choices)
                            .build();
                        dialog.content_area().append(&scroll);
                        dialog.set_response_sensitive(gtk::ResponseType::Accept, true);
                        let folder = folder.clone();
                        dialog.connect_response(glib::clone!(
                            #[weak]
                            list,
                            #[weak]
                            stack,
                            move |dialog, response| {
                                if response == gtk::ResponseType::Accept {
                                    for (choice, url) in &files_with_choices {
                                        if choice.is_active() {
                                            let job = direct::Job::new(
                                                url,
                                                folder.clone(),
                                                false,
                                                parallel,
                                            );
                                            queue_download(job, Default::default(), &list, &stack);
                                        }
                                    }
                                    dialog.close();
                                }
                            }
                        ));
                    }
                    Err(error) => status.set_text(&error),
                }
                glib::ControlFlow::Break
            }
        ),
    );
    dialog.present();
}

fn queue_download(
    job: direct::Job,
    headers: reqwest::header::HeaderMap,
    list: &gtk::ListBox,
    stack: &gtk::Stack,
) {
    match job.save(&direct::store_path()) {
        Ok(()) => start_download(job, headers, false, list),
        Err(error) => list.append(
            &adw::ActionRow::builder()
                .use_markup(false)
                .title(job.name())
                .subtitle(format!("Failed: {}", direct::error_message(&error)))
                .build(),
        ),
    }
    stack.set_visible_child_name("downloads");
}

fn start_download(
    mut job: direct::Job,
    headers: reqwest::header::HeaderMap,
    keep_both: bool,
    list: &gtk::ListBox,
) {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(job.name())
        .subtitle("Starting…")
        .build();
    row.set_widget_name("shelter-active");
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
        let controls = direct::Controls {
            updates: &sender,
            cancelled: &worker_cancelled,
            paused: &worker_paused,
        };
        let result = direct::download(
            &mut job,
            &direct::store_path(),
            &headers,
            keep_both,
            &controls,
        )
        .map_err(|error| {
            direct::Failure::new(error.as_ref(), worker_cancelled.load(Ordering::Relaxed))
        });
        let _ = sender.send(Update::Finished(Box::new(job), result));
    });
    glib::timeout_add_local(Duration::from_millis(200), move || {
        while let Ok(update) = receiver.try_recv() {
            match update {
                Update::Name(name) => row.set_title(&name),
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
                Update::Finished(job, result) => {
                    cancel.set_visible(false);
                    pause.set_visible(false);
                    let Some(list) = filter_list.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    match result {
                        Ok(path) => {
                            progress.set_fraction(1.0);
                            row.set_subtitle(&format!("Saved to {}", path.display()));
                            add_open_button(&row, path);
                            if record_history(&row, Some(job.id())) {
                                if let Err(error) = job.forget(&direct::store_path()) {
                                    row.set_subtitle(&format!(
                                        "{} · Could not finish saving recovery state: {error}",
                                        row.subtitle().unwrap_or_default()
                                    ));
                                }
                            }
                        }
                        Err(error) => {
                            row.set_subtitle(&error.status());
                            row.set_widget_name("shelter-retry");
                            add_retry_button(&row, &list, *job, error.conflict);
                        }
                    }
                    list.invalidate_filter();
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

fn report_error(window: &gtk::Window, title: &str, detail: &str) {
    let dialog = gtk::MessageDialog::builder()
        .transient_for(window)
        .modal(true)
        .message_type(gtk::MessageType::Error)
        .buttons(gtk::ButtonsType::Close)
        .text(title)
        .secondary_text(detail)
        .build();
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.present();
}

fn add_retry_button(row: &adw::ActionRow, list: &gtk::ListBox, job: direct::Job, conflict: bool) {
    let label = if conflict { "Keep Both…" } else { "Retry" };
    let button = gtk::Button::with_label(label);
    button.set_valign(gtk::Align::Center);
    button.connect_clicked(glib::clone!(
        #[weak]
        row,
        #[weak]
        list,
        move |_| {
            if !conflict && !job.needs_headers {
                list.remove(&row);
                start_download(job.clone(), Default::default(), false, &list);
                return;
            }
            let Some(window) = row.root().and_downcast::<gtk::Window>() else {
                return;
            };
            let title = if conflict {
                "Keep Both Files?"
            } else {
                "Retry Download"
            };
            let dialog = gtk::Dialog::builder()
                .title(title)
                .transient_for(&window)
                .modal(true)
                .build();
            dialog.add_button("Cancel", gtk::ResponseType::Cancel);
            dialog.add_button(
                if conflict { "Keep Both" } else { "Retry" },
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
            if job.needs_headers {
                content.append(&gtk::Label::new(Some(
                    "Re-enter the original request headers.",
                )));
                content.append(&headers);
            }
            let validation = gtk::Label::new(None);
            validation.add_css_class("error");
            content.append(&validation);
            let job = job.clone();
            dialog.connect_response(glib::clone!(
                #[weak]
                row,
                #[weak]
                list,
                move |dialog, response| {
                    if response == gtk::ResponseType::Accept {
                        let buffer = headers.buffer();
                        let parsed = parse_request_headers(&buffer.text(
                            &buffer.start_iter(),
                            &buffer.end_iter(),
                            false,
                        ));
                        match parsed {
                            Ok(headers) if !job.needs_headers || !headers.is_empty() => {
                                list.remove(&row);
                                start_download(job.clone(), headers, conflict, &list);
                            }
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
                    }
                    dialog.close();
                }
            ));
            dialog.present();
        }
    ));
    row.add_suffix(&button);
}

fn estimate_remaining(bytes: u64, total: u64, elapsed: f64) -> Option<u64> {
    if bytes == 0 || bytes >= total || !elapsed.is_finite() || elapsed <= 0.0 {
        return None;
    }
    Some((((total - bytes) as f64 * elapsed) / bytes as f64).ceil() as u64)
}

fn record_history(row: &adw::ActionRow, id: Option<&str>) -> bool {
    row.set_widget_name("shelter-history");
    let status = row
        .subtitle()
        .map(|value| value.to_string())
        .unwrap_or_default();
    let entry = history::HistoryEntry {
        id: id.map(str::to_owned),
        name: row.title().to_string(),
        status: status.clone(),
    };
    match history::HistoryStore::new(history::default_path()).append(entry.clone()) {
        Ok(()) => {
            add_remove_button(row, entry);
            true
        }
        Err(error) => {
            row.set_subtitle(&format!("{status} · Could not save history: {error}"));
            false
        }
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

#[derive(Debug)]
struct HttpStatus(reqwest::StatusCode);

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "HTTP {}", self.0)
    }
}

impl std::error::Error for HttpStatus {}

fn request_with_retry(
    url: &url::Url,
    headers: &reqwest::header::HeaderMap,
    cancelled: &AtomicBool,
) -> Result<reqwest::blocking::Response, Box<dyn std::error::Error>> {
    let restrict_redirects = headers
        .keys()
        .any(|name| !matches!(name.as_str(), "range" | "if-range"));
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
                return Err(HttpStatus(response.status()).into())
            }
            Ok(response) => return Ok(response),
            Err(error) if attempt == 2 || !(error.is_connect() || error.is_timeout()) => {
                return Err(format!("Network request failed: {}", error.without_url()).into())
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
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicU64;

    fn download(
        url: &url::Url,
        directory: PathBuf,
        headers: &reqwest::header::HeaderMap,
        sender: &mpsc::Sender<Update>,
        cancelled: &AtomicBool,
        paused: &(Mutex<bool>, Condvar),
    ) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let mut job = direct::Job::new(url, directory.clone(), !headers.is_empty(), false);
        let store = directory.join("records");
        job.save(&store)?;
        direct::download(
            &mut job,
            &store,
            headers,
            false,
            &direct::Controls {
                cancelled,
                paused,
                updates: sender,
            },
        )
    }

    fn partial(directory: &std::path::Path) -> Option<PathBuf> {
        std::fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "part")
            })
    }

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn fixture_directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        path
    }

    fn serve(
        responses: Vec<(&'static str, &'static [u8])>,
    ) -> (url::Url, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for (expected, response) in responses {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("Fixture did not receive {expected}: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(&mut stream);
                let mut request = String::new();
                use std::io::BufRead;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    request.push_str(&line.to_ascii_lowercase());
                }
                assert!(request.contains(expected), "{request}");
                stream.write_all(response).unwrap();
            }
        });
        (
            url::Url::parse(&format!("http://{address}/file.txt")).unwrap(),
            worker,
        )
    }

    #[test]
    fn restores_a_checkpoint_and_discards_uncommitted_bytes() {
        let (url, server) = serve(vec![
            ("get /file.txt", b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nhello"),
            ("range: bytes=5-9", b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"changed\"\r\nConnection: close\r\n\r\nother"),
            ("range: bytes=5-9", b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nworld"),
        ]);
        let directory = fixture_directory();
        let store = directory.join("records");
        let mut job = direct::Job::new(&url, directory.clone(), false, false);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(false), Condvar::new()),
            updates: &updates,
        };
        assert!(direct::download(&mut job, &store, &Default::default(), false, &controls).is_err());
        drop(job);
        std::fs::OpenOptions::new()
            .append(true)
            .open(partial(&directory).unwrap())
            .unwrap()
            .write_all(b"uncommitted")
            .unwrap();
        let mut job = direct::Job::load_all(&store)
            .unwrap()
            .pop()
            .unwrap()
            .unwrap();
        let path =
            direct::download(&mut job, &store, &Default::default(), false, &controls).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"helloworld");
        // A close after publication but before updating history returns the same file.
        let mut job = direct::Job::load_all(&store)
            .unwrap()
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(
            direct::download(&mut job, &store, &Default::default(), false, &controls).unwrap(),
            path
        );
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn keeps_both_files_after_a_destination_conflict() {
        const FULL: &[u8] =
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
        let (url, server) = serve(vec![("get /file.txt", FULL), ("get /file.txt", FULL)]);
        let directory = fixture_directory();
        std::fs::write(directory.join("file.txt"), b"original").unwrap();
        std::fs::write(directory.join("file (1).txt"), b"first").unwrap();
        let store = directory.join("records");
        let mut job = direct::Job::new(&url, directory.clone(), false, false);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(false), Condvar::new()),
            updates: &updates,
        };
        assert!(
            direct::download(&mut job, &store, &Default::default(), false, &controls)
                .unwrap_err()
                .is::<direct::Conflict>()
        );
        let path =
            direct::download(&mut job, &store, &Default::default(), true, &controls).unwrap();
        assert_eq!(path, directory.join("file (2).txt"));
        assert_eq!(std::fs::read(path).unwrap(), b"hello");
        assert_eq!(
            std::fs::read(directory.join("file.txt")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(directory.join("file (1).txt")).unwrap(),
            b"first"
        );
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn downloads_two_validated_ranges_concurrently() {
        const SIZE: usize = 4 * 1024 * 1024;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            use std::io::BufRead;
            let accept = || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            stream
                                .set_read_timeout(Some(Duration::from_secs(3)))
                                .unwrap();
                            stream
                                .set_write_timeout(Some(Duration::from_secs(3)))
                                .unwrap();
                            break stream;
                        }
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("Expected concurrent range request: {error}"),
                    }
                }
            };
            let request = |stream: &mut std::net::TcpStream| {
                let mut reader = std::io::BufReader::new(stream);
                let mut lines = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    lines.push_str(&line.to_ascii_lowercase());
                }
                lines
            };
            let mut initial = accept();
            assert!(!request(&mut initial).contains("range:"));
            write!(initial, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"test\"\r\n\r\n", SIZE * 2).unwrap();
            let mut first = accept();
            let mut second = accept();
            let mut starts = Vec::new();
            for stream in [&mut first, &mut second] {
                let request = request(stream);
                assert!(request.contains("if-range: \"test\""));
                let start = if request.contains(&format!("range: bytes=0-{}", SIZE - 1)) {
                    0
                } else {
                    assert!(request.contains(&format!("range: bytes={SIZE}-{}", SIZE * 2 - 1)));
                    SIZE
                };
                starts.push(start);
                write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {SIZE}\r\nETag: \"test\"\r\nConnection: close\r\n\r\n", start + SIZE - 1, SIZE * 2).unwrap();
                stream
                    .write_all(&vec![if start == 0 { b'a' } else { b'b' }; SIZE])
                    .unwrap();
            }
            starts.sort_unstable();
            assert_eq!(starts, [0, SIZE]);
        });
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let directory = fixture_directory();
        let store = directory.join("records");
        let mut job = direct::Job::new(&url, directory.clone(), false, true);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(false), Condvar::new()),
            updates: &updates,
        };
        let result = direct::download(&mut job, &store, &Default::default(), false, &controls);
        worker.join().unwrap();
        let bytes = std::fs::read(result.unwrap()).unwrap();
        assert_eq!(bytes.len(), SIZE * 2);
        assert!(bytes[..SIZE].iter().all(|byte| *byte == b'a'));
        assert!(bytes[SIZE..].iter().all(|byte| *byte == b'b'));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pause_closes_the_connection_and_resume_requests_only_missing_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (send_byte, paused_by_user) = mpsc::channel();
        let (closed, connection_closed) = mpsc::channel();
        let server = std::thread::spawn(move || {
            use std::io::BufRead;
            let read_request = |stream: &mut std::net::TcpStream| {
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(stream);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    request.push_str(&line.to_ascii_lowercase());
                }
                request
            };
            let (mut initial, _) = listener.accept().unwrap();
            assert!(!read_request(&mut initial).contains("range:"));
            initial.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nhello").unwrap();
            paused_by_user.recv_timeout(Duration::from_secs(3)).unwrap();
            // Allow an in-flight read to wake up. The byte must not be committed.
            let _ = initial.write_all(b"!");
            match initial.read(&mut [0]) {
                Ok(0) => {}
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
                other => panic!("The initial connection should close while paused: {other:?}"),
            }
            closed.send(()).unwrap();
            let (mut resumed, _) = listener.accept().unwrap();
            let request = read_request(&mut resumed);
            assert!(request.contains("range: bytes=5-9"), "{request}");
            assert!(request.contains("if-range: \"same\""), "{request}");
            resumed.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nworld").unwrap();
        });
        let directory = fixture_directory();
        let target = directory.clone();
        let (sender, events) = mpsc::channel();
        let paused = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_paused = paused.clone();
        let (finish, finished) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
            let result = download(
                &url,
                target,
                &Default::default(),
                &sender,
                &AtomicBool::new(false),
                &worker_paused,
            );
            finish
                .send(result.map_err(|error| error.to_string()))
                .unwrap();
        });
        loop {
            if let Update::Progress(bytes, total) =
                events.recv_timeout(Duration::from_secs(3)).unwrap()
            {
                assert_eq!((bytes, total), (5, Some(10)));
                *paused.0.lock().unwrap() = true;
                send_byte.send(()).unwrap();
                break;
            }
        }
        connection_closed
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        {
            let mut paused_state = paused.0.lock().unwrap();
            *paused_state = false;
            paused.1.notify_one();
        }
        let path = finished
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"helloworld");
        worker.join().unwrap();
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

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
    ) -> (Result<PathBuf, String>, Vec<u8>) {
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
            assert!(text.contains("range: bytes=5-9"));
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
            std::fs::read(partial(&directory).unwrap()).unwrap(),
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
        while partial(&directory).is_none() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let path = partial(&directory).expect("download did not start");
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
