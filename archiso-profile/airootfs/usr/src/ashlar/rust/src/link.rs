//! Ashlar Link — the user's own Ashlar computers reach each other, at home and over Tailscale.
//!
//! Everything goes through a small SSH server of the user's own (`ashlar-link run`), which only knows paired computers
//! and gives them no command line: whatever they ask for ends in `ashlar-link serve` (`link_serve.rs`), which does the few
//! things it knows. It is off until the user switches it on. How two computers get to know each other: `pair`.

use crate::json::{Json, object};
use crate::lock::{sha256, write_whole};
use crate::{home, output, runtime_dir, settings};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// These four are open in /etc/ashlar/firewall.nft, for the home network and Tailscale only.
pub const SSH_PORT: u16 = 8766;
const FIND_PORT: u16 = 8766;
const ANSWER_PORT: u16 = 8768;
pub const PAIR_PORT: u16 = 8767;

pub const PROGRAM: &str = "/usr/local/bin/ashlar-link";
/// In settings.json
pub const ON: &str = "link_on";
pub const NAME: &str = "link_name";
/// The background program
pub const PID: &str = "ashlar-link.pid";
/// The window, while it waits for a new computer
pub const PAIRING: &str = "ashlar-link-pairing.pid";

const QUESTION: &str = "ashlar-link 1 who";
const ANSWER: &str = "ashlar-link 1 here";

/// A name that is safe to show, and to send as a line: no control characters, not empty, not long
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    let name = name.trim();
    if name.is_empty() { "Ashlar computer".into() } else { name.into() }
}

/// What the other computers call this one
pub fn own_name() -> String {
    let chosen = settings::load().text(NAME).to_string();
    clean_name(&if chosen.trim().is_empty() { fs::read_to_string("/etc/hostname").unwrap_or_default() } else { chosen })
}

/// The folder with this computer's keys and those of the paired ones. It is in no snapshot, and never published.
pub fn folder() -> PathBuf {
    home(".local/share/ashlar-link")
}

// ---- Who is who

/// The middle of a public key as SSH writes it. Every Ed25519 key is this long and begins like this.
fn is_key(text: &str) -> bool {
    text.len() == 68
        && text.starts_with("AAAAC3NzaC1lZDI1NTE5AAAAI")
        && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
}

fn is_user(text: &str) -> bool {
    (1..=32).contains(&text.len())
        && text.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        && !text.starts_with('-')
}

/// What one computer tells another about itself when they are paired
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub name: String,
    pub user: String,
    /// With this one it comes to others
    key: String,
    /// By this one it is recognized
    host: String,
}

impl Card {
    fn line(&self) -> String {
        [self.name.as_str(), &self.user, &self.key, &self.host].join("\t")
    }

    /// None for anything that must not get into the files of SSH.
    fn read(line: &str) -> Option<Card> {
        let [name, user, key, host] = line.split('\t').collect::<Vec<_>>()[..] else { return None };
        let fine = clean_name(name) == name && is_user(user) && is_key(key) && is_key(host) && key != host;
        fine.then(|| Card { name: name.into(), user: user.into(), key: key.into(), host: host.into() })
    }

    pub fn id(&self) -> String {
        sha256(self.host.as_bytes())[..16].into()
    }

    /// This computer's own. Makes the keys the first time.
    pub fn own() -> io::Result<Card> {
        let folder = folder();
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        let key = |file: &str| -> io::Result<String> {
            let path = folder.join(file);
            if !path.exists() {
                let mut make = Command::new("ssh-keygen");
                make.args(["-q", "-t", "ed25519", "-N", "", "-C", "ashlar-link", "-f"]).arg(&path);
                let made = make.stdin(Stdio::null()).stdout(Stdio::null()).status()?;
                if !made.success() {
                    return Err(io::Error::other("the keys could not be made"));
                }
            }
            let public = fs::read_to_string(path.with_extension("pub"))?;
            let key = public.split_whitespace().nth(1).filter(|key| is_key(key));
            key.map(str::to_string).ok_or_else(|| io::Error::other("a key of this computer cannot be read"))
        };
        // SAFETY: getuid cannot fail.
        let id = unsafe { crate::getuid() }.to_string();
        let user = output(5, &["id", "-nu", &id]).1.trim().to_string();
        Ok(Card { name: own_name(), user, key: key("key")?, host: key("host")? })
    }
}

