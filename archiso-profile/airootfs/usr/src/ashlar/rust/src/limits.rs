//! How much of the user's AI subscriptions is used, and when their limits start again. Each AI is asked with its own
//! program, which costs nothing of the limit. Nobody's sign-in is read here.

use crate::ai_apps;
use crate::json::Json;
use crate::solitaire::day_number;
use crate::{clock, output};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const FIVE_HOURS: i64 = 5 * HOUR;
const WEEK: i64 = 7 * DAY;
const MONTH: i64 = 30 * DAY;

#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    /// The models it is for, "" when it is for all of them
    pub models: String,
    /// From 0 to 1
    pub used: f64,
    /// In seconds since 1970. None: it has not begun.
    pub resets: Option<i64>,
    /// In seconds
    pub lasts: i64,
}

/// An AI app that is installed
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub app: &'static str,
    /// None when it did not say
    pub limits: Option<Vec<Limit>>,
}

struct Source {
    id: &'static str,
    app: &'static str,
    /// What it is asked with. In UTC, as Claude writes its times for people.
    words: &'static [&'static str],
    read: fn(&str, i64) -> Option<Vec<Limit>>,
}

const SOURCES: [Source; 3] = [
    Source {
        id: "claude-code",
        app: "Claude",
        // Without the user's additions it answers sooner, and it leaves no chat behind.
        words: &["claude", "-p", "/usage", "--safe-mode", "--strict-mcp-config", "--no-session-persistence", "--output-format", "json"],
        read: from_claude,
    },
    Source { id: "agy", app: "Antigravity", words: &["agy", "--no-server", "usage", "--json"], read: from_agy },
    Source { id: "grok", app: "Grok", words: &["grok", "usage", "--json"], read: from_grok },
];

/// Asks all that are installed, at the same time. Takes some seconds.
pub fn ask() -> Vec<Account> {
    let path = format!("PATH={}", ai_apps::path().to_string_lossy());
    let here = SOURCES.iter().filter(|source| ai_apps::installed(source.id));
    std::thread::scope(|scope| {
        let asked: Vec<_> = here
            .map(|source| {
                let words = [&["env", "TZ=UTC", path.as_str()], source.words].concat();
                (source, scope.spawn(move || (source.read)(&output(30, &words).1, clock::seconds())))
            })
            .collect();
        asked.into_iter().map(|(source, answer)| Account { app: source.app, limits: answer.join().ok().flatten() }).collect()
    })
}

// ---- What they answer

fn some(limits: Vec<Limit>) -> Option<Vec<Limit>> {
    (!limits.is_empty()).then_some(limits)
}

/// Lines such as "Current week (all models): 60% used · day 4 of 7 · resets Jan 4, 11am (UTC)"
fn from_claude(answer: &str, now: i64) -> Option<Vec<Limit>> {
    let answer = Json::parse(answer)?;
    let limit = |line: &str| {
        let (name, rest) = line.strip_prefix("Current ")?.split_once(": ")?;
        let used: f64 = rest.split_once("% used")?.0.trim().parse().ok()?;
        let lasts = if name.starts_with("session") { FIVE_HOURS } else if name.starts_with("week") { WEEK } else { return None };
        let models = name.split_once('(').map_or("", |(_, models)| models.trim_end_matches(')'));
        let resets = rest.split_once("resets ").and_then(|(_, when)| written_time(when.split_once(" (UTC)")?.0, now));
        let models = if models == "all models" { "" } else { models }.to_string();
        Some(Limit { models, used: (used / 100.0).clamp(0.0, 1.0), resets, lasts })
    };
    some(answer.text("result").lines().filter_map(limit).collect())
}

