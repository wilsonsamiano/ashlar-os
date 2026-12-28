//! ashlar-palm — ignores the top of the Type Cover touchpad while someone is typing.
//!
//! The touchpad is read exclusively and played again through a second one, without the contacts
//! the palm gate refuses. When this program stops, the real touchpad is given back.
//! While the windows slide under two fingers, those fingers are taken from the pointer too.

use ashlar_native::palm::{self, Ev, Gate};
use ashlar_native::{POLL_GONE, POLLIN, PollFd, now_s, runtime_dir, sleep, stop_on_signals, stopping, wait_for};
use std::ffi::{CStr, c_int, c_ulong};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

const O_NONBLOCK: i32 = 0o4000;
const EVENT_SIZE: usize = 24;
const TOUCHPAD_NAME: &str = "Microsoft Surface Keyboard Touchpad";
const KEYBOARD_NAME: &str = "Microsoft Surface Keyboard";
const KEY_A: u16 = 30;

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

const fn request(dir: u64, kind: u8, nr: u64, size: u64) -> u64 {
    (dir << 30) | (size << 16) | ((kind as u64) << 8) | nr
}

fn now_ms() -> f64 {
    now_s() * 1000.0
}

fn device_name(file: &File) -> String {
    let mut buf = [0u8; 256];
    let ask = request(2, b'E', 0x06, buf.len() as u64);
    // SAFETY: the kernel writes a C string of at most `buf`'s length.
    let done = unsafe { ioctl(file.as_raw_fd(), ask, buf.as_mut_ptr()) };
    if done < 0 {
        return String::new();
    }
    CStr::from_bytes_until_nul(&buf).map(|text| text.to_string_lossy().into_owned()).unwrap_or_default()
}

fn bit_is_set(file: &File, kind: u16, code: u16) -> bool {
    let mut bits = [0u8; 128];
    let ask = request(2, b'E', u64::from(0x20 + kind), bits.len() as u64);
    // SAFETY: the kernel writes one bitmap into `bits`.
    let done = unsafe { ioctl(file.as_raw_fd(), ask, bits.as_mut_ptr()) };
    done >= 0 && bits.get(usize::from(code / 8)).is_some_and(|byte| byte & (1 << (code % 8)) != 0)
}

fn events_of(name: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir("/dev/input") else { return Vec::new() };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"event")))
        .filter(|path| OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path).is_ok_and(|file| device_name(&file) == name))
        .collect()
}

/// A touchpad with the same axes as `real`, so the pointer feels unchanged. Closed when dropped.
struct ClonePad {
    file: File,
}

impl ClonePad {
    fn open(real: &File) -> std::io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).custom_flags(O_NONBLOCK).open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        copy_bits(real, fd)?;
        let mut setup = [0u8; 92];
        copy_id(real, &mut setup)?;
        let name = b"Ashlar Palm Touchpad";
        setup[8..8 + name.len()].copy_from_slice(name);
        let ask = request(1, b'U', 3, setup.len() as u64); // UI_DEV_SETUP
        // SAFETY: `setup` is one struct uinput_setup, which is what this ioctl reads.
        if unsafe { ioctl(fd, ask, setup.as_ptr()) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        copy_axes(real, fd)?;
        let create = request(0, b'U', 1, 0); // UI_DEV_CREATE
        // SAFETY: this ioctl takes no pointer.
        if unsafe { ioctl(fd, create) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { file })
    }
}

