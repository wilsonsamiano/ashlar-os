//! Rich App Store details: metadata, screenshots, written reviews (ODRS), and top YouTube reviews.
//!
//! Zero external crates; uses `curl` with short timeouts and caches JSON + media in
//! `~/.cache/ashlar-store/` so repeat opens are instant.

use crate::json::{Json, object};
use crate::store_about::{self, About};
use crate::{home, output, store, web_apps};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const USER_AGENT: &str = "AshlarOS/1.0";
const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screenshot {
    pub thumb_url: String,
    pub full_url: String,
    pub caption: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WrittenReview {
    pub author: String,
    pub rating: u8,
    pub summary: String,
    pub body: String,
    pub version: String,
    pub date: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoReview {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub views: String,
    pub duration: String,
    pub thumb_url: String,
    pub watch_url: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppDetails {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub description: String,
    pub developer: String,
    pub license: String,
    pub version: String,
    pub release_notes: String,
    pub download_size: String,
    pub installed_size: String,
    pub installs_total: Option<u64>,
    pub installs_month: Option<u64>,
    pub homepage: String,
    pub source_url: String,
    pub flathub_id: String,
    pub categories: Vec<String>,
    pub screenshots: Vec<Screenshot>,
    pub avg_rating: Option<f32>,
    pub review_count: usize,
    pub reviews: Vec<WrittenReview>,
    pub videos: Vec<VideoReview>,
    pub youtube_search_url: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PacmanInfo {
    pub version: String,
    pub description: String,
    pub url: String,
    pub licenses: String,
    pub download_size: String,
    pub installed_size: String,
    pub packager: String,
}

// ---- Formatting helpers

pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn stars_text(rating: u8) -> String {
    let r = rating.clamp(0, 5) as usize;
    format!("{}{}", "★".repeat(r), "☆".repeat(5 - r))
}

pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Pure-Rust civil date (YYYY-MM-DD) from Unix seconds (Howard Hinnant's algorithm).
fn date_from_unix(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Converts simple AppStream HTML descriptions into readable plain text with bullet points.
pub fn html_to_text(html: &str) -> String {
    let mut raw = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '<' {
            raw.push(c);
            continue;
        }
        let mut tag = String::new();
        for tc in chars.by_ref() {
            if tc == '>' {
                break;
            }
            tag.push(tc);
        }
        let t = tag.trim().to_ascii_lowercase();
        let name = t.split_whitespace().next().unwrap_or("");
        match name {
            "p" | "ul" | "ol" | "div" | "h1" | "h2" | "h3" | "h4" => raw.push('\n'),
            "/p" | "/ul" | "/ol" | "/div" | "/h1" | "/h2" | "/h3" | "/h4" => raw.push_str("\n\n"),
            "br" | "br/" => raw.push('\n'),
            "li" => raw.push_str("• "),
            "/li" => raw.push('\n'),
            _ => {}
        }
    }
    let decoded = decode_entities(&raw);
    let mut lines: Vec<String> = Vec::new();
    let mut blank = false;
    for line in decoded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !lines.is_empty() && !blank {
                lines.push(String::new());
                blank = true;
            }
        } else {
            lines.push(trimmed.to_string());
            blank = false;
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

// ---- Pure parsers

pub fn parse_pacman_info(text: &str) -> PacmanInfo {
    let mut info = PacmanInfo::default();
    let mut current_key = String::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            if !key.is_empty() && !line.starts_with(' ') {
                let val = v.trim();
                current_key = key.to_string();
                let val = if val.eq_ignore_ascii_case("None") { "" } else { val };
                match key {
                    "Version" => info.version = val.to_string(),
                    "Description" => info.description = val.to_string(),
                    "URL" => info.url = val.to_string(),
                    "Licenses" => info.licenses = val.to_string(),
                    "Download Size" => info.download_size = val.to_string(),
                    "Installed Size" => info.installed_size = val.to_string(),
                    "Packager" => info.packager = val.to_string(),
                    _ => {}
                }
                continue;
            }
        }
        if current_key == "Description" && line.starts_with(' ') {
            let extra = line.trim();
            if !extra.is_empty() {
                if !info.description.is_empty() {
                    info.description.push(' ');
                }
                info.description.push_str(extra);
            }
        }
    }
    info
}

fn known_flathub_id(item: &Json) -> Option<String> {
    if store::backend(item) == "flatpak" {
        let pkg = item.text("pkg").split_whitespace().next()?;
        return (!pkg.is_empty()).then(|| pkg.to_string());
    }
    match item.text("id") {
        "localsend" => Some("org.localsend.localsend_app".to_string()),
        "brave" => Some("com.brave.Browser".to_string()),
        "mpv" => Some("io.mpv.Mpv".to_string()),
        "steam" => Some("com.valvesoftware.Steam".to_string()),
        "gnome-calendar" => Some("org.gnome.Calendar".to_string()),
        "file-roller" => Some("org.gnome.FileRoller".to_string()),
        "opencode-desktop" => Some("ai.opencode.opencode".to_string()),
        "artcraft-launcher" | "ai.storyteller.artcraft-launcher" => Some("ai.storyteller.artcraft-launcher".to_string()),
        _ => None,
    }
}

/// Strictly matches a Flathub search hit to an Ashlar catalog entry so screenshots belong to the right app.
pub fn match_flathub_hit(item: &Json, hits: &[Json]) -> Option<String> {
    let want_name = item.text("name").trim().to_lowercase();
    let want_id = item.text("id").trim().to_lowercase();
    let want_pkg = item.text("pkg").split_whitespace().next().unwrap_or("").trim().to_lowercase();
    for hit in hits {
        let app_id = hit.text("app_id").trim();
        if app_id.is_empty() {
            continue;
        }
        let hit_name = hit.text("name").trim().to_lowercase();
        let last_seg = app_id.rsplit('.').next().unwrap_or("").to_lowercase();
        let exact_name = !want_name.is_empty() && hit_name == want_name;
        let exact_seg = (!want_pkg.is_empty() && last_seg == want_pkg) || (!want_id.is_empty() && last_seg == want_id);
        if exact_name || exact_seg {
            return Some(app_id.to_string());
        }
    }
    None
}

fn is_preferred_img(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let path = lower.split('?').next().unwrap_or(&lower);
    path.ends_with(".png") || path.ends_with(".jpg") || path.ends_with(".jpeg")
}

pub fn parse_flathub_appstream(json: &Json, details: &mut AppDetails) {
    if details.name.is_empty() && !json.text("name").is_empty() {
        details.name = json.text("name").to_string();
    }
    if !json.text("developer_name").is_empty() {
        details.developer = json.text("developer_name").to_string();
    }
    if !json.text("project_license").is_empty() {
        details.license = json.text("project_license").to_string();
    }
    if !json.text("summary").is_empty() {
        details.summary = json.text("summary").to_string();
    }
    if !json.text("description").is_empty() {
        let text = html_to_text(json.text("description"));
        if !text.is_empty() {
            details.description = text;
        }
    }
    if let Some(urls) = json.get("urls") {
        if !urls.text("homepage").is_empty() {
            details.homepage = urls.text("homepage").to_string();
        }
        if !urls.text("vcs-browser").is_empty() {
            details.source_url = urls.text("vcs-browser").to_string();
        }
    }
    if let Some(first_rel) = json.get("releases").and_then(|r| r.list().first()) {
        if details.version.is_empty() && !first_rel.text("version").is_empty() {
            details.version = first_rel.text("version").to_string();
        }
        if !first_rel.text("description").is_empty() {
            details.release_notes = html_to_text(first_rel.text("description"));
        }
    }
    if let Some(cats) = json.get("categories") {
        details.categories = cats
            .list()
            .iter()
            .filter_map(|c| match c {
                Json::Text(t) if !t.is_empty() => Some(t.clone()),
                _ => None,
            })
            .take(5)
            .collect();
    }
    let mut shots = Vec::new();
    if let Some(list) = json.get("screenshots") {
        for entry in list.list().iter().take(6) {
            let sizes = entry.get("sizes").map(Json::list).unwrap_or(&[]);
            let mut candidates: Vec<(u32, &str)> = sizes
                .iter()
                .filter_map(|s| {
                    let src = s.text("src");
                    if src.is_empty() {
                        return None;
                    }
                    let w = s.text("width").parse::<u32>().or_else(|_| s.number("width").map(|n| n as u32).ok_or(())).unwrap_or(0);
                    Some((w, src))
                })
                .collect();
            if candidates.is_empty() {
                continue;
            }
            let preferred: Vec<(u32, &str)> = candidates.iter().copied().filter(|(_, u)| is_preferred_img(u)).collect();
            if !preferred.is_empty() {
                candidates = preferred;
            }
            candidates.sort_by_key(|(w, _)| *w);
            let full_url = candidates.last().map(|(_, u)| (*u).to_string()).unwrap_or_default();
            let thumb_url = candidates
                .iter()
                .find(|(w, _)| *w >= 500 && *w <= 900)
                .or_else(|| candidates.iter().find(|(w, _)| *w >= 320))
                .or_else(|| candidates.last())
                .map(|(_, u)| (*u).to_string())
                .unwrap_or_default();
            let caption = entry.text("caption").trim().to_string();
            if !thumb_url.is_empty() {
                shots.push(Screenshot { thumb_url, full_url, caption });
            }
        }
    }
    if !shots.is_empty() {
        details.screenshots = shots;
    }
}

pub fn parse_odrs_reviews(json: &Json) -> (Option<f32>, Vec<WrittenReview>) {
    parse_odrs_reviews_for("", json)
}

/// Parses ODRS written reviews, ensuring every review matches `expected_app_id` (when provided)
/// and computing `avg` over the exact reviews returned so the rating and count always agree.
pub fn parse_odrs_reviews_for(expected_app_id: &str, json: &Json) -> (Option<f32>, Vec<WrittenReview>) {
    let mut sum: f32 = 0.0;
    let mut reviews = Vec::new();
    for entry in json.list() {
        let entry_app_id = entry.text("app_id").trim();
        if !expected_app_id.is_empty() && !entry_app_id.is_empty() && !entry_app_id.eq_ignore_ascii_case(expected_app_id) {
            continue;
        }
        let raw_rating = entry.number("rating").unwrap_or(-1.0);
        if !(0.0..=100.0).contains(&raw_rating) {
            continue;
        }
        let stars = ((raw_rating / 20.0).round() as i32).clamp(1, 5) as u8;
        let summary = entry.text("summary").trim().to_string();
        let body = entry.text("description").trim().to_string();
        if summary.is_empty() && body.is_empty() {
            continue;
        }
        let author = match entry.text("user_display").trim() {
            "" => "Community User".to_string(),
            name => name.to_string(),
        };
        let version = entry.text("version").trim().to_string();
        let date = entry.number("date_created").map(|n| date_from_unix(n as i64)).unwrap_or_default();
        sum += stars as f32;
        reviews.push(WrittenReview { author, rating: stars, summary, body, version, date });
        if reviews.len() >= 6 {
            break;
        }
    }
    let avg = (!reviews.is_empty()).then(|| sum / reviews.len() as f32);
    (avg, reviews)
}

fn joined_runs(val: Option<&Json>) -> String {
    let Some(val) = val else { return String::new() };
    let simple = val.text("simpleText");
    if !simple.is_empty() {
        return simple.trim().to_string();
    }
    let mut out = String::new();
    if let Some(runs) = val.get("runs") {
        for r in runs.list() {
            out.push_str(r.text("text"));
        }
    }
    out.trim().to_string()
}

/// Extracts a balanced JSON object slice starting at the opening `{`.
fn balanced_json_object(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'{') {
        return None;
    }
    let mut depth = 0_usize;
    let mut in_str = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return text.get(..=i);
                }
            }
            _ => {}
        }
    }
    None
}

