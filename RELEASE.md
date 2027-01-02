# AshlarOS 2027 Release Candidate 1

A release candidate for most 64-bit Intel and AMD PCs with UEFI. It is nearly finished, though mistakes are still possible.

**This is a release candidate. Installing it erases the whole drive, with Windows and all files on it.** Copy what you want to keep first. You can try everything from the USB drive without changing the computer.

## Accounts and limits for children
In **Settings → Account**, an administrator can add accounts for other people in the house, each with its own desktop, files and PIN. For a child's account, **Limits & PIN** lets you choose which apps they can use, how long they can use the device each day, and when it is bedtime; when the time is over, the screen locks until an administrator enters their PIN for 30 more minutes. Websites cannot be limited yet.

## What you need
- A 64-bit Intel or AMD computer with UEFI (most from 2013 on), 4 GB of memory or more, and a drive of 32 GB or more
- A USB drive of 4 GB or more
- Secure Boot switched off, to start from the USB drive

## Install it
1. Write the ISO to the USB drive, for example with [balenaEtcher](https://etcher.balena.io/). `SHA256SUMS.txt` tells whether the download is complete.
2. Switch Secure Boot off in the firmware settings, and start from the USB drive. Surface: hold Volume up and press Power. Many others: F2, F9, F10, F12 or Esc while it starts.
3. Look around. When you like it, tap **Install AshlarOS** on Home.

If the screen stays black, start again and choose **safe graphics** in the menu. It is slow, as the processor draws everything.

## What was tried
| Computer | |
|---|---|
| Microsoft Surface Go 2 | In daily use |
| HP EliteBook x360 1030 G2 | In use |
| Other PCs with Intel or AMD graphics | Should work, not tried yet |
| PCs with NVIDIA graphics | Least certain. Only the open driver is included |
| Macs, Chromebooks, ARM processors, PCs without UEFI | Not supported |

Wi-Fi chips by Broadcom often need a driver that is not included. Use a cable or a USB Wi-Fi adapter then.

Please [report](https://github.com/wilsonsamiano/ashlar-os/issues) how it goes on your computer, with its exact model.

Website: https://wilsonsamiano.github.io/ashlar-os/
