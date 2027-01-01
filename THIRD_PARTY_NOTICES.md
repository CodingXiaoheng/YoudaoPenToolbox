# 第三方开源声明、免责声明与二进制组件溯源 / Third-Party Notices, Disclaimer & Binary Provenance

本文档适用于 **YoudaoPenToolbox** 源码仓库及其全部发布产物（Android APK、Windows / Linux 桌面版、WebUSB + WASM 网页版与独立 `miniapp_cli`）。  
This document applies to the **YoudaoPenToolbox** repository and all release artifacts (Android APK, Windows / Linux desktop builds, WebUSB + WASM web edition, and standalone `miniapp_cli`).

---

## 1. 独立第三方声明与商标合理使用 / Non-Affiliation & Trademark Notice (Nominative Fair Use)

- **中文**：`YoudaoPenToolbox` 是独立的社区开源硬件救援、数据备份与离线包管理研究工具，**与网易 / 网易有道（广州网易计算机系统有限公司、北京网易有道计算机系统有限公司）以及瑞芯微电子股份有限公司（Rockchip）无任何隶属、合作、赞助、背书或官方授权关系**。文档、代码及界面中提及的“有道”、“有道词典笔”、“Youdao”、“P5”、“P6”、“X3S”、“X6 Pro”、“X7”、“X7 Pro”、“Rockchip”、“RK3566”、“RK3562”等名称、型号与商标均归各自权利人所有，仅作硬件兼容性说明之用（指示性合理使用 / Nominative Fair Use）。
- **English**: `YoudaoPenToolbox` is an independent, community-developed open-source hardware rescue, backup, and offline package management tool. It is **not affiliated with, endorsed by, sponsored by, or officially authorized by NetEase / Youdao (广州网易计算机系统有限公司 / 北京网易有道计算机系统有限公司) or Rockchip Electronics Co., Ltd.** All product names, model identifiers, and trademarks (`有道`, `有道词典笔`, `Youdao`, `P5`, `P6`, `X3S`, `X6 Pro`, `X7`, `X7 Pro`, `Rockchip`, `RK3566`, `RK3562`) belong to their respective owners and are referenced strictly for hardware compatibility identification (**Nominative Fair Use**).

---

## 2. 技术合规边界与使用免责声明 / Technical Compliance & Usage Disclaimer

### 零漏洞利用与零引导链篡改 / Zero Exploit & Zero Bootchain Modification
- **中文**：本工具**不挖掘、不利用任何词典笔原厂固件安全漏洞，也不绕过任何云端服务器或在线账号鉴权**。它仅通过瑞芯微 SoC 公开标准的硬件级 USB 引导协议（`Rockusb Loader / BootROM Maskrom → 0x0471 DDR → 0x0472 RAM U-Boot → Fastboot`），将独立构建的开源 Linux 救援镜像加载到易失性内存（RAM）中运行，**全程不修改任何 eMMC 原厂引导分区（`uboot` / `trust` / `boot` / `system`）**。
- **English**: This tool **exploits no firmware security vulnerabilities and bypasses no cloud servers or online authentication**. It boots a standalone open-source Linux rescue image purely in volatile RAM via standard hardware-level Rockchip SoC USB boot protocols (`Rockusb Loader / BootROM Maskrom → 0x0471 DDR → 0x0472 RAM U-Boot → Fastboot`), **without modifying stock eMMC boot partitions (`uboot` / `trust` / `boot` / `system`)**.

### 反盗版护栏与系统安全保护 / Anti-Piracy & System Safety Guardrails
- **中文**：为尊重商业应用开发者权益，本工具在宿主端预检与救援端离线 `miniapp_cli install` 双端内置付费应用精确 `appid` 安装黑名单（如 `8001782559140681` 学习计划，返回退出码 **`52`**），**全局不提供任何 `.amr` 提取或导出功能**，并对原厂核心系统应用加装卸载保护（返回退出码 **`51`**）。
- **English**: To respect commercial MiniApp developers, this toolbox enforces dual-stage exact-`appid` install blocking for paid apps (e.g., `8001782559140681` 学习计划, exit code **`52`**), provides **zero `.amr` extraction or export capability anywhere**, and protects core stock system apps from uninstallation (exit code **`51`**).

