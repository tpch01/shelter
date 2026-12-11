#[cfg(target_os = "linux")]
use crate::APP_ID;
use crate::{network_dialog, queue::Queue};
use adw::prelude::*;
use gtk::glib;
use serde::{Deserialize, Serialize};
pub use shelter::local::write_private;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub fn apply(self) {
        let scheme = match self {
            Self::System => adw::ColorScheme::Default,
            Self::Light => adw::ColorScheme::ForceLight,
            Self::Dark => adw::ColorScheme::ForceDark,
        };
        adw::StyleManager::default().set_color_scheme(scheme);
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub downloads: PathBuf,
    pub torrents: PathBuf,
    pub temporary: PathBuf,
    pub notifications: bool,
    pub prevent_suspend: bool,
}

impl Settings {
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        for folder in [&self.downloads, &self.torrents, &self.temporary] {
            if !folder.as_os_str().is_empty() && (!folder.is_absolute() || !folder.is_dir()) {
                return Err(io::Error::other("Choose an existing local folder"));
            }
        }
        write_private(path, &serde_json::to_vec(self).map_err(io::Error::other)?)
    }

    pub fn destination(&self, torrent: bool) -> PathBuf {
        if torrent && !self.torrents.as_os_str().is_empty() {
            self.torrents.clone()
        } else if !self.downloads.as_os_str().is_empty() {
            self.downloads.clone()
        } else {
            glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(glib::home_dir)
        }
    }
}

#[cfg(target_os = "linux")]
pub fn launch_at_login() -> bool {
    autostart_path().is_file()
}

#[cfg(target_os = "linux")]
fn autostart_path() -> PathBuf {
    glib::user_config_dir()
        .join("autostart")
        .join(format!("{APP_ID}.desktop"))
}

