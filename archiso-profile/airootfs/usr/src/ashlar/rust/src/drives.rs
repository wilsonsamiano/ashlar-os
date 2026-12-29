//! The drives that AshlarOS can be installed on, for ashlar-installer

use crate::json::Json;
use crate::output;
use std::fs;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    BuiltIn,
    Card,
    Usb,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Drive {
    /// For example /dev/nvme0n1
    pub path: String,
    pub kind: Kind,
    size: String,
    model: String,
    /// It has an AshlarOS that can be upgraded.
    pub has_ashlar: bool,
}

impl Drive {
    pub fn text(&self) -> String {
        let kind = match self.kind {
            Kind::BuiltIn => "Built-in storage",
            Kind::Card => "Memory card",
            Kind::Usb => "USB drive",
        };
        format!("{kind}  —  {}  ({})", self.size, self.path)
    }

    /// With the name its maker gave it, which can be long
    pub fn full_text(&self) -> String {
        [self.text().as_str(), &self.model].join("\n").trim().to_string()
    }
}

/// Whether this is true for the drive or anything on it, like its partitions
fn any(part: &Json, is: &impl Fn(&Json) -> bool) -> bool {
    is(part) || part.get("children").is_some_and(|parts| parts.list().iter().any(|part| any(part, is)))
}

/// The drives in the answer of `lsblk`. The built-in one comes first, as the first one is chosen unless the user picks
/// another.
fn drives_in(blocks: &Json, is_card: impl Fn(&str) -> bool) -> Vec<Drive> {
    let runs_from = |part: &Json| {
        let places = part.get("mountpoints").map_or(&[][..], |places| places.list());
        places.iter().any(|place| matches!(place, Json::Text(place) if ["/", "/run/archiso/bootmnt"].contains(&place.as_str())))
    };
    let mut drives = Vec::new();
    for block in blocks.get("blockdevices").map_or(&[][..], |blocks| blocks.list()) {
        let path = block.text("path");
        let name = path.trim_start_matches("/dev/");
        // eMMC storage also shows its two small start areas, which hold no system.
        let is_no_drive = ["loop", "zram", "sr", "fd"].iter().any(|start| name.starts_with(start)) || name.contains("boot") || name.contains("rpmb");
        if block.text("type") != "disk" || is_no_drive || block.text("size") == "0B" || any(block, &runs_from) {
            continue;
        }
        let kind = if block.text("tran") == "usb" {
            Kind::Usb
        } else if is_card(name) {
            Kind::Card
        } else {
            Kind::BuiltIn
        };
        drives.push(Drive {
            path: path.into(),
            kind,
            size: block.text("size").into(),
            model: block.text("model").trim().into(),
            has_ashlar: any(block, &|part| part.text("label") == "ASHLAR_ROOT"),
        });
    }
    drives.sort_by_key(|drive| drive.kind);
    drives
}

pub fn drives() -> Vec<Drive> {
    // Only with the names does it put the partitions inside their drive.
    let printed = output(20, &["lsblk", "-J", "-o", "NAME,PATH,SIZE,MODEL,TYPE,TRAN,LABEL,MOUNTPOINTS"]).1;
    let is_card = |name: &str| fs::read_to_string(format!("/sys/block/{name}/device/type")).is_ok_and(|kind| kind.trim() == "SD");
    drives_in(&Json::parse(&printed).unwrap_or(Json::Null), is_card)
}

/// What the script that installs says
#[derive(PartialEq, Debug)]
pub enum Step {
    /// How much is done, from 0 to 1, and what comes now
    At(f64, String),
    /// The recovery key of the encrypted drive
    Recovery(String),
    /// Something the user should know at the end
    Note(String),
    Other(String),
}

