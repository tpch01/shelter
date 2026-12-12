use crate::{queue::Queue, vpn};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;

struct Profiles {
    ids: RefCell<Vec<Option<String>>>,
    loading: Cell<bool>,
}

pub fn show(parent: &adw::PreferencesWindow, queue: &Rc<Queue>) {
    let dialog = gtk::Dialog::builder()
        .title("VPN para torrents")
        .transient_for(parent)
        .modal(true)
        .use_header_bar(1)
        .default_width(480)
        .build();
    dialog.add_button("Cerrar", gtk::ResponseType::Close);
    dialog.connect_response(|dialog, _| dialog.close());

    let content = dialog.content_area();
    content.set_spacing(12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    let group = adw::PreferencesGroup::builder()
        .description("Selecciona un perfil de NetworkManager e indica la interfaz del túnel en Red. Shelter requiere ambos para iniciar los torrents.")
        .build();
    let selector = adw::ComboRow::builder().title("Perfil de VPN").build();
    group.add(&selector);

    let commands = adw::ActionRow::builder().title("Conexión").build();
    let connect = gtk::Button::with_label("Conectar");
    let disconnect = gtk::Button::with_label("Desconectar");
    for button in [&connect, &disconnect] {
        button.set_valign(gtk::Align::Center);
        button.set_sensitive(false);
        commands.add_suffix(button);
    }
    group.add(&commands);
    let import = adw::ActionRow::builder()
        .title("Importar perfil…")
        .subtitle("OpenVPN (.ovpn) o WireGuard (.conf)")
        .activatable(true)
        .build();
    import.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));
    group.add(&import);
    content.append(&group);

    let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
    content.append(&status);
    let profiles = Rc::new(Profiles {
        ids: RefCell::new(vec![None]),
        loading: Cell::new(false),
    });

    let refresh = Rc::new(glib::clone!(
        #[weak]
        group,
        #[weak]
        selector,
        #[weak]
        status,
        #[weak]
        queue,
        #[strong]
        profiles,
        move || {
            let profiles = profiles.clone();
            group.set_sensitive(false);
            status.set_text("Cargando perfiles…");
            glib::spawn_future_local(async move {
                match gio::spawn_blocking(vpn::profiles).await.unwrap() {
                    Ok(found) => {
                        let selected = queue
                            .network()
                            .ok()
                            .and_then(|settings| settings.torrent_vpn);
                        let mut names = vec!["Sin perfil".to_owned()];
                        let mut ids = vec![None];
                        for profile in found {
                            names.push(profile.name);
                            ids.push(Some(profile.id));
                        }
                        if !ids.contains(&selected) {
                            names.push("Perfil guardado no disponible".into());
                            ids.push(selected.clone());
                        }
                        let index = ids.iter().position(|id| id == &selected).unwrap_or(0);
                        profiles.loading.set(true);
                        *profiles.ids.borrow_mut() = ids;
                        let names: Vec<_> = names.iter().map(String::as_str).collect();
                        selector.set_model(Some(&gtk::StringList::new(&names)));
                        selector.set_selected(index as u32);
                        profiles.loading.set(false);
                        status.set_text("");
                    }
                    Err(error) => status.set_text(&error.to_string()),
                }
                group.set_sensitive(true);
            });
        }
    ));

    selector.connect_selected_notify(glib::clone!(
        #[weak]
        parent,
        #[weak]
        queue,
        #[weak]
        status,
        #[weak]
        connect,
        #[weak]
        disconnect,
        #[strong]
        profiles,
        move |row| {
            if profiles.loading.get() {
                return;
            }
            let id = profiles
                .ids
                .borrow()
                .get(row.selected() as usize)
                .cloned()
                .flatten();
            let Ok(mut settings) = queue.network() else {
                return;
            };
            if id != settings.torrent_vpn {
                let previous = settings.torrent_vpn.clone();
                settings.torrent_vpn = id.clone();
                match queue.save_network(settings) {
                    Ok(true) => parent.add_toast(adw::Toast::new(
                        "Reanuda los torrents pausados para usar el nuevo perfil.",
                    )),
                    Ok(false) => {}
                    Err(error) => {
                        status.set_text(&error.to_string());
                        let index = profiles
                            .ids
                            .borrow()
                            .iter()
                            .position(|id| id == &previous)
                            .unwrap_or_default();
                        row.set_selected(index as u32);
                        return;
                    }
                }
            }
            connect.set_sensitive(id.is_some());
            disconnect.set_sensitive(id.is_some());
        }
    ));

    for (button, connected) in [(&connect, true), (&disconnect, false)] {
        button.connect_clicked(glib::clone!(
            #[weak]
            group,
            #[weak]
            status,
            #[weak]
            queue,
            move |_| {
                let Some(id) = queue
                    .network()
                    .ok()
                    .and_then(|settings| settings.torrent_vpn)
                else {
                    return;
                };
                if !connected {
                    queue.pause_torrents();
                }
                group.set_sensitive(false);
                status.set_text(if connected {
                    "Conectando…"
                } else {
                    "Desconectando…"
                });
                glib::spawn_future_local(async move {
                    let result = gio::spawn_blocking(move || vpn::set_connected(&id, connected))
                        .await
                        .unwrap();
                    finish(
                        &status,
                        result,
                        if connected {
                            "VPN conectada en NetworkManager."
                        } else {
                            "VPN desconectada."
                        },
                    );
                    group.set_sensitive(true);
                });
            }
        ));
    }

    import.connect_activated(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        group,
        #[weak]
        status,
        #[strong]
        refresh,
        move |_| {
            let picker = gtk::FileChooserNative::new(
                Some("Importar perfil VPN"),
                Some(&dialog),
                gtk::FileChooserAction::Open,
                Some("Importar"),
                Some("Cancelar"),
            );
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Perfiles de VPN"));
            for pattern in ["*.ovpn", "*.OVPN", "*.conf", "*.CONF"] {
                filter.add_pattern(pattern);
            }
            picker.add_filter(&filter);
            picker.connect_response(glib::clone!(
                #[weak]
                group,
                #[weak]
                status,
                #[strong]
                refresh,
                move |picker, response| {
                    if response == gtk::ResponseType::Accept {
                        if let Some(path) = picker.file().and_then(|file| file.path()) {
                            let refresh = refresh.clone();
                            group.set_sensitive(false);
                            status.set_text("Importando perfil…");
                            glib::spawn_future_local(async move {
                                let result = gio::spawn_blocking(move || vpn::import(&path))
                                    .await
                                    .unwrap();
                                if result.is_ok() {
                                    refresh();
                                } else {
                                    finish(&status, result, "");
                                    group.set_sensitive(true);
                                }
                            });
                        }
                    }
                    picker.destroy();
                }
            ));
            picker.show();
        }
    ));
    // Update the command buttons even if the initial selection signal was suppressed while loading.
    let saved = queue
        .network()
        .ok()
        .is_some_and(|settings| settings.torrent_vpn.is_some());
    connect.set_sensitive(saved);
    disconnect.set_sensitive(saved);
    refresh();
    dialog.present();
}

fn finish(label: &gtk::Label, result: io::Result<()>, success: &str) {
    match result {
        Ok(()) => label.set_text(success),
        Err(error) => label.set_text(&error.to_string()),
    }
}