fn words_of(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// Checks whether a YouTube video title mentions a distinctive word from the app name so unrelated
/// results are filtered out.
pub fn video_matches_app(title: &str, app_name: &str) -> bool {
    if app_name.trim().is_empty() {
        return true;
    }
    const STOP: &[&str] = &[
        "app", "the", "for", "and", "desktop", "client", "editor", "viewer", "player", "manager",
        "media", "browser", "linux", "cli", "foss", "oss", "free", "open", "source", "online",
        "gnome", "kde", "ai", "review", "text", "image", "document", "disk", "usage", "analyzer",
        "archive", "firewall", "camera", "borg", "backup", "2fa", "3ds", "plus",
    ];
    let name_words = words_of(app_name);
    let distinctive: Vec<&str> = name_words
        .iter()
        .map(String::as_str)
        .filter(|w| w.len() >= 2 && !STOP.contains(w))
        .collect();
    let needles: Vec<&str> = if distinctive.is_empty() {
        name_words.iter().map(String::as_str).filter(|w| w.len() >= 2).collect()
    } else {
        distinctive
    };
    if needles.is_empty() {
        return true;
    }
    let title_lower = title.to_lowercase();
    let title_words = words_of(title);
    needles.iter().any(|needle| {
        title_words.iter().any(|tw| tw == needle || (needle.len() >= 4 && tw.contains(needle)))
            || (needle.len() >= 4 && title_lower.contains(needle))
    })
}

/// Extracts up to 4 top YouTube review videos directly from `ytInitialData` without parsing the full HTML.
pub fn parse_youtube_reviews(html: &str) -> Vec<VideoReview> {
    parse_youtube_reviews_for("", html)
}

/// Extracts up to 4 relevant YouTube review videos matching `app_name`.
pub fn parse_youtube_reviews_for(app_name: &str, html: &str) -> Vec<VideoReview> {
    let needle = "\"videoRenderer\":";
    let search_in = html.find("var ytInitialData = ").map(|i| &html[i..]).unwrap_or(html);
    let mut seen = HashSet::new();
    let mut videos = Vec::new();
    let mut rest = search_in;
    while let Some(pos) = rest.find(needle) {
        rest = &rest[pos + needle.len()..];
        let Some(slice) = balanced_json_object(rest.trim_start()) else { continue };
        let Some(vr) = Json::parse(slice) else { continue };
        let video_id = vr.text("videoId").trim().to_string();
        let title = joined_runs(vr.get("title"));
        let duration = joined_runs(vr.get("lengthText"));
        if video_id.is_empty() || title.is_empty() || duration.is_empty() || !seen.insert(video_id.clone()) {
            continue;
        }
        if !video_matches_app(&title, app_name) {
            continue;
        }
        let channel = {
            let c = joined_runs(vr.get("ownerText"));
            if c.is_empty() { joined_runs(vr.get("longBylineText")) } else { c }
        };
        let views = joined_runs(vr.get("shortViewCountText"));
        videos.push(VideoReview {
            thumb_url: format!("https://i.ytimg.com/vi/{video_id}/mqdefault.jpg"),
            watch_url: format!("https://www.youtube.com/watch?v={video_id}"),
            video_id,
            title,
            channel,
            views,
            duration,
        });
        if videos.len() >= 4 {
            break;
        }
    }
    videos
}

// ---- JSON cache serialization

fn details_to_json(d: &AppDetails) -> Json {
    let shots = Json::List(
        d.screenshots
            .iter()
            .map(|s| object([("thumb", s.thumb_url.as_str().into()), ("full", s.full_url.as_str().into()), ("caption", s.caption.as_str().into())]))
            .collect(),
    );
    let reviews = Json::List(
        d.reviews
            .iter()
            .map(|r| {
                object([
                    ("author", r.author.as_str().into()),
                    ("rating", f64::from(r.rating).into()),
                    ("summary", r.summary.as_str().into()),
                    ("body", r.body.as_str().into()),
                    ("version", r.version.as_str().into()),
                    ("date", r.date.as_str().into()),
                ])
            })
            .collect(),
    );
    let videos = Json::List(
        d.videos
            .iter()
            .map(|v| {
                object([
                    ("video_id", v.video_id.as_str().into()),
                    ("title", v.title.as_str().into()),
                    ("channel", v.channel.as_str().into()),
                    ("views", v.views.as_str().into()),
                    ("duration", v.duration.as_str().into()),
                    ("thumb_url", v.thumb_url.as_str().into()),
                    ("watch_url", v.watch_url.as_str().into()),
                ])
            })
            .collect(),
    );
    let cats = Json::List(d.categories.iter().map(|c| c.as_str().into()).collect());
    object([
        ("id", d.id.as_str().into()),
        ("name", d.name.as_str().into()),
        ("summary", d.summary.as_str().into()),
        ("description", d.description.as_str().into()),
        ("developer", d.developer.as_str().into()),
        ("license", d.license.as_str().into()),
        ("version", d.version.as_str().into()),
        ("release_notes", d.release_notes.as_str().into()),
        ("download_size", d.download_size.as_str().into()),
        ("installed_size", d.installed_size.as_str().into()),
        ("installs_total", d.installs_total.map_or(Json::Null, |n| (n as f64).into())),
        ("installs_month", d.installs_month.map_or(Json::Null, |n| (n as f64).into())),
        ("homepage", d.homepage.as_str().into()),
        ("source_url", d.source_url.as_str().into()),
        ("flathub_id", d.flathub_id.as_str().into()),
        ("categories", cats),
        ("screenshots", shots),
        ("avg_rating", d.avg_rating.map_or(Json::Null, |n| f64::from(n).into())),
        ("review_count", (d.review_count as f64).into()),
        ("reviews", reviews),
        ("videos", videos),
        ("youtube_search_url", d.youtube_search_url.as_str().into()),
    ])
}

fn details_from_json(j: &Json) -> Option<AppDetails> {
    if j.text("id").is_empty() {
        return None;
    }
    Some(AppDetails {
        id: j.text("id").to_string(),
        name: j.text("name").to_string(),
        summary: j.text("summary").to_string(),
        description: j.text("description").to_string(),
        developer: j.text("developer").to_string(),
        license: j.text("license").to_string(),
        version: j.text("version").to_string(),
        release_notes: j.text("release_notes").to_string(),
        download_size: j.text("download_size").to_string(),
        installed_size: j.text("installed_size").to_string(),
        installs_total: j.number("installs_total").map(|n| n as u64),
        installs_month: j.number("installs_month").map(|n| n as u64),
        homepage: j.text("homepage").to_string(),
        source_url: j.text("source_url").to_string(),
        flathub_id: j.text("flathub_id").to_string(),
        categories: j.get("categories").map(Json::list).unwrap_or(&[]).iter().filter_map(|c| match c {
            Json::Text(t) => Some(t.clone()),
            _ => None,
        }).collect(),
        screenshots: j.get("screenshots").map(Json::list).unwrap_or(&[]).iter().map(|s| Screenshot {
            thumb_url: s.text("thumb").to_string(),
            full_url: s.text("full").to_string(),
            caption: s.text("caption").to_string(),
        }).collect(),
        avg_rating: j.number("avg_rating").map(|n| n as f32),
        review_count: j.number("review_count").unwrap_or(0.0) as usize,
        reviews: j.get("reviews").map(Json::list).unwrap_or(&[]).iter().map(|r| WrittenReview {
            author: r.text("author").to_string(),
            rating: r.number("rating").unwrap_or(0.0) as u8,
            summary: r.text("summary").to_string(),
            body: r.text("body").to_string(),
            version: r.text("version").to_string(),
            date: r.text("date").to_string(),
        }).collect(),
        videos: j.get("videos").map(Json::list).unwrap_or(&[]).iter().map(|v| VideoReview {
            video_id: v.text("video_id").to_string(),
            title: v.text("title").to_string(),
            channel: v.text("channel").to_string(),
            views: v.text("views").to_string(),
            duration: v.text("duration").to_string(),
            thumb_url: v.text("thumb_url").to_string(),
            watch_url: v.text("watch_url").to_string(),
        }).collect(),
        youtube_search_url: j.text("youtube_search_url").to_string(),
    })
}

fn cache_dir(sub: &str) -> PathBuf {
    home(&format!(".cache/ashlar-store/{sub}"))
}

fn safe_name(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect()
}

fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn read_cache(id: &str) -> Option<AppDetails> {
    let path = cache_dir("details").join(format!("{}.json", safe_name(id)));
    let age = SystemTime::now().duration_since(fs::metadata(&path).ok()?.modified().ok()?).ok()?;
    if age > CACHE_TTL {
        return None;
    }
    details_from_json(&Json::parse(&fs::read_to_string(&path).ok()?)?)
}

fn write_cache(details: &AppDetails) {
    let dir = cache_dir("details");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{}.json", safe_name(&details.id)));
    let tmp = dir.join(format!("{}.json.tmp", safe_name(&details.id)));
    if fs::write(&tmp, details_to_json(details).to_string()).is_ok() {
        let _ = fs::rename(tmp, path);
    }
}

// ---- Network calls (short timeouts)

fn curl_get(url: &str, ua: &str, max_time: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-fsSLg", "--proto", "=https", "--max-filesize", "8388608", "--max-time", max_time, "-A", ua, url])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn curl_post_json(url: &str, body: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-fsSLg", "--proto", "=https", "--max-filesize", "8388608", "--max-time", "8", "-A", USER_AGENT, "-H", "Content-Type: application/json", "-d", body, url])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn fetch_flathub_id(item: &Json) -> Option<String> {
    if let Some(id) = known_flathub_id(item) {
        return Some(id);
    }
    // Flathub has other apps with the names of these, such as Warp and Files.
    if about(item).is_some() || store::backend(item) == "ai" {
        return None;
    }
    let name = item.text("name");
    if name.is_empty() {
        return None;
    }
    let body = object([("query", name.into()), ("hits_per_page", 5.0.into())]).to_string();
    let resp = curl_post_json("https://flathub.org/api/v2/search", &body)?;
    let json = Json::parse(&resp)?;
    match_flathub_hit(item, json.get("hits")?.list())
}

