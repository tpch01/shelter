use crate::{choose_download_folder, direct::Job, queue::Queue, torrent, ui};
use adw::prelude::*;
use gtk::glib;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use url::Url;

pub fn show(queue: &Rc<Queue>, initial: Option<&str>) {
    let Some(parent) = queue.parent() else {
        return;
    };
    let dialog = gtk::Dialog::builder()
        .title("Add Torrent or Magnet")
        .transient_for(&parent)
        .modal(true)
        .default_width(490)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    let next = dialog.add_button("Preview", gtk::ResponseType::Accept);
    next.add_css_class("suggested-action");
    let content = dialog.content_area();
    space(&content);
    let url = gtk::Entry::builder()
        .placeholder_text("magnet:?xt=… or https://…")
        .activates_default(true)
        .build();
    ui::accessible_label(&url, "Torrent URL");
    if let Some(initial) = initial {
        url.set_text(initial);
    }
    let open = gtk::Button::with_label("Open .torrent…");
    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    content.append(&url);
    content.append(&open);
    content.append(&status);
    open.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        url,
        move |_| {
            let chooser = gtk::FileChooserNative::new(
                Some("Open Torrent"),
                Some(&dialog),
                gtk::FileChooserAction::Open,
                Some("Open"),
                Some("Cancel"),
            );
            let filter = gtk::FileFilter::new();
            filter.add_pattern("*.torrent");
            filter.add_mime_type("application/x-bittorrent");
            chooser.add_filter(&filter);
            chooser.connect_response(glib::clone!(
                #[weak]
                url,
                move |chooser, response| {
                    if response == gtk::ResponseType::Accept {
                        if let Some(file) = chooser.file() {
                            url.set_text(&file.uri());
                        }
                    }
                    chooser.destroy();
                }
            ));
            chooser.show();
        }
    ));
    let cancelled = Arc::new(AtomicBool::new(false));
    let close_cancelled = cancelled.clone();
    dialog.connect_close_request(move |_| {
        close_cancelled.store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    dialog.set_default_response(gtk::ResponseType::Accept);
    dialog.connect_response(glib::clone!(
        #[weak]
        queue,
        move |dialog, response| {
            if response != gtk::ResponseType::Accept {
                dialog.close();
                return;
            }
            if !next.is_sensitive() {
                return;
            }
            let Ok(source) = Url::parse(url.text().trim()) else {
                status.set_text("Enter a URL, a magnet link or choose a torrent file.");
                return;
            };
            let policy = match queue.network().and_then(|settings| {
                let proxy = settings.proxy_url()?;
                Ok(torrent::Policy::from_settings(&settings, proxy))
            }) {
                Ok(policy) => policy,
                Err(error) => {
                    status.set_text(&error.to_string());
                    return;
                }
            };
            next.set_sensitive(false);
            open.set_sensitive(false);
            url.set_sensitive(false);
            status.set_text("Loading torrent metadata…");
            let worker_cancelled = cancelled.clone();
            let worker_source = source.clone();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let result = torrent::preview(&worker_source, &policy, &worker_cancelled)
                    .map_err(|error| error.to_string());
                let _ = sender.send(result);
            });
            let cancelled = cancelled.clone();
            glib::timeout_add_local(
                Duration::from_millis(100),
                glib::clone!(
                    #[weak]
                    dialog,
                    #[weak]
                    status,
                    #[weak]
                    next,
                    #[weak]
                    url,
                    #[weak]
                    open,
                    #[weak]
                    queue,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move || {
                        if cancelled.load(Ordering::Relaxed) {
                            return glib::ControlFlow::Break;
                        }
                        let result = match receiver.try_recv() {
                            Ok(result) => result,
                            Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                Err("Torrent lookup stopped".into())
                            }
                        };
                        match result {
                            Ok(preview) => {
                                select(&queue, source.clone(), preview);
                                dialog.close();
                            }
                            Err(error) => {
                                status.set_text(&error);
                                next.set_sensitive(true);
                                url.set_sensitive(true);
                                open.set_sensitive(true);
                            }
                        }
                        glib::ControlFlow::Break
                    }
                ),
            );
        }
    ));
    dialog.present();
    if initial.is_some() {
        dialog.response(gtk::ResponseType::Accept);
    }
}

