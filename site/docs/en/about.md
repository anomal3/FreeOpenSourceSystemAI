# About

## License

FossAi is released under the **GNU GPL v3** ([LICENSE](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/LICENSE)).
Copyright 2026 Roman Koshcheev ([anomal3](https://github.com/anomal3)), Vitaly Ardashov ([gerzoid](https://github.com/gerzoid)).

## Source code

- Repository: [anomal3/FreeOpenSourceSystemAI](https://github.com/anomal3/FreeOpenSourceSystemAI).
- OBSOS browser: [anomal3/OBSOS](https://github.com/anomal3/OBSOS).
- What is done and where the code lives: [AGENTS.md](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/AGENTS.md); the day-by-day work log is in [docs/roadmap](https://github.com/anomal3/FreeOpenSourceSystemAI/tree/main/docs/roadmap) (Russian).
- Where it all started: [an article on DTF](https://dtf.ru/id549403) (Russian).

Building needs Rust nightly (version in `rust-toolchain.toml`) and QEMU 9.0+ with edk2 firmware; `cargo xtask run --arch x86_64` builds and runs in QEMU.

## Reporting a bug

- The [bug tracker](https://game.blueboxproduction.ru/bugs/) page: bugs are grouped by signature; reports come from the system itself (the `bugreport` command, the panic screen with a dump) without personal data - addresses and paths are masked.
- Offline: `bugreport save` puts a signed `.fbr` file on the desktop; upload it on the tracker page.
- Ordinary remarks and questions: [GitHub Issues](https://github.com/anomal3/FreeOpenSourceSystemAI/issues).

## Plans for 1.0 {#plans-for-10}

The full list is in [ROADMAP.md](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/ROADMAP.md) (Russian). The order of work towards 1.0:

1. **Updates and recovery** - a health check before a slot is confirmed, recovery mode, revoking a bad release (done, being checked on hardware).
2. **Tests on real computers** - a lab of several machines with PiKVM/Raspberry Pi: scenarios run on hardware the same way as in QEMU.
3. **Security audit** - own fuzzing of parsers, syzkaller against the Linux layer, a threat model; then an external audit (network services RDP, SSH, SMB first).
4. **SDK and documentation** - the C# SDK is out (v1.0.0); left: notifications and tray for native programs, a developer key, SHA-256 of files in the `.fpk` manifest, C templates.
5. **Drivers from Linux** - a compatibility layer modelled on FreeBSD's LinuxKPI (permissively licensed drivers only; first candidate is ath9k).
6. Also: AMD graphics, Intel Wi-Fi and the RDP client, OBS on a GPU, VLC, aarch64 images again, interface localization.