fn fetch_odrs(app_id: &str) -> (Option<f32>, Vec<WrittenReview>) {
    let body = object([
        ("app_id", app_id.into()),
        ("distro", "Arch Linux".into()),
        ("locale", "en_US".into()),
        ("limit", 8.0.into()),
        ("user_hash", "a".repeat(40).as_str().into()),
        ("version", "unknown".into()),
    ])
    .to_string();
    let Some(resp) = curl_post_json("https://odrs.gnome.org/1.0/reviews/api/fetch", &body) else {
        return (None, Vec::new());
    };
    let Some(json) = Json::parse(&resp) else {
        return (None, Vec::new());
    };
    parse_odrs_reviews_for(app_id, &json)
}

/// Cleans an app's display name for YouTube review queries (strips parenthetical tags like "(Discord)"
/// or "(OSS)", resolves generic GNOME/Arch names, and keeps the distinctive name before "/").
pub fn youtube_search_name(item: &Json) -> String {
    match item.text("id") {
        "gufw" => return "GUFW".to_string(),
        "file-roller" => return "File Roller".to_string(),
        "baobab" => return "GNOME Disk Usage Analyzer".to_string(),
        "gnome-text-editor" => return "GNOME Text Editor".to_string(),
        "gnome-clocks" => return "GNOME Clocks".to_string(),
        "gnome-weather" => return "GNOME Weather".to_string(),
        "gnome-maps" => return "GNOME Maps".to_string(),
        "snapshot" => return "GNOME Snapshot".to_string(),
        "papers" => return "GNOME Papers".to_string(),
        "loupe" => return "GNOME Loupe".to_string(),
        "authenticator" => return "GNOME Authenticator".to_string(),
        _ => {}
    }
    let name = item.text("name").trim();
    let base = name.split('(').next().unwrap_or(name).split('/').next().unwrap_or(name).trim();
    if base.is_empty() { name.to_string() } else { base.to_string() }
}