pub fn step(line: &str) -> Step {
    if let Some(key) = line.strip_prefix("RECOVERY:") {
        return Step::Recovery(key.trim().into());
    }
    if let Some(text) = line.strip_prefix("NOTE:") {
        return Step::Note(text.trim().into());
    }
    let parts = line.strip_prefix("PROGRESS:").and_then(|rest| rest.split_once(':'));
    match parts.and_then(|(percent, text)| Some((percent.parse::<f64>().ok()?, text))) {
        Some((percent, text)) => Step::At((percent / 100.0).clamp(0.0, 1.0), text.into()),
        None => Step::Other(line.trim().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_drive_comes_first_and_the_running_system_not_at_all() {
        let printed = r#"{"blockdevices": [
            {"path":"/dev/loop0","size":"2G","model":null,"type":"loop","tran":null,"label":null,"mountpoints":["/run/archiso/airootfs"]},
            {"path":"/dev/sda","size":"28G","model":"Stick","type":"disk","tran":"usb","label":null,"mountpoints":[null], "children":[
                {"path":"/dev/sda1","size":"28G","model":null,"type":"part","tran":null,"label":"ASHLAR","mountpoints":[null], "children":[
                    {"path":"/dev/mapper/ventoy","size":"2G","model":null,"type":"dm","tran":null,"label":null,"mountpoints":["/run/archiso/bootmnt"]}]}]},
            {"path":"/dev/sdb","size":"1T","model":"Disk ","type":"disk","tran":"usb","label":null,"mountpoints":[null]},
            {"path":"/dev/sdc","size":"0B","model":"Reader","type":"disk","tran":"usb","label":null,"mountpoints":[null]},
            {"path":"/dev/mmcblk0","size":"231.7G","model":null,"type":"disk","tran":"mmc","label":null,"mountpoints":[null], "children":[
                {"path":"/dev/mmcblk0p1","size":"231.7G","model":null,"type":"part","tran":"mmc","label":"backup","mountpoints":["/run/media/x/backup"]}]},
            {"path":"/dev/mmcblk1","size":"58G","model":null,"type":"disk","tran":"mmc","label":null,"mountpoints":[null]},
            {"path":"/dev/mmcblk1boot0","size":"4M","model":null,"type":"disk","tran":"mmc","label":null,"mountpoints":[null]},
            {"path":"/dev/zram0","size":"3.8G","model":null,"type":"disk","tran":null,"label":null,"mountpoints":["[SWAP]"]},
            {"path":"/dev/nvme0n1","size":"119.2G","model":"KBG40","type":"disk","tran":"nvme","label":null,"mountpoints":[null], "children":[
                {"path":"/dev/nvme0n1p2","size":"118.7G","model":null,"type":"part","tran":"nvme","label":"ASHLAR_ROOT","mountpoints":[null]}]}]}"#;
        let found = drives_in(&Json::parse(printed).unwrap(), |name| name == "mmcblk0");
        let texts: Vec<_> = found.iter().map(Drive::text).collect();
        assert_eq!(texts, [
            "Built-in storage  —  58G  (/dev/mmcblk1)",
            "Built-in storage  —  119.2G  (/dev/nvme0n1)",
            "Memory card  —  231.7G  (/dev/mmcblk0)",
            "USB drive  —  1T  (/dev/sdb)",
        ]);
        assert_eq!(found.iter().map(|drive| drive.has_ashlar).collect::<Vec<_>>(), [false, true, false, false]);
        assert_eq!(found[1].full_text(), "Built-in storage  —  119.2G  (/dev/nvme0n1)\nKBG40");
        assert_eq!(found[0].full_text(), found[0].text());
        // An installed system does not offer the drive it runs from.
        let running = printed.replace(r#""label":"ASHLAR_ROOT","mountpoints":[null]"#, r#""label":"ASHLAR_ROOT","mountpoints":["/"]"#);
        assert_eq!(drives_in(&Json::parse(&running).unwrap(), |_| false).iter().filter(|drive| drive.has_ashlar).count(), 0);
        assert!(drives_in(&Json::Null, |_| false).is_empty());
    }

    #[test]
    fn reads_the_steps_of_the_script() {
        assert_eq!(step("PROGRESS:30:Copying: all"), Step::At(0.3, "Copying: all".into()));
        assert_eq!(step("PROGRESS:300:x"), Step::At(1.0, "x".into()));
        assert_eq!(step("ERROR: no kernel"), Step::Other("ERROR: no kernel".into()));
        assert_eq!(step("RECOVERY:abc-def"), Step::Recovery("abc-def".into()));
        assert_eq!(step("NOTE:Secure Boot stays off."), Step::Note("Secure Boot stays off.".into()));
        assert_eq!(step("PROGRESS:x:y"), Step::Other("PROGRESS:x:y".into()));
    }
}