/// A paired computer
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub card: Card,
    /// Where it was the last time
    pub address: Option<Ipv4Addr>,
}

impl Device {
    pub fn id(&self) -> String {
        self.card.id()
    }
}

pub fn devices() -> Vec<Device> {
    devices_in(&folder())
}

fn devices_in(folder: &Path) -> Vec<Device> {
    let list = fs::read_to_string(folder.join("devices.json")).ok().and_then(|text| Json::parse(&text));
    let read = |entry: &Json| {
        let line = ["name", "user", "key", "host"].map(|key| entry.text(key)).join("\t");
        Some(Device { card: Card::read(&line)?, address: entry.text("address").parse().ok() })
    };
    list.iter().flat_map(Json::list).filter_map(read).collect()
}

/// Writes the list, and from it what SSH reads: who may come in, and how to recognize the others.
fn save_in(folder: &Path, devices: &[Device]) -> io::Result<()> {
    let entry = |device: &Device| {
        let card = &device.card;
        let address = device.address.map(|address| address.to_string()).unwrap_or_default();
        object([
            ("name", card.name.as_str().into()),
            ("user", card.user.as_str().into()),
            ("key", card.key.as_str().into()),
            ("host", card.host.as_str().into()),
            ("address", address.as_str().into()),
        ])
    };
    let may_come_in = |device: &Device| format!("restrict,command=\"{PROGRAM} serve {}\" ssh-ed25519 {}\n", device.id(), device.card.key);
    let known = |device: &Device| format!("{} ssh-ed25519 {}\n", device.id(), device.card.host);
    // Who may come in is written first, so that a computer that was removed is out even when the rest fails.
    write_whole(&folder.join("authorized_keys"), &devices.iter().map(may_come_in).collect::<String>())?;
    write_whole(&folder.join("known_hosts"), &devices.iter().map(known).collect::<String>())?;
    write_whole(&folder.join("devices.json"), &Json::List(devices.iter().map(entry).collect()).pretty())
}

/// Adds a computer, or replaces what was known about it.
pub fn add(card: Card, address: Option<Ipv4Addr>) -> io::Result<()> {
    let mut all = devices();
    all.retain(|device| device.id() != card.id());
    all.push(Device { card, address });
    save_in(&folder(), &all)
}

/// From now on it can neither come in nor be reached.
pub fn remove(id: &str) -> io::Result<()> {
    let mut all = devices();
    all.retain(|device| device.id() != id);
    save_in(&folder(), &all)
}

fn remember_address(id: &str, address: Ipv4Addr) {
    let mut all = devices();
    if let Some(device) = all.iter_mut().find(|device| device.id() == id && device.address != Some(address)) {
        device.address = Some(address);
        let _ = save_in(&folder(), &all);
    }
}

// ---- Finding each other

/// A computer that answered. Anybody could claim this, so nothing but the address is used: SSH checks who it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub address: Ipv4Addr,
    /// It waits for a new computer right now.
    pub pairs: bool,
}

fn read_answer(text: &str, address: Ipv4Addr) -> Option<Found> {
    let mut parts = text.strip_prefix(ANSWER)?.strip_prefix('\t')?.splitn(3, '\t');
    let (id, pairs, name) = (parts.next()?, parts.next()?, parts.next()?);
    let is_id = id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit());
    is_id.then(|| Found { id: id.into(), name: clean_name(name), address, pairs: pairs == "pairs" })
}

/// The user's other computers in Tailscale, wherever they are
fn tailscale_addresses(status: &Json) -> Vec<Ipv4Addr> {
    let Some(Json::Object(others)) = status.get("Peer") else { return Vec::new() };
    let online = others.iter().map(|(_, other)| other).filter(|other| other.flag("Online", false));
    online.filter_map(|other| other.get("TailscaleIPs")?.list().iter().find_map(|ip| match ip {
        Json::Text(ip) => ip.parse().ok(),
        _ => None,
    })).collect()
}

pub fn tailscale() -> Json {
    Json::parse(&output(4, &["tailscale", "status", "--json"]).1).unwrap_or(Json::Null)
}