/// "Jan 4, 2027, 11:30am", also without the year or the whole date
fn written_time(text: &str, now: i64) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (date, time) = text.rsplit_once(", ").unwrap_or(("", text));
    let (time, afternoon) = match time.strip_suffix("am") {
        Some(time) => (time, 0),
        None => (time.strip_suffix("pm")?, 12),
    };
    let (hour, minute) = time.split_once(':').unwrap_or((time, "0"));
    let (hour, minute): (i64, i64) = (hour.parse().ok()?, minute.parse().ok()?);
    if !(1..=12).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let of_day = (hour % 12 + afternoon) * HOUR + minute * 60;
    // It was written a moment ago, and may just have passed.
    let soon = now - HOUR;
    if date.is_empty() {
        let today = now.div_euclid(DAY) * DAY + of_day;
        return Some(if today < soon { today + DAY } else { today });
    }
    let (date, year) = match date.split_once(", ") {
        Some((date, year)) => (date, Some(year.parse::<i32>().ok()?)),
        None => (date, None),
    };
    let (month, day) = date.split_once(' ')?;
    let month = MONTHS.iter().position(|name| *name == month)? as i32 + 1;
    let day: i32 = day.parse().ok()?;
    let at = |year| i64::from(day_number((year, month, day))) * DAY + of_day;
    match year {
        Some(year) => Some(at(year)),
        None => {
            let this_year = 1970 + (now / (365 * DAY + DAY / 4)) as i32;
            (this_year - 1..=this_year + 1).map(at).find(|time| *time >= soon)
        }
    }
}

/// "2027-01-03T05:54:29Z"
fn utc(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let numbers = |text: &str, sign| text.split(sign).map(|part| part.parse().ok()).collect::<Option<Vec<i32>>>();
    let [year, month, day] = numbers(date, '-')?[..] else { return None };
    let [hour, minute, second] = numbers(time.split('.').next()?, ':')?[..] else { return None };
    let in_range = (1970..3000).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    in_range.then(|| i64::from(day_number((year, month, day))) * DAY + i64::from(hour * 3600 + minute * 60 + second))
}

fn from_agy(answer: &str, _: i64) -> Option<Vec<Limit>> {
    let answer = Json::parse(answer)?;
    let mut limits = Vec::new();
    for group in answer.get("command")?.get("data")?.get("groups")?.list() {
        let models = group.text("name").trim_end_matches(" Models").trim_end_matches(" models");
        for limit in group.get("buckets").map_or(&[][..], Json::list) {
            let lasts = match limit.text("window") {
                "5h" => FIVE_HOURS,
                "weekly" => WEEK,
                _ => continue,
            };
            // The one for 5 hours does not count once the week is used up.
            let Some(left) = limit.number("remaining_fraction").filter(|_| !limit.flag("disabled", false)) else { continue };
            let resets = utc(limit.text("reset_time"));
            limits.push(Limit { models: models.into(), used: (1.0 - left).clamp(0.0, 1.0), resets, lasts });
        }
    }
    // The shorter one first, as Claude does
    limits.sort_by(|a, b| a.models.cmp(&b.models).reverse().then(a.lasts.cmp(&b.lasts)));
    some(limits)
}

/// As its manual says (17-sessions.md). The version of December 2026 refuses to answer most users.
fn from_grok(answer: &str, _: i64) -> Option<Vec<Limit>> {
    let answer = Json::parse(answer)?;
    let lasts = if answer.text("period") == "monthly" { MONTH } else { WEEK };
    let used = (answer.number("usedPercent")? / 100.0).clamp(0.0, 1.0);
    Some(vec![Limit { models: String::new(), used, resets: utc(answer.text("resetsAt")), lasts }])
}

/// How to order the limits in Settings -> Apps & AI -> Your Limits
pub const SORT_RESET: &str = "reset";
pub const SORT_MANUAL: &str = "manual";

/// Flattens `accounts` into `(app, limit)` entries ordered by soonest reset, or by `manual` key order.
pub fn ordered<'a>(accounts: &'a [Account], sort: &str, manual: &[String]) -> Vec<(&'a str, &'a Limit)> {
    let mut entries: Vec<(&'a str, &'a Limit)> = accounts
        .iter()
        .flat_map(|account| account.limits.iter().flatten().map(move |limit| (account.app, limit)))
        .collect();
    // Always break ties (and order new entries) by soonest reset, then shorter window, then name.
    entries.sort_by(|(app_a, a), (app_b, b)| {
        let reset_key = |limit: &Limit| (limit.resets.is_none(), limit.resets.unwrap_or(i64::MAX));
        reset_key(a)
            .cmp(&reset_key(b))
            .then_with(|| a.lasts.cmp(&b.lasts))
            .then_with(|| a.name(app_a).cmp(&b.name(app_b)))
    });
    if sort == SORT_MANUAL && !manual.is_empty() {
        entries.sort_by_key(|(app, limit)| {
            let key = limit.name(app);
            manual.iter().position(|name| name == &key).unwrap_or(usize::MAX)
        });
    }
    entries
}

