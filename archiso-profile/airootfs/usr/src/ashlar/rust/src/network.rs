//! Whether the tablet is online, and the Wi-Fi networks around it

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, thread};

pub enum Network {
    Wifi(String),
    Wired,
    Offline,
}

/// Asks NetworkManager, which can take seconds. Not for the thread that draws.
pub fn network() -> Network {
    read(&nmcli(5, &["-t", "-f", "TYPE,STATE,CONNECTION", "device"]).unwrap_or_default())
}

fn read(devices: &str) -> Network {
    let mut found = Network::Offline;
    for device in devices.lines() {
        match &fields(device)[..] {
            [kind, state, name] if kind == "wifi" && state.starts_with("connected") => return Network::Wifi(name.clone()),
            [kind, state, _] if kind == "ethernet" && state.starts_with("connected") => found = Network::Wired,
            _ => {}
        }
    }
    found
}

/// Whether each network device is up. Another answer means that it is time to ask NetworkManager again.
pub fn links() -> String {
    let devices = fs::read_dir("/sys/class/net").into_iter().flatten().flatten();
    let mut links: Vec<_> = devices
        .map(|device| format!("{:?} {}", device.file_name(), fs::read_to_string(device.path().join("operstate")).unwrap_or_default()))
        .collect();
    links.sort();
    links.concat()
}

/// What nmcli printed, or as an error what it says went wrong. The command itself is never part of that,
/// because it may hold a password.
pub fn nmcli(seconds: u64, words: &[&str]) -> Result<String, String> {
    let mut command = Command::new("nmcli");
    let command = command.args(words).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| "Wi-Fi is not available on this device.")?;
    let end = Instant::now() + Duration::from_secs(seconds);
    while child.try_wait().is_ok_and(|ended| ended.is_none()) {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timeout".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    match output.status.success() {
        true => Ok(text(&output.stdout)),
        false if output.stderr.is_empty() => Err(text(&output.stdout)),
        false => Err(text(&output.stderr)),
    }
}

/// The fields of a line of `nmcli -t`, where a colon inside of a field is written as \:
fn fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            ':' => fields.push(String::new()),
            '\\' => fields.last_mut().unwrap().extend(chars.next()),
            c => fields.last_mut().unwrap().push(c),
        }
    }
    fields
}

// ---- Wi-Fi

#[derive(Clone, Debug, PartialEq)]
pub struct Wifi {
    pub name: String,
    pub signal: u32,
    pub secure: bool,
    pub connected: bool,
}

impl Wifi {
    pub fn icon(&self) -> &'static str {
        match self.signal {
            75.. => "network-wireless-signal-excellent-symbolic",
            50.. => "network-wireless-signal-good-symbolic",
            25.. => "network-wireless-signal-ok-symbolic",
            _ => "network-wireless-signal-weak-symbolic",
        }
    }

    pub fn strength(&self) -> &'static str {
        match self.signal {
            65.. => "Strong signal",
            40.. => "Good signal",
            _ => "Weak signal",
        }
    }
}

pub struct Nearby {
    /// None when NetworkManager did not answer
    pub networks: Option<Vec<Wifi>>,
    /// The names of networks with a saved password
    pub saved: Vec<String>,
    pub turned_on: bool,
}

/// The networks in reach. Searching for new ones takes some seconds.
pub fn nearby(search: bool) -> Nearby {
    if nmcli(5, &["radio", "wifi"]).is_ok_and(|state| state.trim().eq_ignore_ascii_case("disabled")) {
        return Nearby { networks: Some(Vec::new()), saved: Vec::new(), turned_on: false };
    }
    let saved = nmcli(20, &["-t", "-f", "NAME,TYPE", "connection", "show"]).unwrap_or_default();
    let saved = saved.lines().map(fields).filter(|line| line.len() == 2 && line[1].contains("wireless"));
    let search = if search { "yes" } else { "no" };
    let list = ["-t", "-f", "SSID,SIGNAL,SECURITY,ACTIVE", "device", "wifi", "list", "--rescan", search];
    Nearby {
        saved: saved.map(|mut line| line.swap_remove(0)).collect(),
        networks: nmcli(20, &list).ok().map(|list| read_networks(&list)),
        turned_on: true,
    }
}

/// One for each name, the connected one first and then by signal
fn read_networks(list: &str) -> Vec<Wifi> {
    let mut found: Vec<Wifi> = Vec::new();
    for line in list.lines().map(fields).filter(|line| line.len() == 4 && !line[0].is_empty()) {
        let (signal, connected) = (line[1].parse().unwrap_or(0), line[3] == "yes");
        match found.iter_mut().find(|wifi| wifi.name == line[0]) {
            Some(wifi) => {
                wifi.connected |= connected;
                wifi.signal = wifi.signal.max(signal);
            }
            None => found.push(Wifi {
                name: line[0].clone(),
                signal,
                secure: !["", "--"].contains(&line[2].as_str()),
                connected,
            }),
        }
    }
    found.sort_by_key(|wifi| (!wifi.connected, std::cmp::Reverse(wifi.signal)));
    found
}

/// Connects, with a password if the network needs a new one
pub fn connect(name: &str, password: &str, is_saved: bool) -> Result<String, String> {
    let forget = || drop(nmcli(20, &["connection", "delete", "id", name]));
    if !password.is_empty() && is_saved {
        forget(); // It holds the old password.
    }
    let mut words = vec!["--wait", "40", "device", "wifi", "connect", name];
    if !password.is_empty() {
        words.extend(["password", password]);
    }
    let result = nmcli(50, &words);
    if result.is_err() && (!password.is_empty() || !is_saved) {
        forget(); // Do not keep a password that failed.
    }
    result
}

/// What to tell when that failed, and whether to ask for the password
pub fn explain(error: &str, gave_password: bool) -> (&'static str, bool) {
    let error = error.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| error.contains(word));
    if says(&["secrets were required", "802-11-wireless-security", "psk", "password"]) {
        if gave_password {
            ("That password did not work. Check it and try again.", true)
        } else {
            ("This network needs its password.", true)
        }
    } else if says(&["no network with ssid", "could not be found"]) {
        ("This network is out of range now.", false)
    } else if says(&["timeout", "timed out"]) {
        ("The network did not answer. Move closer to it and try again.", false)
    } else {
        ("Could not connect. Tap to try again.", false)
    }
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

    #[test]
    fn lists_each_network_once() {
        let found = read_networks("Storm:40:WPA2:no\nA\\:b:90::no\n:70:WPA2:no\nStorm:62:WPA2:yes\nWeak:10:--:no\nbroken\n");
        let wifi = |name: &str, signal, secure, connected| Wifi { name: name.into(), signal, secure, connected };
        let wanted = [wifi("Storm", 62, true, true), wifi("A:b", 90, false, false), wifi("Weak", 10, false, false)];
        assert_eq!(found, wanted);
        assert_eq!((found[0].icon(), found[0].strength()), ("network-wireless-signal-good-symbolic", "Good signal"));
    }

    #[test]
    fn explains_failures() {
        assert!(explain("Error: Secrets were required, but not provided", false).1);
        assert!(explain("802-11-wireless-security.psk: invalid", true).0.contains("did not work"));
        assert_eq!(explain("Error: No network with SSID 'x' found.", false), ("This network is out of range now.", false));
        assert!(explain("timeout", false).0.contains("did not answer") && !explain("?", true).1);
    }
}
