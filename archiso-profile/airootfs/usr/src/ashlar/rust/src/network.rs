//! Whether the tablet is online

use std::process::Command;

pub enum Network {
    Wifi(String),
    Wired,
    Offline,
}

/// Asks NetworkManager, which can take seconds. Not for the thread that draws.
pub fn network() -> Network {
    let output = Command::new("nmcli").args(["-t", "-f", "TYPE,STATE,CONNECTION", "device"]).output();
    read(&output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default())
}

fn read(devices: &str) -> Network {
    let mut found = Network::Offline;
    for device in devices.lines() {
        match device.splitn(3, ':').collect::<Vec<_>>()[..] {
            ["wifi", state, name] if state.starts_with("connected") => return Network::Wifi(name.replace("\\:", ":")),
            ["ethernet", state, _] if state.starts_with("connected") => found = Network::Wired,
            _ => {}
        }
    }
    found
}

impl Network {
    pub fn icon(&self) -> &'static str {
        match self {
            Network::Wifi(_) => "network-wireless-signal-excellent-symbolic",
            Network::Wired => "network-wired-symbolic",
            Network::Offline => "network-wireless-offline-symbolic",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_wifi() {
        let wifi = read("ethernet:connected:Wired 1\nwifi:connected:Caf\\:e\nloopback:connected (externally):lo\n");
        assert!(matches!(wifi, Network::Wifi(name) if name == "Caf:e"));
        assert!(matches!(read("wifi:disconnected:\nethernet:connected:x"), Network::Wired));
        assert!(matches!(read(""), Network::Offline));
    }
}