/// The firewall lets answers in on one port only, so when another program is searching, wait until it is done.
fn searching_socket() -> io::Result<UdpSocket> {
    let end = Instant::now() + Duration::from_secs(4);
    loop {
        match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ANSWER_PORT)) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            result => return result,
        }
    }
}

/// Asks who is there, for this long. It never finds this computer itself.
pub fn find(time: Duration) -> io::Result<Vec<Found>> {
    let own = Card::own()?.id();
    let socket = searching_socket()?;
    socket.set_broadcast(true)?;
    let known = devices().into_iter().filter_map(|device| device.address);
    let mut others: Vec<Ipv4Addr> = known.chain(tailscale_addresses(&tailscale())).chain([Ipv4Addr::BROADCAST]).collect();
    others.sort();
    others.dedup();
    let (end, mut found, mut asked) = (Instant::now() + time, Vec::<Found>::new(), None::<Instant>);
    let mut text = [0; 300];
    while Instant::now() < end {
        // Wi-Fi loses some, so ask again.
        if asked.is_none_or(|last| last.elapsed() > Duration::from_millis(500)) {
            asked = Some(Instant::now());
            for address in &others {
                let _ = socket.send_to(QUESTION.as_bytes(), (*address, FIND_PORT));
            }
        }
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        if let Ok((size, SocketAddr::V4(from))) = socket.recv_from(&mut text)
            && let Some(answer) = read_answer(&String::from_utf8_lossy(&text[..size]), *from.ip())
            && answer.id != own
            && !found.iter().any(|other| other.id == answer.id)
        {
            remember_address(&answer.id, answer.address);
            found.push(answer);
        }
    }
    Ok(found)
}

/// Tells one that asks who this is. Only for the background program.
pub fn answer(socket: &UdpSocket, id: &str) {
    let mut text = [0; 64];
    if let Ok((size, from)) = socket.recv_from(&mut text)
        && &text[..size] == QUESTION.as_bytes()
    {
        let pairs = if crate::running_program(PAIRING, "ashlar-link-window").is_some() { "pairs" } else { "-" };
        let _ = socket.send_to(format!("{ANSWER}\t{id}\t{pairs}\t{}", own_name()).as_bytes(), (from.ip(), ANSWER_PORT));
    }
}

pub fn answering_socket() -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, FIND_PORT))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    Ok(socket)
}

// ---- Pairing

/// How long somebody has to compare the numbers and to enter the PIN
const PATIENCE: Duration = Duration::from_secs(180);

