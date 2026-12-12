#[cfg(target_os = "linux")]
use crate::APP_ID;
use crate::{network_dialog, queue::Queue};
use adw::prelude::*;
use gtk::glib;
use serde::{Deserialize, Serialize};
pub use shelter::local::write_private;
use std::cell::RefCell;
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

    pub fn save(&self, path: &Path, previous: &Self) -> io::Result<()> {
        for (folder, old) in [
            (&self.downloads, &previous.downloads),
            (&self.torrents, &previous.torrents),
            (&self.temporary, &previous.temporary),
        ] {
            if folder != old
                && !folder.as_os_str().is_empty()
                && (!folder.is_absolute() || !folder.is_dir())
            {
                return Err(io::Error::other("Elige una carpeta local existente."));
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
        .icon_name("emblem-system-symbolic")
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
    desktop_switch(
        dialog,
        &behavior,
        queue,
        "Avisar al completar o fallar una descarga",
        |settings| &mut settings.notifications,
    );
    #[cfg(target_os = "linux")]
    desktop_switch(
        dialog,
        &behavior,
        queue,
        "Evitar la suspensión durante las descargas",
        |settings| &mut settings.prevent_suspend,
    );
    #[cfg(target_os = "linux")]
    {
        let login = adw::SwitchRow::builder()
            .title("Abrir Shelter al iniciar sesión")
            .active(launch_at_login())
            .build();
        behavior.add(&login);
        login.connect_active_notify(glib::clone!(
            #[weak]
            dialog,
            move |row| {
                let previous = launch_at_login();
                if row.is_active() != previous {
                    if let Err(error) = set_launch_at_login(row.is_active()) {
                        save_error(&dialog, &error);
                        row.set_active(previous);
                    }
                }
            }
        ));
    }
    page.add(&appearance);
    page.add(&behavior);
    dialog.add(&page);

    theme.connect_selected_notify(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        queue,
        move |row| {
            let mut settings = queue.desktop_settings();
            let previous = settings.appearance as u32;
            if row.selected() == previous {
                return;
            }
            settings.appearance = match row.selected() {
                1 => Appearance::Light,
                2 => Appearance::Dark,
                _ => Appearance::System,
            };
            if let Err(error) = queue.save_desktop_settings(settings) {
                save_error(&dialog, &error);
                row.set_selected(previous);
            }
        }
    ));
}

fn desktop_switch(
    dialog: &adw::PreferencesWindow,
    group: &adw::PreferencesGroup,
    queue: &Rc<Queue>,
    title: &str,
    field: fn(&mut Settings) -> &mut bool,
) {
    let row = adw::SwitchRow::builder()
        .title(title)
        .active(*field(&mut queue.desktop_settings()))
        .build();
    group.add(&row);
    row.connect_active_notify(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        queue,
        move |row| {
            let mut settings = queue.desktop_settings();
            let previous = *field(&mut settings);
            if row.is_active() == previous {
                return;
            }
            *field(&mut settings) = row.is_active();
            if let Err(error) = queue.save_desktop_settings(settings) {
                save_error(&dialog, &error);
                row.set_active(previous);
            }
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
    type FolderField = fn(&mut Settings) -> &mut PathBuf;
    let fields: [(_, FolderField); 3] = [
        (downloads, |settings| &mut settings.downloads),
        (torrents, |settings| &mut settings.torrents),
        (temporary, |settings| &mut settings.temporary),
    ];
    for (row, field) in fields {
        let queue = queue.clone();
        save_text(&row, dialog, move |_, text| {
            let mut settings = queue.desktop_settings();
            *field(&mut settings) = PathBuf::from(text);
            queue.save_desktop_settings(settings)
        });
    }
    page.add(&folders);
}

pub(crate) fn save_text(
    row: &adw::EntryRow,
    dialog: &adw::PreferencesWindow,
    save: impl Fn(&adw::PreferencesWindow, &str) -> io::Result<()> + 'static,
) {
    let saved = RefCell::new(row.text().trim().to_owned());
    let commit = Rc::new(glib::clone!(
        #[weak]
        dialog,
        move |row: &adw::EntryRow| {
            let text = row.text();
            let text = text.trim();
            if saved.borrow().as_str() == text {
                return;
            }
            match save(&dialog, text) {
                Ok(()) => {
                    saved.replace(text.to_owned());
                    row.remove_css_class("error");
                    row.set_tooltip_text(None);
                }
                Err(error) => {
                    row.add_css_class("error");
                    row.set_tooltip_text(Some(&error.to_string()));
                    save_error(&dialog, &error);
                }
            }
        }
    ));
    let commit_on_enter = commit.clone();
    row.connect_entry_activated(move |row| commit_on_enter(row));
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(glib::clone!(
        #[weak]
        row,
        move |_| {
            if !row.has_css_class("error") {
                commit(&row);
            }
        }
    ));
    row.add_controller(focus);
    row.connect_changed(|row| {
        row.remove_css_class("error");
        row.set_tooltip_text(None);
    });
}

pub(crate) fn save_error(dialog: &adw::PreferencesWindow, error: &io::Error) {
    dialog.add_toast(adw::Toast::new(&format!(
        "No se pudo guardar el ajuste. {error}"
    )));
}

pub fn add_browser_page(dialog: &adw::PreferencesWindow) {
    use shelter::browser::{Browser, PROGRAM};
    let page = adw::PreferencesPage::builder()
        .title("Navegadores")
        .icon_name("application-x-executable-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Navegadores")
        .description("Carga la extensión Shelter Downloads en el navegador y registra su conexión.")
        .build();
    for browser in [Browser::Firefox, Browser::Chromium, Browser::Chrome] {
        let row = adw::ActionRow::builder().title(browser.label()).build();
        let register = gtk::Button::with_label("Registrar");
        register.set_valign(gtk::Align::Center);
        row.add_suffix(&register);
        row.set_activatable_widget(Some(&register));
        group.add(&row);
        register.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            move |_| {
                let result = shelter::local::current_executable_sibling(PROGRAM)
                    .and_then(|path| browser.install(&path));
                let message = match result {
                    Ok(_) => format!("Conexión registrada para {}.", browser.label()),
                    Err(error) => format!("No se pudo registrar {}. {error}", browser.label()),
                };
                dialog.add_toast(adw::Toast::new(&message));
            }
        ));
    }
    page.add(&group);
    dialog.add(&page);
}