fn set_bit(fd: RawFd, nr: u64, code: i32) -> std::io::Result<()> {
    let ask = request(1, b'U', nr, 4);
    // SAFETY: UI_SET_* takes the code in the argument, not a pointer.
    if unsafe { ioctl(fd, ask, code as c_ulong) } < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

fn copy_bits(real: &File, dest: RawFd) -> std::io::Result<()> {
    // 100 EV, 101 key, 103 absolute, 104 miscellaneous. Sound bits are 106 and must not be used here.
for (kind, nr, len) in [(0u16, 100u64, 8usize), (1, 101, 128), (3, 103, 16), (4, 104, 8)] {
        let mut bits = vec![0u8; len];
        let ask = request(2, b'E', u64::from(0x20 + kind), len as u64);
        // SAFETY: the kernel writes `len` bytes of the event bitmap.
        if unsafe { ioctl(real.as_raw_fd(), ask, bits.as_mut_ptr()) } < 0 {
            continue;
        }
        for (index, byte) in bits.iter().enumerate() {
            for bit in 0..8 {
                if byte & (1 << bit) != 0 {
                    let code = (index * 8 + bit) as i32;
                    if kind == 0 && code == 0 {
                        continue; // EV_SYN is not set this way.
                    }
                    set_bit(dest, nr, code)?;
                }
            }
        }
    }
    let mut props = [0u8; 8];
    let ask = request(2, b'E', 0x09, props.len() as u64); // EVIOCGPROP
    // SAFETY: the kernel writes the property bitmap into `props`.
    // This ioctl returns how many bytes it wrote, not 0, when it works.
    if unsafe { ioctl(real.as_raw_fd(), ask, props.as_mut_ptr()) } >= 0 {
        for (index, byte) in props.iter().enumerate() {
            for bit in 0..8 {
                if byte & (1 << bit) != 0 {
                    set_bit(dest, 110, (index * 8 + bit) as i32)?; // UI_SET_PROPBIT
                }
            }
        }
    }
    Ok(())
}

fn copy_id(real: &File, setup: &mut [u8; 92]) -> std::io::Result<()> {
    let mut id = [0u8; 8];
    let ask = request(2, b'E', 0x02, id.len() as u64); // EVIOCGID
    // SAFETY: the kernel writes one struct input_id, which is 8 bytes.
    if unsafe { ioctl(real.as_raw_fd(), ask, id.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    setup[..8].copy_from_slice(&id);
    Ok(())
}

fn copy_axes(real: &File, dest: RawFd) -> std::io::Result<()> {
    let mut bits = [0u8; 16];
    let ask = request(2, b'E', 0x20 + 3, bits.len() as u64);
    // SAFETY: the kernel writes the absolute-axis bitmap.
    if unsafe { ioctl(real.as_raw_fd(), ask, bits.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    for (index, byte) in bits.iter().enumerate() {
        for bit in 0..8 {
            if byte & (1 << bit) == 0 {
                continue;
            }
            let code = (index * 8 + bit) as u16;
            let mut info = [0u8; 24];
            let read = request(2, b'E', 0x40 + u64::from(code), info.len() as u64);
            // SAFETY: the kernel writes one struct input_absinfo, which is 24 bytes.
            if unsafe { ioctl(real.as_raw_fd(), read, info.as_mut_ptr()) } < 0 {
                continue;
            }
            let mut axis = [0u8; 28];
            axis[..2].copy_from_slice(&code.to_ne_bytes());
            axis[4..].copy_from_slice(&info);
            let write = request(1, b'U', 4, axis.len() as u64); // UI_ABS_SETUP
            // SAFETY: `axis` is one struct uinput_abs_setup.
            if unsafe { ioctl(dest, write, axis.as_ptr()) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

fn grab(file: &File) -> std::io::Result<()> {
    let ask = request(1, b'E', 0x90, 4); // EVIOCGRAB
    // SAFETY: the argument is 1, which grabs the device for this file.
    if unsafe { ioctl(file.as_raw_fd(), ask, 1u64) } < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

fn axis_info(file: &File, axis: u16) -> Option<(i32, i32, i32)> {
    let mut info = [0i32; 6];
    let ask = request(2, b'E', 0x40 + u64::from(axis), 24); // EVIOCGABS(axis)
    // SAFETY: the kernel writes one struct input_absinfo into `info`.
    let done = unsafe { ioctl(file.as_raw_fd(), ask, info.as_mut_ptr()) };
    let resolution = if info[5] > 0 { info[5] } else { 32 };
    (done == 0 && info[2] > info[1]).then_some((info[1], info[2], resolution))
}

fn current_slot(file: &File) -> usize {
    let mut info = [0i32; 6];
    let ask = request(2, b'E', 0x40 + u64::from(palm::ABS_MT_SLOT), 24); // EVIOCGABS(ABS_MT_SLOT)
    // SAFETY: the kernel writes one struct input_absinfo into `info`.
    let done = unsafe { ioctl(file.as_raw_fd(), ask, info.as_mut_ptr()) };
    if done == 0 { info[0].clamp(0, 9) as usize } else { 0 }
}

fn axis_ends(file: &File) -> Option<(i32, i32)> {
    axis_info(file, 0x01).map(|(min, max, _)| (min, max))
}

fn event_bytes(event: &Ev) -> [u8; EVENT_SIZE] {
    let mut bytes = [0u8; EVENT_SIZE];
    bytes[16..18].copy_from_slice(&event.kind.to_ne_bytes());
    bytes[18..20].copy_from_slice(&event.code.to_ne_bytes());
    bytes[20..24].copy_from_slice(&event.value.to_ne_bytes());
    bytes
}

fn write_events(pad: &mut ClonePad, events: &[Ev]) -> std::io::Result<()> {
    for event in events {
        pad.file.write_all(&event_bytes(event))?;
    }
    Ok(())
}

/// Streams palm-filtered touchpad events to ashlar-gestures without stealing slide fingers.
struct PadFeed {
    path: PathBuf,
    listener: UnixListener,
    header: [u8; 24],
    clients: Vec<UnixStream>,
}

impl PadFeed {
    fn open(touch: &File) -> std::io::Result<Self> {
        let (x_min, x_max, x_res) =
            axis_info(touch, palm::ABS_MT_POSITION_X).ok_or_else(|| std::io::Error::other("touchpad has no MT X axis"))?;
        let (y_min, y_max, y_res) =
            axis_info(touch, palm::ABS_MT_POSITION_Y).ok_or_else(|| std::io::Error::other("touchpad has no MT Y axis"))?;
        let mut header = [0u8; 24];
        for (index, value) in [x_min, x_max, x_res, y_min, y_max, y_res].into_iter().enumerate() {
            header[index * 4..index * 4 + 4].copy_from_slice(&value.to_ne_bytes());
        }
        let path = runtime_dir().join(ashlar_native::PAD_FEED_SOCK);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self { path, listener, header, clients: Vec::new() })
    }

    fn accept(&mut self) {
        while let Ok((mut client, _)) = self.listener.accept() {
            if client.set_nonblocking(true).is_ok() && client.write(&self.header).is_ok_and(|n| n == self.header.len()) {
                self.clients.push(client);
            }
        }
    }

    fn send(&mut self, events: &[Ev]) {
        if events.is_empty() || self.clients.is_empty() {
            return;
        }
        let mut buf = Vec::with_capacity(events.len() * EVENT_SIZE);
        for event in events {
            buf.extend_from_slice(&event_bytes(event));
        }
        self.clients.retain_mut(|client| client.write(&buf).is_ok_and(|n| n == buf.len()));
    }
}

impl Drop for PadFeed {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn read_events(file: &mut File) -> std::io::Result<Vec<Ev>> {
    let mut bytes = [0u8; EVENT_SIZE * 64];
    let size = match file.read(&mut bytes) {
        Ok(0) => return Err(std::io::Error::new(ErrorKind::UnexpectedEof, "device closed")),
        Ok(size) => size,
        Err(error) if error.kind() == ErrorKind::WouldBlock || error.kind() == ErrorKind::Interrupted => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut events = Vec::new();
    for event in bytes[..size].chunks_exact(EVENT_SIZE) {
        events.push(Ev {
            kind: u16::from_ne_bytes([event[16], event[17]]),
            code: u16::from_ne_bytes([event[18], event[19]]),
            value: i32::from_ne_bytes([event[20], event[21], event[22], event[23]]),
        });
    }
    Ok(events)
}

/// Proves the uinput calls have the sizes the kernel expects, without becoming a pointer.
fn self_check() -> std::io::Result<()> {
    let file = OpenOptions::new().read(true).write(true).custom_flags(O_NONBLOCK).open("/dev/uinput")?;
    let fd = file.as_raw_fd();
    set_bit(fd, 100, 3)?; // EV_ABS
    set_bit(fd, 103, 0)?; // ABS_X
    let mut axis = [0u8; 28];
    // code 0 is ABS_X. maximum sits at byte 12: code, pad, value, minimum, then maximum.
    axis[12..16].copy_from_slice(&1000i32.to_ne_bytes());
    let write = request(1, b'U', 4, axis.len() as u64);
    // SAFETY: `axis` is one struct uinput_abs_setup.
    if unsafe { ioctl(fd, write, axis.as_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut setup = [0u8; 92];
    let name = b"Ashlar Palm Check";
    setup[8..8 + name.len()].copy_from_slice(name);
    let ask = request(1, b'U', 3, setup.len() as u64);
    // SAFETY: `setup` is one struct uinput_setup.
    if unsafe { ioctl(fd, ask, setup.as_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: UI_DEV_CREATE takes no pointer. Closing `file` removes the device.
    if unsafe { ioctl(fd, request(0, b'U', 1, 0)) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The windows began to slide a moment ago, so the fingers on the pad belong to that.
/// An old mark, left by a shell that stopped, is ignored.
fn stolen() -> bool {
    let mark = runtime_dir().join(ashlar_native::PAD_STEAL_MARK);
    fs::metadata(mark)
        .and_then(|data| data.modified())
        .is_ok_and(|when| when.elapsed().is_ok_and(|age| age < Duration::from_secs(2)))
}

fn serve() -> std::io::Result<()> {
    let Some(touch_path) = events_of(TOUCHPAD_NAME).into_iter().next() else {
        sleep(Duration::from_secs(2));
        return Ok(());
    };
    let mut touch = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(&touch_path)?;
    let (min_y, max_y) = axis_ends(&touch).ok_or_else(|| std::io::Error::other("touchpad has no Y axis"))?;
    let slot = current_slot(&touch);
    let mut gate = Gate::with_slot(palm::top_end(min_y, max_y), slot);
    let mut gesture_gate = Gate::with_slot(palm::top_end(min_y, max_y), slot);
    let mut clone = ClonePad::open(&touch)?;
    grab(&touch)?;
    let mut feed = PadFeed::open(&touch)?;
    let mut keyboards: Vec<File> = events_of(KEYBOARD_NAME)
        .iter()
        .filter_map(|path| OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path).ok())
        .filter(|file| bit_is_set(file, 1, KEY_A))
        .collect();
    eprintln!("ashlar-palm: ignoring the top of the touchpad while typing");
    let mut waiting = Vec::with_capacity(2 + keyboards.len());
    waiting.push(PollFd::readable(touch.as_raw_fd()));
    waiting.push(PollFd::readable(feed.listener.as_raw_fd()));
    waiting.extend(keyboards.iter().map(|file| PollFd::readable(file.as_raw_fd())));
    let mut batch = Vec::new();
    while !stopping() {
        if !wait_for(&mut waiting, 2000) {
            continue;
        }
        if waiting[0].revents & POLL_GONE != 0 {
            return Ok(()); // The cover was detached. Ask again once it is back.
        }
        if waiting[1].revents & POLLIN != 0 {
            feed.accept();
        }
        if waiting[0].revents & POLLIN != 0 {
            for event in read_events(&mut touch)? {
                if event.kind == palm::EV_SYN && event.code == palm::SYN_REPORT {
                    let now = now_ms();
                    if gate.has_sent() && stolen() {
                        write_events(&mut clone, &gate.steal())?;
                    }
                    write_events(&mut clone, &gate.frame(&batch, now))?;
                    feed.send(&gesture_gate.frame(&batch, now));
                    batch.clear();
                } else {
                    batch.push(event);
                }
            }
        }
        for index in 0..keyboards.len() {
            if waiting[index + 2].revents & POLLIN == 0 {
                continue;
            }
            for event in read_events(&mut keyboards[index])? {
                if event.kind == palm::EV_KEY {
                    let now = now_ms();
                    write_events(&mut clone, &gate.key(event.code, event.value, now))?;
                    feed.send(&gesture_gate.key(event.code, event.value, now));
                }
            }
        }
    }
    Ok(())
}

fn main() {
    let only = match File::create(runtime_dir().join("ashlar-palm.lock")) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("ashlar-palm: {error}");
            return;
        }
    };
    // Retry briefly so a restart right after pkill waits for the exiting process to release the lock.
    let mut locked = false;
    for _ in 0..20 {
        if only.try_lock().is_ok() {
            locked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !locked {
        eprintln!("ashlar-palm: already running");
        return;
    }
    if std::env::args().any(|arg| arg == "--self-check") {
        match self_check() {
            Ok(()) => {}
            Err(error) => {
                eprintln!("ashlar-palm: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Err(error) = self_check() {
        eprintln!("ashlar-palm: {error}");
        return;
    }
    stop_on_signals();
    while !stopping() {
        if let Err(error) = serve() {
            eprintln!("ashlar-palm: {error}");
            sleep(Duration::from_secs(2));
        }
    }
}
