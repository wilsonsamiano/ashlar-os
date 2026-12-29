//! The encrypted drive. The security chip (TPM) gives its key only to AshlarOS as signed on this device, and a recovery
//! key opens it where the chip does not. How the drive is encrypted: /usr/local/sbin/ashlar-install-backend.

use crate::output;
use std::fs;
use std::path::Path;

/// The name of the opened drive, and a key for it that only root can read. Whoever is root on the running system could
/// read the drive anyway.
const NAME: &str = "root";
const KEY: &str = "/etc/ashlar/disk/key";
/// The state of Secure Boot that the chip was last tied to
const SEALED: &str = "/etc/ashlar/disk-sealed";
const PCR_7: &str = "/sys/class/tpm/tpm0/pcr-sha256/7";
const VARIABLES: &str = "/sys/firmware/efi/efivars";
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

const OPEN: &str = "Secure Boot is off, so the drive opens by itself for any system on this device.";

type Result<T> = std::result::Result<T, String>;

/// 7: the state and the keys of Secure Boot. 15: nothing has been opened yet. Without 15, a drive prepared by somebody
/// else could be opened with their password, and the system on it could then ask the chip for the key of the real one.
fn pcrs() -> String {
    format!("--tpm2-pcrs=7+15:sha256={}", "0".repeat(64))
}

fn variable(name: &str) -> Option<bool> {
    fs::read(format!("{VARIABLES}/{name}-{GLOBAL}")).ok()?.get(4).map(|value| *value == 1)
}

/// Whether the firmware starts only what is signed. None: there is no such firmware.
pub fn secure_boot() -> Option<bool> {
    variable("SecureBoot")
}

/// Whether the drive that AshlarOS runs from is encrypted. Everybody may ask.
pub fn is_encrypted() -> bool {
    let Ok(drives) = fs::read_dir("/sys/block") else { return false };
    drives.flatten().any(|drive| {
        let read = |file| fs::read_to_string(drive.path().join("dm").join(file)).unwrap_or_default();
        is_opened(&read("name"), &read("uuid"))
    })
}

fn is_opened(name: &str, uuid: &str) -> bool {
    name.trim() == NAME && uuid.starts_with("CRYPT-LUKS2-")
}

/// Whether the chip checks Secure Boot, in the state it is in now, before it opens the drive
pub fn is_sealed() -> bool {
    let read = |path| fs::read_to_string(path).unwrap_or_default().trim().to_string();
    let now = read(PCR_7);
    !now.is_empty() && now == read(SEALED)
}

/// How well the drive is protected, for the user
pub fn protection() -> &'static str {
    protection_when(is_encrypted(), secure_boot() == Some(true), is_sealed(), Path::new(SEALED).exists())
}

fn protection_when(encrypted: bool, secure: bool, sealed: bool, was_sealed: bool) -> &'static str {
    match (encrypted, secure, sealed) {
        (false, ..) => "Not encrypted. Whoever takes the drive out, or starts another system, can read your files.",
        (true, true, true) => "Encrypted ✓  It opens by itself only on this device, and only for AshlarOS.",
        (true, true, false) => "Encrypted, but not tied to Secure Boot yet. Restart the tablet once.",
        (true, false, _) if was_sealed => "Encrypted. Secure Boot is off, so every start needs the recovery key.",
        (true, false, _) => "Encrypted, but Secure Boot is off: another system started on this device could open it.",
    }
}

/// The partition in the answer of `cryptsetup status`
fn partition_in(status: &str) -> Option<&str> {
    status.lines().find_map(|line| line.trim().strip_prefix("device:")).map(str::trim).filter(|path| path.starts_with("/dev/"))
}

fn recovery_key_in(printed: &str) -> Option<&str> {
    let is_part = |part: &str| part.len() == 8 && part.bytes().all(|letter| b"cbdefghijklnrtuv".contains(&letter));
    printed.split_whitespace().find(|word| word.split('-').count() == 8 && word.split('-').all(is_part))
}

fn partition() -> Result<String> {
    if !is_encrypted() || !Path::new(KEY).exists() {
        return Err("this drive is not encrypted.".into());
    }
    let status = output(20, &["cryptsetup", "status", NAME]).1;
    partition_in(&status).map(str::to_string).ok_or_else(|| "the encrypted drive was not found.".into())
}

fn enroll(words: &[&str]) -> Result<String> {
    let partition = partition()?;
    let key = format!("--unlock-key-file={KEY}");
    let (done, printed) = output(90, &[&["systemd-cryptenroll", &key], words, &[&partition]].concat());
    done.then_some(printed).ok_or_else(|| "the drive did not take the change.".into())
}

/// Ties the key of the drive to Secure Boot, at the first start and after the keys of Secure Boot changed. The old
/// place of the key is only removed once the new one is there.
pub fn seal() -> Result<&'static str> {
    if is_sealed() {
        return Ok("The drive is tied to Secure Boot.");
    }
    if secure_boot() != Some(true) {
        let was_tied = Path::new(SEALED).exists();
        return Ok(if was_tied { "Secure Boot is off, so the drive only opens with the recovery key." } else { OPEN });
    }
    enroll(&["--tpm2-device=auto", &pcrs(), "--wipe-slot=tpm2"])?;
    fs::copy(PCR_7, SEALED).map_err(|error| error.to_string())?;
    Ok("The drive is now tied to Secure Boot.")
}

/// A new recovery key. The one before stops working.
pub fn new_recovery_key() -> Result<String> {
    let printed = enroll(&["--recovery-key", "--wipe-slot=recovery"])?;
    recovery_key_in(&printed).map(str::to_string).ok_or_else(|| "no recovery key was made.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_partition() {
        let status = "/dev/mapper/root is active and is in use.\n  type:    LUKS2\n  device:  /dev/nvme0n1p2\n  mode:    read/write\n";
        assert_eq!(partition_in(status), Some("/dev/nvme0n1p2"));
        assert_eq!(partition_in("/dev/mapper/root is inactive.\n"), None);
    }

    #[test]
    fn finds_the_recovery_key_only() {
        let key = ["cbdefghi"; 8].join("-");
        assert_eq!(recovery_key_in(&format!("A secret recovery key:\n    {key}\nKeep it.\n")), Some(key.as_str()));
        assert_eq!(recovery_key_in("no-key here"), None);
        assert_eq!(recovery_key_in(&["abcdefgh"; 8].join("-")), None);
    }

    #[test]
    fn knows_an_encrypted_drive() {
        assert!(is_opened("root\n", "CRYPT-LUKS2-0123-root\n"));
        assert!(!is_opened("root\n", "LVM-0123\n"));
        assert!(!is_opened("stick\n", "CRYPT-LUKS2-0123-stick\n"));
    }

    #[test]
    fn promises_no_more_than_there_is() {
        assert!(protection_when(false, true, true, true).starts_with("Not encrypted"));
        assert!(protection_when(true, true, true, true).contains('✓'));
        for (secure, sealed, was) in [(false, false, false), (false, false, true), (true, false, false), (false, true, true)] {
            assert!(!protection_when(true, secure, sealed, was).contains('✓'));
        }
    }

    #[test]
    fn ties_to_secure_boot_and_a_closed_drive() {
        assert_eq!(pcrs(), format!("--tpm2-pcrs=7+15:sha256={}", "0".repeat(64)));
    }
}