// ---- In words

impl Limit {
    /// "Claude · 5 hours"
    pub fn name(&self, app: &str) -> String {
        let length = match self.lasts {
            FIVE_HOURS => "5 hours",
            WEEK => "Week",
            _ => "Month",
        };
        let models = if self.models.is_empty() { String::new() } else { format!(" · {}", self.models) };
        format!("{app}{models} · {length}")
    }

    /// How much is used, how much of the time is over, and when it starts again
    pub fn about(&self, now: i64) -> String {
        let percent = |part: f64| (part * 100.0).round() as i64;
        let used = if self.used >= 1.0 { "Used up".to_string() } else { format!("{} % used", percent(self.used)) };
        let Some(resets) = self.resets else { return format!("{used}. The time starts with your next message.") };
        let left = resets - now;
        if left <= 0 {
            return "It has just started again.".into();
        }
        let over = percent(1.0 - left as f64 / self.lasts as f64).clamp(0, 100);
        let days = clock::day_of(resets) - clock::day_of(now);
        let day = match days {
            0 => "today".to_string(),
            1 => "tomorrow".to_string(),
            2..7 => clock::text_at(resets, "%A"),
            _ => clock::text_at(resets, "%A, %B %-d"),
        };
        let time = clock::text_at(resets, "%-I:%M %p");
        // A month is not always as long as `lasts`.
        let over = if self.lasts == MONTH { String::new() } else { format!(", {over} % of the time is over") };
        format!("{used}{over}. Resets {day} at {time}, in {}.", how_long(left))
    }
}