/// Where YouTube shows reviews of this app
pub fn youtube_search(item: &Json) -> String {
    let query_name = youtube_search_name(item);
    // "Amp" or "Goose" alone would find other things; games shouldn't say "app" (returns mobile app videos).
    let query = if store::backend(item) == "ai" || item.text("category") == "AI Apps" {
        format!("{query_name} AI review")
    } else if item.text("category") == "Gaming" {
        format!("{query_name} review")
    } else {
        format!("{query_name} app review")
    };
    format!("https://www.youtube.com/results?search_query={}", url_encode(&query))
}

fn fetch_youtube(url: &str, query_name: &str) -> Vec<VideoReview> {
    curl_get(url, BROWSER_UA, "8").map(|html| parse_youtube_reviews_for(query_name, &html)).unwrap_or_default()
}

/// The text AshlarOS brings for an app that Flathub does not know
pub fn about(item: &Json) -> Option<&'static About> {
    store_about::about(item.text("id"))
}

/// Wilson's own apps: nobody reviews them on YouTube or Flathub.
pub fn is_wilsons(item: &Json) -> bool {
    store::backend(item) == "web" || about(item).is_some_and(|app| app.developer == "Wilson Samiano")
}

/// Pictures that come with AshlarOS: /usr/share/ashlar/store/<id>-1.jpg and so on
fn own_pictures(id: &str) -> Vec<Screenshot> {
    (1..=9)
        .map(|number| format!("/usr/share/ashlar/store/{id}-{number}.jpg"))
        .take_while(|file| Path::new(file).is_file())
        .map(|file| Screenshot { thumb_url: file.clone(), full_url: file, caption: String::new() })
        .collect()
}