#[cfg(target_os = "linux")]
pub fn set_launch_at_login(enabled: bool) -> io::Result<()> {
    let path = autostart_path();
    if enabled {
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_str()
            .ok_or_else(|| io::Error::other("Invalid launcher path"))?;
        if executable.contains(['\n', '\r']) {
            return Err(io::Error::other("Invalid launcher path"));
        }
        // Escape each reserved character for the quoted Exec argument, then for the desktop file.
        let executable = escape_exec(executable);
        write_private(&path, format!("[Desktop Entry]\nType=Application\nName=Shelter\nExec=\"{executable}\"\nIcon={APP_ID}\nTerminal=false\n").as_bytes())
    } else {
        match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(target_os = "linux")]
fn escape_exec(path: &str) -> String {
    let mut escaped = String::new();
    for character in path.chars() {
        match character {
            '%' => escaped.push('%'),
            '\\' => escaped.push_str("\\\\\\"),
            '"' | '`' | '$' => escaped.push_str("\\\\"),
            _ => {}
        }
        escaped.push(character);
    }
    escaped
}

pub fn add_general_page(dialog: &adw::PreferencesWindow, queue: &Rc<Queue>) {
    let page = adw::PreferencesPage::builder()
        .title("General")
        .icon_name("preferences-system-symbolic")
        .build();
    let appearance = adw::PreferencesGroup::builder().title("Apariencia").build();
    let settings = queue.desktop_settings();
    let theme = adw::ComboRow::builder()
        .title("Tema")
        .model(&gtk::StringList::new(&["Del sistema", "Claro", "Oscuro"]))
        .selected(settings.appearance as u32)
        .build();
    appearance.add(&theme);
    let behavior = adw::PreferencesGroup::builder().title("Escritorio").build();
    let notifications = toggle(
        &behavior,
        "Avisar al completar o fallar una descarga",
        settings.notifications,
    );
    #[cfg(target_os = "linux")]
    let inhibit = toggle(
        &behavior,
        "Evitar la suspensión durante las descargas",
        settings.prevent_suspend,
    );
    #[cfg(target_os = "linux")]
    let login = toggle(
        &behavior,
        "Abrir Shelter al iniciar sesión",
        launch_at_login(),
    );
    let (save, message) = apply_controls(&behavior, "Aplicar ajustes generales");
    page.add(&appearance);
    page.add(&behavior);
    dialog.add(&page);
    save.connect_clicked(glib::clone!(
        #[weak]
        queue,
        move |_| {
            let settings = Settings {
                appearance: match theme.selected() {
                    1 => Appearance::Light,
                    2 => Appearance::Dark,
                    _ => Appearance::System,
                },
                notifications: notifications.is_active(),
                #[cfg(target_os = "linux")]
                prevent_suspend: inhibit.is_active(),
                ..queue.desktop_settings()
            };
            let result = queue.save_desktop_settings(settings);
            #[cfg(target_os = "linux")]
            let result = result.and_then(|()| {
                if launch_at_login() == login.is_active() {
                    Ok(())
                } else {
                    set_launch_at_login(login.is_active())
                }
            });
            show_save_result(&message, result);
        }
    ));
}

pub fn add_folders(
    dialog: &adw::PreferencesWindow,
    page: &adw::PreferencesPage,
    queue: &Rc<Queue>,
) {
    let settings = queue.desktop_settings();
    let folders = adw::PreferencesGroup::builder().title("Carpetas")
        .description("Deja los campos vacíos para usar las carpetas predeterminadas. La carpeta temporal debe estar en el mismo sistema de archivos que el destino.")
        .build();
    let downloads = network_dialog::browse(
        &folders,
        dialog.upcast_ref(),
        "Carpeta de descargas",
        &settings.downloads,
        gtk::FileChooserAction::SelectFolder,
    );
    let torrents = network_dialog::browse(
        &folders,
        dialog.upcast_ref(),
        "Carpeta de torrents",
        &settings.torrents,
        gtk::FileChooserAction::SelectFolder,
    );
    let temporary = network_dialog::browse(
        &folders,
        dialog.upcast_ref(),
        "Carpeta temporal",
        &settings.temporary,
        gtk::FileChooserAction::SelectFolder,
    );
    let (save, message) = apply_controls(&folders, "Aplicar carpetas");
    page.add(&folders);
    save.connect_clicked(glib::clone!(
        #[weak]
        queue,
        move |_| {
            let settings = Settings {
                downloads: PathBuf::from(downloads.text().trim()),
                torrents: PathBuf::from(torrents.text().trim()),
                temporary: PathBuf::from(temporary.text().trim()),
                ..queue.desktop_settings()
            };
            show_save_result(&message, queue.save_desktop_settings(settings));
        }
    ));
}

fn apply_controls(group: &adw::PreferencesGroup, label: &str) -> (gtk::Button, gtk::Label) {
    let message = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    let save = gtk::Button::with_label(label);
    save.add_css_class("suggested-action");
    save.set_halign(gtk::Align::End);
    group.add(&message);
    group.add(&save);
    (save, message)
}

fn show_save_result(label: &gtk::Label, result: io::Result<()>) {
    match result {
        Ok(()) => {
            label.remove_css_class("error");
            label.set_text("Preferencias guardadas.");
        }
        Err(error) => {
            label.add_css_class("error");
            label.set_text(&error.to_string());
        }
    }
    label.set_visible(true);
}

fn toggle(group: &adw::PreferencesGroup, title: &str, active: bool) -> gtk::Switch {
    let row = adw::ActionRow::builder().title(title).build();
    let toggle = gtk::Switch::builder()
        .active(active)
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&toggle);
    row.set_activatable_widget(Some(&toggle));
    group.add(&row);
    toggle
}

pub fn add_browser_page(dialog: &adw::PreferencesWindow) {
    use shelter::browser::{Browser, PROGRAM};
    let page = adw::PreferencesPage::builder()
        .title("Integraciones")
        .icon_name("web-browser-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Navegadores")
        .description("Carga la extensión Shelter Downloads en el navegador y registra su conexión.")
        .build();
    let feedback = gtk::Label::builder().wrap(true).xalign(0.0).build();
    for browser in [Browser::Firefox, Browser::Chromium, Browser::Chrome] {
        let row = adw::ActionRow::builder().title(browser.label()).build();
        let register = gtk::Button::with_label("Registrar");
        register.set_valign(gtk::Align::Center);
        row.add_suffix(&register);
        row.set_activatable_widget(Some(&register));
        group.add(&row);
        register.connect_clicked(glib::clone!(
            #[weak]
            feedback,
            move |_| {
                let result = shelter::local::current_executable_sibling(PROGRAM)
                    .and_then(|path| browser.install(&path));
                match result {
                    Ok(_) => {
                        feedback.remove_css_class("error");
                        feedback
                            .set_text(&format!("Conexión registrada para {}.", browser.label()));
                    }
                    Err(error) => {
                        feedback.add_css_class("error");
                        feedback.set_text(&error.to_string());
                    }
                }
            }
        ));
    }
    group.add(&feedback);
    page.add(&group);
    dialog.add(&page);
}
