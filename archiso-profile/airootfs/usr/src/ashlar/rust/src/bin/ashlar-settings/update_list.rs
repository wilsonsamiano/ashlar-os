//! The list of updates, for Settings and the App Store: what is new in AshlarOS, the apps, and the system in a few groups

use crate::app::{fact, group, line_unfolds, note, title};
use crate::gtk::{self, Object};
use ashlar_native::updates::{Found, Item};

/// One line with a name, and a few words below it if there are any
fn item(item: &Item) -> Object {
    if item.about.is_empty() {
        return gtk::column(2).class("line").with(&gtk::label(&item.name).class("line-name").left().wrapped());
    }
    fact(&item.name, &note(&item.about))
}

fn items(items: &[Item]) -> Object {
    let lines: Vec<Object> = items.iter().map(item).collect();
    group(&lines.iter().collect::<Vec<_>>())
}

pub fn list(found: &Found) -> Object {
    let mut list = gtk::column(12);
    if let Some(news) = &found.os {
        let plain = [Item { name: "A new version".into(), about: "Small improvements and corrections".into() }];
        list = list.with(&title("New in AshlarOS")).with(&items(if news.is_empty() { &plain } else { news }));
    }
    if !found.apps.is_empty() {
        list = list.with(&title("Apps")).with(&items(&found.apps));
    }
    if !found.system.is_empty() {
        let lines: Vec<Object> = found.system.iter().map(|part| {
            let count = part.parts.len();
            let about = format!("{}. {count} {}", part.about, if count == 1 { "update" } else { "updates" });
            let parts: Vec<String> = part.parts.iter().map(|item| format!("{}   {}", item.name, item.about)).collect();
            line_unfolds(part.name, &about, &note(&parts.join("\n")))
        }).collect();
        list = list.with(&title("System")).with(&group(&lines.iter().collect::<Vec<_>>()));
    }
    list
}
