use crate::{network, preferences, queue::Queue};
use adw::prelude::*;
use gtk::glib;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub fn add_page(dialog: &adw::PreferencesWindow, queue: &Rc<Queue>) {
    let page = adw::PreferencesPage::builder()
        .title("Red")
        .icon_name("network-workgroup-symbolic")
        .build();
    dialog.add(&page);
    let settings = match queue.network() {
        Ok(settings) => settings,
        Err(error) => {
            let group = adw::PreferencesGroup::builder()
                .title("No se pudo leer la configuración de red")
                .description(error.to_string())
                .build();
            page.add(&group);
            return;
        }
    };
    let general = adw::PreferencesGroup::builder()
        .title("Red")
        .description("Cambiar los ajustes de conexión pausa las descargas afectadas.")
        .build();
    let proxy = entry(&general, "Proxy HTTP o SOCKS5", &settings.proxy);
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
    let uploads = adw::SwitchRow::builder()
        .title("Permitir la subida en torrents")
        .active(settings.torrent_uploads)
        .build();
    torrents.add(&uploads);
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
    if cfg!(target_os = "linux") {
        let vpn = adw::ActionRow::builder()
            .title("VPN para torrents…")
            .activatable(true)
            .build();
        vpn.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        vpn.connect_activated(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            move |_| {
                crate::vpn_dialog::show(&dialog, &queue);
            }
        ));
        torrents.add(&vpn);
    }
    let privacy = adw::PreferencesGroup::builder().title("Privacidad").build();
    let keep_sources = adw::SwitchRow::builder()
        .title("Conservar los enlaces originales en el historial")
        .subtitle("Permite volver a descargar un elemento desde su entrada completada.")
        .active(!settings.omit_history_sources)
        .build();
    privacy.add(&keep_sources);
    page.add(&general);
    page.add(&torrents);
    page.add(&privacy);

    type TextSetter = fn(&mut network::Settings, &str);
    let texts: [(_, TextSetter); 4] = [
        (proxy, |settings, text| settings.proxy = text.to_owned()),
        (interface, |settings, text| {
            settings.torrent_interface = text.to_owned()
        }),
        (blocklist, |settings, text| {
            settings.blocklist = PathBuf::from(text)
        }),
        (watch, |settings, text| settings.watch = PathBuf::from(text)),
    ];
    for (row, set) in texts {
        let queue = queue.clone();
        preferences::save_text(&row, dialog, move |dialog, text| {
            let mut settings = queue.network()?;
            set(&mut settings, text);
            save(dialog, &queue, settings)
        });
    }
    port.connect_value_notify(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        queue,
        move |row| {
            let value = row.value() as u16;
            let saved = save_value(&dialog, &queue, value, |settings| {
                &mut settings.torrent_port
            });
            row.set_value(f64::from(saved));
        }
    ));
    upload_limit.connect_value_notify(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        queue,
        move |row| {
            let value = row.value() as u32;
            let saved = save_value(&dialog, &queue, value, |settings| {
                &mut settings.torrent_upload_kib
            });
            row.set_value(f64::from(saved));
        }
    ));
    uploads.connect_active_notify(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        queue,
        move |row| {
            let saved = save_value(&dialog, &queue, row.is_active(), |settings| {
                &mut settings.torrent_uploads
            });
            row.set_active(saved);
        }
    ));
    keep_sources.connect_active_notify(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        queue,
        move |row| {
            let omitted = save_value(&dialog, &queue, !row.is_active(), |settings| {
                &mut settings.omit_history_sources
            });
            row.set_active(!omitted);
        }
    ));
}

fn save_value<T: Copy + PartialEq>(
    dialog: &adw::PreferencesWindow,
    queue: &Rc<Queue>,
    value: T,
    field: impl Fn(&mut network::Settings) -> &mut T,
) -> T {
    let mut settings = queue
        .network()
        .expect("network preferences are loaded before editing");
    let previous = *field(&mut settings);
    if value != previous {
        *field(&mut settings) = value;
        if let Err(error) = save(dialog, queue, settings) {
            preferences::save_error(dialog, &error);
            return previous;
        }
    }
    value
}

fn save(
    dialog: &adw::PreferencesWindow,
    queue: &Rc<Queue>,
    settings: network::Settings,
) -> io::Result<()> {
    if queue.save_network(settings)? {
        dialog.add_toast(adw::Toast::new(
            "Reanuda las descargas pausadas para usar los nuevos ajustes.",
        ));
    }
    Ok(())
}

fn entry(group: &adw::PreferencesGroup, title: &str, value: &str) -> adw::EntryRow {
    let row = adw::EntryRow::builder().title(title).text(value).build();
    group.add(&row);
    row
}

fn spin(group: &adw::PreferencesGroup, title: &str, value: f64, max: f64) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(0.0, max, 1.0);
    row.set_title(title);
    row.set_numeric(true);
    row.set_value(value);
    group.add(&row);
    row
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
        .icon_name(if action == gtk::FileChooserAction::SelectFolder {
            "folder-symbolic"
        } else {
            "document-open-symbolic"
        })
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
                            row.emit_by_name::<()>("entry-activated", &[]);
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