fn random() -> io::Result<String> {
    let mut bytes = [0; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(sha256(&bytes))
}

fn is_random(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn promise(random: &str, card: &str) -> String {
    sha256(format!("ashlar-link promise\n{random}\n{card}").as_bytes())
}

/// The six digits that both computers show
fn code(first: (&str, &str), second: (&str, &str)) -> String {
    let all = sha256(format!("ashlar-link code\n{}\n{}\n{}\n{}", first.0, first.1, second.0, second.1).as_bytes());
    let number = u64::from_str_radix(&all[..12], 16).unwrap_or(0) % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}

/// Two computers get to know each other. Both users see the same six digits, or somebody is in between.
///
/// The one that starts first promises its card, without showing it (a hash with a random number in it), and shows it only
/// after it has the other's. So neither side, nor anybody in between, can try cards until the digits fit: there is one try,
/// and it works once in a million times. `agrees` shows the digits and waits for the user. Only when both agreed is
/// there an answer, and only then may the card be saved.
pub fn pair(stream: &TcpStream, own: &Card, starts: bool, agrees: impl FnOnce(&Card, &str) -> bool) -> Result<Card, String> {
    let gone = |_| "The other computer stopped.".to_string();
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(gone)?;
    let mut from = BufReader::new(stream.take_copy().map_err(gone)?.take(4096));
    let mut read = || -> Result<String, String> {
        let mut line = String::new();
        from.read_line(&mut line).map_err(gone)?;
        line.strip_suffix('\n').map(str::to_string).ok_or_else(|| "The other computer stopped.".to_string())
    };
    let tell = |line: &str| (&mut &*stream).write_all(format!("{line}\n").as_bytes()).map_err(gone);
    let wrong = || "The other computer answered something wrong. Try again.".to_string();

    let (random, card) = (random().map_err(|error| error.to_string())?, own.line());
    let promised = if starts {
        tell(&format!("ashlar-link 1 pair {}", promise(&random, &card)))?;
        None
    } else {
        let line = read()?;
        Some(line.strip_prefix("ashlar-link 1 pair ").filter(|text| is_random(text)).ok_or_else(wrong)?.to_string())
    };
    let show = || tell(&format!("{random}\t{card}"));
    if !starts {
        show()?;
    }
    let line = read()?;
    let (others_random, others_card) = line.split_once('\t').filter(|(text, _)| is_random(text)).ok_or_else(wrong)?;
    let other = Card::read(others_card).filter(|other| other.host != own.host).ok_or_else(wrong)?;
    if promised.is_some_and(|promised| promised != promise(others_random, others_card)) {
        return Err("Somebody changed what the computers told each other. Nothing was saved.".into());
    }
    if starts {
        show()?;
    }
    let (mine, others) = ((random.as_str(), card.as_str()), (others_random, others_card));
    let digits = if starts { code(mine, others) } else { code(others, mine) };
    if !agrees(&other, &digits) {
        let _ = tell("no");
        return Err("Stopped. Nothing was saved.".into());
    }
    tell("yes")?;
    stream.set_read_timeout(Some(PATIENCE)).map_err(gone)?;
    match read()?.as_str() {
        "yes" => Ok(other),
        _ => Err("It was stopped on the other computer. Nothing was saved.".into()),
    }
}

/// `TcpStream::try_clone` under a name that does not hide that both are the same connection
trait TakeCopy {
    fn take_copy(&self) -> io::Result<TcpStream>;
}

impl TakeCopy for TcpStream {
    fn take_copy(&self) -> io::Result<TcpStream> {
        self.try_clone()
    }
}

// ---- Asking another computer for something

/// What `ssh` is started with, so that it uses nothing of the user's own SSH settings
fn ssh(folder: &Path, device: &Device, address: Ipv4Addr, request: &str) -> Command {
    let mut command = Command::new("ssh");
    let file = |name: &str| folder.join(name).display().to_string();
    command.args(["-F", "none", "-T", "-p", &SSH_PORT.to_string(), "-i", &file("key")]);
    for option in [
        "IdentitiesOnly=yes".into(),
        "IdentityAgent=none".into(),
        "BatchMode=yes".into(),
        "ConnectTimeout=4".into(),
        "ServerAliveInterval=5".into(),
        "StrictHostKeyChecking=yes".into(),
        "HostKeyAlgorithms=ssh-ed25519".into(),
        "UpdateHostKeys=no".into(),
        "GlobalKnownHostsFile=/dev/null".into(),
        format!("UserKnownHostsFile=\"{}\"", file("known_hosts")),
        format!("HostKeyAlias={}", device.id()),
        "LogLevel=ERROR".into(),
    ] {
        command.args(["-o", &option]);
    }
    command.arg(format!("{}@{address}", device.card.user)).arg(request);
    command
}

/// A connection that stays open for both directions
pub struct Line {
    child: Child,
    pub to: ChildStdin,
    pub from: ChildStdout,
}

impl Line {
    /// The other side sees that its input ends.
    pub fn end(self) {
        let Line { mut child, to, from } = self;
        drop((to, from));
        std::thread::spawn(move || child.wait());
    }
}

/// Asks for something that goes on. It answers "ready", or the reason why not.
///
/// The connection stays open for two minutes afterwards, so that going back and forth does not take a new greeting
/// each time.
pub fn open_line(device: &Device, request: &str) -> Result<Line, String> {
    open_line_with(device, request, true)
}

/// The same with a connection of its own, for a lot of data: it must not hold up a keyboard that works there.
pub fn open_own_line(device: &Device, request: &str) -> Result<Line, String> {
    open_line_with(device, request, false)
}

fn open_line_with(device: &Device, request: &str, shared: bool) -> Result<Line, String> {
    let away = format!("{} is not there. Is it on, awake, and is Ashlar Link switched on?", device.card.name);
    let try_at = |address: Ipv4Addr| -> Result<Option<Line>, String> {
        let mut command = ssh(&folder(), device, address, request);
        if shared {
            // First of all, as SSH takes the options only before the address.
            let mut all = Command::new("ssh");
            for option in [
                "IPQoS=ef".into(), // Wi-Fi sends what is marked like a call first.
                "ControlMaster=auto".into(),
                "ControlPersist=120".into(),
                format!("ControlPath={}/ashlar-link-{}-{address}", runtime_dir().display(), device.id()),
            ] {
                all.args(["-o", &option]);
            }
            all.args(command.get_args());
            command = all;
        }
        let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let mut child = child.map_err(|error| error.to_string())?;
        let (Some(to), Some(mut from)) = (child.stdin.take(), child.stdout.take()) else { return Ok(None) };
        // Byte by byte, so that nothing of what follows is lost in a buffer
        let (mut said, mut byte) = (Vec::new(), [0]);
        while said.len() < 500 && from.read(&mut byte).is_ok_and(|size| size == 1) && byte[0] != b'\n' {
            said.push(byte[0]);
        }
        if said == b"ready" {
            return Ok(Some(Line { child, to, from }));
        }
        drop((to, from));
        let status = child.wait().map_err(|error| error.to_string())?;
        match status.code() {
            Some(NOT_REACHED) | None => Ok(None),
            _ if said.is_empty() => Err(format!("{} could not do that.", device.card.name)),
            _ => Err(String::from_utf8_lossy(&said).into_owned()),
        }
    };
    if let Some(address) = device.address
        && let Some(line) = try_at(address)?
    {
        return Ok(line);
    }
    let found = find(Duration::from_millis(1500)).map_err(|_| away.clone())?;
    let Some(found) = found.into_iter().find(|found| found.id == device.id()) else { return Err(away) };
    try_at(found.address)?.ok_or_else(|| format!("{} does not know this computer anymore. Add it again on both.", device.card.name))
}

/// SSH's own exit code for "could not get there"
const NOT_REACHED: i32 = 255;

/// Asks a paired computer for something, and gives it `input`. What it says is the answer, or the reason why not.
pub fn ask(device: &Device, request: &str, mut input: impl FnMut() -> io::Result<Box<dyn Read>>) -> Result<String, String> {
    let away = format!("{} is not there. Is it on, awake, and is Ashlar Link switched on?", device.card.name);
    let mut try_at = |address: Ipv4Addr| -> Result<Option<String>, String> {
        let failed = |error: io::Error| error.to_string();
        let mut data = input().map_err(failed)?;
        let mut command = ssh(&folder(), device, address, request);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(failed)?;
        if let Some(mut to) = child.stdin.take() {
            // It ends early when the other one refuses, and then says why.
            let _ = io::copy(&mut data, &mut to);
        }
        let done = child.wait_with_output().map_err(failed)?;
        let said = String::from_utf8_lossy(&done.stdout).trim().to_string();
        match done.status.code() {
            Some(0) => Ok(Some(said)),
            Some(NOT_REACHED) | None => Ok(None),
            _ if said.is_empty() => Err(format!("{} could not do that.", device.card.name)),
            _ => Err(said),
        }
    };
    if let Some(address) = device.address
        && let Some(said) = try_at(address)?
    {
        return Ok(said);
    }
    // It has another address now, or is somewhere else.
    let found = find(Duration::from_millis(1500)).map_err(|_| away.clone())?;
    let Some(found) = found.into_iter().find(|found| found.id == device.id()) else { return Err(away) };
    // It is there, but it does not let this one in: it was removed there, or was installed anew.
    try_at(found.address)?.ok_or_else(|| format!("{} does not know this computer anymore. Add it again on both.", device.card.name))
}

pub fn ask_simply(device: &Device, request: &str) -> Result<String, String> {
    ask(device, request, || Ok(Box::new(io::empty())))
}

/// Puts text on the other computer's clipboard. A link is also opened there.
pub fn send_text(device: &Device, text: &str) -> Result<String, String> {
    let text = text.as_bytes().to_vec();
    ask(device, "text", || Ok(Box::new(io::Cursor::new(text.clone()))))
}

/// `progress` gets how much of it is on its way, from 0 to 1.
pub fn send_file(device: &Device, path: &Path, progress: impl Fn(f64) + Clone + 'static) -> Result<String, String> {
    struct Counted<F: Fn(f64)>(io::Take<fs::File>, u64, F);
    impl<F: Fn(f64)> Read for Counted<F> {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            let size = self.0.read(to)?;
            self.2(1.0 - self.0.limit() as f64 / self.1.max(1) as f64);
            Ok(size)
        }
    }
    let about = fs::metadata(path).map_err(|error| error.to_string())?;
    if !about.is_file() {
        return Err("Only single files can be sent. Pack a folder first.".into());
    }
    let name: String = path.file_name().unwrap_or_default().to_string_lossy().bytes().map(|byte| format!("{byte:02x}")).collect();
    let size = about.len();
    ask(device, &format!("file {size} {name}"), || {
        Ok(Box::new(Counted(fs::File::open(path)?.take(size), size, progress.clone())))
    })
}

// ---- The server

/// Its settings. Nobody gets in but with the key of a paired computer, and nobody gets more than `ashlar-link serve`.
pub fn server_config(folder: &Path, desktop: &[(&str, String)]) -> String {
    let folder = folder.display();
    let mut config = format!(
        "# Written by ashlar-link every time it starts\n\
         Port {SSH_PORT}\n\
         AddressFamily inet\n\
         HostKey \"{folder}/host\"\n\
         HostKeyAlgorithms ssh-ed25519\n\
         PubkeyAcceptedAlgorithms ssh-ed25519\n\
         AuthorizedKeysFile \"{folder}/authorized_keys\"\n\
         PidFile none\n\
         AuthenticationMethods publickey\n\
         PasswordAuthentication no\n\
         KbdInteractiveAuthentication no\n\
         UsePAM no\n\
         DisableForwarding yes\n\
         PermitTTY no\n\
         PermitUserRC no\n\
         PermitUserEnvironment no\n\
         MaxAuthTries 2\n\
         MaxStartups 5:50:20\n\
         LoginGraceTime 15\n\
         ClientAliveInterval 10\n\
         ClientAliveCountMax 3\n\
         PrintMotd no\n\
         IPQoS ef\n\
         LogLevel ERROR\n"
    );
    // What a program needs to open a window. A quote in it would end the setting.
    let fine = desktop.iter().filter(|(_, value)| !value.is_empty() && !value.contains(['"', '\n', '\\']));
    let words: Vec<String> = fine.map(|(name, value)| format!("\"{name}={value}\"")).collect();
    if !words.is_empty() {
        config += &format!("SetEnv {}\n", words.join(" "));
    }
    config
}

/// Starts the background program when Ashlar Link is on, or ends it.
pub fn apply() {
    let runs = crate::running_program(PID, "ashlar-link");
    match (settings::load().flag(ON, false), runs) {
        (true, None) => crate::spawn(&[PROGRAM, "run"]),
        (false, Some(process)) => {
            output(5, &["kill", &process.to_string()]);
        }
        _ => (),
    }
}

pub fn is_running() -> bool {
    crate::running_program(PID, "ashlar-link").is_some()
}

/// Notes that this program waits for a new computer, until the answer is dropped.
pub struct Waits;

impl Waits {
    pub fn new() -> io::Result<Waits> {
        fs::write(runtime_dir().join(PAIRING), std::process::id().to_string())?;
        Ok(Waits)
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        let _ = fs::remove_file(runtime_dir().join(PAIRING));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn card(name: &str, letter: char) -> Card {
        let key = |end: char| format!("AAAAC3NzaC1lZDI1NTE5AAAAI{}{end}", letter.to_string().repeat(42));
        Card { name: name.into(), user: "ashlar".into(), key: key('K'), host: key('H') }
    }

    fn meet(first: impl FnOnce(&Card, &str) -> bool + Send + 'static, second: impl FnOnce(&Card, &str) -> bool) -> [Result<Card, String>; 2] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = listener.local_addr().unwrap();
        let other = std::thread::spawn(move || pair(&TcpStream::connect(to).unwrap(), &card("One", 'a'), true, first));
        let answer = pair(&listener.accept().unwrap().0, &card("Two", 'b'), false, second);
        [other.join().unwrap(), answer]
    }

    #[test]
    fn both_show_the_same_digits_and_know_each_other() {
        let (tell, digits) = std::sync::mpsc::channel();
        let [first, second] = meet(move |_, code| tell.send(code.to_string()).is_ok(), |_, code| digits.recv().unwrap() == code && code.len() == 7);
        assert_eq!((first, second), (Ok(card("Two", 'b')), Ok(card("One", 'a'))));
    }

    #[test]
    fn nothing_is_saved_when_one_says_no() {
        assert!(meet(|_, _| false, |_, _| true).iter().all(Result::is_err));
        assert!(meet(|_, _| true, |_, _| false).iter().all(Result::is_err));
    }

    #[test]
    fn a_broken_promise_is_noticed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = listener.local_addr().unwrap();
        let cheat = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(to).unwrap();
            let (random, line) = ("0".repeat(64), card("One", 'a').line());
            writeln!(stream, "ashlar-link 1 pair {}", promise(&random, &line)).unwrap();
            let mut seen = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut seen).unwrap();
            writeln!(stream, "{random}\t{}", card("One", 'c').line()).unwrap(); // Another card than it promised
        });
        let answer = pair(&listener.accept().unwrap().0, &card("Two", 'b'), false, |_, _| panic!("asked the user"));
        assert!(answer.unwrap_err().starts_with("Somebody changed"));
        cheat.join().unwrap();
    }

    #[test]
    fn cards_cannot_bring_anything_into_the_files() {
        let good = card("Wilson's laptop", 'a');
        assert_eq!(Card::read(&good.line()), Some(good.clone()));
        let with = |change: fn(&mut Card)| {
            let mut card = good.clone();
            change(&mut card);
            Card::read(&card.line())
        };
        assert_eq!(with(|card| card.key.push_str("\" x")), None);
        assert_eq!(with(|card| card.key.replace_range(60..61, "\n")), None);
        assert_eq!(with(|card| card.user = "-oProxyCommand=x".into()), None);
        assert_eq!(with(|card| card.user = "a b".into()), None);
        assert_eq!(with(|card| card.name = "a\u{1b}[31m".into()), None);
        assert_eq!(with(|card| card.host = card.key.clone()), None);
    }

    #[test]
    fn the_list_is_what_ssh_reads() {
        let folder = std::env::temp_dir().join(format!("ashlar-link-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let all = [Device { card: card("One", 'a'), address: Some(Ipv4Addr::new(10, 0, 0, 2)) }, Device { card: card("Two", 'b'), address: None }];
        save_in(&folder, &all).unwrap();
        assert_eq!(devices_in(&folder), all);
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        let first = format!("restrict,command=\"{PROGRAM} serve {}\" ssh-ed25519 {}\n", all[0].id(), all[0].card.key);
        assert!(read("authorized_keys").starts_with(&first) && read("authorized_keys").lines().count() == 2);
        assert!(read("known_hosts").starts_with(&format!("{} ssh-ed25519 {}\n", all[0].id(), all[0].card.host)));
        save_in(&folder, &all[..1]).unwrap();
        assert!(!read("authorized_keys").contains(&all[1].card.key));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn answers_are_read_with_care() {
        let at = Ipv4Addr::new(192, 168, 1, 9);
        let found = read_answer("ashlar-link 1 here\t0123456789abcdef\tpairs\tTablet", at).unwrap();
        assert_eq!((found.name.as_str(), found.pairs, found.address), ("Tablet", true, at));
        assert_eq!(read_answer("ashlar-link 1 here\t../../x\tpairs\tTablet", at), None);
        assert_eq!(read_answer("something else", at), None);
        let status = r#"{"Peer":{"a":{"Online":true,"TailscaleIPs":["fd7a::1","100.64.0.7"]},"b":{"Online":false,"TailscaleIPs":["100.64.0.8"]}}}"#;
        assert_eq!(tailscale_addresses(&Json::parse(status).unwrap()), [Ipv4Addr::new(100, 64, 0, 7)]);
        assert!(server_config(Path::new("/x"), &[("A", "b".into()), ("C", "d\"\nPort 1".into())]).ends_with("SetEnv \"A=b\"\n"));
    }
}
