use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    kind: String,
}

fn nmcli(args: &[&OsStr]) -> io::Result<String> {
    let output = Command::new("nmcli")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| io::Error::other(format!("NetworkManager (nmcli): {error}")))?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "NetworkManager rechazó la operación ({}).",
            output.status.code().unwrap_or_default()
        )));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

fn command(args: &[&str]) -> io::Result<String> {
    let args: Vec<_> = args.iter().map(OsStr::new).collect();
    nmcli(&args)
}

fn parse_profiles(output: &str) -> Vec<Profile> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, ':');
            let id = fields.next()?;
            let kind = fields.next()?;
            let name = fields.next()?;
            if !matches!(kind, "vpn" | "wireguard") || !gtk::glib::uuid_string_is_valid(id) {
                return None;
            }
            let mut characters = name.chars();
            let mut label = String::new();
            while let Some(character) = characters.next() {
                label.push(if character == '\\' {
                    characters.next().unwrap_or(character)
                } else {
                    character
                });
            }
            Some(Profile {
                id: id.into(),
                kind: kind.into(),
                name: label,
            })
        })
        .collect()
}

fn enumerate(active: bool) -> io::Result<Vec<Profile>> {
    let mut args = vec![
        "--wait",
        "3",
        "--terse",
        "--fields",
        "UUID,TYPE,NAME",
        "connection",
        "show",
    ];
    if active {
        args.push("--active");
    }
    command(&args).map(|output| parse_profiles(&output))
}

pub fn profiles() -> io::Result<Vec<Profile>> {
    enumerate(false)
}

pub fn import(path: &Path) -> io::Result<()> {
    let kind = match path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("ovpn") => "openvpn",
        Some("conf") => "wireguard",
        _ => return Err(io::Error::other("Selecciona un perfil .ovpn o .conf.")),
    };
    nmcli(&[
        OsStr::new("--wait"),
        OsStr::new("15"),
        OsStr::new("connection"),
        OsStr::new("import"),
        OsStr::new("type"),
        OsStr::new(kind),
        OsStr::new("file"),
        path.as_os_str(),
    ])?;
    Ok(())
}

pub fn set_connected(id: &str, connected: bool) -> io::Result<()> {
    let action = if connected { "up" } else { "down" };
    command(&["--wait", "30", "connection", action, "uuid", id])?;
    Ok(())
}

fn active_profile(id: &str) -> io::Result<Profile> {
    enumerate(true)?
        .into_iter()
        .find(|profile| profile.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| {
            io::Error::other("Conecta el perfil de VPN elegido antes de transferir torrents.")
        })
}

pub fn check_active(id: &str) -> io::Result<()> {
    active_profile(id).map(|_| ())
}

pub fn check_device(id: &str, device: &str) -> io::Result<()> {
    let profile = active_profile(id)?;
    let device_kind = command(&[
        "--wait",
        "3",
        "--get-values",
        "GENERAL.TYPE",
        "device",
        "show",
        device,
    ])?;
    let valid = match profile.kind.as_str() {
        "wireguard" => {
            let expected = command(&[
                "--wait",
                "3",
                "--get-values",
                "connection.interface-name",
                "connection",
                "show",
                "uuid",
                id,
            ])?;
            device_kind.trim() == "wireguard" && expected.trim() == device
        }
        "vpn" => device_kind.trim() == "tun",
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(io::Error::other(
            "Selecciona la interfaz del túnel de la VPN en Preferencias → Red.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_network_profiles_and_parses_escaped_names() {
        let vpn = "aa1f76bc-a105-474d-b501-889ecf79948a";
        let ethernet = "8eedcd2b-2a87-427d-82f1-2294ce0cf965";
        let output = format!(
            r"{vpn}:vpn:Trabajo\: región\\equipo
{ethernet}:ethernet:Red local
not-a-uuid:wireguard:Otro perfil"
        );
        let profiles = parse_profiles(&output);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, vpn);
        assert_eq!(profiles[0].name, r"Trabajo: región\equipo");
    }
}
