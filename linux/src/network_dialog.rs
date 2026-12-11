use crate::{network, queue::Queue};
use adw::prelude::*;
use gtk::glib;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub fn add_page(dialog: &adw::PreferencesWindow, queue: &Rc<Queue>) {
    let page = adw::PreferencesPage::builder()
        .title("Red y torrents")
        .icon_name("network-workgroup-symbolic")
        .build();
    let general = adw::PreferencesGroup::builder().title("Red").build();
    let network = queue.network();
    let settings = network.as_ref().cloned().unwrap_or_default();
    let proxy = entry(&general, "Proxy HTTP", &settings.proxy);
    let torrents = adw::PreferencesGroup::builder()
        .title("Torrents")
        .description(
            "Deja la interfaz vacía para usar la ruta del sistema. El puerto 0 selecciona un puerto disponible.",
        )
        .build();
    let interface = entry(
        &torrents,
        "Interfaz de red (p. ej., wg0)",
        &settings.torrent_interface,
    );
    let port = spin(
        &torrents,
        "Puerto de entrada",
        f64::from(settings.torrent_port),
        65_535.0,
    );
    let upload = adw::ActionRow::builder()
        .title("Permitir la subida en torrents")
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
        "Límite de subida en KiB/s (0 = sin límite)",
        f64::from(settings.torrent_upload_kib),
        1_048_576.0,
    );
    let blocklist = browse(
        &torrents,
        dialog.upcast_ref(),
        "Archivo de bloqueo de IP",
        &settings.blocklist,
        gtk::FileChooserAction::Open,
    );
    let watch = browse(
        &torrents,
        dialog.upcast_ref(),
        "Carpeta de importación",
        &settings.watch,
        gtk::FileChooserAction::SelectFolder,
    );
    let privacy = adw::PreferencesGroup::builder().title("Privacidad").build();
    let source = adw::ActionRow::builder()
        .title("Conservar los enlaces originales en el historial")
        .subtitle("Permite volver a descargar un elemento desde su entrada completada.")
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
        feedback.set_text(&format!("No se pudo leer la configuración de red. {error}"));
        feedback.add_css_class("error");
    }
    let save = gtk::Button::with_label("Aplicar");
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
                    feedback.set_text("Preferencias guardadas. Reanuda las descargas afectadas para aplicar los cambios de red o de torrents.");
                }
                Err(error) => {
                    feedback.set_text(&error.to_string());
                    feedback.add_css_class("error");
                }
            }
        }
    ));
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
                Some("Seleccionar"),
                Some("Cancelar"),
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
