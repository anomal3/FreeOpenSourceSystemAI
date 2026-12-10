# Install

## System requirements

| | |
|---|---|
| CPU | x86-64 (aarch64 images are not built at the moment) |
| Firmware | **UEFI** only, BIOS is not supported; **turn Secure Boot off** |
| Memory | 2 GB or more (the live system idles at about 44 MiB) |
| Medium | a USB stick of 4 GB or more (each ISO is under 2 GiB), or a virtual machine |
| Network | Intel e1000 / virtio in a VM; on hardware - Realtek, Intel, Broadcom, Marvell, Aquantia, Atheros drivers |

## What to download

The latest images are on the [releases page](https://github.com/anomal3/FreeOpenSourceSystemAI/releases). Releases up to and including v0.9.1168 are a raw `.img.7z` (Live and Installer separately; unpack with 7-Zip). From the next release there is **one hybrid ISO**, `FossAi_<version>_x86_64_release.iso`, which needs no unpacking.

## The choice window

After the ISO boots, a window opens:

![Choice window](../assets/screens/iso-choice.jpg){ width=640 }

- **Run FossAi without installing** - Live: the system runs from the medium, **the disk is not touched**, everything lives in memory and disappears at shutdown;
- **Install FossAi** - the installation wizard.

Use arrows/Tab and Enter, or the mouse; the language link is bottom left. Nothing starts while you use the machine; a minute without input starts Live.

## Writing to a USB stick

!!! warning "Rufus: DD mode only"
    In Rufus choose **DD Image** mode. "ISO Image" mode unpacks the files to FAT32 and the heavy packages (Proton, OBS, VLC) do not reach the stick.

- **Ventoy** (recommended): install Ventoy once, then copy the `.iso` to the stick and pick it in the menu (normal mode; Memdisk if it does not boot).
- **Rufus** - DD Image mode.
- **balenaEtcher**, USBImager - write the `.iso` as is.
- **Linux:** `sudo dd if=FossAi_<version>_x86_64_release.iso of=/dev/sdX bs=4M status=progress conv=fsync` (check `lsblk`: everything on the stick is erased).

To boot, open the boot menu at power-on (**F12**, **F11**, **F8** or **Esc**, depending on the vendor) and choose the stick marked **UEFI**.

## VirtualBox

1. Create a machine: type *Other*, version *Other/Unknown (64-bit)*, no disk.
2. *System -> Motherboard*: **Enable EFI**. Processors: 2-4. Memory: 2 GB or more.
3. *Display -> Graphics Controller*: **VBoxVGA**.
4. *Network -> Adapter 1 -> Advanced -> Adapter Type*: **Intel PRO/1000 MT Desktop (82540EM)**.
5. *USB*: **USB 3.0 (xHCI)** - the mouse works through it.
6. Attach the `.iso` to the CD/DVD drive and start; the desktop appears in 20-40 seconds.

**Hyper-V:** a generation 2 machine, Secure Boot off. **QEMU:** `qemu-system-x86_64 -machine q35 -m 2G -smp 4 -cpu max -bios OVMF.fd -cdrom FossAi_<version>_x86_64_release.iso`.

!!! note
    VirtualBox on Windows with Hyper-V enabled (WSL2, Docker Desktop) runs in a slow mode where multi-threaded programs stall together with the desktop. Use QEMU or a host without Hyper-V. Live from an optical disc runs without packages (Proton, OBS...) for now.

## Updates and rollback

An installed system updates itself: **Settings -> System update** ("Check for updates") or the `sysupdate` command. Updates are signed; the installation runs at reboot with a percentage display.

The system keeps two slots (A/B), so a failed update does not break the machine:

- a new version counts as good only after a health check: the session, services and desktop must stay up for about 15 seconds;
- if the new version does not start, the boot loader returns to the previous slot after failed attempts, and the desktop shows an "Update cancelled" notification;
- if both slots are bad, a recovery mode menu opens;
- a bad release can be revoked on the server: the cancelled version is not offered again.

![System update](../assets/screens/settings-update.jpg){ width=640 }

Details: the [9 December work log](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/docs/roadmap/2026-12-09.md) (Russian) and [docs/LIVE.md](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/docs/LIVE.md).
