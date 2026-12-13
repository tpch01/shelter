use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub proxy: String,
    pub torrent_interface: String,
    pub torrent_vpn: Option<String>,
    pub torrent_uploads: bool,
    pub torrent_upload_kib: u32,
    pub torrent_port: u16,
    pub blocklist: PathBuf,
    pub watch: PathBuf,
    pub omit_history_sources: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            proxy: String::new(),
            torrent_interface: String::new(),
            torrent_vpn: None,
            torrent_uploads: true,
            torrent_upload_kib: 0,
            torrent_port: 0,
            blocklist: PathBuf::new(),
            watch: PathBuf::new(),
            omit_history_sources: false,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(data) => serde_json::from_slice(&data).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path, previous: Option<&Self>) -> io::Result<()> {
        self.proxy_url()?;
        if let Some(profile) = &self.torrent_vpn {
            if !gtk::glib::uuid_string_is_valid(profile) {
                return Err(io::Error::other(
                    "El perfil VPN debe identificarse por su UUID.",
                ));
            }
        } else if !self.torrent_interface.is_empty()
            && previous.is_none_or(|previous| previous.torrent_interface != self.torrent_interface)
        {
            interface_addresses(&self.torrent_interface)?;
        }
        if !self.blocklist.as_os_str().is_empty() {
            if !self.blocklist.is_absolute() {
                return Err(io::Error::other("Choose the full path to the IP blocklist"));
            }
            read_blocklist(&self.blocklist)?;
        }
        if !self.watch.as_os_str().is_empty() && !(self.watch.is_absolute() && self.watch.is_dir())
        {
            return Err(io::Error::other("Choose an existing torrent import folder"));
        }
        let parent = path.parent().expect("settings directory");
        fs::create_dir_all(parent)?;
        let temporary = path.with_extension("tmp");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, self).map_err(io::Error::other)?;
        file.sync_all()?;
        fs::rename(temporary, path)?;
        File::open(parent)?.sync_all()
    }

    pub fn proxy_url(&self) -> io::Result<Option<Url>> {
        if self.proxy.is_empty() {
            return Ok(None);
        }
        let invalid = || {
            io::Error::other("Enter an HTTP or SOCKS5 proxy address without credentials, for example socks5://127.0.0.1:1080")
        };
        let url = Url::parse(&self.proxy).map_err(|_| invalid())?;
        if !matches!(url.scheme(), "http" | "socks5")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || !matches!(url.path(), "" | "/")
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        Ok(Some(url))
    }
}

pub fn read_blocklist(path: &Path) -> io::Result<Vec<String>> {
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let mut text = String::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("The IP blocklist exceeds 16 MiB"));
    }
    let mut rules = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let rule = line.split('#').next().unwrap().trim();
        if rule.is_empty() {
            continue;
        }
        let (address, prefix) = rule
            .split_once('/')
            .map_or((rule, None), |(address, prefix)| (address, Some(prefix)));
        let address = address.parse::<IpAddr>();
        if !address.is_ok_and(|address| {
            prefix.is_none_or(|prefix| {
                prefix
                    .parse::<u8>()
                    .is_ok_and(|prefix| prefix <= if address.is_ipv4() { 32 } else { 128 })
            })
        }) {
            return Err(io::Error::other(format!(
                "Invalid IP or CIDR rule on line {}",
                index + 1
            )));
        }
        rules.push(rule.to_owned());
    }
    if rules.is_empty() {
        return Err(io::Error::other("The IP blocklist has no rules"));
    }
    Ok(rules)
}

pub fn interface_addresses(name: &str) -> io::Result<Vec<IpAddr>> {
    let name_c = CString::new(name)?;
    let mut list = std::ptr::null_mut();
    // getifaddrs provides a linked list valid until freeifaddrs is called.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut current = list;
    let mut addresses = Vec::new();
    while !current.is_null() {
        let interface = unsafe { &*current };
        if unsafe { CStr::from_ptr(interface.ifa_name) } == name_c.as_c_str()
            && interface.ifa_flags & libc::IFF_UP as u32 != 0
            && !interface.ifa_addr.is_null()
        {
            match unsafe { (*interface.ifa_addr).sa_family } as libc::c_int {
                libc::AF_INET => {
                    let address = unsafe { &*interface.ifa_addr.cast::<libc::sockaddr_in>() };
                    addresses.push(IpAddr::from(address.sin_addr.s_addr.to_ne_bytes()));
                }
                libc::AF_INET6 => {
                    let address = unsafe { &*interface.ifa_addr.cast::<libc::sockaddr_in6>() };
                    addresses.push(IpAddr::from(address.sin6_addr.s6_addr));
                }
                _ => {}
            }
        }
        current = interface.ifa_next;
    }
    unsafe { libc::freeifaddrs(list) };
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.is_empty() {
        return Err(io::Error::other(format!(
            "Network interface {name} is unavailable"
        )));
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enables_uploads_by_default_but_preserves_explicit_preferences() {
        assert!(Settings::default().torrent_uploads);
        let legacy: Settings = serde_json::from_str("{}").unwrap();
        assert!(legacy.torrent_uploads);
        let saved: Settings = serde_json::from_str(r#"{"torrent_uploads":false}"#).unwrap();
        assert!(!saved.torrent_uploads);
    }

    #[test]
    fn an_unavailable_interface_never_falls_back_to_the_default_route() {
        assert!(interface_addresses("shelter-test-missing").is_err());
        #[cfg(target_os = "linux")]
        let loopback = "lo";
        #[cfg(target_os = "macos")]
        let loopback = "lo0";
        assert!(interface_addresses(loopback)
            .unwrap()
            .contains(&IpAddr::from([127, 0, 0, 1])));
    }

    #[test]
    fn rejects_credentials_and_paths_in_proxy_preferences() {
        let mut settings = Settings {
            proxy: "http://example.test:8080".into(),
            ..Default::default()
        };
        assert!(settings.proxy_url().unwrap().is_some());
        settings.proxy = "socks5://127.0.0.1:1080".into();
        assert!(settings.proxy_url().unwrap().is_some());
        for value in [
            "http://user:secret@example.test",
            "http://example.test/a",
            "socks5://user:secret@example.test:1080",
        ] {
            settings.proxy = value.into();
            assert!(settings.proxy_url().is_err());
        }
    }
}
