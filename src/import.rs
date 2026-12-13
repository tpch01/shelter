use crate::{choose_download_folder, queue::Queue, report_error, torrent, torrent_dialog, ui};
use adw::prelude::*;
use gtk::{gio, glib};
use shelter::local::{Add, Kind};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::rc::Rc;
use url::Url;

const MAX_IMPORT: u64 = 1024 * 1024;

pub fn open(queue: &Rc<Queue>, uri: &str) {
    let Ok(url) = Url::parse(uri) else {
        return;
    };
    if is_torrent(&url) {
        torrent_dialog::show(queue, Some(uri));
        return;
    }
    let result = if url.scheme() == "shelter" {
        app_links(&url)
    } else if matches!(url.scheme(), "http" | "https") {
        Ok(vec![url])
    } else {
        return;
    };
    match result {
        Ok(links) => show(queue, &join(&links)),
        Err(error) => {
            if let Some(parent) = queue.parent() {
                report_error(&parent, "Could not open the Shelter link", &error);
            }
        }
    }
}

pub fn show(queue: &Rc<Queue>, initial: &str) {
    let Some(parent) = queue.parent() else {
        return;
    };
    let dialog = gtk::Dialog::builder()
        .title("Import Downloads")
        .modal(true)
        .transient_for(&parent)
        .default_width(570)
        .default_height(340)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    let accept = dialog.add_button("Choose Folder…", gtk::ResponseType::Accept);
    accept.add_css_class("suggested-action");
    let content = dialog.content_area();
    content.set_spacing(8);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_bottom(18);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let paste = gtk::Button::with_label("Paste Links");
    let open = gtk::Button::with_label("Import Text File…");
    actions.append(&paste);
    actions.append(&open);
    content.append(&actions);
    let view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .monospace(true)
        .top_margin(6)
        .left_margin(6)
        .right_margin(6)
        .bottom_margin(6)
        .build();
    ui::accessible_label(&view, "Download links, one per line");
    let buffer = view.buffer();
    buffer.set_text(initial);
    let scroller = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .min_content_height(150)
        .has_frame(true)
        .child(&view)
        .build();
    content.append(&scroller);
    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    content.append(&status);
    let paused = gtk::CheckButton::with_label("Add paused");
    paused.set_active(!queue.starts_automatically());
    content.append(&paused);
    let update = glib::clone!(
        #[weak]
        accept,
        #[weak]
        status,
        move |buffer: &gtk::TextBuffer| {
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            match parse(&text) {
                Ok(links) if !links.is_empty() => {
                    accept.set_sensitive(true);
                    status.set_text(&format!("{} links ready to import", links.len()));
                }
                Ok(_) => {
                    accept.set_sensitive(false);
                    status.set_text("Paste links or import them from a text file.");
                }
                Err(error) => {
                    accept.set_sensitive(false);
                    status.set_text(&error);
                }
            }
        }
    );
    update(&buffer);
    buffer.connect_changed(update);
    paste.connect_clicked(glib::clone!(
        #[weak]
        buffer,
        #[weak]
        status,
        move |button| {
            button.clipboard().read_text_async(
                gio::Cancellable::NONE,
                glib::clone!(
                    #[weak]
                    buffer,
                    #[weak]
                    status,
                    move |result| match result {
                        Ok(Some(text)) => buffer.set_text(&text),
                        Ok(None) => status.set_text("The clipboard has no text."),
                        Err(_) => status.set_text("Could not read the clipboard."),
                    }
                ),
            );
        }
    ));
    open.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        buffer,
        #[weak]
        status,
        move |_| {
            let chooser = gtk::FileChooserNative::new(
                Some("Import Download Links"),
                Some(&dialog),
                gtk::FileChooserAction::Open,
                Some("Import"),
                Some("Cancel"),
            );
            chooser.connect_response(glib::clone!(
                #[weak]
                buffer,
                #[weak]
                status,
                move |chooser, response| {
                    if response == gtk::ResponseType::Accept {
                        let result = chooser
                            .file()
                            .and_then(|file| file.path())
                            .ok_or_else(|| io::Error::other("Choose a local text file"))
                            .and_then(|path| read_links_file(&path));
                        match result {
                            Ok(text) => buffer.set_text(&text),
                            Err(error) => status.set_text(&error.to_string()),
                        }
                    }
                    chooser.destroy();
                }
            ));
            chooser.show();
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
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            let Ok(links) = parse(&text) else {
                return;
            };
            if links.is_empty() {
                return;
            }
            let folder = queue
                .desktop_settings()
                .destination(links.iter().all(is_torrent));
            let start_paused = paused.is_active();
            choose_download_folder(
                dialog.upcast_ref(),
                folder,
                glib::clone!(
                    #[weak]
                    dialog,
                    #[weak]
                    queue,
                    #[weak]
                    buffer,
                    #[weak]
                    status,
                    move |folder| {
                        let mut failures = Vec::new();
                        let mut last_error = String::new();
                        for source in &links {
                            let result = queue.add_for_client(Add {
                                source: source.as_str().into(),
                                destination: Some(folder.clone()),
                                kind: Kind::Auto,
                                paused: Some(start_paused),
                                ..Default::default()
                            });
                            if let Err(error) = result {
                                failures.push(source.clone());
                                last_error = error;
                            }
                        }
                        if failures.is_empty() {
                            dialog.close();
                        } else {
                            buffer.set_text(&join(&failures));
                            status.set_text(&format!(
                                "{} added. {} could not be added. {last_error}",
                                links.len() - failures.len(),
                                failures.len()
                            ));
                        }
                    }
                ),
            );
        }
    ));
    dialog.present();
}