/// These texts are never cached, as they change with AshlarOS.
fn add_about(item: &Json, details: &mut AppDetails) {
    let Some(app) = about(item) else { return };
    details.description = app.text.to_string();
    if details.developer.is_empty() {
        details.developer = app.developer.to_string();
    }
    if details.homepage.is_empty() {
        details.homepage = app.website.to_string();
    }
    if is_wilsons(item) && details.source_url.is_empty() && app.website.starts_with("https://github.com/") {
        details.source_url = app.website.to_string();
    }
}

/// What can be shown at once, before anything is downloaded
pub fn first_details(item: &Json) -> AppDetails {
    let mut details = AppDetails {
        id: item.text("id").to_string(),
        name: item.text("name").to_string(),
        summary: item.text("desc").to_string(),
        youtube_search_url: youtube_search(item),
        ..AppDetails::default()
    };
    add_about(item, &mut details);
    details
}

fn add_builtin_assets(item: &Json, details: &mut AppDetails) {
    match item.text("id") {
        "brightguard" => {
            let cover = "/usr/share/ashlar/brightguard-cover.png";
            if Path::new(cover).is_file() {
                details.screenshots.push(Screenshot {
                    thumb_url: cover.to_string(),
                    full_url: cover.to_string(),
                    caption: "Brightguard".to_string(),
                });
            }
        }
        "emberos" | "ember" => {
            details.source_url = "https://github.com/wilsonsamiano/emberos".to_string();
            let pic = home(".local/share/ashlar-games/emberos/ember.png");
            if pic.is_file() {
                let s = pic.to_string_lossy().into_owned();
                details.screenshots.push(Screenshot { thumb_url: s.clone(), full_url: s, caption: "Ember OS".to_string() });
            }
        }
        _ => {}
    }
    details.screenshots.extend(own_pictures(item.text("id")));
    if store::backend(item) == "web" {
        details.developer = "Wilson Samiano".to_string();
        if let Some(app) = web_apps::APPS.iter().find(|a| a.id == item.text("pkg") || a.id == item.text("id")) {
            let url = match app.source {
                web_apps::Source::Repository(repo, _) | web_apps::Source::Android(repo, _) => {
                    format!("https://github.com/wilsonsamiano/{repo}")
                }
                web_apps::Source::Site(site) => site.to_string(),
            };
            details.homepage = url.clone();
            if url.contains("github.com") {
                details.source_url = url;
            }
        }
    }
}

/// What pacman knows, which changes with every update and install, so it is never cached.
fn add_pacman_info(item: &Json, details: &mut AppDetails) {
    if store::backend(item) != "pacman" {
        return;
    }
    let Some(pkg) = item.text("pkg").split_whitespace().next() else { return };
    let (ok, text) = output(6, &["pacman", "-Qi", pkg]);
    let (ok, text) = if ok { (ok, text) } else { output(8, &["pacman", "-Si", pkg]) };
    if !ok {
        return;
    }
    let info = parse_pacman_info(&text);
    for (field, known) in [
        (&mut details.version, info.version),
        (&mut details.homepage, info.url),
        (&mut details.license, info.licenses),
        (&mut details.download_size, info.download_size),
        (&mut details.installed_size, info.installed_size),
    ] {
        if !known.is_empty() {
            *field = known;
        }
    }
    if details.summary.is_empty() {
        details.summary = info.description;
    }
}

/// Fetches full app details with 24h disk caching. Always returns a usable `AppDetails`.
pub fn fetch_details(item: &Json) -> AppDetails {
    let id = item.text("id").to_string();
    let name = item.text("name").to_string();

    // A page from before AshlarOS had a text for this app can be that of another app with its name.
    let right = |cached: &AppDetails| {
        cached.flathub_id.is_empty() || about(item).is_none() || known_flathub_id(item).as_ref() == Some(&cached.flathub_id)
    };
    if let Some(mut cached) = read_cache(&id).filter(right) {
        if cached.youtube_search_url.is_empty() {
            cached.youtube_search_url = youtube_search(item);
        }
        add_pacman_info(item, &mut cached);
        add_about(item, &mut cached);
        return cached;
    }

    let mut details = AppDetails {
        id: id.clone(),
        name: name.clone(),
        summary: item.text("desc").to_string(),
        description: item.text("desc").to_string(),
        youtube_search_url: youtube_search(item),
        ..AppDetails::default()
    };
    add_builtin_assets(item, &mut details);

    let videos = youtube_search(item);
    let query_name = youtube_search_name(item);
    let own = is_wilsons(item);
    let yt_thread = std::thread::spawn(move || if own { Vec::new() } else { fetch_youtube(&videos, &query_name) });

    let mut complete = true;
    // Flathub metadata + stats + ODRS written reviews
    if !own
        && let Some(fh_id) = fetch_flathub_id(item)
    {
        details.flathub_id = fh_id.clone();
        let fh_for_stats = fh_id.clone();
        let fh_for_odrs = fh_id.clone();
        let stats_thread = std::thread::spawn(move || {
            let url = format!("https://flathub.org/api/v2/stats/{fh_for_stats}");
            curl_get(&url, USER_AGENT, "8").and_then(|t| Json::parse(&t))
        });
        let odrs_thread = std::thread::spawn(move || fetch_odrs(&fh_for_odrs));

        let appstream_url = format!("https://flathub.org/api/v2/appstream/{fh_id}");
        if let Some(txt) = curl_get(&appstream_url, USER_AGENT, "8")
            && let Some(json) = Json::parse(&txt)
        {
            parse_flathub_appstream(&json, &mut details);
        } else {
            complete = false;
        }
        if let Ok(Some(stats)) = stats_thread.join() {
            details.installs_total = stats.number("installs_total").map(|n| n as u64);
            details.installs_month = stats.number("installs_last_month").map(|n| n as u64);
        }
        if let Ok((avg, reviews)) = odrs_thread.join() {
            details.review_count = reviews.len();
            details.avg_rating = avg;
            details.reviews = reviews;
        }
    }

    if let Ok(videos) = yt_thread.join() {
        details.videos = videos;
    }

    // Without internet the page would otherwise stay empty for a day.
    if complete && !details.videos.is_empty() {
        write_cache(&details);
    }
    add_pacman_info(item, &mut details);
    add_about(item, &mut details);
    details
}

