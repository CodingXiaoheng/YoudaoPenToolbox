<div align="center">

# YoudaoPenToolbox

[简体中文](README.md) | **English**

[![CI](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml)
[![Release](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/CodingXiaoheng/YoudaoPenToolbox)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/releases)

A pure-RAM USB rescue toolbox for **Youdao Dictionary Pens**, built primarily for **Android phones via USB OTG** (with a companion Linux CLI and an offline `miniapp_cli`).  
Boot into RAM rescue **without modifying eMMC boot partitions** to safely install/uninstall `.amr` MiniApps, toggle desktop icons, stream firmware backups, and switch A/B slots.

</div>

---

## Supported Devices & Storage Layouts

| SoC | USB Maskrom PID | Supported Models | Stock `packages.json` Layout |
| :--- | :--- | :--- | :--- |
| **RK3566** | `2207:350a` | **Youdao Dictionary Pen P5** (`almond_platform`)<br>**Youdao Dictionary Pen X3S** (`x3s_platform`) | Single-tier: `/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| **RK3562** | `2207:350d` | **Youdao Dictionary Pen X7 Pro / Long-Battery** (`popcorn` / `y02_1`)<br>**Youdao Dictionary Pen X7** (`orange`)<br>**Youdao Dictionary Pen X6 Pro (64-bit)** (`melon_pro`)<br>**Youdao Dictionary Pen P6** (`olive`) | Two-tier: `/userdata/miniapp/data/mini_app/pkg/packages.json` + `/userdisk/secondary/miniapp/data/mini_app/pkg/` |

> **Scope note**: Older non-RK3566/RK3562 models (e.g., RK3326 X3, CV1826 X5 / X6P Gen1, R3) are not currently covered by this RAM rescue kernel.

---

## Key Features

### 1. Rootless Android OTG One-Click RAM Rescue
- Native Jetpack Compose + Rust JNI (`arm64-v8a` / `x86_64`) drives the full `Loader → Maskrom → 0x0471 DDR → 0x0472 RAM U-Boot → Fastboot → RAM Rescue (2207:0011, MTP + unauthenticated Root ADB)` sequence over Android USB Host OTG.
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

## Linux CLI Reference

Extract `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz` from Releases:

```bash
./pen-toolbox status                                   # Inspect connected USB mode
./pen-toolbox boot                                     # Boot device into RAM rescue
./pen-toolbox amr-blacklist                            # Show built-in paid app blacklist
./pen-toolbox amr-info ./app.amr                       # Inspect local .amr metadata & ABIs
./pen-toolbox amr-list [--include-icons] [--include-hidden]
./pen-toolbox amr-install ./app.amr [--force-arch]     # Upload & install .amr offline
./pen-toolbox amr-uninstall <appID> [--purge-data]     # Uninstall app offline
./pen-toolbox mtp-ls                                   # List MTP storages & virtual images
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
- Rust (`stable`) with targets: `aarch64-unknown-linux-musl`, `aarch64-linux-android`, `x86_64-linux-android`
- `u-boot-tools` (`mkimage`, `dumpimage`), `device-tree-compiler` (`dtc`), `cpio`
- JDK 21, Android SDK (`compileSdk 36`), Android NDK (auto-detected via `ANDROID_NDK_HOME` or `$ANDROID_HOME/ndk/*`)

> On a fresh clone without `.build_cache/`, `firmware/scripts/build_initramfs.sh` automatically bootstraps the kernel, DTBs, and base initramfs binaries from the tracked `profiles/generic-rk356{6,2}/rescue.itb` images using `dumpimage` + `cpio`, rebuilds `miniapp_cli` / `rescue-ctl` / `mtp-responder`, and repacks `rescue.itb`.

```bash
# Run all Rust unit tests (pen-pm-core + rk-rescue-core + device-tools)
make test

# Rebuild offline miniapp_cli and repack generic-rk3566 / generic-rk3562 rescue.itb
make rescue-image

# Build Linux CLI and signed Android release APK (falls back to debug signing if no keystore env vars are set)
make host-linux
make android-release   # output: dist/android/youdao-pen-toolbox-release.apk
```

### Custom Release Signing (Optional)
Provide these GitHub Repository Secrets (or environment variables) to sign release APKs with your own keystore:
- `ANDROID_KEYSTORE_BASE64` (decoded to `ANDROID_KEYSTORE_PATH` in CI)
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD` (optional, defaults to `ANDROID_KEYSTORE_PASSWORD`)

---

## Automated Release Workflow

Pushing a `v*` tag (e.g., `git tag v0.1.0 && git push origin v0.1.0`) or manually triggering the **Release** workflow with `release_tag` runs the full test suite, builds all artifacts, and publishes them to GitHub Releases with generated release notes:
- `YoudaoPenToolbox-<version>-android.apk`
- `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz`
- `miniapp_cli-<version>-linux-aarch64-musl`
- `SHA256SUMS.txt`

---

## Disclaimer

- Intended solely for personal device maintenance, app management, backup, and recovery. Do not use it to redistribute paid apps or tamper with devices you do not own.
- Although rescue mode runs purely in RAM and system apps are uninstall-protected, direct partition edits and A/B slot switching carry inherent risk—always back up critical partitions first.
