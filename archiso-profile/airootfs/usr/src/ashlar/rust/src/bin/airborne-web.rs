//! airborne-web — shows this tablet's screen on your phone, over Tailscale or the same Wi-Fi (port 8765).
//!
//! Every request needs the token from ~/.config/airborne/token.

use ashlar_native::json::{Json, object};
use ashlar_native::{home, remote};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;
use std::time::Duration;

const PAGE: &str = include_str!("../airborne-web.html");
const NO_PICTURE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 420"><rect width="640" height="420" fill="#0a0c12"/><text x="320" y="215" fill="#b4bed2" font-family="sans-serif" font-size="20" text-anchor="middle">Screen Off / Unavailable</text></svg>"##;
const LARGEST_REQUEST: u64 = 1 << 20;

struct Reply {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

fn reply(status: &'static str, kind: &'static str, body: impl Into<Vec<u8>>) -> Reply {
    Reply { status, kind, body: body.into() }
}

fn json(status: &'static str, value: Json) -> Reply {
    reply(status, "application/json", value.to_string())
}

fn token() -> std::io::Result<String> {
    let file = home(".config/airborne/token");
    if let Ok(token) = fs::read_to_string(&file)
        && !token.trim().is_empty()
    {
        return Ok(token.trim().into());
    }
    let mut random = [0; 18];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let token = remote::base64(&random).replace('+', "-").replace('/', "_");
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
    writeln!(file, "{token}")?;
    Ok(token)
}

/// Takes equally long wherever the first wrong letter is, so that the token cannot be guessed letter by letter
fn same(given: &str, token: &str) -> bool {
    given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0, |wrong, (a, b)| wrong | (a ^ b)) == 0
}

fn agent_path() -> String {
    let own = [".local/bin", ".antigravity/bin", ".grok/bin", ".opencode/bin", ".npm-global/bin"];
    let own: Vec<_> = own.iter().map(|folder| home(folder).to_string_lossy().into_owned()).collect();
    format!("{}:/usr/local/bin:/usr/bin:/bin", own.join(":"))
}

fn ask(agent: &str, prompt: &str) -> Reply {
    let options: &[&str] = match agent {
        "claude" => &["-p", "--dangerously-skip-permissions"],
        "agy" | "grok" | "gemini" => &["-p"],
        "codex" => &["exec"],
        "opencode" => &["run"],
        _ => return json("400 Bad Request", object([("reply", "There is no such AI.".into())])),
    };
    let path = agent_path();
    let Some(program) = path.split(':').map(|folder| format!("{folder}/{agent}")).find(|file| fs::metadata(file).is_ok()) else {
        return json("400 Bad Request", object([("reply", format!("Agent '{agent}' is not installed.").as_str().into())]));
    };
    let mut command = Command::new(program);
    remote::on_desktop(&mut command).env("PATH", path).args(options).arg(prompt);
    let said = match remote::run(&mut command, Duration::from_secs(180)) {
        Ok(printed) if printed.text().trim().is_empty() => printed.err,
        Ok(printed) => printed.text(),
        Err(error) => error,
    };
    json("200 OK", object([("reply", said.trim().into())]))
}

fn answer(method: &str, path: &str, body: &str) -> Reply {
    let input = Json::parse(body).unwrap_or(object([]));
    let done = || json("200 OK", object([("ok", true.into())]));
    match (method, path) {
        ("GET", "/") => reply("200 OK", "text/html; charset=utf-8", PAGE),
        ("GET", "/frame.jpg") => {
            let width = remote::screen_size().map_or(1280.0, |(width, _)| width);
            match remote::picture(960.0, 70, width) {
                Ok((jpeg, _, _)) => reply("200 OK", "image/jpeg", jpeg),
                Err(_) => reply("200 OK", "image/svg+xml", NO_PICTURE),
            }
        }
        ("POST", "/api/tap") => {
            let Some((width, height)) = remote::screen_size() else {
                return json("503 Service Unavailable", object([("ok", false.into())]));
            };
            let at = |key, size: f64| ((input.number(key).unwrap_or(0.5).clamp(0.0, 1.0) * size).round() as i64).to_string();
            let _ = remote::ctl(&["click", &at("nx", width), &at("ny", height)], 20);
            done()
        }
        ("POST", "/api/ctl") => {
            let words: Vec<_> = input.text("cmd").split_whitespace().collect();
            if !words.is_empty() {
                let _ = remote::ctl(&words, 20);
            }
            done()
        }
        ("POST", "/api/ask") => ask(input.text("agent"), input.text("prompt").trim()),
        _ => reply("404 Not Found", "text/plain", "Not found"),
    }
}

fn serve(stream: TcpStream, token: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut request = BufReader::new((&stream).take(LARGEST_REQUEST));
    let mut line = String::new();
    request.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (method, address) = (words.next().unwrap_or("").to_string(), words.next().unwrap_or("").to_string());
    let mut length = 0;
    loop {
        let mut line = String::new();
        if request.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let (path, query) = address.split_once('?').unwrap_or((&address, ""));
    let given = query.split('&').find_map(|part| part.strip_prefix("token=")).map(remote::unescape);
    let reply = if !same(&given.unwrap_or_default(), token) {
        reply("403 Forbidden", "text/plain", "Invalid token")
    } else if length > LARGEST_REQUEST {
        reply("413 Content Too Large", "text/plain", "Too large")
    } else {
        let mut body = Vec::new();
        request.take(length).read_to_end(&mut body)?;
        answer(&method, path, &String::from_utf8_lossy(&body))
    };
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        reply.status, reply.kind, reply.body.len()
    );
    (&stream).write_all(head.as_bytes())?;
    (&stream).write_all(&reply.body)
}

fn main() -> std::io::Result<()> {
    let token: &'static str = Box::leak(token()?.into_boxed_str());
    let port = std::env::var("AIRBORNE_PORT").ok().and_then(|port| port.parse().ok()).unwrap_or(8765);
    for stream in TcpListener::bind(("0.0.0.0", port))?.incoming() {
        match stream {
            Ok(stream) => drop(std::thread::Builder::new().spawn(move || serve(stream, token))),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Ok(())
}