### 合法个人维护与风险自担 / Lawful Personal Use & Assumption of Risk
- **中文（严肃风险警告）**：**非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发异常或影响官方保修，请确认由设备所有权人知情自愿操作。** 进行内存救援引导、安装第三方 `.amr` 应用、挂载读写系统分区或切换 A/B 槽位均存在系统损坏（变砖）、数据丢失及丧失原厂官方保修的严肃风险！
- **English (Serious Risk Warning)**: **Unofficial third-party software has not been tested or certified by the original device manufacturer. It may alter the device experience, increase battery drain, cause malfunctions or bricking, and affect or void the official warranty. Please confirm informed, voluntary operation by the lawful device owner.**
- **中文**：本软件按“现状（AS IS）”免费提供，不附带任何明示或默示担保。仅供设备所有人在本人合法拥有的硬件上进行个人维护、备份与救砖调试，**严禁用于未授权访问他人设备、商业收费刷机/破解服务或侵权传播付费软件**。虽然救援模式全程运行于 RAM，涉及分区写操作（高级文件管理、编辑系统文件或切换 A/B 槽位）仍存在固有风险；操作前请务必使用「备份救砖」导出关键分区镜像，因使用本工具导致的任何数据丢失、硬件故障或保修影响均由使用者自行承担。
- **English**: This software is provided free of charge **"AS IS"** without warranty of any kind, strictly for device owners maintaining hardware they lawfully own. It is **prohibited for unauthorized access to third-party devices, commercial paid flashing/unlocking services, or infringing redistribution of paid software**. Although rescue mode executes purely in RAM, direct partition edits and A/B slot operations carry inherent risk—always back up critical partitions first. Users assume full responsibility for any data loss, hardware malfunction, or warranty impact.

---

## 3. 二进制组件开源溯源清单 / Prebuilt Binary Components & Open-Source Provenance

> **重要说明 / Important Notice**：  
> **本仓库及全部发布产物中不包含任何网易有道自研闭源二进制文件、私有动态库（如 `libfalcon.so`）、原厂系统固件镜像或签名私钥。**  
> **Zero proprietary Youdao closed-source binaries, libraries (such as `libfalcon.so`), firmware images, or private keys are included anywhere in this repository or its release packages.**

### 3.1 `profiles/generic-rk356{6,2}/rescue.itb`（FIT 内存救援镜像）

| 内部组件 / Component | 版本与用途 / Version & Role | 许可证 / License | 上游来源 / Upstream Source | 构建脚本 / Build Script |
| :--- | :--- | :--- | :--- | :--- |
| `kernel` (`Image.gz`) | Linux Kernel `6.1.172`（Rockchip Linux `develop-6.1` 极简无模块内存救援配置） | `GPL-2.0-only` | `https://github.com/rockchip-linux/kernel` · `https://www.kernel.org/` | `firmware/kernel/rescue_arm64.config`, `firmware/scripts/build_kernel.sh`, `firmware/scripts/build_fit.sh` |
| `fdt` (`rk3566-generic-rescue.dtb`, `rk3562-generic-rescue.dtb`) | 通用 RK3566 / RK3562 内存救援设备树 | `MIT` / `(GPL-2.0+ OR MIT)` | 本仓库自研维护 / First-party | `firmware/dts/rk356{6,2}-generic-rescue.dts`, `firmware/scripts/build_kernel.sh` |
| `ramdisk` → `/usr/bin/miniapp_cli`, `/usr/bin/mtp-responder`, `/usr/bin/rescue-ctl`, `/init` | 第一方静态 Rust 工具（`aarch64-unknown-linux-musl`）与初始化脚本 | `MIT` | 本仓库自研源码 / First-party | `crates/pen-pm-core/`, `firmware/device-tools/`, `firmware/initramfs_overlay/init`, `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `/bin/busybox` | BusyBox (`aarch64`) 基础救援 Shell 与系统工具集 | `GPL-2.0-only` | `https://busybox.net/` | `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `/usr/bin/adbd` | Android Debug Bridge daemon（`android-tools 4.2.2+git20130218` 免鉴权 FunctionFS 救援调试守护进程） | `Apache-2.0` | `https://android.googlesource.com/platform/system/core/`（Buildroot `android-tools`） | `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `/sbin/e2fsck`, `libext2fs.so.2`, `libe2p.so.2`, `libcom_err.so.2` | `e2fsprogs` ext4 文件系统检查工具与库 | `GPL-2.0` / `LGPL-2.0` | `https://git.kernel.org/pub/scm/fs/ext2/e2fsprogs.git` | `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `libblkid.so.1`, `libuuid.so.1` | `util-linux` 块设备与 UUID 库 | `LGPL-2.1-or-later` / `BSD-3-Clause` | `https://git.kernel.org/pub/scm/utils/util-linux/util-linux.git` | `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `/lib64/ld-linux-aarch64.so.1`, `libc.so.6`, `libpthread.so.0`, `libdl.so.2`, `libatomic.so.1` | GNU C Library (`glibc`, ARMv8.0-A) 与 GCC `libatomic` | `LGPL-2.1-or-later` / `GPL-3.0-with-GCC-exception` | `https://www.gnu.org/software/libc/` · `https://gcc.gnu.org/` | `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `/lib64/libz.so.1` | `zlib` 压缩库 | `Zlib` | `https://zlib.net/` | `firmware/scripts/build_initramfs.sh` |
| `ramdisk` → `/lib64/libcrypto.so.1.1`, `/lib64/libcrypt.so.1` | 极简空实现 C 符号占位存根（仅导出 `RSA_verify` / `crypt` / `crypt_r` 返回 0） | `MIT` | 内联生成于本仓库脚本 | `firmware/scripts/build_initramfs.sh` |

