use crate::local;
use serde_json::json;
use std::io;
use std::path::{Path, PathBuf};

pub const HOST: &str = "io.github.tpch01.shelter";
pub const PROGRAM: &str = "shelter-browser";
pub const FIREFOX_ID: &str = "downloads@shelter.tpch01.github.io";
pub const CHROMIUM_ORIGIN: &str = "chrome-extension://fcjpmndediipljnjbeeefokhaingimie/";

#[derive(Clone, Copy)]
pub enum Browser {
    Firefox,
    Chromium,
    Chrome,
}

impl Browser {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "firefox" => Some(Self::Firefox),
            "chromium" => Some(Self::Chromium),
            "chrome" => Some(Self::Chrome),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chromium => "Chromium",
            Self::Chrome => "Google Chrome",
        }
    }

    pub fn install(self, executable: &Path) -> io::Result<PathBuf> {
        if !executable.is_absolute() || !executable.is_file() {
            return Err(io::Error::other(
                "Install the shelter-browser executable first",
            ));
        }
        let path = self.directory().join(format!("{HOST}.json"));
        let mut manifest = json!({
            "name": HOST,
            "description": "Send selected links to Shelter",
            "path": executable,
            "type": "stdio"
        });
        match self {
            Self::Firefox => manifest["allowed_extensions"] = json!([FIREFOX_ID]),
            Self::Chromium | Self::Chrome => manifest["allowed_origins"] = json!([CHROMIUM_ORIGIN]),
        }
        local::write_private(
            &path,
            &serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?,
        )?;
        Ok(path)
    }

    fn directory(self) -> PathBuf {
        use gtk::glib;
        #[cfg(target_os = "linux")]
        let base = match self {
            Self::Firefox => glib::home_dir().join(".mozilla/native-messaging-hosts"),
            Self::Chromium => glib::user_config_dir().join("chromium/NativeMessagingHosts"),
            Self::Chrome => glib::user_config_dir().join("google-chrome/NativeMessagingHosts"),
        };
        #[cfg(target_os = "macos")]
        let base = glib::home_dir()
            .join("Library/Application Support")
            .join(match self {
                Self::Firefox => "Mozilla/NativeMessagingHosts",
                Self::Chromium => "Chromium/NativeMessagingHosts",
                Self::Chrome => "Google/Chrome/NativeMessagingHosts",
            });
        base
    }
}
