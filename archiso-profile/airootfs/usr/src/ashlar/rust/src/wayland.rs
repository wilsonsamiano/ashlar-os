//! The part of the Wayland protocol that every program needs which talks to the desktop by itself.

use crate::runtime_dir;
use std::collections::VecDeque;
use std::ffi::{c_int, c_void};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

pub const DISPLAY: u32 = 1;
pub const REGISTRY: u32 = 2;

/// Reads the parts of a message; None when it is shorter than it should be.
pub struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    pub fn number(&mut self) -> Option<u32> {
        let (number, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u32::from_ne_bytes(*number))
    }

    pub fn text(&mut self) -> Option<String> {
        let size = self.number()? as usize;
        let bytes = self.0.get(..size)?;
        self.0 = self.0.get(size.next_multiple_of(4)..).unwrap_or_default();
        Some(String::from_utf8_lossy(bytes.strip_suffix(b"\0").unwrap_or(bytes)).into_owned())
    }
}

/// Text as it is written into a message
pub fn text(text: &str) -> Vec<u8> {
    let mut content = (text.len() as u32 + 1).to_ne_bytes().to_vec();
    content.extend(text.as_bytes());
    content.resize(4 + (text.len() + 1).next_multiple_of(4), 0);
    content
}

/// Numbers as they are written into a message
pub fn numbers(numbers: &[u32]) -> Vec<u8> {
    numbers.iter().flat_map(|number| number.to_ne_bytes()).collect()
}

/// The connection to the desktop
pub struct Connection {
    socket: UnixStream,
    received: Vec<u8>,
    next_id: u32,
    /// Open files that came with messages, for programs that asked for them
    files: Option<VecDeque<OwnedFd>>,
}

impl Connection {
    /// Asks for the registry at once.
    pub fn open() -> Option<Self> {
        let runtime = runtime_dir();
        let name = std::env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty()).map(PathBuf::from);
        let name = name.or_else(|| {
            let files = std::fs::read_dir(&runtime).ok()?.flatten().map(|entry| entry.file_name());
            let mut displays = files.filter(|name| {
                let name = name.to_string_lossy();
                name.starts_with("wayland-") && !name.contains(".lock")
            });
            displays.next().map(PathBuf::from)
        });
        // join() keeps a name that is already a full path.
        let socket = UnixStream::connect(runtime.join(name.unwrap_or("wayland-0".into()))).ok()?;
        let mut connection = Self { socket, received: Vec::new(), next_id: REGISTRY + 1, files: None };
        connection.send(DISPLAY, 1, &numbers(&[REGISTRY]));
        Some(connection)
    }

    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// A failure to send shows up in receive(), as the connection has ended then.
    pub fn send(&mut self, object: u32, request: u16, content: &[u8]) {
        let _ = self.socket.write_all(&message(object, request, content));
    }

    /// The same, with an open file
    pub fn send_file(&mut self, object: u32, request: u16, content: &[u8], file: RawFd) -> bool {
        let mut message = message(object, request, content);
        let mut part = Part { start: message.as_mut_ptr().cast(), size: message.len() };
        // One control message: its size (16 bytes and the file), SOL_SOCKET, SCM_RIGHTS, the file, and a gap
        let mut control = Control { size: 20, level: 1, kind: 1, file, gap: 0 };
        let head = Head {
            name: std::ptr::null_mut(),
            name_size: 0,
            parts: &mut part,
            count: 1,
            control: (&raw mut control).cast(),
            control_size: size_of::<Control>(),
            flags: 0,
        };
        // SAFETY: the structs have the layout of msghdr, iovec and cmsghdr, and live until the call is done.
        unsafe { sendmsg(self.socket.as_raw_fd(), &head, 0) == message.len() as isize }
    }

    pub fn bind(&mut self, name: u32, interface: &str, version: u32) -> u32 {
        let id = self.new_id();
        let content = [numbers(&[name]), text(interface), numbers(&[version, id])].concat();
        self.send(REGISTRY, 0, &content);
        id
    }

    pub fn as_raw_fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }

    /// From now on files that come with messages are kept for `take_file`. Otherwise they are closed at once.
    pub fn keep_files(&mut self) {
        self.files = Some(VecDeque::new());
    }

    /// The file that belongs to the oldest message with one
    pub fn take_file(&mut self) -> Option<OwnedFd> {
        self.files.as_mut()?.pop_front()
    }

    fn read_with_files(&mut self, chunk: &mut [u8]) -> Option<usize> {
        const MOST: usize = 28; // as many as the desktop sends at once
        let mut part = Part { start: chunk.as_mut_ptr().cast(), size: chunk.len() };
        // The size, SOL_SOCKET and SCM_RIGHTS, then the files, two in each number
        let mut control = [0_u64; 2 + MOST / 2];
        let mut head = Head {
            name: std::ptr::null_mut(),
            name_size: 0,
            parts: &mut part,
            count: 1,
            control: control.as_mut_ptr().cast(),
            control_size: size_of_val(&control),
            flags: 0,
        };
        const CLOSE_ON_EXEC: c_int = 0x4000_0000;
        // SAFETY: the structs have the layout of msghdr and iovec, and live until the call is done.
        let size = unsafe { recvmsg(self.socket.as_raw_fd(), &mut head, CLOSE_ON_EXEC) };
        if head.control_size >= 16 && control[1] == 1 | 1 << 32 {
            let count = (control[0] as usize).saturating_sub(16) / 4;
            let numbers = control[2..].iter().flat_map(|two| [*two as u32 as c_int, (*two >> 32) as c_int]);
            // SAFETY: the kernel has just opened these for this program, and nobody else closes them.
            let files = numbers.take(count.min(MOST)).map(|file| unsafe { OwnedFd::from_raw_fd(file) });
            self.files.as_mut()?.extend(files);
        }
        usize::try_from(size).ok().filter(|size| *size > 0)
    }

    /// Everything that has arrived: object, event and content. None when the connection has ended.
    pub fn receive(&mut self) -> Option<Vec<(u32, u16, Vec<u8>)>> {
        let mut chunk = [0; 16384];
        let size = match self.files {
            Some(_) => self.read_with_files(&mut chunk)?,
            None => self.socket.read(&mut chunk).ok().filter(|size| *size > 0)?,
        };
        self.received.extend(&chunk[..size]);
        let (mut rest, mut messages) = (&self.received[..], Vec::new());
        while rest.len() >= 8 {
            let mut head = Reader(rest);
            let (object, word) = (head.number()?, head.number()?);
            let size = (word >> 16) as usize;
            if size < 8 || rest.len() < size {
                break;
            }
            messages.push((object, word as u16, rest[8..size].to_vec()));
            rest = &rest[size..];
        }
        self.received = rest.to_vec();
        Some(messages)
    }
}

