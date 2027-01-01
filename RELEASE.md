# AshlarOS 2026 Beta Edition

The first public version, and the first for most PCs, not only for the Surface Go 2.

**This is a beta. Installing it erases the whole drive, with Windows and all files on it.** Copy what you want to keep first. You can try everything from the USB drive without changing the computer.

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
