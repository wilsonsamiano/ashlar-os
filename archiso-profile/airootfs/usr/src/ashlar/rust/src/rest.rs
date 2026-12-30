//! What the tablet does when its cover closes, or when nobody uses it: screen off, lock, sleep. The user chooses it in
//! Settings → Battery, on battery and plugged in apart. `ashlar-rest` carries it out.

use crate::json::Json;

/// What closing the cover does
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cover {
    Nothing,
    Dark,
    Lock,
    Sleep,
    LockAndSleep,
}

/// In the order of the list in Settings
pub const COVER: [(&str, &str, Cover); 5] = [
    ("nothing", "Nothing", Cover::Nothing),
    ("off", "Turn off the screen", Cover::Dark),
    ("lock", "Turn off and lock", Cover::Lock),
    ("sleep", "Sleep without locking", Cover::Sleep),
    ("sleep-lock", "Lock and sleep", Cover::LockAndSleep),
];
/// Minutes until something happens
pub const TIMES: [(&str, &str); 9] = [
    ("1", "1 minute"), ("3", "3 minutes"), ("5", "5 minutes"), ("10", "10 minutes"), ("15", "15 minutes"), ("30", "30 minutes"),
    ("60", "1 hour"), ("120", "2 hours"), ("never", "Never"),
];
/// The names in the settings, on battery and plugged in, and what counts without a choice
pub const ON_COVER: [(&str, &str); 2] = [("cover_battery", "lock"), ("cover_plugged", "lock")];
pub const SCREEN_OFF: [(&str, &str); 2] = [("screen_off_battery", "10"), ("screen_off_plugged", "never")];
pub const SLEEP: [(&str, &str); 2] = [("sleep_battery", "never"), ("sleep_plugged", "never")];
pub const LOCKS: &str = "rest_locks";

/// The choice for this setting
pub fn chosen(settings: &Json, (name, otherwise): (&'static str, &'static str)) -> String {
    let text = settings.text(name);
    if text.is_empty() { otherwise.into() } else { text.into() }
}

fn minutes(settings: &Json, setting: (&'static str, &'static str)) -> Option<u32> {
    chosen(settings, setting).parse().ok().filter(|minutes| (1..=600).contains(minutes))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Dark,
    Light,
    Lock,
    Sleep,
}

/// What counts now
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub cover: Cover,
    /// Minutes without a touch or a key
    pub dark_after: Option<u32>,
    pub sleep_after: Option<u32>,
    /// Whether it locks when one of those two happens
    pub locks: bool,
}

impl Plan {
    pub fn of(settings: &Json, plugged_in: bool) -> Plan {
        let at = usize::from(plugged_in);
        let cover = chosen(settings, ON_COVER[at]);
        Plan {
            cover: COVER.iter().find(|(id, ..)| *id == cover).map_or(Cover::Lock, |(.., cover)| *cover),
            dark_after: minutes(settings, SCREEN_OFF[at]),
            sleep_after: minutes(settings, SLEEP[at]),
            locks: settings.flag(LOCKS, true),
        }
    }
}

pub struct Rest {
    pub plan: Plan,
    pub closed: bool,
    /// The screen went dark because nobody used it, so the next touch brings it back. After "Screen Off" it does not.
    dark: bool,
}

impl Rest {
    pub fn new(plan: Plan, closed: bool) -> Rest {
        Rest { plan, closed, dark: false }
    }

    fn cover_acts(&self) -> Vec<Act> {
        match self.plan.cover {
            Cover::Nothing => vec![],
            Cover::Dark => vec![Act::Dark],
            Cover::Lock => vec![Act::Dark, Act::Lock],
            Cover::Sleep => vec![Act::Dark, Act::Sleep],
            Cover::LockAndSleep => vec![Act::Dark, Act::Lock, Act::Sleep],
        }
    }

    pub fn cover(&mut self, closed: bool) -> Vec<Act> {
        if std::mem::replace(&mut self.closed, closed) == closed {
            return vec![];
        }
        if closed {
            return self.cover_acts();
        }
        self.dark = false;
        vec![Act::Light]
    }