fn select(queue: &Rc<Queue>, source: Url, preview: torrent::Preview) {
    let Some(parent) = queue.parent() else {
        return;
    };
    let dialog = gtk::Dialog::builder()
        .title("Torrent Contents")
        .transient_for(&parent)
        .modal(true)
        .default_width(530)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    let accept = dialog.add_button("Choose Folder…", gtk::ResponseType::Accept);
    accept.add_css_class("suggested-action");
    let content = dialog.content_area();
    space(&content);
    let title = gtk::Label::builder()
        .label(&preview.title)
        .wrap(true)
        .xalign(0.0)
        .build();
    title.add_css_class("heading");
    content.append(&title);
    let file_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(230)
        .propagate_natural_height(true)
        .child(&file_list)
        .build();
    let files: Vec<_> = preview
        .files
        .into_iter()
        .map(|file| {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let check = gtk::CheckButton::builder().active(true).build();
            ui::accessible_label(&check, &file.path.to_string_lossy());
            let name = gtk::Label::builder()
                .label(file.path.to_string_lossy())
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .hexpand(true)
                .xalign(0.0)
                .build();
            name.set_tooltip_text(Some(&file.path.to_string_lossy()));
            let size = gtk::Label::new(Some(&glib::format_size(file.size)));
            size.add_css_class("dim-label");
            line.append(&check);
            line.append(&name);
            line.append(&size);
            file_list.append(&line);
            (file.index, check)
        })
        .collect();
    content.append(&scroller);
    let sequential = gtk::CheckButton::with_label("Download pieces sequentially");
    let seeding = gtk::CheckButton::with_label("Seed after downloading");
    let ratio = gtk::SpinButton::with_range(0.1, 100.0, 0.1);
    ratio.set_digits(1);
    ratio.set_value(1.0);
    ratio.set_sensitive(false);
    ui::accessible_label(&ratio, "Maximum seed ratio");
    seeding.set_sensitive(
        queue
            .network()
            .is_ok_and(|settings| settings.torrent_uploads),
    );
    if !seeding.is_sensitive() {
        seeding.set_tooltip_text(Some("Enable torrent uploads in Preferences first"));
    }
    seeding.connect_toggled(glib::clone!(
        #[weak]
        ratio,
        move |seed| ratio.set_sensitive(seed.is_active())
    ));
    let seed_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    seed_row.append(&seeding);
    seed_row.append(&ratio);
    let paused = gtk::CheckButton::with_label("Add paused");
    paused.set_active(!queue.starts_automatically());
    content.append(&sequential);
    content.append(&seed_row);
    content.append(&paused);
    let tracker_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let tracker_scroller = gtk::ScrolledWindow::builder()
        .max_content_height(130)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&tracker_list)
        .build();
    let tracker_rows: Vec<_> = preview
        .trackers
        .into_iter()
        .map(|url| {
            let check = gtk::CheckButton::builder().label(&url).active(true).build();
            tracker_list.append(&check);
            (url, check)
        })
        .collect();
    let add_tracker = gtk::Entry::builder()
        .placeholder_text("Add tracker URL (optional)")
        .build();
    tracker_list.append(&add_tracker);
    let tracker_expander = gtk::Expander::builder()
        .label("Trackers")
        .child(&tracker_scroller)
        .build();
    content.append(&tracker_expander);
    let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
    status.add_css_class("error");
    content.append(&status);
    dialog.connect_response(glib::clone!(
        #[weak]
        queue,
        move |dialog, response| {
            if response != gtk::ResponseType::Accept {
                dialog.close();
                return;
            }
            let files: Vec<_> = files
                .iter()
                .filter_map(|(index, check)| check.is_active().then_some(*index))
                .collect();
            if files.is_empty() {
                status.set_text("Select at least one file.");
                return;
            }
            let tracker = add_tracker.text();
            let mut added_trackers = Vec::new();
            if !tracker.trim().is_empty() {
                let Some(url) = torrent::tracker_url(tracker.trim()) else {
                    status.set_text("Enter an HTTP, HTTPS or UDP tracker URL.");
                    return;
                };
                added_trackers.push(url);
            }
            let torrent = torrent::Selection {
                title: preview.title.clone(),
                metadata: preview.metadata.clone(),
                files,
                sequential: sequential.is_active(),
                seed_ratio: seeding.is_active().then(|| ratio.value()),
                added_trackers,
                excluded_trackers: tracker_rows
                    .iter()
                    .filter(|(_, check)| !check.is_active())
                    .filter_map(|(url, _)| torrent::tracker_url(url))
                    .collect(),
                tracker_urls: tracker_rows
                    .iter()
                    .filter_map(|(url, _)| torrent::tracker_url(url))
                    .collect(),
            };
            let source = source.clone();
            let start_paused = paused.is_active();
            choose_download_folder(
                dialog.upcast_ref(),
                queue.desktop_settings().destination(true),
                glib::clone!(
                    #[weak]
                    queue,
                    #[weak]
                    dialog,
                    move |folder| {
                        let job =
                            Job::new(&source, folder, false, false).with_torrent(torrent.clone());
                        queue.add(job, Default::default(), start_paused);
                        dialog.close();
                    }
                ),
            );
        }
    ));
    dialog.present();
}

