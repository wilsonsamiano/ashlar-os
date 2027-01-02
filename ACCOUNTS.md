# Accounts: the plan

Wilson, 2027-01-01: several accounts of different types on one device, also for children by age. The administrator of the
computer controls what a child can install, which websites open, and more, also from other AshlarOS computers that are
paired with it. Everything is asked before an installation begins.

## What an account is

A real user of Linux, with a home folder that only it can read (0700) and a PIN, face and settings of its own. What an
account may do is decided by programs of root, never by the shell of the child: a hidden button is no protection.

| Type | Apps | System and `sudo` | Websites | Time |
|---|---|---|---|---|
| Administrator | everything | with PIN or face, as now | everything | no limit |
| Standard | for itself, from Flathub and the makers | no: an administrator enters their PIN | everything | no limit |
| Teen, 13 to 17 | asks first | no | adult and dangerous ones are blocked | limit and bedtime can be set |
| Child, 8 to 12 | asks first, only apps for its age | no | the same, safe search is always on | limit and bedtime are on |
| Young child, up to 7 | only what was chosen | no, and no terminal | only the ones that were chosen | limit and bedtime are on |

The type follows from the date of birth and moves on with it, but the administrator is asked first. Each line can be changed
for each child.

## Where each rule is enforced

- **The list of accounts and rules**: `/var/lib/ashlar/accounts`, only root writes it. `ashlar-account`, started by `sudo`
  and behind the PIN of an administrator, is the only way to change it.
- **PIN**: one per account, `/var/lib/ashlar/pins/<user id>`, wrong ones are counted for each account.
  `/var/lib/ashlar/pin` becomes the one of user 1000.
- **Administrator rights**: only administrators are in `wheel` and have a line in `sudoers`. For others the window of
  `ashlar-approve` asks for the PIN of an administrator, for this one thing, and nothing is remembered.
- **Apps**: `ashlar-guard`, a service of root, is asked by the kernel before any program starts (fanotify, `FAN_OPEN_EXEC_PERM`),
  and refuses what is not approved, what does not belong to root (downloads, the home folder, USB drives), terminals, package
  managers and languages such as Python. An approved app may start programs of its own, except a file manager or a browser.
  Programs that are several apps (`ashlar-tools`, `ashlar-play`, `ashlar-webapp`, `ashlar-games`) look for themselves. The shell
  hides what is closed, and Home shows what is approved. All of it is in `guard.rs`.
- **Websites**: a resolver of our own decides by user, so it works in every browser and app. `nftables` lets a child's
  programs reach no other one (port 53 and 853, known addresses of DNS over HTTPS). Brave has policies for the whole
  computer only, so the child's Brave gets its own in a mount space: no other DNS, safe search, no private windows, no
  extensions.
- **Time**: the same service counts the minutes while the screen is not locked (`/var/lib/ashlar/times`), warns 10 and 2 minutes
  before, then locks it, and ends the desktop if that does not work. `ashlar-approve` does not take the PIN of the account then,
  but the one of an administrator, for 30 minutes more, also at bedtime.

## Changing accounts

`greetd` starts a session for whoever was chosen on the lock screen. The first version ends the other session ("Switch
Account" closes the apps, and says so): two desktops at once do not fit into the 4 GB of a Surface Go 2. An encrypted drive
opens for everybody who has an account, so the lock screen and the home folders are what keeps them apart.

## From another computer

Ashlar Link gets its own fixed list of requests: see the accounts, change a rule, answer a request ("Mia asks for Krita"),
give more time, lock. It is only for computers of an administrator, and the child's account can't see or remove them. A
computer that is switched off takes the change over when it is there again, and the newest one counts.

## Order of work

1. Accounts, PINs and rules for root (`accounts.rs`, `ashlar-account`), with tests. Nothing changes for user 1000.
2. Session and lock screen: choose, switch, and the way back. Only in a virtual machine at first.
3. Settings → Accounts, names and pictures in Start, Home and the lock screen.
4. Rules for children: apps, time, websites. With attacks by a child that knows the terminal.
5. Ashlar Link.
6. The installer: all questions first, then it runs to the end by itself.
7. The Surface and the EliteBook, after a snapshot, when Wilson says so.

## Decided since (2027-01-01)

- Switching to another account closes the apps of the first one, on every device. It is said before, so that nothing is lost.
- The account that a device has today becomes its administrator. On Wilson's devices it is called Wilson. The user of Linux stays `ashlar`.
- There are pictures to choose from, drawn for AshlarOS: `/usr/share/ashlar/people`.

- Programs of other accounts must not run without their desktop (`linger` is refused in `40-ashlar-admin.rules`, and taken away when somebody switches): these accounts are in the group `input` for the gestures, and could read the PIN of whoever comes next.

Done, and tried in a virtual machine: steps 1 to 3 (names, pictures, Add Account, a PIN for each, switching and deleting), and of
step 4 apps and time, in Settings → Account → Limits & PIN, or `sudo ashlar-account limits <user> approved=… weekday=60`.

## Still open

- **Websites**: nothing limits them yet, so whoever may use a browser can open every page. Settings says so next to each browser.
- Asking for an app ("Mia asks for Krita"): a child has to ask in person so far. The type does not move on with the age yet.
- Only apps of the whole system can be approved, not what an administrator has from Flathub for themselves.
- An approved app that can change any file (an editor) could change `wayfire.ini` or a tile. What those start is refused as well, but a shell command would run.
- Sound goes on behind the lock screen when the time is over.
- When an administrator enters their PIN at the desktop of somebody else, a program of that person could read the keys (group `input`). For children `ashlar-guard` refuses such a program. For a standard account the gestures need a way without that group, or the window of `ashlar-approve` has to take the keyboard for itself. Until then: change to your own account for it.
- `ashlar-account renew` puts the `wayfire.ini` of AshlarOS over the one of the other accounts at every update, with what they changed there in Settings.
- Fingerprints are only for the first account.
