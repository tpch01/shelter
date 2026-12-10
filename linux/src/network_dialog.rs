use crate::{network, queue::Queue};
use adw::prelude::*;
use gtk::glib;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub fn show(queue: &Rc<Queue>) {
    let Some(parent) = queue.parent() else {
        return;
    };
    let dialog = adw::PreferencesWindow::builder()
        .transient_for(&parent)
        .modal(true)
        .title("Network and Torrents")
        .build();
    let page = adw::PreferencesPage::new();
    let general = adw::PreferencesGroup::builder().title("Network").build();
    let network = queue.network();
    let settings = network.as_ref().cloned().unwrap_or_default();
    let proxy = entry(&general, "HTTP proxy", &settings.proxy);
    let torrents = adw::PreferencesGroup::builder()
        .title("Torrents")
        .description(
            "An empty interface uses the system route. A port of 0 selects an available port.",
        )
        .build();
    let interface = entry(
        &torrents,
        "Network interface (e.g. wg0)",
        &settings.torrent_interface,
    );
    let port = spin(
        &torrents,
        "Incoming port",
        f64::from(settings.torrent_port),
        65_535.0,
    );
    let upload = adw::ActionRow::builder()
        .title("Allow torrent uploads")
        .build();
    let uploads = gtk::Switch::builder()
        .active(settings.torrent_uploads)
        .valign(gtk::Align::Center)
        .build();
    upload.add_suffix(&uploads);
    upload.set_activatable_widget(Some(&uploads));
    torrents.add(&upload);
    let upload_limit = spin(
        &torrents,
        "Upload limit in KiB/s (0 = unlimited)",
        f64::from(settings.torrent_upload_kib),
        1_048_576.0,
    );
    let blocklist = browse(
        &torrents,
        dialog.upcast_ref(),
        "IP blocklist file",
        &settings.blocklist,
        gtk::FileChooserAction::Open,
    );
    let watch = browse(
        &torrents,
        dialog.upcast_ref(),
        "Import folder",
        &settings.watch,
        gtk::FileChooserAction::SelectFolder,
    );
    let privacy = adw::PreferencesGroup::builder().title("Privacy").build();
    let source = adw::ActionRow::builder()
        .title("Keep original links in history")
        .subtitle("Needed to download the same item again from a completed entry.")
        .build();
    let keep_sources = gtk::Switch::builder()
        .active(!settings.omit_history_sources)
        .valign(gtk::Align::Center)
        .build();
    source.add_suffix(&keep_sources);
    source.set_activatable_widget(Some(&keep_sources));
    privacy.add(&source);
    let save_group = adw::PreferencesGroup::new();
    let feedback = gtk::Label::builder().wrap(true).xalign(0.0).build();
    if let Err(error) = network {
        feedback.set_text(&format!(
            "The saved network settings could not be read. {error}"
        ));
        feedback.add_css_class("error");
    }
    let save = gtk::Button::with_label("Apply");
    save.add_css_class("suggested-action");
    save.set_halign(gtk::Align::End);
    save_group.add(&feedback);
    save_group.add(&save);
    page.add(&general);
    page.add(&torrents);
    page.add(&privacy);
    page.add(&save_group);
    dialog.add(&page);
    save.connect_clicked(glib::clone!(
        #[weak] queue,
        move |_| {
            let settings = network::Settings {
                proxy: proxy.text().trim().to_owned(),
                torrent_interface: interface.text().trim().to_owned(),
                torrent_uploads: uploads.is_active(),
                torrent_upload_kib: upload_limit.value_as_int() as u32,
                torrent_port: port.value_as_int() as u16,
                blocklist: PathBuf::from(blocklist.text().trim()),
                watch: PathBuf::from(watch.text().trim()),
                omit_history_sources: !keep_sources.is_active(),
            };
            match queue.save_network(settings) {
                Ok(()) => {
                    feedback.remove_css_class("error");
                    feedback.set_text("Settings saved. Resume affected downloads to use the new route or torrent settings.");
                }
                Err(error) => {
                    feedback.set_text(&error.to_string());
                    feedback.add_css_class("error");
                }
            }
        }
    ));
    dialog.present();
}

fn entry(group: &adw::PreferencesGroup, title: &str, value: &str) -> adw::EntryRow {
    let row = adw::EntryRow::builder().title(title).text(value).build();
    group.add(&row);
    row
}

fn spin(group: &adw::PreferencesGroup, title: &str, value: f64, max: f64) -> gtk::SpinButton {
    let row = adw::ActionRow::builder().title(title).build();
    let input = gtk::SpinButton::with_range(0.0, max, 1.0);
    input.set_valign(gtk::Align::Center);
    input.set_value(value);
    row.add_suffix(&input);
    row.set_activatable_widget(Some(&input));
    group.add(&row);
    input
}

pub(crate) fn browse(
    group: &adw::PreferencesGroup,
    parent: &gtk::Window,
    title: &'static str,
    path: &Path,
    action: gtk::FileChooserAction,
) -> adw::EntryRow {
    let row = entry(group, title, &path.to_string_lossy());
    let button = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text(title)
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    row.add_suffix(&button);
    button.connect_clicked(glib::clone!(
        #[weak]
        parent,
        #[weak]
        row,
        move |_| {
            let chooser = gtk::FileChooserNative::new(
                Some(title),
                Some(&parent),
                action,
                Some("Select"),
                Some("Cancel"),
            );
            chooser.connect_response(glib::clone!(
                #[weak]
                row,
                move |chooser, response| {
                    if response == gtk::ResponseType::Accept {
                        if let Some(path) = chooser.file().and_then(|file| file.path()) {
                            row.set_text(&path.to_string_lossy());
                        }
                    }
                    chooser.destroy();
                }
            ));
            chooser.show();
        }
    ));
    row
}