    /// Another choice, or the charger came or went. A closed tablet then does what counts from now on.
    pub fn change(&mut self, plan: Plan) -> Vec<Act> {
        let other = plan.cover != self.plan.cover;
        self.plan = plan;
        if other && self.closed { self.cover_acts() } else { vec![] }
    }

    fn unused(&mut self, dark_already: bool, last: &[Act]) -> Vec<Act> {
        self.dark |= !dark_already;
        let mut acts = vec![Act::Dark];
        acts.extend(self.plan.locks.then_some(Act::Lock));
        acts.extend(last);
        acts
    }

    /// Nobody has used it for as long as `dark_after` says.
    pub fn unused_for_dark(&mut self, dark_already: bool) -> Vec<Act> {
        self.unused(dark_already, &[])
    }

    pub fn unused_for_sleep(&mut self, dark_already: bool) -> Vec<Act> {
        self.unused(dark_already, &[Act::Sleep])
    }

    /// Somebody touched it.
    pub fn used(&mut self) -> Vec<Act> {
        // The closed cover can press a key.
        if self.closed || !std::mem::take(&mut self.dark) { vec![] } else { vec![Act::Light] }
    }

    /// It woke up. Closed, something else than the user woke it, such as the charger.
    pub fn woke(&mut self) -> Vec<Act> {
        if self.closed {
            let sleeps = matches!(self.plan.cover, Cover::Sleep | Cover::LockAndSleep);
            return if sleeps { vec![Act::Sleep] } else { vec![] };
        }
        self.dark = false;
        vec![Act::Light]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(settings: &str, plugged_in: bool) -> Plan {
        Plan::of(&Json::parse(settings).unwrap(), plugged_in)
    }

    #[test]
    fn choices_are_read_for_battery_and_charger() {
        let settings = r#"{"cover_battery": "sleep-lock", "cover_plugged": "nothing", "screen_off_battery": "3", "sleep_battery": "15", "rest_locks": false}"#;
        assert_eq!(plan(settings, false), Plan { cover: Cover::LockAndSleep, dark_after: Some(3), sleep_after: Some(15), locks: false });
        assert_eq!(plan(settings, true), Plan { cover: Cover::Nothing, dark_after: None, sleep_after: None, locks: false });
        // Without a choice nothing sleeps, and something wrong in the file must not leave it open.
        assert_eq!(plan("{}", false), Plan { cover: Cover::Lock, dark_after: Some(10), sleep_after: None, locks: true });
        assert_eq!(plan(r#"{"cover_battery": "x", "sleep_battery": "0"}"#, false), plan("{}", false));
        for (name, otherwise) in ON_COVER {
            assert!(COVER.iter().any(|(id, ..)| *id == otherwise), "{name}");
        }
        for (name, otherwise) in SCREEN_OFF.into_iter().chain(SLEEP) {
            assert!(TIMES.iter().any(|(id, _)| *id == otherwise), "{name}");
        }
    }

    #[test]
    fn the_cover_does_what_was_chosen() {
        let mut rest = Rest::new(plan(r#"{"cover_plugged": "nothing", "cover_battery": "sleep-lock"}"#, true), false);
        assert!(rest.cover(true).is_empty() && rest.cover(true).is_empty());
        // Unplugged while it is closed
        let battery = plan(r#"{"cover_battery": "sleep-lock"}"#, false);
        assert_eq!(rest.change(battery.clone()), [Act::Dark, Act::Lock, Act::Sleep]);
        assert!(rest.change(battery).is_empty());
        assert_eq!(rest.woke(), [Act::Sleep], "the charger woke it");
        assert!(rest.used().is_empty());
        assert_eq!(rest.cover(false), [Act::Light]);
    }

    #[test]
    fn a_touch_brings_back_only_what_went_dark_by_itself() {
        let mut rest = Rest::new(plan("{}", false), false);
        assert_eq!(rest.unused_for_dark(false), [Act::Dark, Act::Lock]);
        assert_eq!(rest.used(), [Act::Light]);
        assert!(rest.used().is_empty());
        rest.unused_for_dark(true);
        assert!(rest.used().is_empty(), "the user had turned it off");
        assert_eq!(rest.unused_for_sleep(true), [Act::Dark, Act::Lock, Act::Sleep]);
        assert_eq!(rest.woke(), [Act::Light]);
    }
}
