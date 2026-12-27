//! airborne-mcp — lets Claude Code, Antigravity (`agy`) and the Gemini CLI see and use this tablet.
//!
//! It is an MCP server: it reads requests from its input, one line of JSON each, and prints the answers.

use ashlar_native::json::{Json, object};
use ashlar_native::remote;
use std::io::Write;
use std::process::Command;
use std::time::Duration;

const TOOLS: &str = r#"[
{"name":"screen_capture","description":"Capture the Surface Go 2 Wayland screen as JPEG.","inputSchema":{"type":"object","properties":{"max_width":{"type":"integer"}}}},
{"name":"mouse_click","description":"Click logical (x, y) on screen.","inputSchema":{"type":"object","properties":{"x":{"type":"integer"},"y":{"type":"integer"},"button":{"type":"string"},"double":{"type":"boolean"}},"required":["x","y"]}},
{"name":"mouse_scroll","description":"Scroll up or down.","inputSchema":{"type":"object","properties":{"direction":{"type":"string"},"steps":{"type":"integer"}}}},
{"name":"keyboard_type","description":"Type text via Wayland virtual keyboard.","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}},
{"name":"keyboard_key","description":"Send key combo like alt+Tab, super+Left, alt+F4.","inputSchema":{"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}},
{"name":"browser_control","description":"Open a URL or search YouTube in policy-stripped Brave.","inputSchema":{"type":"object","properties":{"url":{"type":"string"},"youtube_search":{"type":"string"}}}},
{"name":"game_mode","description":"Launch Brightguard or Ember OS in Portrait Game Mode, or exit Game Mode.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["brightguard","ember","exit"]}},"required":["action"]}},
{"name":"os_control","description":"Run an ashlar-ctl command (status, home, rail, switcher, cascade, desktop, snap, rotate, volume, brightness, blackout, lock).","inputSchema":{"type":"object","properties":{"command":{"type":"string"},"value":{"type":"string"}},"required":["command"]}},
{"name":"run_shell","description":"Execute a bash command on Ashlar OS.","inputSchema":{"type":"object","properties":{"command":{"type":"string"},"timeout":{"type":"integer"}},"required":["command"]}}
]"#;

type Answer = Result<Json, String>;

fn text(text: &str) -> Json {
    object([("type", "text".into()), ("text", text.into())])
}

fn result(is_error: bool, content: Vec<Json>) -> Json {
    object([("isError", is_error.into()), ("content", Json::List(content))])
}

fn shortened(text: &str) -> String {
    text.chars().take(16000).collect()
}

fn ctl(words: &[&str]) -> Answer {
    let printed = remote::ctl(words, 20)?;
    let all = printed.text() + &printed.err;
    let all = if all.trim().is_empty() { "ok" } else { all.trim() };
    Ok(result(!printed.success, vec![text(&shortened(all))]))
}

/// A whole number, which some AIs send as text
fn number(input: &Json, key: &str) -> Option<i64> {
    input.number(key).or_else(|| input.text(key).trim().parse().ok()).map(|number| number as i64)
}

fn needed(input: &Json, key: &str) -> Result<String, String> {
    match input.get(key) {
        Some(Json::Text(text)) => Ok(text.clone()),
        Some(value @ (Json::Number(_) | Json::Bool(_))) => Ok(value.to_string()),
        _ => Err(format!("`{key}` is missing")),
    }
}

fn screen_capture(input: &Json) -> Answer {
    let max_width = number(input, "max_width").unwrap_or(1280).clamp(320, 1920) as f64;
    let (width, height) = remote::screen_size().unwrap_or((1280.0, 853.0));
    let (jpeg, image_width, image_height) = remote::picture(max_width, 78, width)?;
    let picture = object([("type", "image".into()), ("data", remote::base64(&jpeg).as_str().into()), ("mimeType", "image/jpeg".into())]);
    let sizes = object([
        ("image_width", f64::from(image_width).into()),
        ("image_height", f64::from(image_height).into()),
        ("logical_width", width.into()),
        ("logical_height", height.into()),
    ]);
    Ok(object([("content", Json::List(vec![picture, text(&sizes.to_string())]))]))
}

fn call(name: &str, input: &Json) -> Answer {
    let given = |key: &str| Some(input.text(key)).filter(|text| !text.is_empty());
    match name {
        "screen_capture" => screen_capture(input),
        "mouse_click" => {
            let place = |key| number(input, key).map(|at| at.to_string()).ok_or(format!("`{key}` is missing"));
            let (x, y) = (place("x")?, place("y")?);
            if input.flag("double", false) {
                return ctl(&["doubleclick", &x, &y]);
            }
            ctl(&["click", &x, &y, given("button").unwrap_or("left")])
        }
        "mouse_scroll" => {
            let steps = number(input, "steps").unwrap_or(3).to_string();
            ctl(&["scroll", given("direction").unwrap_or("down"), &steps])
        }
        "keyboard_type" => ctl(&["type", &needed(input, "text")?]),
        "keyboard_key" => ctl(&["key", &needed(input, "key")?]),
        "browser_control" => match given("youtube_search") {
            Some(search) => ctl(&["youtube", "search", search]),
            None => ctl(&["browser", "url", given("url").unwrap_or("https://www.google.com")]),
        },
        "game_mode" => match needed(input, "action")?.as_str() {
            game @ ("brightguard" | "ember") => ctl(&["games", "launch", game, "--portrait"]),
            _ => ctl(&["gamemode", "exit"]),
        },
        "os_control" => {
            let (command, value) = (needed(input, "command")?, needed(input, "value").unwrap_or_default());
            let mut words = vec![command.as_str()];
            words.extend(value.split_whitespace());
            ctl(&words)
        }
        "run_shell" => {
            let seconds = number(input, "timeout").unwrap_or(30).clamp(1, 180) as u64;
            let mut bash = Command::new("/bin/bash");
            bash.args(["-lc", &needed(input, "command")?]);
            let printed = remote::run(remote::on_desktop(&mut bash), Duration::from_secs(seconds))?;
            let all = format!("exit={}\n{}{}", printed.code, printed.text(), printed.err);
            Ok(result(!printed.success, vec![text(&shortened(&all))]))
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn answer(request: &Json) -> Option<Json> {
    let id = request.get("id").cloned().filter(|id| *id != Json::Null);
    let reply = match request.text("method") {
        "initialize" => object([
            ("protocolVersion", "2024-11-05".into()),
            ("capabilities", object([("tools", object([]))])),
            ("serverInfo", object([("name", "airborne-mcp".into()), ("version", "3.0.0".into())])),
        ]),
        "ping" => object([]),
        "tools/list" => object([("tools", Json::parse(TOOLS).unwrap_or(Json::Null))]),
        "tools/call" => {
            let none = object([]);
            let params = request.get("params").unwrap_or(&none);
            call(params.text("name"), params.get("arguments").unwrap_or(&none)).unwrap_or_else(|error| result(true, vec![text(&error)]))
        }
        method => {
            let error = object([("code", (-32601.0).into()), ("message", format!("Unsupported method: {method}").as_str().into())]);
            return Some(object([("jsonrpc", "2.0".into()), ("id", id?), ("error", error)]));
        }
    };
    Some(object([("jsonrpc", "2.0".into()), ("id", id?), ("result", reply)]))
}

fn main() {
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { break };
        let Some(answer) = Json::parse(&line).as_ref().and_then(answer) else { continue };
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{answer}").and_then(|()| out.flush()).is_err() {
            break;
        }
    }
}