fn read_links_file(path: &Path) -> io::Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Choose a regular text file"));
    }
    let mut input = String::new();
    file.take(MAX_IMPORT + 1).read_to_string(&mut input)?;
    if input.len() as u64 > MAX_IMPORT {
        return Err(io::Error::other("The link file exceeds 1 MiB"));
    }
    Ok(input)
}

fn join(links: &[Url]) -> String {
    links.iter().map(Url::as_str).collect::<Vec<_>>().join("\n")
}

pub(crate) fn is_torrent(url: &Url) -> bool {
    torrent::is_magnet(url)
        || (matches!(url.scheme(), "file" | "http" | "https")
            && url.path().to_ascii_lowercase().ends_with(".torrent"))
}

fn web_or_magnet(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    (torrent::is_magnet(&url)
        || (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()))
    .then_some(url)
}

fn app_links(url: &Url) -> Result<Vec<Url>, String> {
    if url.host_str() != Some("add") || !matches!(url.path(), "" | "/") {
        return Err("Expected shelter://add with a download link".into());
    }
    let links = url
        .query_pairs()
        .filter(|(name, _)| name == "url")
        .map(|(_, value)| {
            web_or_magnet(&value)
                .ok_or_else(|| "The Shelter link contains an unsupported URL".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    if links.is_empty() {
        return Err("The Shelter link contains no download URL".into());
    }
    parse(&join(&links))
}

fn parse(text: &str) -> Result<Vec<Url>, String> {
    let (links, invalid) = parse_batch(text)?;
    if let Some(line) = invalid.first() {
        return Err(format!("Line {line} contains an invalid download URL."));
    }
    Ok(links)
}

pub(crate) fn parse_batch(text: &str) -> Result<(Vec<Url>, Vec<usize>), String> {
    if text.len() as u64 > MAX_IMPORT {
        return Err("The link list exceeds 1 MiB.".into());
    }
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    let mut invalid = Vec::new();
    for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        for token in line.split_whitespace() {
            let Some(url) = web_or_magnet(token) else {
                invalid.push(index + 1);
                continue;
            };
            if seen.insert(url.clone()) {
                if links.len() >= 500 {
                    return Err("Import up to 500 links at a time.".into());
                }
                links.push(url);
            }
        }
    }
    Ok((links, invalid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unique_links_and_leaves_fragments_intact() {
        let list = parse("\u{feff}# List\r\nhttps://example.test/a#part https://example.test/b\nhttps://example.test/a#part").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].fragment(), Some("part"));
        assert!(parse("https://example.test/a\nfile:///tmp/example.torrent")
            .unwrap_err()
            .contains("Line 2"));
    }

    #[test]
    fn extracts_encoded_links_from_app_urls() {
        let url =
            Url::parse("shelter://add?url=https%3A%2F%2Fexample.test%2Fa%3Fx%3D1%26y%3D2").unwrap();
        assert_eq!(app_links(&url).unwrap()[0].query(), Some("x=1&y=2"));
        assert!(
            app_links(&Url::parse("shelter://add?url=file%3A%2F%2F%2Ftmp%2Fa").unwrap()).is_err()
        );
    }
}
