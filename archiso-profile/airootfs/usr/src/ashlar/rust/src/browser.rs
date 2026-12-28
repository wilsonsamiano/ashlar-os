//! Shows a page in Brave. A running Brave answers on a port of its own, where only this tablet can reach it.

use crate::json::{Json, object};
use std::io::{BufRead, BufReader, Error, ErrorKind, Read, Result, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const PORT: u16 = 9222;
/// More than any answer to these questions
const LIMIT: u64 = 16 << 20;

fn wrong(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, what)
}

/// Sends a request, and reads the start of the answer: the connection, and how much follows
fn ask(port: u16, path: &str, headers: &str) -> Result<(BufReader<TcpStream>, u64)> {
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(6)))?;
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}\r\n").as_bytes())?;
    let (mut answer, mut size) = (BufReader::new(stream), 0);
    loop {
        let mut line = String::new();
        if answer.by_ref().take(1 << 16).read_line(&mut line)? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        match line.trim_end().split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                size = value.trim().parse().map_err(|_| wrong("size"))?;
            }
            None if line.trim_end().is_empty() => return Ok((answer, size)),
            _ => {}
        }
    }
}

/// A message to Brave: the last piece, text, and mixed with a mask as the rules for browsers ask for
fn frame(text: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut frame = vec![0x81];
    match text.len() {
        size @ 0..126 => frame.push(0x80 | size as u8),
        size @ 126..65536 => {
            frame.push(0x80 | 126);
            frame.extend((size as u16).to_be_bytes());
        }
        size => {
            frame.push(0x80 | 127);
            frame.extend((size as u64).to_be_bytes());
        }
    }
    frame.extend(mask);
    frame.extend(text.iter().zip(mask.iter().cycle()).map(|(byte, mask)| byte ^ mask));
    frame
}

/// The next message: what kind it is, and what is in it. Those of a browser have no mask.
fn message(from: &mut impl Read) -> Result<(u8, Vec<u8>)> {
    let mut start = [0; 2];
    from.read_exact(&mut start)?;
    let size = match start[1] {
        126 => {
            let mut size = [0; 2];
            from.read_exact(&mut size)?;
            u64::from(u16::from_be_bytes(size))
        }
        127 => {
            let mut size = [0; 8];
            from.read_exact(&mut size)?;
            u64::from_be_bytes(size)
        }
        size @ 0..126 => u64::from(size),
        _ => return Err(wrong("mask")),
    };
    if size > LIMIT {
        return Err(wrong("size"));
    }
    let mut content = vec![0; size as usize];
    from.read_exact(&mut content)?;
    Ok((start[0] & 0x0f, content))
}

/// Opens this address in the page that is in front. An error when Brave does not run, or has no page.
fn navigate(port: u16, address: &str) -> Result<()> {
    let (answer, size) = ask(port, "/json", "Connection: close\r\n")?;
    let mut pages = String::new();
    answer.take(size.min(LIMIT)).read_to_string(&mut pages)?;
    let pages = Json::parse(&pages).ok_or_else(|| wrong("pages"))?;
    let page = pages.list().iter().find(|page| page.text("type") == "page" && !page.text("webSocketDebuggerUrl").is_empty());
    let page = page.ok_or(ErrorKind::NotFound)?.text("webSocketDebuggerUrl");
    let path = page.find("/devtools/").map(|at| &page[at..]).ok_or_else(|| wrong("address"))?;

    // The key only has to look like one: nothing between here and Brave could mix up two answers.
    let headers = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: YXNobGFyLWN0bC1hc2tzIQ==\r\nSec-WebSocket-Version: 13\r\n";
    let (mut answer, _) = ask(port, path, headers)?;
    let request = object([("id", 1.0.into()), ("method", "Page.navigate".into()), ("params", object([("url", address.into())]))]);
    answer.get_mut().write_all(&frame(request.to_string().as_bytes(), *b"ctl!"))?;
    loop {
        match message(&mut answer)? {
            (1, text) => {
                let reply = Json::parse(&String::from_utf8_lossy(&text)).unwrap_or(Json::Null);
                if reply.number("id") == Some(1.0) {
                    return if reply.get("error").is_some() { Err(wrong("refused")) } else { Ok(()) };
                }
            }
            (8, _) => return Err(ErrorKind::ConnectionAborted.into()),
            _ => {}
        }
    }
}

/// True when a running Brave shows this address now
pub fn show(address: &str) -> bool {
    navigate(PORT, address).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn frames_of_every_size() {
        for size in [0, 5, 125, 126, 65535, 65536] {
            let text = vec![b'x'; size];
            let mut sent = frame(&text, [0; 4]);
            // As Brave would send it: without the mark for a mask, and without the mask
            sent[1] &= 0x7f;
            let mask = sent.len() - size - 4;
            sent.drain(mask..mask + 4);
            assert_eq!(message(&mut &sent[..]).unwrap(), (1, text));
        }
        assert_eq!(frame(b"ab", [1, 2, 3, 4]), [0x81, 0x82, 1, 2, 3, 4, b'a' ^ 1, b'b' ^ 2]);
        assert!(message(&mut &[0x81, 127, 255, 255, 255, 255, 255, 255, 255, 255][..]).is_err());
    }

    /// A pretend Brave with these pages. What it was asked to open comes back.
    fn brave(pages: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = door.local_addr().unwrap().port();
        let work = move || {
            let next = || {
                let mut visitor = BufReader::new(door.accept().unwrap().0);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    visitor.read_line(&mut request).unwrap();
                }
                (visitor, request)
            };
            let (mut first, _) = next();
            write!(first.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{pages}", pages.len()).unwrap();
            if pages == "[]" {
                return String::new();
            }
            let (mut second, request) = next();
            second.get_mut().write_all(b"HTTP/1.1 101 Go\r\n\r\n").unwrap();
            let mut sent = [0; 6];
            second.read_exact(&mut sent).unwrap();
            let mut text = vec![0; usize::from(sent[1] & 0x7f)];
            second.read_exact(&mut text).unwrap();
            // An event may come before the answer.
            second.get_mut().write_all(b"\x81\x0c{\"method\":1}\x81\x15{\"id\":1,\"result\":{}} ").unwrap();
            let text = text.iter().zip(sent[2..].iter().cycle()).map(|(byte, mask)| byte ^ mask).collect();
            format!("{} {}", request.split(' ').nth(1).unwrap(), String::from_utf8(text).unwrap())
        };
        (port, std::thread::spawn(work))
    }

    #[test]
    fn opens_an_address_in_a_running_brave() {
        let (port, asked) = brave(r#"[{"type":"iframe","webSocketDebuggerUrl":"x"},{"type":"page","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/A"}]"#);
        navigate(port, "https://a.b/?c=\"d\"").unwrap();
        let wanted = r#"/devtools/page/A {"id":1,"method":"Page.navigate","params":{"url":"https://a.b/?c=\"d\""}}"#;
        assert_eq!(asked.join().unwrap(), wanted);
        let (port, asked) = brave("[]");
        assert!(navigate(port, "https://a.b").is_err());
        asked.join().unwrap();
        assert!(navigate(port, "https://a.b").is_err()); // nobody is there anymore
    }
}