pub fn trackers(parent: &gtk::Window, trackers: &[String]) {
    let dialog = gtk::Dialog::builder()
        .title("Torrent Trackers")
        .transient_for(parent)
        .modal(true)
        .default_width(420)
        .build();
    dialog.add_button("Close", gtk::ResponseType::Close);
    dialog.connect_response(|dialog, _| dialog.close());
    let content = dialog.content_area();
    space(&content);
    let labels = if trackers.is_empty() {
        "No trackers reported".into()
    } else {
        trackers.join("\n")
    };
    let label = gtk::Label::builder()
        .label(labels)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .build();
    content.append(
        &gtk::ScrolledWindow::builder()
            .min_content_height(120)
            .child(&label)
            .build(),
    );
    dialog.present();
}

pub fn edit_trackers(
    parent: &gtk::Window,
    selection: &torrent::Selection,
    save: impl Fn(Vec<String>, Vec<String>) -> bool + 'static,
) {
    let dialog = gtk::Dialog::builder()
        .title("Edit Torrent Trackers")
        .transient_for(parent)
        .modal(true)
        .default_width(480)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    dialog
        .add_button("Save", gtk::ResponseType::Accept)
        .add_css_class("suggested-action");
    let content = dialog.content_area();
    space(&content);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let mut rows = Vec::new();
    for url in selection
        .tracker_urls
        .iter()
        .chain(&selection.added_trackers)
    {
        if rows.iter().any(|(value, _)| value == url) {
            continue;
        }
        let check = gtk::CheckButton::builder()
            .label(url)
            .active(!selection.excluded_trackers.contains(url))
            .build();
        list.append(&check);
        rows.push((url.clone(), check));
    }
    content.append(
        &gtk::ScrolledWindow::builder()
            .max_content_height(180)
            .propagate_natural_height(true)
            .child(&list)
            .build(),
    );
    let add = gtk::Entry::builder()
        .placeholder_text("Add tracker URL (optional)")
        .build();
    content.append(&add);
    let feedback = gtk::Label::builder().wrap(true).xalign(0.0).build();
    feedback.add_css_class("error");
    content.append(&feedback);
    let original = selection.tracker_urls.clone();
    dialog.connect_response(move |dialog, response| {
        if response != gtk::ResponseType::Accept {
            dialog.close();
            return;
        }
        let mut added = Vec::new();
        let mut excluded = Vec::new();
        for (url, check) in &rows {
            if original.contains(url) {
                if !check.is_active() {
                    excluded.push(url.clone());
                }
            } else if check.is_active() {
                added.push(url.clone());
            }
        }
        let url = add.text();
        if !url.trim().is_empty() {
            let Some(url) = torrent::tracker_url(url.trim()) else {
                feedback.set_text("Enter an HTTP, HTTPS or UDP tracker URL.");
                return;
            };
            excluded.retain(|excluded| excluded != &url);
            if !original.contains(&url) && !added.contains(&url) {
                added.push(url);
            }
        }
        if save(added, excluded) {
            dialog.close();
        }
    });
    dialog.present();
}

fn space(content: &gtk::Box) {
    content.set_spacing(10);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_bottom(18);
}
