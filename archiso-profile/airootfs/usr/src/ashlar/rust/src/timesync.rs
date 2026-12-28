//! The clock and the time zone. The clock comes from time servers, or from the answers of web servers where a network
//! lets nothing else through.

use crate::json::{Json, object};
use crate::recipes::{Result, delete};
use crate::{clock, output};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ZONES: &str = "/usr/share/zoneinfo";
/// systemd-timesyncd makes it anew whenever it is started and has got the time.
const SYNCED: &str = "/run/systemd/timesync/synchronized";
const WHO: &str = "AshlarOS-TimeSync/1.0";
/// Without encryption, as certificates look wrong while the clock is
const WEB_SERVERS: [&str; 3] = ["http://clients3.google.com/generate_204", "http://archlinux.org", "http://neverssl.com"];
const WHERE_AM_I: [&str; 2] = ["https://ipapi.co/timezone", "http://ip-api.com/line/?fields=timezone"];
const FORMAT: &str = "%Y-%m-%d %H:%M %Z";

/// The file of a time zone like "Europe/Paris"
fn zone_file(zone: &str) -> Option<PathBuf> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/_+-".contains(c);
    if zone.is_empty() || zone.starts_with(['/', '-']) || !zone.chars().all(is_plain) {
        return None;
    }
    // There are other files in that folder, too.
    let (file, mut start) = (Path::new(ZONES).join(zone), [0; 4]);
    fs::File::open(&file).and_then(|mut file| file.read_exact(&mut start)).ok()?;
    (start == *b"TZif").then_some(file)
}

/// The seconds since 1970 of a date like "Mon, 28 Dec 2026 22:31:20 GMT"
fn seconds(date: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let words: Vec<&str> = date.split_whitespace().collect();
    let [_, day, month, year, time, "GMT"] = words[..] else { return None };
    let month = MONTHS.iter().position(|name| *name == month)? as i64 + 1;
    let (day, year): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    let time: Vec<i64> = time.split(':').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    let [hour, minute, second] = time[..] else { return None };
    // Before 2024 it is the server whose clock is wrong.
    let ranges = (2024..2100).contains(&year) && (1..=31).contains(&day);
    if !ranges || !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    // Counted in years that begin in March, so that a leap day is the last one
    let (years, months) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = years * 365 + years / 4 - years / 100 + years / 400 + (months * 153 + 2) / 5 + day - 1 - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn date_in(headers: &str) -> Option<i64> {
    headers.lines().filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("date")).and_then(|(_, date)| seconds(date))
}

fn from_web_servers() -> Option<i64> {
    WEB_SERVERS.iter().find_map(|address| date_in(&output(6, &["curl", "-sI", "--max-time", "4", "-A", WHO, address]).1))
}

/// Sets the clock now.
pub fn sync() -> Result {
    // Time servers from now on, also when they do not answer today
    let _ = output(10, &["timedatectl", "set-ntp", "true"]);
    let _ = output(10, &["systemctl", "restart", "systemd-timesyncd"]);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        if Path::new(SYNCED).exists() {
            println!("Synced via NTP: {}", clock::text(FORMAT));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let now = from_web_servers().ok_or("could not get the time. Check the Wi-Fi connection.")?;
    if !output(5, &["date", "-u", "-s", &format!("@{now}")]).0 {
        return Err("only root may set the clock".into());
    }
    let _ = output(10, &["hwclock", "--systohc", "--utc"]);
    println!("Synced via HTTP Date: {}", clock::text(FORMAT));
    Ok(())
}

pub fn set_zone(zone: &str) -> Result {
    let file = zone_file(zone).ok_or_else(|| format!("there is no time zone {zone}"))?;
    if !output(10, &["timedatectl", "set-timezone", zone]).0 {
        // Without systemd, as while installing
        let new = Path::new("/etc/.localtime.ashlar-new");
        delete(new)?;
        let set = std::os::unix::fs::symlink(file, new).and_then(|()| fs::rename(new, "/etc/localtime"));
        set.map_err(|error| format!("could not set the time zone: {error}"))?;
    }
    println!("Time zone set to {zone}");
    Ok(())
}

/// Sets the time zone of the place where this network is.
pub fn find_zone() -> Result {
    let zone = WHERE_AM_I.iter().find_map(|address| {
        let (worked, answer) = output(7, &["curl", "-fsSL", "--max-time", "5", "-A", WHO, address]);
        let zone = answer.lines().next().unwrap_or_default().trim().to_string();
        (worked && zone_file(&zone).is_some()).then_some(zone)
    });
    set_zone(&zone.ok_or("could not find out the time zone")?)
}

pub fn status() -> Json {
    let link = fs::read_link("/etc/localtime").unwrap_or_default().to_string_lossy().into_owned();
    let zone = link.split_once("zoneinfo/").map_or("UTC", |(_, zone)| zone);
    let synced = output(5, &["timedatectl", "show", "-p", "NTPSynchronized", "--value"]).1.trim() == "yes";
    object([("timezone", zone.into()), ("ntp_synced", synced.into()), ("local_time", clock::text("%Y-%m-%d %H:%M:%S %Z").as_str().into())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_date_of_web_servers() {
        for date in [
            "Mon, 28 Dec 2026 22:31:20 GMT",
            "Thu, 29 Feb 2024 00:00:00 GMT",
            "Fri, 01 Mar 2024 23:59:59 GMT",
            "Sat, 31 Dec 2050 12:00:00 GMT",
            "Mon, 01 Jan 2029 00:00:01 GMT",
        ] {
            let real = std::process::Command::new("date").args(["-u", "-d", date, "+%s"]).output().unwrap();
            assert_eq!(seconds(date).unwrap().to_string(), String::from_utf8_lossy(&real.stdout).trim(), "{date}");
        }
        for wrong in ["", "Mon, 01 Jan 2001 00:00:00 GMT", "Mon, 28 Dec 2026 25:00:00 GMT", "Mon, 28 Dec 2026 22:31 GMT", "28 Dec 2026"] {
            assert_eq!(seconds(wrong), None, "{wrong}");
        }
        assert_eq!(date_in("HTTP/1.1 204 No Content\r\ndate: Mon, 28 Dec 2026 22:31:20 GMT\r\n"), Some(1_798_497_080));
        assert_eq!(date_in("HTTP/1.1 200 OK\r\n"), None);
    }

    #[test]
    fn only_time_zones_are_time_zones() {
        assert!(zone_file("Etc/GMT+7").is_some() && zone_file("America/Denver").is_some());
        for wrong in ["", "tzdata.zi", "leapseconds", "America", "../zoneinfo/UTC", "/usr/share/zoneinfo/UTC", "-h", "No/Where"] {
            assert_eq!(zone_file(wrong), None, "{wrong}");
        }
    }
}
