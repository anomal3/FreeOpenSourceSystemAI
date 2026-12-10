---
title: FossAi
hide:
  - toc
---

<div class="hero" markdown>

# FossAi

<p class="lead">An operating system written from scratch in Rust: its own kernel and drivers, a Windows 11 style desktop, and Linux, Windows and .NET programs.</p>

[Download](#download){ .md-button .md-button--primary }
[Install](install.md){ .md-button }
[SDK for developers](sdk/README.md){ .md-button }

</div>

## About FossAi

FossAi is an operating system written in Rust starting from an empty folder: its own kernel and drivers, its own desktop and a Linux layer that runs Debian programs, Windows games and programs (Proton, Wine, DXVK) and .NET applications. It targets x86-64 and aarch64 and boots through UEFI only. The code is written by AI together with one human; every step is verified in QEMU and on real hardware.

<div class="grid cards shots" markdown>

-   **A Windows 11 style desktop**

    Start menu, taskbar, tray, notifications, window snapping, dark and light themes, a classic look.

    ![Start menu](../assets/screens/start-menu.jpg)

-   **Files and Settings**

    Tabs, drag and drop, recycle bin; Settings, Task Manager, Device Manager, network connections.

    ![Files](../assets/screens/files.jpg)

-   **Installer and first-run setup**

    An installer with component selection, first-run setup (OOBE), password and PIN sign-in.

    ![Installer](../assets/screens/installer.jpg)

-   **One ISO: Live or install**

    The boot window lets you run FossAi without installing, or install it to a disk.

    ![ISO choice window](../assets/screens/iso-choice.jpg)

-   **Signed updates with rollback**

    Windows Update style network updates, A/B slots, a health check of the new version and automatic rollback.

    ![System update](../assets/screens/settings-update.jpg)

-   **Network and Wi-Fi**

    Own network stack, TLS 1.3, WPA2/WPA3, Realtek, Intel, Broadcom and other drivers; SMB, SSH/SFTP, RDP server.

    ![Settings - Wi-Fi](../assets/screens/settings-wifi.jpg)

-   **Linux programs without rebuilding**

    The Linux layer runs Debian programs: Chromium, OBS Studio, VLC, Node.js and more.

    ![Chromium](../assets/screens/chromium.jpg)

-   **Windows programs and games**

    Wine, Proton and DXVK; Freedoom and other games.

    ![Freedoom](../assets/screens/freedoom.jpg)

-   **OBS Studio**

    Screen and audio recording; OBS on a GPU does not work yet, encoding runs on the CPU.

    ![OBS Studio](../assets/screens/obs-studio.jpg)

-   **OBSOS browser (BETA)**

    Own browser on the Servo engine: tabs, bookmarks, passwords, WebGL and WebRTC calls.

    ![OBSOS](../assets/screens/obsos.jpg)

-   **C# and WinForms**

    Own .NET runtime and Mono; a C# SDK with templates for Visual Studio and Rider.

    ![A C# program in FossAi](../assets/screens/sdk-cs.jpg)

</div>

## Download {#download}

| What | Where |
|---|---|
| **Operating system** (x86-64, UEFI) | [GitHub releases](https://github.com/anomal3/FreeOpenSourceSystemAI/releases) - current pre-release [v0.9.1168](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/tag/v0.9.1168) |
| **C# SDK** (installer, templates, documentation) | [sdk-v1.0.0](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/tag/sdk-v1.0.0) |

The v0.9.1168 image is an `.img.7z` (write it to a USB stick with Rufus in DD mode or balenaEtcher). From the next release there will be **one ISO** with a "Live / install" choice window. See [Install](install.md) for details.

## Status

!!! warning "Pre-release 0.9.x"
    The system installs and runs on real hardware, but version 1.0 is not out yet. Back up your data before using a real computer, and try Live mode or a virtual machine first.

- Verified: install, update and rollback in QEMU, the desktop, Files, Settings, wired networking, USB, NVIDIA (display and Vulkan through NVK), first-run setup. The single ISO is being tested on a ThinkPad P52 laptop.
- Not verified on hardware: Wi-Fi and the newer LAN drivers, "Windows Update style" updating.
- Known problems: OBS on a GPU does not work, VLC crashes during playback, 6 GHz Wi-Fi can only scan, aarch64 images are not built at the moment, the interface is Russian only.

What comes next is on the [About](about.md#plans-for-10) page.