fn how_long(seconds: i64) -> String {
    let (days, hours, minutes) = (seconds / DAY, seconds % DAY / HOUR, seconds % HOUR / 60);
    match (days, hours, minutes) {
        (0, 0, _) => format!("{} min", minutes.max(1)),
        (0, _, _) => format!("{hours} h {minutes} min"),
        (1, _, _) => format!("1 day {hours} h"),
        _ => format!("{days} days {hours} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-01 05:40 UTC
    const NOW: i64 = 1_798_782_000;

    fn limit(models: &str, used: f64, resets: Option<&str>, lasts: i64) -> Limit {
        Limit { models: models.into(), used, resets: resets.map(|time| utc(time).unwrap()), lasts }
    }

    #[test]
    fn reads_times() {
        assert_eq!(utc("2027-01-01T05:40:00Z"), Some(NOW));
        assert_eq!(utc("2027-01-01T05:40:00.123Z"), Some(NOW));
        for wrong in ["", "2027-13-01T05:40:00Z", "2027-01-01", "x-01-01T05:40:00Z"] {
            assert_eq!(utc(wrong), None, "{wrong}");
        }
        for (text, time) in [
            ("Jan 1, 8:10am", "2027-01-01T08:10:00Z"), ("Jan 4, 11am", "2027-01-04T11:00:00Z"),
            ("Jan 4, 2027, 12pm", "2027-01-04T12:00:00Z"), ("12:30am", "2027-01-02T00:30:00Z"), ("8pm", "2027-01-01T20:00:00Z"),
        ] {
            assert_eq!(written_time(text, NOW), utc(time), "{text}");
        }
        // Over the end of the year
        assert_eq!(written_time("Jan 2, 1am", NOW - 2 * DAY), utc("2027-01-02T01:00:00Z"));
        assert_eq!(written_time("Dec 31, 1pm", NOW - 2 * DAY), utc("2026-12-31T13:00:00Z"));
        for wrong in ["", "Foo 4, 11am", "Jan 4, 13am", "Jan 4", "soon"] {
            assert_eq!(written_time(wrong, NOW), None, "{wrong}");
        }
    }

    #[test]
    fn reads_claude() {
        let answer = r#"{"result":"You are using your subscription\n\nCurrent session: 23% used · 2h 23m of 5h · resets Jan 1, 8:10am (UTC)\nCurrent week (all models): 60% used · day 4 of 7 · resets Jan 4, 11am (UTC)\nCurrent week (Opus): 0% used\n\nLast 24h · 1005 requests\n  85%  Start fresh"}"#;
        let found = [
            limit("", 0.23, Some("2027-01-01T08:10:00Z"), FIVE_HOURS),
            limit("", 0.6, Some("2027-01-04T11:00:00Z"), WEEK),
            limit("Opus", 0.0, None, WEEK),
        ];
        assert_eq!(from_claude(answer, NOW).unwrap(), found);
        assert_eq!(from_claude(r#"{"result":"Please sign in"}"#, NOW), None);
        assert_eq!(from_claude("", NOW), None);
    }

    #[test]
    fn reads_agy() {
        let answer = r#"{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","remaining_fraction":0.75,"reset_time":"2027-01-03T05:54:29Z"},{"window":"5h","remaining_fraction":1,"reset_time":"2027-01-01T09:58:32Z"}]},{"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":0,"reset_time":"2027-01-03T21:54:06Z"},{"window":"5h","disabled":true,"remaining_fraction":1}]}]}}}"#;
        let found = [
            limit("Gemini", 0.0, Some("2027-01-01T09:58:32Z"), FIVE_HOURS),
            limit("Gemini", 0.25, Some("2027-01-03T05:54:29Z"), WEEK),
            limit("Claude and GPT", 1.0, Some("2027-01-03T21:54:06Z"), WEEK),
        ];
        assert_eq!(from_agy(answer, NOW).unwrap(), found);
        assert_eq!(from_agy("{}", NOW), None);
    }

    #[test]
    fn reads_grok() {
        let answer = r#"{"status":"ok","plan":"Pro","period":"weekly","usedPercent":42.5,"resetsAt":"2027-01-08T00:00:00Z"}"#;
        assert_eq!(from_grok(answer, NOW).unwrap(), [limit("", 0.425, Some("2027-01-08T00:00:00Z"), WEEK)]);
        assert_eq!(from_grok(r#"{"status":"ok","usedPercent":null}"#, NOW), None);
        assert_eq!(from_grok("Error: `grok usage` can't show your plan's usage here yet.", NOW), None);
    }

    #[test]
    fn says_it_in_words() {
        let mut one = Limit { models: "Opus".into(), used: 0.234, resets: Some(NOW + 2 * HOUR + 1800), lasts: FIVE_HOURS };
        assert_eq!(one.name("Claude"), "Claude · Opus · 5 hours");
        let about = one.about(NOW);
        assert!(about.starts_with("23 % used, 50 % of the time is over. Resets to") && about.ends_with("M, in 2 h 30 min."), "{about}");
        one.used = 1.0;
        assert!(one.about(NOW).starts_with("Used up, 50 %"));
        assert_eq!(one.about(NOW + DAY), "It has just started again.");
        one.resets = None;
        assert_eq!(one.about(NOW), "Used up. The time starts with your next message.");
        assert_eq!([how_long(20), how_long(DAY + 60), how_long(3 * DAY + 5 * HOUR)], ["1 min", "1 day 0 h", "3 days 5 h"]);
    }

    #[test]
    fn orders_by_reset_or_manual() {
        let accounts = vec![
            Account {
                app: "Claude",
                limits: Some(vec![
                    limit("", 0.6, Some("2027-01-04T11:00:00Z"), WEEK),
                    limit("", 0.2, Some("2027-01-01T08:10:00Z"), FIVE_HOURS),
                    limit("Opus", 0.0, None, WEEK),
                ]),
            },
            Account {
                app: "Antigravity",
                limits: Some(vec![
                    limit("Gemini", 0.1, Some("2027-01-01T07:00:00Z"), FIVE_HOURS),
                    limit("Claude and GPT", 1.0, Some("2027-01-03T21:54:06Z"), WEEK),
                ]),
            },
            Account { app: "Grok", limits: None },
        ];
        let names = |sort, manual: &[String]| -> Vec<String> {
            ordered(&accounts, sort, manual).into_iter().map(|(app, limit)| limit.name(app)).collect()
        };
        assert_eq!(
            names(SORT_RESET, &[]),
            vec![
                "Antigravity · Gemini · 5 hours",
                "Claude · 5 hours",
                "Antigravity · Claude and GPT · Week",
                "Claude · Week",
                "Claude · Opus · Week",
            ]
        );
        let manual = vec!["Claude · Week".into(), "Claude · 5 hours".into()];
        assert_eq!(
            names(SORT_MANUAL, &manual),
            vec![
                "Claude · Week",
                "Claude · 5 hours",
                "Antigravity · Gemini · 5 hours",
                "Antigravity · Claude and GPT · Week",
                "Claude · Opus · Week",
            ]
        );
    }
}