/// Tells the desktop that somebody is watching, so that the screen stays on, for as long as this is kept. GTK 4.24 has a
/// call for this, but tells Wayfire nothing.
pub struct Awake {
    _desktop: Connection,
}

impl Awake {
    pub fn new() -> Option<Self> {
        let mut desktop = Connection::open()?;
        let done = desktop.new_id();
        desktop.send(DISPLAY, 0, &numbers(&[done]));
        let (mut surfaces, mut manager) = (None, None);
        'all: loop {
            for (object, event, content) in desktop.receive()? {
                if object == done {
                    break 'all;
                }
                let mut content = reader(&content);
                if (object, event) == (REGISTRY, 0)
                    && let (Some(name), Some(interface)) = (content.number(), content.text())
                {
                    match interface.as_str() {
                        "wl_compositor" => surfaces = Some(name),
                        "zwp_idle_inhibit_manager_v1" => manager = Some(name),
                        _ => {}
                    }
                }
            }
        }
        let surfaces = desktop.bind(surfaces?, "wl_compositor", 1);
        let manager = desktop.bind(manager?, "zwp_idle_inhibit_manager_v1", 1);
        // It is asked for a surface, which needs no content.
        let (surface, asked) = (desktop.new_id(), desktop.new_id());
        desktop.send(surfaces, 0, &numbers(&[surface]));
        desktop.send(manager, 1, &numbers(&[asked, surface]));
        Some(Self { _desktop: desktop })
    }
}

pub fn reader(content: &[u8]) -> Reader<'_> {
    Reader(content)
}

fn message(object: u32, request: u16, content: &[u8]) -> Vec<u8> {
    let size = 8 + content.len() as u32;
    let mut message = numbers(&[object, (size << 16) | u32::from(request)]);
    message.extend(content);
    message
}

#[repr(C)]
struct Part {
    start: *mut c_void,
    size: usize,
}

#[repr(C)]
struct Control {
    size: usize,
    level: c_int,
    kind: c_int,
    file: c_int,
    gap: c_int,
}

#[repr(C)]
struct Head {
    name: *mut c_void,
    name_size: u32,
    parts: *mut Part,
    count: usize,
    control: *mut c_void,
    control_size: usize,
    flags: c_int,
}

unsafe extern "C" {
    fn sendmsg(socket: c_int, message: *const Head, flags: c_int) -> isize;
    fn recvmsg(socket: c_int, message: *mut Head, flags: c_int) -> isize;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_the_same() {
        let content = [text("wl_shm"), numbers(&[7]), text("abc")].concat();
        assert_eq!(content.len(), 4 + 8 + 4 + 4 + 4);
        let mut reader = reader(&content);
        assert_eq!((reader.text(), reader.number(), reader.text(), reader.number()), (Some("wl_shm".into()), Some(7), Some("abc".into()), None));
        assert_eq!(message(3, 2, &[1, 2, 3, 4]).len(), 12);
    }
}