> *说明 / Note*：`firmware/scripts/extract_p5_bins.sh` 仅用于在开发调试时从设备端提取上述**通用开源** `adbd` / `e2fsck` 及其开源运行时依赖库；实际打包时会通过 `build_initramfs.sh` (`REFRESH_TARGET_LIBS=1`) 替换为 ARMv8.0-A 交叉工具链 `glibc` 与 `MIT` 占位存根，确保兼容 Cortex-A53 且不包含任何专有闭源库。

### 3.2 `profiles/generic-rk356{6,2}/{usb471.bin,usb472.bin}`（纯内存 USB 引导载荷）

| 文件 / Artifact | 组成与用途 / Composition & Role | 许可证 / License | 上游来源 / Upstream Source | 构建脚本 / Build Script |
| :--- | :--- | :--- | :--- | :--- |
| `profiles/generic-rk3566/usb471.bin`, `usb472.bin` | 主线 `U-Boot 2026.04`（纯内存 Fastboot + `MSFT100` MS OS Descriptors，已禁用 `FASTBOOT_FLASH`）+ 公开 `rkbin` `rk3566_ddr_1056MHz_v1.23.bin` 与 `rk3568_bl31_v1.45.elf` | `GPL-2.0-or-later`（U-Boot）；`rkbin` 许可条款（DDR/BL31） | `https://source.denx.de/u-boot/u-boot.git` · `https://github.com/rockchip-linux/rkbin` | `firmware/scripts/build_uboot_rk3566.sh` |
| `profiles/generic-rk3562/usb471.bin` | 公开 `rkbin` `rk3562_ddr_1056MHz_v1.07.bin`（RAM 初始化） | Rockchip `rkbin` 许可条款 | `https://github.com/rockchip-linux/rkbin` | `firmware/scripts/build_uboot_rk3562.sh` |
| `profiles/generic-rk3562/usb472.bin` | Rockchip `U-Boot 2017.09`（纯内存 Fastboot，已禁用全部 Flash/eMMC 写操作与存储节点）+ 公开 `rkbin` `rk3562_bl31_v1.22.elf` | `GPL-2.0-or-later`（U-Boot）；`rkbin` 许可条款（BL31） | `https://github.com/rockchip-linux/u-boot` · `https://github.com/rockchip-linux/rkbin` | `firmware/scripts/build_uboot_rk3562.sh`, `firmware/scripts/patch_rk_uboot.py` |

*关于 `rkbin` / Note on Rockchip `rkbin`*：`rk3566_ddr_*.bin`、`rk3568_bl31_*.elf`、`rk3562_ddr_*.bin`、`rk3562_bl31_*.elf` 为瑞芯微官方在 GitHub 公开分发的 SoC 启动固件组件，按其仓库 `LICENSE` 条款随芯片启动载荷再分发。

### 3.3 宿主端、Web 端与 Android 端开源依赖 / Host, Web & Android Dependencies

| 领域 / Domain | 主要依赖 / Key Libraries | 许可证 / License |
| :--- | :--- | :--- |
| Rust 工作区与 WASM (`Cargo.toml`) | `base64`, `jni`, `libc`, `md-5`, `serde`, `serde_json`, `sha2`, `windows-sys`, `zip` | `MIT` / `Apache-2.0` |
| Android 客户端 (`android/app/build.gradle.kts`) | AndroidX Core / Lifecycle / Activity Compose, Jetpack Compose, Material 3, JUnit | `Apache-2.0`（JUnit: `EPL-1.0`） |

---

## 4. GPL / LGPL 源码复现与获取说明 / GPL & LGPL Source Code Reproducibility Offer

- **中文**：所有内核配置（`firmware/kernel/rescue_arm64.config`）、设备树源码（`firmware/dts/`）以及面向纯内存救援的 U-Boot 补丁脚本（`firmware/scripts/build_uboot_rk3566.sh`、`firmware/scripts/build_uboot_rk3562.sh`、`firmware/scripts/patch_rk_uboot.py`）均以明文形式完整追踪于本仓库，可直接基于上表列出的公开上游仓库复现构建。若您需要特定发布版本对应的 GPL/LGPL 上游完整源代码归档或对应补丁协助，请在 [GitHub Issues](https://github.com/CodingXiaoheng/YoudaoPenToolbox/issues) 提交说明，维护者将在合理时间内予以协助提供。
- **English**: All kernel configurations (`firmware/kernel/rescue_arm64.config`), device tree sources (`firmware/dts/`), and RAM-rescue U-Boot patch scripts (`firmware/scripts/build_uboot_rk3566.sh`, `firmware/scripts/build_uboot_rk3562.sh`, `firmware/scripts/patch_rk_uboot.py`) are tracked in plain text in this repository for full reproducibility from the public upstream repositories listed above. If you require corresponding GPL/LGPL complete upstream source archives for a specific release build, please open an issue at [GitHub Issues](https://github.com/CodingXiaoheng/YoudaoPenToolbox/issues) and the maintainer will assist within a reasonable timeframe.
