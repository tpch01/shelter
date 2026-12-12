use crate::{choose_download_folder, direct::Job, media, queue::Queue, ui};
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use url::Url;

pub fn show(queue: &Rc<Queue>, initial: &str) {
    let Some(parent) = queue.parent() else {
        return;
    };
    let dialog = gtk::Dialog::builder()
        .title("Download Video or Audio")
        .transient_for(&parent)
        .modal(true)
        .default_width(460)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    let download = dialog.add_button("Choose Folder…", gtk::ResponseType::Accept);
    download.set_sensitive(false);
    download.add_css_class("suggested-action");
    let content = dialog.content_area();
    content.set_spacing(10);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_bottom(18);
    let url = gtk::Entry::builder().placeholder_text("https://…").build();
    url.set_text(initial);
    ui::accessible_label(&url, "Media URL");
    let lookup = gtk::Button::with_label("Look Up Formats");
    let source = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    url.set_hexpand(true);
    source.append(&url);
    source.append(&lookup);
    content.append(&source);
    let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
    let formats = gtk::DropDown::builder()
        .enable_search(true)
        .visible(false)
        .build();
    ui::accessible_label(&formats, "Media format");
    let paused = gtk::CheckButton::with_label("Add paused");
    paused.set_active(!queue.starts_automatically());
    content.append(&status);
    content.append(&formats);
    content.append(&paused);
    let selection = Rc::new(RefCell::new(None));
    let busy = Rc::new(Cell::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let close_cancelled = cancelled.clone();
    dialog.connect_close_request(move |_| {
        close_cancelled.store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    url.connect_changed(glib::clone!(
        #[weak]
        formats,
        #[weak]
        download,
        #[strong]
        selection,
        move |_| {
            selection.borrow_mut().take();
            formats.set_visible(false);
            download.set_sensitive(false);
        }
    ));
    lookup.connect_clicked(glib::clone!(
        #[weak]
        url,
        #[weak]
        status,
        #[weak]
        formats,
        #[weak]
        download,
        #[strong]
        busy,
        #[weak]
        queue,
        #[strong]
        selection,
        move |lookup| {
            let Ok(source) = Url::parse(url.text().trim()) else {
                status.set_text("Enter a valid HTTP or HTTPS URL.");
                return;
            };
            if !matches!(source.scheme(), "http" | "https") {
                status.set_text("Enter a valid HTTP or HTTPS URL.");
                return;
            }
            let proxy = match queue.network().and_then(|settings| settings.proxy_url()) {
                Ok(proxy) => proxy,
                Err(error) => {
                    status.set_text(&error.to_string());
                    return;
                }
            };
            lookup.set_sensitive(false);
            url.set_sensitive(false);
            download.set_sensitive(false);
            formats.set_visible(false);
            status.set_text("Looking up formats…");
            busy.set(true);
            let worker_cancelled = cancelled.clone();
            let default_format = queue.media_format();
            let worker_source = source.clone();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let result = media::preview(&worker_source, &worker_cancelled, proxy.as_ref())
                    .map_err(|error| error.to_string());
                let _ = sender.send(result);
            });
            let cancelled = cancelled.clone();
            glib::timeout_add_local(
                Duration::from_millis(100),
                glib::clone!(
                    #[weak]
                    url,
                    #[weak]
                    lookup,
                    #[weak]
                    status,
                    #[weak]
                    formats,
                    #[weak]
                    download,
                    #[strong]
                    busy,
                    #[strong]
                    selection,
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
                                Err("Media lookup stopped".into())
                            }
                        };
                        lookup.set_sensitive(true);
                        url.set_sensitive(true);
                        busy.set(false);
                        match result {
                            Ok(preview) => {
                                let labels: Vec<_> = preview
                                    .formats
                                    .iter()
                                    .map(|(_, label)| label.as_str())
                                    .collect();
                                formats.set_model(Some(&gtk::StringList::new(&labels)));
                                formats.set_selected(default_format);
                                formats.set_visible(true);
                                if preview.collection {
                                    status.set_text(&format!(
                                        "{} · {} items",
                                        preview.title, preview.entry_count
                                    ));
                                } else {
                                    status.set_text(&preview.title);
                                }
                                *selection.borrow_mut() = Some((source.clone(), preview));
                                download.set_sensitive(true);
                            }
                            Err(error) => status.set_text(&error),
                        }
                        glib::ControlFlow::Break
                    }
                ),
            );
        }
    ));
    dialog.connect_response(glib::clone!(
        #[weak]
        queue,
        move |dialog, response| {
            if response != gtk::ResponseType::Accept {
                dialog.close();
                return;
            }
            if busy.get() {
                return;
            }
            let selection = selection.borrow();
            let Some((source, preview)) = selection.as_ref() else {
                return;
            };
            let Some((format, _)) = preview.formats.get(formats.selected() as usize) else {
                return;
            };
            let source = source.clone();
            let media = media::Selection {
                title: preview.title.clone(),
                format: format.clone(),
                collection: preview.collection,
            };
            let start_paused = paused.is_active();
            choose_download_folder(
                dialog.upcast_ref(),
                queue.desktop_settings().destination(false),
                glib::clone!(
                    #[weak]
                    queue,
                    #[weak]
                    dialog,
                    move |folder| {
                        let job = Job::new(&source, folder, false, false).with_media(media.clone());
                        queue.add(job, Default::default(), start_paused);
                        dialog.close();
                    }
                ),
            );
        }
    ));
    dialog.present();
}
