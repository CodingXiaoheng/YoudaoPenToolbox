<div align="center">

# YoudaoPenToolbox

[简体中文](README.md) | **English**

[![CI](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml)
[![Release](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/CodingXiaoheng/YoudaoPenToolbox)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

A pure-RAM USB rescue toolbox for **Youdao Dictionary Pens**, built primarily for **Android phones via USB OTG** (with companion **Windows / Linux CLIs** and an offline `miniapp_cli`).  
Boot into RAM rescue **without modifying eMMC boot partitions** to safely install/uninstall `.amr` MiniApps, toggle desktop icons, stream firmware backups, and switch A/B slots.

</div>

> [!IMPORTANT]
> **Independent Third-Party Notice**: This project is an independent open-source tool ([MIT License](LICENSE)) and is **not affiliated with, endorsed by, or authorized by NetEase / Youdao or Rockchip**. Product names and models are referenced strictly for hardware compatibility identification (Nominative Fair Use). It **exploits no firmware vulnerabilities**, boots an open-source rescue kernel purely in volatile RAM via standard SoC USB boot protocols, and **contains zero proprietary Youdao closed-source binaries (e.g., `libfalcon.so`)**. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

## Supported Devices & Storage Layouts

| SoC | USB Maskrom PID | Supported Models | Stock `packages.json` Layout |
| :--- | :--- | :--- | :--- |
| **RK3566** | `2207:350a` | **Youdao Dictionary Pen P5** (`almond_platform`)<br>**Youdao Dictionary Pen X3S** (`x3s_platform`) | Single-tier: `/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| **RK3562** | `2207:350d` | **Youdao Dictionary Pen X6 Pro (64-bit)** (`melon_pro`) | Single-tier: `/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| **RK3562** | `2207:350d` | **Youdao Dictionary Pen X7 Pro / Long-Battery** (`popcorn` / `y02_1`)<br>**Youdao Dictionary Pen X7** (`orange`)<br>**Youdao Dictionary Pen P6** (`olive`) | Two-tier: `/userdata/miniapp/data/mini_app/pkg/packages.json` + `/userdisk/secondary/miniapp/data/mini_app/pkg/` |

> **Scope note**: Older non-RK3566/RK3562 models (e.g., RK3326 X3, CV1826 X5 / X6P Gen1, R3) are not currently covered by this RAM rescue kernel.

---

## Key Features

### 1. Rootless Android OTG One-Click RAM Rescue
- Native Jetpack Compose + Rust JNI (`arm64-v8a` / `x86_64`) drives the full `Loader → Maskrom → 0x0471 DDR → 0x0472 RAM U-Boot → Fastboot → RAM Rescue (2207:0019, MTP + unauthenticated Root ADB)` sequence over Android USB Host OTG.
- Kernel and initramfs execute exclusively in RAM with zero eMMC bootloader modification and hardware watchdog safety.

### 2. Shared Offline `miniapp_cli` (Stock `libfalcon.so` PMS Parity)
A single pure-Rust core crate (`crates/pen-pm-core`) compiles into both the **Android JNI library** and the **rescue-bundled `/usr/bin/miniapp_cli` (static `aarch64-unknown-linux-musl`)**, faithfully reproducing Stock `IotPackageManager` on-disk contracts:
- **Single-tier & two-tier auto-detection**: operates under `/mnt/rescue_root/...` in rescue mode while stripping the rescue prefix for `installPath` / `packageDir` written into `packages.json` (always trailing `/`).
- **`manifest.json` integrity check**: verifies file sizes and MD5 digests for all entries declared under `"cert"`.
- **Architecture library flattening** (matching Stock `JQuick::processArchLibs`): selects `libs/<arch>-<platStem>` → `libs/<platStem>` → `libs/<arch>` → `libs/arm64-v8a` and flattens into `libs/` with `0755`.
- **Pure-Rust ELF64 `DT_RUNPATH` patching** (matching Stock `chrpathSoFiles` / `patchelf_rpath_deps`): injects the runtime `libs/` path into `libjsapi_*.so` binaries that depend on sibling private `.so` libraries (reusing `PT_NOTE` as a 64 KiB-aligned `PT_LOAD` segment when necessary).
- **A/B slot flipping & whitelist cleanup guard**: fresh installs land in `a/`; upgrades flip `a/ ↔ b/` while preserving `<appid>/data/` and existing `addDesktop` preferences; automatically ensures `/userdata/.disable_app_whitelist_clean` exists so stock firmware does not wipe sideloaded apps on reboot.
- **System app protection**: refuses to uninstall presets/core apps defined in `local_packages*.json`, `presetpkgs/*.amr`, `(flag & 0x1) != 0`, or core categories like `HOME`/`TOP_PANEL`/`GUIDE`/`Youdao_IM`/`SETTING` (exit code **`51`**).

### 3. Built-in Paid App Blacklist
To respect commercial MiniApp developers, the toolbox includes an exact-`appid` install blacklist:
- **`8001782559140681` — 学习计划**
- **Dual enforcement**: blocked both during **Android local `.amr` preflight** and inside the **rescue-bundled offline `miniapp_cli install`** (exit code **`52`**).
- Already-installed blacklisted apps may still be uninstalled; **no `.amr` extraction/export feature is provided anywhere in the toolbox**.
- *Boundary note*: this blocks one-click toolbox installs and standard offline CLI invocations; it cannot stop someone from recompiling `miniapp_cli` or manually editing files on disk.

### 4. Streaming Backup & Advanced Tools
- **Backup & Unbrick**: streaming `>4 GiB` whole-disk and per-partition `.img` dumps (`<2 MiB` RAM usage, SHA-256 verification, foreground WakeLock), diagnostic log viewer, and A/B slot inspection/switching.
- **Advanced Tools**: read/write partition file explorer (with inline text editing) and an unauthenticated root shell with quick chips (`miniapp_cli list`, `miniapp_cli blacklist`, `rescue-ctl slot-info`).

---

## Online Web Edition (WebUSB + WASM)

A zero-install graphical Web edition is live at: **[https://pentool.codingxiaoheng.me](https://pentool.codingxiaoheng.me)**

- **Supported browsers**: **Chrome / Edge** on Windows, macOS, Linux, ChromeOS, and Android. All USB transfers and `.amr` inspections run locally inside the browser — nothing is uploaded to any server.
- **Full feature parity**: one-click RAM rescue boot (`Loader → Maskrom → Fastboot → Rescue`), installed app management (real icons, desktop visibility toggles, uninstall), drag-and-drop/multi-select `.amr` WASM preflight with paid blacklist blocking, streaming `>4 GiB` firmware backup with WASM SHA-256 verification (via File System Access API on desktop Chrome/Edge), partition file explorer, and root terminal. Automatically falls back to Root ADB whenever the host OS claims MTP Interface 0.
- **iOS / iPadOS note**: Due to Apple/WebKit platform restrictions, no browser on iPhone/iPad supports WebUSB for direct cable access; however, the page can still perform offline `.amr` inspection and blacklist checks.

---

## Android App Usage

1. Download and install the latest `YoudaoPenToolbox-<version>-android.apk` from [Releases](https://github.com/CodingXiaoheng/YoudaoPenToolbox/releases).
2. **Recommended entry flow** (stock firmware ADB protocol may be non-standard):
   - Power off the dictionary pen **completely**;
   - **Hold the Function Key**, then plug the pen into your phone via an OTG cable (`Rockusb Loader` or `BootROM Maskrom` should appear);
   - Tap **「一键启动内存救援环境」** (on OPPO / OnePlus / ColorOS phones, make sure the system OTG toggle is enabled first).
3. Once rescue mode is active, switch to **App Manager**:
   - Browse installed apps with real icons, versions, A/B slots, and system/3rd-party badges;
   - Tap **Install AMR** to select one or more `.amr` files (local preflight checks ABI compatibility, `cert` count, and paid blacklist status);
   - Toggle **desktop visibility** or **uninstall** third-party apps (with optional `--purge-data`).
4. Tap **Reboot to Stock OS** when finished.

---

## Windows / Linux Desktop Edition (Built-in Local WebUI + CLI Wizard)

Download and extract the archive matching your platform from Releases:
- **Windows**: `YoudaoPenToolbox-<version>-windows-x86_64.zip` (**after extracting the full zip, double-click `pen-toolbox.exe` to launch both the console wizard and the built-in graphical WebUI in your default browser**; or run `.\pen-toolbox.exe` / `.\pen-toolbox.exe webui` in PowerShell / CMD; `rk-rescue.exe` is also provided for compatibility)
- **Linux**: `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz` (run `./pen-toolbox webui` to open the local WebUI, or `./pen-toolbox` / `./pen-toolbox wizard` for the interactive wizard)

### Built-in Local WebUI & Interactive Wizard (Double-Click Ready)
Double-clicking `pen-toolbox.exe` on Windows starts an embedded loopback (`127.0.0.1`) WebUI server powered directly by the native Rust USB engine (`rockusb.sys` + `WinUSB` — **no Zadig swap, no multi-stage WebUSB chooser prompts, works in any browser**) and opens it automatically alongside the step-by-step console wizard (press `[w]` anytime to reopen the browser):
1. **Connect & Boot**: Walks through powering off, holding the Function Key while plugging in USB, polling for device connection, and one-click RAM rescue boot (also supports manual Profile selection and offline `.amr`/blacklist preflight);
2. **AMR & Rescue Management**: Graphical app manager with real icons, drag-and-drop multi-`.amr` preflight & installation, uninstall, desktop icon toggle, 64-bit streaming firmware backup (`>4 GiB` safe with SHA-256 verification), partition file explorer, root terminal, A/B slot management, and safe reboot to stock OS.

> **Windows USB driver note**: Loader / Maskrom modes support both Rockchip's `rockusb.sys` and `WinUSB`. Fastboot and RAM Rescue modes enumerate driverlessly on Windows 10/11 via Microsoft OS Descriptors (`MSFT100`) — MTP storage mounts directly in Windows Explorer ("This PC"), while `pen-toolbox.exe` handles `amr-install` / `amr-list` / `amr-uninstall` / `amr-set-desktop` / `shell` automatically over WinUSB ADB.

```bash
# Linux: ./pen-toolbox   |   Windows: .\pen-toolbox.exe
./pen-toolbox wizard                                   # Launch wizard + background WebUI (Windows double-click auto-opens browser)
./pen-toolbox webui [--port 17890] [--no-open]         # Run standalone local graphical WebUI server
./pen-toolbox status                                   # Inspect connected USB mode
./pen-toolbox boot                                     # Boot device into RAM rescue
./pen-toolbox amr-blacklist                            # Show built-in paid app blacklist
./pen-toolbox amr-info ./app.amr                       # Inspect local .amr metadata & ABIs
./pen-toolbox amr-list [--include-icons] [--include-hidden]
./pen-toolbox amr-install ./app.amr [--force-arch]     # Upload & install .amr offline (auto ADB push fallback on Windows)
./pen-toolbox amr-uninstall <appID> [--purge-data]     # Uninstall app offline
./pen-toolbox amr-set-desktop <appID> <on|off>         # Toggle desktop icon visibility
./pen-toolbox mtp-ls                                   # List MTP storages & virtual images (on Windows, browse in Explorer)
./pen-toolbox mtp-pull Partitions/boot_b.img ./boot_b.img
./pen-toolbox reboot [normal|loader|recovery|fastboot] # Safe reboot
```

### Offline `miniapp_cli` (inside Rescue Shell)

```bash
miniapp_cli list [--include-icons] [--include-hidden] [--root <dir>] [--json]
miniapp_cli info <path.amr> [--json]
miniapp_cli install <path.amr> [--force-arch] [--root <dir>] [--json]
miniapp_cli uninstall <appID> [--purge-data] [--root <dir>] [--json]
miniapp_cli set-desktop <appID> <on|off> [--root <dir>] [--json]
miniapp_cli blacklist [--json]
```

Exit codes: `0` success, `1` invalid args / IO / archive / arch error, `50` package not found, `51` protected system app, `52` blocked by paid app blacklist.

---

## Building from Source

### Prerequisites
- Rust (`stable`) with targets: `x86_64-pc-windows-gnu`, `aarch64-unknown-linux-musl`, `aarch64-linux-android`, `x86_64-linux-android`, `wasm32-unknown-unknown`
- Node.js >= 20 (for `make web-test` and syntax checks on embedded `web/webui/app.js`)
- `gcc-mingw-w64-x86-64` (for cross-compiling the Windows CLI on Linux)
- `u-boot-tools` (`mkimage`, `dumpimage`), `device-tree-compiler` (`dtc`), `cpio`, `zip`
- JDK 21, Android SDK (`compileSdk 36`), Android NDK (auto-detected via `ANDROID_NDK_HOME` or `$ANDROID_HOME/ndk/*`)

> Normal `make dist-cli`, `make web`, and `make android-release` targets do not repack `profiles/generic-rk356{6,2}/rescue.itb`, keeping git status clean. Run `make rescue-image` explicitly when updating firmware tools (it auto-bootstraps `.build_cache/` from tracked `rescue.itb` images and sets default mount mode to `rw`).

```bash
# List all targets
make help

# Run full test suite (host + device-tools + upstream core parity check + web-test)
make test

# Check shared core parity with sibling RK_MTP_DebugTool
./scripts/sync_upstream_core.sh --check

# Rebuild offline miniapp_cli and repack generic-rk3566 / generic-rk3562 rescue.itb
make rescue-image

# Build Linux and Windows CLIs (with embedded local WebUI, staged into dist/)
make dist-cli

# Build and test static WebUSB + WASM edition (staged into dist/web/)
make web-test

# Build signed Android release APK (falls back to debug signing if no keystore env vars are set)
make android-release   # output: dist/android/youdao-pen-toolbox-release.apk

# Package all release archives + SHA256SUMS.txt into dist/release/
make package
```

### Custom Release Signing (Optional)
Provide these GitHub Repository Secrets (or environment variables) to sign release APKs with your own keystore:
- `ANDROID_KEYSTORE_BASE64` (decoded to `ANDROID_KEYSTORE_PATH` in CI)
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD` (optional, defaults to `ANDROID_KEYSTORE_PASSWORD`)

---

## Automated Release Workflow

Pushing a `v*` tag (e.g., `git tag v0.1.2 && git push origin v0.1.2`) or manually triggering the **Release** workflow with `release_tag` runs the full test suite, builds all artifacts, and packages them via `scripts/package_release.sh`:
- `YoudaoPenToolbox-<version>-android.apk`
- `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz`
- `YoudaoPenToolbox-<version>-windows-x86_64.zip`
- `YoudaoPenToolbox-<version>-web.tar.gz`
- `miniapp_cli-<version>-linux-aarch64-musl`
- `SHA256SUMS.txt`

---

## Disclaimer, License & Binary Open-Source Provenance

- **Non-Affiliation & Trademarks**: `YoudaoPenToolbox` is an independent, community-developed open-source tool with no affiliation, sponsorship, or authorization from NetEase / Youdao or Rockchip. All product names, model identifiers, and trademarks belong to their respective owners and are used strictly for hardware compatibility identification (Nominative Fair Use).
- **Compliance & Risk**: This tool exploits no firmware vulnerabilities, bypasses no cloud authentication, provides no `.amr` extraction/export, and enforces a built-in paid-app install blacklist (exit code `52`). Intended solely for personal maintenance, backup, and recovery of hardware you lawfully own; commercial paid unlocking/flashing and infringing redistribution are prohibited. Although rescue mode runs purely in RAM and system apps are uninstall-protected, direct partition edits and A/B slot switching carry inherent risk—always back up critical partitions first and use at your own risk.
- **License & Binary Provenance**: First-party source code is licensed under the **[MIT License](LICENSE)**. Prebuilt RAM rescue payloads (`profiles/generic-rk356{6,2}/rescue.itb`, `usb471.bin`, `usb472.bin`) contain only upstream open-source components (Linux Kernel `6.1.172`, Mainline/Rockchip U-Boot, BusyBox, `adbd`, `e2fsprogs`, `glibc`, `zlib`, etc.) and public Rockchip `rkbin` SoC boot blobs — **zero proprietary Youdao closed-source binaries or private keys**. See **[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)** for full license details, upstream links, and reproducible build scripts.