/// Deletes what has not been downloaded lately, because screenshots add up.
pub fn tidy_cache() {
    for dir in ["media", "details"] {
        for file in fs::read_dir(cache_dir(dir)).into_iter().flatten().flatten() {
            let age = file.metadata().and_then(|about| about.modified()).ok().and_then(|when| when.elapsed().ok());
            if age.is_some_and(|age| age > KEEP) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightboxSwipe {
    Next,
    Prev,
    Close,
}

pub const BACK_EDGE_ZONE: f64 = 60.0;
pub const BACK_ACTIVATE_DX: f64 = 80.0;
pub const BACK_ARROW_SIZE: f64 = 48.0;
/// GTK scrolls a row of screenshots from 8 pixels on, and would take the finger away if this were more.
const BACK_CLAIM_DX: f64 = 8.0;
const BACK_ARROW_MAX_X: f64 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackArrowPose {
    pub x: f64,
    pub y: f64,
    pub opacity: f64,
    pub ready: bool,
}

/// Whether a touch started inside the left-edge zone for the browser-style back arrow.
pub fn back_edge_start(start_x: f64) -> bool {
    (0.0..=BACK_EDGE_ZONE).contains(&start_x)
}

/// Whether a rightward drag from the left edge clearly intends to go back
/// (and should claim the pointer before scrolling or text selection begins).
pub fn should_claim_back_edge(dx: f64, dy: f64) -> bool {
    dx >= BACK_CLAIM_DX && dx > dy.abs() * 1.4
}

/// Whether a released left-edge drag has travelled far enough to navigate back.
pub fn back_edge_commit(dx: f64, dy: f64) -> bool {
    dx >= BACK_ACTIVATE_DX && dx > dy.abs() * 1.25
}

/// Computes the floating left-edge back arrow position, opacity, and ready state.
pub fn back_arrow_pose(start_y: f64, dx: f64, dy: f64, area_height: f64) -> Option<BackArrowPose> {
    if dx <= 4.0 || (dx < BACK_CLAIM_DX && dy.abs() > dx * 1.2) {
        return None;
    }
    let t = (dx / BACK_ACTIVATE_DX).clamp(0.0, 1.0);
    let extra = ((dx - BACK_ACTIVATE_DX).max(0.0) * 0.12).min(12.0);
    let x = -BACK_ARROW_SIZE + (BACK_ARROW_SIZE + BACK_ARROW_MAX_X) * t + extra;
    let max_y = (area_height - BACK_ARROW_SIZE - 16.0).max(16.0);
    let raw_y = start_y - BACK_ARROW_SIZE * 0.5;
    let y = if area_height > 0.0 { raw_y.clamp(16.0, max_y) } else { raw_y.max(16.0) };
    let opacity = (dx / 36.0).clamp(0.15, 1.0);
    let ready = back_edge_commit(dx, dy);
    Some(BackArrowPose { x, y, opacity, ready })
}

/// Whether a drag on the screenshot lightbox clearly intends to swipe between
/// photos or swipe down to close.
pub fn should_claim_lightbox_swipe(dx: f64, dy: f64) -> bool {
    (dx.abs() >= 24.0 && dx.abs() > dy.abs() * 1.3) || (dy >= 36.0 && dy > dx.abs() * 1.5)
}

/// Classifies a completed drag on the screenshot lightbox.
pub fn lightbox_swipe(dx: f64, dy: f64, count: usize) -> Option<LightboxSwipe> {
    if dx <= -55.0 && dx.abs() > dy.abs() * 1.3 {
        (count > 1).then_some(LightboxSwipe::Next)
    } else if dx >= 55.0 && dx.abs() > dy.abs() * 1.3 {
        Some(if count > 1 { LightboxSwipe::Prev } else { LightboxSwipe::Close })
    } else if dy >= 90.0 && dy > dx.abs() * 1.5 {
        Some(LightboxSwipe::Close)
    } else {
        None
    }
}

/// Returns an already-cached local path for a screenshot or thumbnail without hitting the network.
pub fn cached_media(url_or_path: &str) -> Option<PathBuf> {
    if url_or_path.is_empty() {
        return None;
    }
    let as_path = Path::new(url_or_path);
    if as_path.is_absolute() {
        return as_path.is_file().then(|| as_path.to_path_buf());
    }
    if !url_or_path.starts_with("https://") {
        return None;
    }
    let target = cache_dir("media").join(format!("{:016x}.img", fnv1a(url_or_path)));
    fs::metadata(&target).is_ok_and(|m| m.is_file() && m.len() > 0).then_some(target)
}

/// Returns a local file path for a screenshot/thumbnail, downloading and caching remote HTTPS URLs.
pub fn download_media(url_or_path: &str) -> Option<PathBuf> {
    if let Some(path) = cached_media(url_or_path) {
        return Some(path);
    }
    if !url_or_path.starts_with("https://") {
        return None;
    }
    let dir = cache_dir("media");
    fs::create_dir_all(&dir).ok()?;
    let target = dir.join(format!("{:016x}.img", fnv1a(url_or_path)));
    // The next screenshot may already be on its way when someone swipes to it, so each download has its own file.
    static DOWNLOADS: AtomicUsize = AtomicUsize::new(0);
    let number = DOWNLOADS.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{:016x}.{}.{number}.tmp", fnv1a(url_or_path), std::process::id()));
    let status = Command::new("curl")
        .args(["-fsSLg", "--proto", "=https", "--max-time", "10", "--max-filesize", "8388608", "-A", USER_AGENT, "-o"])
        .arg(&tmp)
        .arg(url_or_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if !status.success() || !fs::metadata(&tmp).is_ok_and(|m| m.len() > 0) {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    fs::rename(&tmp, &target).ok()?;
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_appstream_html_to_clean_text() {
        let html = "<p>Fast &amp; free editor.</p><ul><li>Layers</li><li>Filters &lt;PRO&gt;</li></ul><p>Line 1<br/>Line 2</p>";
        assert_eq!(html_to_text(html), "Fast & free editor.\n\n• Layers\n• Filters <PRO>\n\nLine 1\nLine 2");
    }

    #[test]
    fn parses_pacman_info() {
        let raw = "Repository      : extra\nName            : vlc\nVersion         : 3.0.21-1\nDescription     : Multi-platform MPEG, VCD/DVD,\n                  and DivX player\nURL             : https://www.videolan.org/vlc/\nLicenses        : GPL-2.0-or-later\nDownload Size   : 12.34 MiB\nInstalled Size  : 60.12 MiB\nPackager        : Arch\n";
        let info = parse_pacman_info(raw);
        assert_eq!(info.version, "3.0.21-1");
        assert_eq!(info.description, "Multi-platform MPEG, VCD/DVD, and DivX player");
        assert_eq!(info.url, "https://www.videolan.org/vlc/");
        assert_eq!(info.license_or_empty(), "GPL-2.0-or-later");
        assert_eq!(info.download_size, "12.34 MiB");
        assert_eq!(info.installed_size, "60.12 MiB");
    }

    impl PacmanInfo {
        fn license_or_empty(&self) -> &str {
            &self.licenses
        }
    }

    #[test]
    fn strictly_matches_flathub_hits() {
        let item = Json::parse(r#"{"id":"vlc","name":"VLC","pkg":"vlc"}"#).unwrap();
        let hits = Json::parse(r#"[{"app_id":"com.example.Other","name":"Other"},{"app_id":"org.videolan.VLC","name":"VLC"}]"#).unwrap();
        assert_eq!(match_flathub_hit(&item, hits.list()).as_deref(), Some("org.videolan.VLC"));
        let bad = Json::parse(r#"[{"app_id":"com.example.VlcHelper","name":"VLC Helper"}]"#).unwrap();
        assert_eq!(match_flathub_hit(&item, bad.list()), None);
    }

    #[test]
    fn apps_with_a_text_of_their_own_are_not_mixed_up_with_others() {
        let warp = object([("id", "warp".into()), ("name", "Warp".into()), ("backend", "ai".into()), ("desc", "Terminal".into())]);
        assert_eq!(fetch_flathub_id(&warp), None);
        let details = first_details(&warp);
        assert_eq!((details.developer.as_str(), details.homepage.as_str()), ("Warp", "https://www.warp.dev/"));
        assert!(details.description.contains("terminal") && details.summary == "Terminal");
        assert!(details.youtube_search_url.ends_with("Warp+AI+review") && !is_wilsons(&warp));
        let game = object([("id", "tic-tac-toe".into()), ("backend", "builtin".into())]);
        assert!(is_wilsons(&game));
        assert_eq!(first_details(&game).source_url, "https://github.com/wilsonsamiano/tic-tac-toe");
    }

    #[test]
    fn parses_flathub_appstream_and_prefers_png() {
        let raw = r#"{
            "name":"GIMP","developer_name":"The GIMP team","project_license":"GPL-3.0+",
            "summary":"Image editor","description":"<p>Edit <b>photos</b>.</p>",
            "urls":{"homepage":"https://gimp.org","vcs-browser":"https://gitlab.gnome.org/GNOME/gimp"},
            "categories":["Graphics","2DGraphics"],
            "releases":[{"version":"3.0.0","description":"<p>Major update</p>"}],
            "screenshots":[{"caption":"Main window","sizes":[
                {"width":"1920","src":"https://dl.flathub.org/a_orig.png"},
                {"width":"624","src":"https://dl.flathub.org/a_624.png"},
                {"width":"1248","src":"https://dl.flathub.org/a_1248.webp"}
            ]}]
        }"#;
        let mut d = AppDetails::default();
        parse_flathub_appstream(&Json::parse(raw).unwrap(), &mut d);
        assert_eq!(d.developer, "The GIMP team");
        assert_eq!(d.version, "3.0.0");
        assert_eq!(d.release_notes, "Major update");
        assert_eq!(d.description, "Edit photos.");
        assert_eq!(d.screenshots.len(), 1);
        assert_eq!(d.screenshots[0].thumb_url, "https://dl.flathub.org/a_624.png");
        assert_eq!(d.screenshots[0].full_url, "https://dl.flathub.org/a_orig.png");
    }

    #[test]
    fn parses_odrs_written_reviews() {
        let raw = r#"[
            {"app_id":"org.gimp.GIMP","rating":100,"summary":"Great","description":"Works fast.","user_display":"Alex","version":"3.0","date_created":1735689600},
            {"app_id":"org.other.App","rating":20,"summary":"Wrong app","description":"Should be skipped.","user_display":"Other"},
            {"app_id":"org.gimp.GIMP","rating":60,"summary":"Okay","description":"Good enough.","user_display":"","version":"2.10","date_created":0},
            {"rating":80,"summary":"","description":"","user_display":"Empty"}
        ]"#;
        let (avg, reviews) = parse_odrs_reviews_for("org.gimp.GIMP", &Json::parse(raw).unwrap());
        assert_eq!(reviews.len(), 2);
        assert_eq!(reviews[0].rating, 5);
        assert_eq!(reviews[0].date, "2025-01-01");
        assert_eq!(reviews[1].rating, 3);
        assert_eq!(reviews[1].author, "Community User");
        assert!((avg.unwrap() - 4.0).abs() < 1e-4);
    }

    #[test]
    fn parses_odrs_avg_matches_returned_reviews() {
        let raw = r#"[
            {"rating":100,"summary":"1","description":"a"},
            {"rating":100,"summary":"2","description":"b"},
            {"rating":100,"summary":"3","description":"c"},
            {"rating":100,"summary":"4","description":"d"},
            {"rating":100,"summary":"5","description":"e"},
            {"rating":100,"summary":"6","description":"f"},
            {"rating":20,"summary":"7","description":"g"},
            {"rating":20,"summary":"8","description":"h"}
        ]"#;
        let (avg, reviews) = parse_odrs_reviews(&Json::parse(raw).unwrap());
        assert_eq!(reviews.len(), 6);
        assert!((avg.unwrap() - 5.0).abs() < 1e-4);
    }

    #[test]
    fn cleans_youtube_queries_and_filters_irrelevant_videos() {
        let ollama = object([("id", "ollama".into()), ("name", "Ollama".into()), ("category", "AI Apps".into()), ("backend", "pacman".into())]);
        assert!(youtube_search(&ollama).ends_with("Ollama+AI+review"));
        let steam = object([("id", "steam".into()), ("name", "Steam".into()), ("category", "Gaming".into()), ("backend", "pacman".into())]);
        assert!(youtube_search(&steam).ends_with("Steam+review"));
        let vesktop = object([("id", "vesktop".into()), ("name", "Vesktop (Discord)".into()), ("category", "Communication".into()), ("backend", "flatpak".into())]);
        assert!(youtube_search(&vesktop).ends_with("Vesktop+app+review"));
        let gufw = object([("id", "gufw".into()), ("name", "Firewall (GUFW)".into()), ("category", "Utilities".into()), ("backend", "pacman".into())]);
        assert!(youtube_search(&gufw).ends_with("GUFW+app+review"));
        let clocks = object([("id", "gnome-clocks".into()), ("name", "Clocks".into()), ("category", "Utilities".into()), ("backend", "flatpak".into())]);
        assert!(youtube_search(&clocks).ends_with("GNOME+Clocks+app+review"));

        let html = r#"<script>var ytInitialData = {"x":[
            {"videoRenderer":{"videoId":"bad1","title":{"simpleText":"Best iPhone Apps 2026"},"lengthText":{"simpleText":"9:00"}}},
            {"videoRenderer":{"videoId":"good1","title":{"simpleText":"VLC Media Player Review"},"lengthText":{"simpleText":"4:30"}}}
        ]};</script>"#;
        let vids = parse_youtube_reviews_for("VLC Media Player", html);
        assert_eq!(vids.len(), 1);
        assert_eq!(vids[0].video_id, "good1");
    }

    #[test]
    fn parses_youtube_video_renderers() {
        let html = r#"<script>var ytInitialData = {"x":[{"videoRenderer":{"videoId":"abc123","title":{"runs":[{"text":"GIMP 3 Review"}]},"ownerText":{"runs":[{"text":"TechCh"}]},"shortViewCountText":{"simpleText":"12K"},"lengthText":{"simpleText":"10:05"}}},{"videoRenderer":{"videoId":"abc123","title":{"runs":[{"text":"Dup"}]},"lengthText":{"simpleText":"1:00"}}},{"videoRenderer":{"videoId":"live1","title":{"runs":[{"text":"Live Stream"}]}}},{"videoRenderer":{"videoId":"xyz789","title":{"simpleText":"Full Walkthrough"},"longBylineText":{"runs":[{"text":"LinuxLab"}]},"shortViewCountText":{"simpleText":"5K"},"lengthText":{"simpleText":"8:30"}}}]};</script>"#;
        let vids = parse_youtube_reviews(html);
        assert_eq!(vids.len(), 2);
        assert_eq!(vids[0].video_id, "abc123");
        assert_eq!(vids[0].channel, "TechCh");
        assert_eq!(vids[0].duration, "10:05");
        assert_eq!(vids[1].video_id, "xyz789");
        assert_eq!(vids[1].channel, "LinuxLab");
    }

    #[test]
    fn formats_counts_stars_and_cache_roundtrip() {
        assert_eq!(format_count(4_026_700), "4.0M");
        assert_eq!(format_count(54_809), "54.8K");
        assert_eq!(format_count(820), "820");
        assert_eq!(stars_text(4), "★★★★☆");

        let d = AppDetails {
            id: "gimp".into(),
            name: "GIMP".into(),
            installs_total: Some(4_000_000),
            avg_rating: Some(4.5),
            review_count: 2,
            screenshots: vec![Screenshot { thumb_url: "t".into(), full_url: "f".into(), caption: "c".into() }],
            reviews: vec![WrittenReview { author: "A".into(), rating: 5, summary: "S".into(), body: "B".into(), version: "3".into(), date: "2025-01-01".into() }],
            videos: vec![VideoReview { video_id: "v1".into(), title: "T".into(), channel: "C".into(), views: "1K".into(), duration: "5:00".into(), thumb_url: "th".into(), watch_url: "w".into() }],
            ..AppDetails::default()
        };
        let back = details_from_json(&details_to_json(&d)).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn classifies_left_edge_back_gesture() {
        assert!(back_edge_start(0.0));
        assert!(back_edge_start(25.0));
        assert!(back_edge_start(60.0));
        assert!(!back_edge_start(-1.0));
        assert!(!back_edge_start(61.0));
        assert!(!back_edge_start(200.0));

        assert!(should_claim_back_edge(20.0, 5.0));
        assert!(should_claim_back_edge(8.0, 0.0));
        assert!(!should_claim_back_edge(7.0, 0.0));
        assert!(!should_claim_back_edge(-30.0, 0.0));
        assert!(!should_claim_back_edge(20.0, 20.0));

        assert!(back_edge_commit(85.0, 10.0));
        assert!(!back_edge_commit(60.0, 0.0));
        assert!(!back_edge_commit(90.0, 90.0));
        assert!(!back_edge_commit(-90.0, 0.0));

        assert_eq!(back_arrow_pose(200.0, 3.0, 0.0, 600.0), None);
        assert_eq!(back_arrow_pose(200.0, 7.0, 20.0, 600.0), None);

        let mid = back_arrow_pose(200.0, 20.0, 0.0, 600.0).unwrap();
        assert!(mid.x < 0.0);
        assert!(!mid.ready);

        let full = back_arrow_pose(200.0, 80.0, 0.0, 600.0).unwrap();
        assert!((full.x - 24.0).abs() < 1e-6);
        assert!((full.opacity - 1.0).abs() < 1e-6);
        assert!(full.ready);

        let over = back_arrow_pose(200.0, 160.0, 0.0, 600.0).unwrap();
        assert!(over.x > 24.0 && over.x <= 36.0);
        assert!(over.ready);

        assert_eq!(back_arrow_pose(0.0, 80.0, 0.0, 600.0).unwrap().y, 16.0);
        assert_eq!(back_arrow_pose(900.0, 80.0, 0.0, 600.0).unwrap().y, 536.0);
    }

    #[test]
    fn classifies_lightbox_swipes() {
        assert_eq!(lightbox_swipe(-70.0, 10.0, 3), Some(LightboxSwipe::Next));
        assert_eq!(lightbox_swipe(70.0, 10.0, 3), Some(LightboxSwipe::Prev));
        assert_eq!(lightbox_swipe(5.0, 110.0, 3), Some(LightboxSwipe::Close));
        assert_eq!(lightbox_swipe(70.0, 10.0, 1), Some(LightboxSwipe::Close));
        assert_eq!(lightbox_swipe(-70.0, 10.0, 1), None);
        assert_eq!(lightbox_swipe(-30.0, 5.0, 3), None);
        assert_eq!(lightbox_swipe(30.0, 5.0, 3), None);
        assert_eq!(lightbox_swipe(60.0, 60.0, 3), None);
        assert_eq!(lightbox_swipe(5.0, 50.0, 3), None);

        assert!(should_claim_lightbox_swipe(-28.0, 5.0));
        assert!(should_claim_lightbox_swipe(28.0, 5.0));
        assert!(should_claim_lightbox_swipe(5.0, 40.0));
        assert!(!should_claim_lightbox_swipe(15.0, 0.0));
        assert!(!should_claim_lightbox_swipe(30.0, 30.0));
    }
}
