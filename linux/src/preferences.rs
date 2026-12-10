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

pub fn add_page(dialog: &adw::PreferencesWindow, queue: &Rc<Queue>) {
    let page = adw::PreferencesPage::builder()
        .title("Application")
        .icon_name("preferences-system-symbolic")
        .build();
    let appearance = adw::PreferencesGroup::builder().title("Appearance").build();
    let settings = queue.desktop_settings();
    let theme = adw::ComboRow::builder()
        .title("Color scheme")
        .model(&gtk::StringList::new(&["System", "Light", "Dark"]))
        .selected(settings.appearance as u32)
        .build();
    appearance.add(&theme);
    let folders = adw::PreferencesGroup::builder().title("Folders")
        .description("Leave fields blank to use the default folder. The temporary folder must be on the destination’s filesystem.")
        .build();
    let downloads = network_dialog::browse(
        &folders,
        dialog.upcast_ref(),
        "Downloads",
        &settings.downloads,
        gtk::FileChooserAction::SelectFolder,
    );
    let torrents = network_dialog::browse(
        &folders,
        dialog.upcast_ref(),
        "Torrents",
        &settings.torrents,
        gtk::FileChooserAction::SelectFolder,
    );
    let temporary = network_dialog::browse(
        &folders,
        dialog.upcast_ref(),
        "Temporary files",
        &settings.temporary,
        gtk::FileChooserAction::SelectFolder,
    );
    let behavior = adw::PreferencesGroup::builder().title("Desktop").build();
    let notifications = toggle(
        &behavior,
        "Notify when a download finishes or fails",
        settings.notifications,
    );
    #[cfg(target_os = "linux")]
    let inhibit = toggle(
        &behavior,
        "Prevent suspension while downloading",
        settings.prevent_suspend,
    );
    #[cfg(target_os = "linux")]
    let login = toggle(&behavior, "Open Shelter at login", launch_at_login());
    let actions = adw::PreferencesGroup::new();
    let message = gtk::Label::builder().xalign(0.0).wrap(true).build();
    let save = gtk::Button::with_label("Apply");
    save.add_css_class("suggested-action");
    save.set_halign(gtk::Align::End);
    actions.add(&message);
    actions.add(&save);
    for group in [&appearance, &folders, &behavior, &actions] {
        page.add(group);
    }
    dialog.add(&page);
    add_browser_page(dialog);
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
                downloads: PathBuf::from(downloads.text().trim()),
                torrents: PathBuf::from(torrents.text().trim()),
                temporary: PathBuf::from(temporary.text().trim()),
                notifications: notifications.is_active(),
                #[cfg(target_os = "linux")]
                prevent_suspend: inhibit.is_active(),
                #[cfg(not(target_os = "linux"))]
                prevent_suspend: false,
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
            match result {
                Ok(()) => {
                    message.remove_css_class("error");
                    message.set_text("Preferences saved.");
                }
                Err(error) => {
                    message.add_css_class("error");
                    message.set_text(&error.to_string());
                }
            }
        }
    ));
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

fn add_browser_page(dialog: &adw::PreferencesWindow) {
    use shelter::browser::{Browser, PROGRAM};
    let page = adw::PreferencesPage::builder()
        .title("Browsers")
        .icon_name("web-browser-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Browser connection")
        .description(
            "Load the Shelter Downloads extension in your browser, then register its connection.",
        )
        .build();
    let feedback = gtk::Label::builder().wrap(true).xalign(0.0).build();
    for browser in [Browser::Firefox, Browser::Chromium, Browser::Chrome] {
        let row = adw::ActionRow::builder().title(browser.label()).build();
        let register = gtk::Button::with_label("Register");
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
                            .set_text(&format!("Connection registered for {}.", browser.label()));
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
