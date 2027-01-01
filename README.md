<div align="center">

# YoudaoPenToolbox · 有道词典笔工具箱

**简体中文** | [English](README_EN.md)

[![CI](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml)
[![Release](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/CodingXiaoheng/YoudaoPenToolbox)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

基于纯内存 USB 救援环境的**有道词典笔工具箱**（面向 **Android 手机 OTG**，附带 **Windows / Linux CLI** 与离线 `miniapp_cli`）。  
**零 eMMC 引导改动**即可进入救援环境，安全安装/卸载 `.amr` 应用、管理桌面显隐、流式备份固件镜像与切换 A/B 槽位。

</div>

> [!IMPORTANT]
> **独立第三方声明**：本项目为独立社区开源研究工具（[MIT License](LICENSE)），**与网易 / 网易有道及瑞芯微（Rockchip）无任何隶属、合作或官方授权关系**；提及的产品名称与型号仅作硬件兼容性说明（Nominative Fair Use）。本工具**不利用任何固件安全漏洞**，仅通过芯片标准硬件 USB 协议纯内存启动开源救援系统，**不包含任何有道闭源二进制文件（如 `libfalcon.so`）**。详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

---

## 支持机型与存储拓扑

| SoC | USB Maskrom PID | 覆盖机型 | 原厂 `packages.json` 布局 |
| :--- | :--- | :--- | :--- |
| **RK3566** | `2207:350a` | **有道词典笔 P5** (`almond_platform`)<br>**有道词典笔 X3S** (`x3s_platform`) | 单层：`/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| **RK3562** | `2207:350d` | **有道词典笔 X6 Pro 64位版** (`melon_pro`) | 单层：`/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| **RK3562** | `2207:350d` | **有道词典笔 X7 Pro / 长续航版** (`popcorn` / `y02_1`)<br>**有道词典笔 X7** (`orange`)<br>**有道词典笔 P6** (`olive`) | 双层：`/userdata/miniapp/data/mini_app/pkg/packages.json` + `/userdisk/secondary/miniapp/data/mini_app/pkg/` |

> **说明**：老款非 RK3566/RK3562 平台（如 RK3326 的 X3、CV1826 的 X5/X6P 一代、R3 等）暂不在当前内存救援内核支持范围内。关于 X6 Pro (`melon_pro`) PMS 单层布局及救援 `adbd` FunctionFS 排障的详细逆向笔记，见 [docs/reverse_engineering_x6p_pms_and_adbd.md](docs/reverse_engineering_x6p_pms_and_adbd.md)。

---

## 核心特性

### 1. Android 手机 OTG 一键内存救援（免 Root）
- 原生 Jetpack Compose + Rust JNI（`arm64-v8a` / `x86_64`），直接通过 Android USB Host OTG 走完 `Loader → Maskrom → 0x0471 DDR → 0x0472 RAM U-Boot → Fastboot → 内存救援系统 (2207:0019, MTP + 免授权 Root ADB)`。
- 救援内核与 initramfs 全程仅在 RAM 运行，不修改任何 eMMC 分区引导数据，并自带硬件看门狗保护。

### 2. 双端同源离线 `miniapp_cli`（完整兼容原厂 `libfalcon.so` PMS 契约）
共享纯 Rust 核心库 `crates/pen-pm-core` 同时编译进 **Android JNI** 与 **救援固件内置 `/usr/bin/miniapp_cli`（静态 `aarch64-unknown-linux-musl`）**，完整复刻原厂 `IotPackageManager` 磁盘行为：
- **单/双层布局自动识别**：救援态实际操作 `/mnt/rescue_root/...`，写入 `packages.json` 的 `installPath` / `packageDir` 自动脱去救援前缀并保持末尾 `/`。
- **`manifest.json` 完整性校验**：若包内含 `"cert"` 字段，自动逐文件校验字节大小与 MD5。
- **多架构原生库目录拍平**（对齐原厂 `JQuick::processArchLibs`）：按 `libs/<arch>-<platStem>` → `libs/<platStem>` → `libs/<arch>` → `libs/arm64-v8a` 优先级拍平提取至 `libs/` 并赋 `0755`。
- **ELF64 `DT_RUNPATH` 自动修补**（对齐原厂 `chrpathSoFiles` / `patchelf_rpath_deps`）：内置纯 Rust 补丁器，为依赖同目录私有 `.so` 的 `libjsapi_*.so` 注入真机 `RUNPATH`（复用 `PT_NOTE` 为 64 KiB 对齐 `PT_LOAD`）。
- **A/B 槽位翻转与白名单清退免疫**：新装落入 `a/`，升级自动翻转 `a/ ↔ b/` 并保留 `<appid>/data/` 与原有 `addDesktop`；自动创建 `/userdata/.disable_app_whitelist_clean` 防止重启后被原厂白名单清退。
- **系统应用防误删**：严格保护 `local_packages*.json`、`presetpkgs/*.amr`、`(flag & 0x1) != 0` 及 `HOME`/`TOP_PANEL`/`GUIDE`/`Youdao_IM`/`SETTING` 等核心包（返回退出码 **`51`**）。

### 3. 内置付费应用黑名单
为保护社区商业/付费应用开发者权益，工具箱内置精确 `appid` 黑名单：
- **`8001782559140681` — 学习计划**
- **双端拦截**：在 **Android 选包本地预检阶段** 与 **救援固件离线 `miniapp_cli install` 阶段**（退出码 **`52`**）双重拦截安装；
- 对笔上**已安装**的黑名单应用允许正常卸载，**全局不提供任何 `.amr` 提取导出功能**。
- *边界说明*：本机制旨在阻止通过工具箱一键安装及常规离线命令行调用，无法防止用户自行修改源码重编译 `miniapp_cli` 或手动解包编辑系统注册表。

### 4. 流式固件备份救砖与高级工具
- **备份救砖**：支持 `>4 GiB` 整盘/分区流式导出（RAM 占用 `<2 MiB`，带 SHA-256 校验与前台 WakeLock 保活）、设备诊断日志查看、A/B 槽位查询与切换。
- **高级工具**：内置分区文件管理器（读写/重命名/在线文本编辑）与免授权 Root 终端（内置 `miniapp_cli list`、`miniapp_cli blacklist`、`rescue-ctl slot-info` 等快捷指令）。

---

## 在线 Web 版（WebUSB + WASM）

免安装图形化网页版已部署至：**[https://pentool.codingxiaoheng.me](https://pentool.codingxiaoheng.me)**

- **支持平台**：Windows / macOS / Linux / ChromeOS 与 Android 手机的 **Chrome / Edge** 浏览器（设备 USB 通信与 `.amr` 解析全程在浏览器本地执行，不上传任何用户数据到服务器）。
- **功能对等**：支持一键引导进入内存救援模式（`Loader → Maskrom → Fastboot → Rescue`）、已安装应用管理（含真实图标、桌面显隐、卸载）、拖拽/多选 `.amr` 本地 WASM 预检与付费黑名单拦截、流式固件备份（桌面 Chrome/Edge 直写磁盘，支持 `>4 GiB` 与 SHA-256 校验）、分区文件管理与免授权 Root 终端；当宿主系统占用了 MTP 接口时会自动回退到 Root ADB 通道。
- **iOS / iPadOS 说明**：受苹果系统与 WebKit 限制，iPhone / iPad 上所有浏览器均不支持 WebUSB，无法用数据线直连词典笔；但仍可在该网页中离线预检本地 `.amr` 安装包与黑名单。

---

## Android 手机端使用指南

1. 从 [Releases](https://github.com/CodingXiaoheng/YoudaoPenToolbox/releases) 下载并安装最新的 `YoudaoPenToolbox-<version>-android.apk`。
2. **推荐进入方式**（原厂固件系统态 ADB 协议可能非标准）：
   - 将词典笔**彻底关机**；
   - **按住词典笔【功能键】不放**，用 OTG 数据线连接手机（App 顶部识别为 `Rockusb Loader` 或 `BootROM Maskrom`）；
   - 点击 **「一键启动内存救援环境」**（部分手机如 OPPO / 一加 / ColorOS 需先开启系统「OTG 连接」开关）。
3. 救援就绪后，切换到 **「应用管理」** 标签页：
   - 查看笔上已安装应用（含真实图标、版本号、槽位及第三方/系统标识）；
   - 点击 **「安装 AMR」** 选择手机本地 `.amr` 包（支持多选，自动完成本地预检与付费黑名单拦截）；
   - 第三方应用可一键切换 **「桌面显示」** 或 **「卸载」**（可选 `--purge-data` 清除数据）。
4. 操作完成后，点击 **「安全重启回词典笔原系统」**。

---

## Windows / Linux 桌面版（内置本地 WebUI + CLI 向导）

从 Releases 下载并解压对应平台包即可使用：
- **Windows**：`YoudaoPenToolbox-<version>-windows-x86_64.zip`（**完整解压后直接双击 `pen-toolbox.exe`，即会同时启动命令行向导并在默认浏览器自动打开本地图形化 WebUI**；亦可在 PowerShell / CMD 中运行 `.\pen-toolbox.exe` 或 `.\pen-toolbox.exe webui`，并提供兼容名 `rk-rescue.exe`）
- **Linux**：`YoudaoPenToolbox-<version>-linux-x86_64.tar.gz`（运行 `./pen-toolbox webui` 启动图形化 WebUI，或无参数运行 `./pen-toolbox` / `./pen-toolbox wizard` 进入交互式向导）

### 本地图形化 WebUI 与交互式向导（双击即用）
在 Windows 资源管理器中双击 `pen-toolbox.exe`，程序会在本地回环地址（`127.0.0.1`）启动内嵌 WebUI 控制台并自动弹出浏览器（原生调用底层 `rockusb.sys` 与 `WinUSB`，**无需安装 Zadig、无需逐阶段点击浏览器 WebUSB 授权弹窗，且不限浏览器**），同时命令行窗口保留分步中文向导（随时可按 `[w]` 重新唤起浏览器）：
1. **连接与引导**：逐步指导关机按住【功能键】插线、自动轮询等待 USB 连接、一键引导进入内存救援环境（也支持手动选择机型 Profile 或离线预检 `.amr` 与黑名单）；
2. **AMR 与救援管理**：图形化查看已安装应用（含真实图标）、拖拽/批量安装或升级 `.amr`、卸载应用、切换桌面显隐、64 位流式导出 `>4 GiB` 固件镜像与日志（带 SHA-256 校验）、分区文件管理、进入免授权 Root 终端、查看/切换 A/B 槽位，以及安全重启回原系统。

> **Windows 驱动说明**：Loader / Maskrom 阶段同时兼容瑞芯微官方 `rockusb.sys` 与 `WinUSB` 驱动；RAM Fastboot 及内存救援态通过 Microsoft OS Descriptors (`MSFT100`) 在 Windows 10/11 下免驱枚举——MTP 存储会直接挂载到「此电脑 / 文件资源管理器」，`pen-toolbox.exe` 的 `amr-install` / `amr-list` / `amr-uninstall` / `amr-set-desktop` / `shell` 等命令会自动经由 WinUSB ADB 完成通信与文件推送。

```bash
# Linux 使用 ./pen-toolbox ；Windows 使用 .\pen-toolbox.exe
./pen-toolbox wizard                                   # 启动向导 + 后台本地 WebUI（Windows 双击默认进入并自动打开浏览器）
./pen-toolbox webui [--port 17890] [--no-open]         # 独立启动本地图形化 WebUI 控制台
./pen-toolbox status                                   # 查看 USB 设备模式
./pen-toolbox boot                                     # 一键启动内存救援环境
./pen-toolbox amr-blacklist                            # 查看内置付费应用黑名单
./pen-toolbox amr-info ./app.amr                       # 本地预检 .amr 信息与架构
./pen-toolbox amr-list [--include-icons] [--include-hidden]
./pen-toolbox amr-install ./app.amr [--force-arch]     # 上传并离线安装 .amr（Windows 自动回退 ADB 推送）
./pen-toolbox amr-uninstall <appID> [--purge-data]     # 离线卸载应用
./pen-toolbox amr-set-desktop <appID> <on|off>         # 切换桌面显示开关
./pen-toolbox mtp-ls                                   # 列出 MTP 分区与备份镜像（Windows 请直接打开资源管理器）
./pen-toolbox mtp-pull Partitions/boot_b.img ./boot_b.img
./pen-toolbox reboot [normal|loader|recovery|fastboot] # 安全重启
```

### 离线 `miniapp_cli`（救援模式 Shell 内）

```bash
miniapp_cli list [--include-icons] [--include-hidden] [--root <dir>] [--json]
miniapp_cli info <path.amr> [--json]
miniapp_cli install <path.amr> [--force-arch] [--root <dir>] [--json]
miniapp_cli uninstall <appID> [--purge-data] [--root <dir>] [--json]
miniapp_cli set-desktop <appID> <on|off> [--root <dir>] [--json]
miniapp_cli blacklist [--json]
```

退出码：`0` 成功，`1` 参数/IO/包错误，`50` 应用未安装，`51` 系统应用受保护禁删，`52` 命中付费应用黑名单拦截。

---

## 从源码构建

### 前置依赖
- Rust (`stable`) 及目标：`x86_64-pc-windows-gnu`、`aarch64-unknown-linux-musl`、`aarch64-linux-android`、`x86_64-linux-android`、`wasm32-unknown-unknown`
- Node.js >= 20（用于运行 `make web-test` 与内嵌 `web/webui/app.js` 语法校验）
- `gcc-mingw-w64-x86-64`（Linux 交叉编译 Windows CLI）
- `u-boot-tools`（`mkimage`、`dumpimage`）、`device-tree-compiler`（`dtc`）、`cpio`、`zip`
- JDK 21、Android SDK (`compileSdk 36`)、Android NDK（自动探测 `ANDROID_NDK_HOME` 或 `$ANDROID_HOME/ndk/*`）

> 常规 `make dist-cli`、`make web`、`make android-release` 不会重打包 `profiles/generic-rk356{6,2}/rescue.itb`，避免污染工作区。仅在修改固件端工具后显式执行 `make rescue-image`（会自动从现有 `rescue.itb` 自举 `.build_cache/` 并写入默认 `rw` 挂载配置）。

```bash
# 查看全部目标
make help

# 运行全部测试（host + device-tools + 上游核心一致性校验 + web-test）
make test

# 校验与同级 RK_MTP_DebugTool 共享核心是否一致
./scripts/sync_upstream_core.sh --check

# 重建离线 miniapp_cli 并重打包双机型 rescue.itb（默认写入 rw 挂载模式）
make rescue-image

# 构建 Linux 与 Windows CLI（含内嵌本地 WebUI，产物位于 dist/）
make dist-cli

# 构建并测试 WebUSB + WASM 静态网页版（产物位于 dist/web/）
make web-test

# 构建 Android Release APK（未设置签名环境变量时自动使用 debug 签名保证可安装）
make android-release   # 产物: dist/android/youdao-pen-toolbox-release.apk

# 一键打包全部发布产物与 SHA256SUMS.txt -> dist/release/
make package
```

### 自定义 Release 签名（可选）
在 GitHub Repository Secrets 或本地环境变量中配置以下项即可为 Release APK 使用正式签名证书：
- `ANDROID_KEYSTORE_BASE64`（CI 自动解码为 `ANDROID_KEYSTORE_PATH`）
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`（可选，默认同 `ANDROID_KEYSTORE_PASSWORD`）

---

## 自动 Release 工作流

- 推送 `v*` 标签（例如 `git tag v0.1.2 && git push origin v0.1.2`）或在 Actions 页面手动触发 **Release** 工作流（填入 `release_tag`），会通过 `scripts/package_release.sh` 统一打包并发布以下产物与 `SHA256SUMS.txt`：
  - `YoudaoPenToolbox-<version>-android.apk`
  - `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz`
  - `YoudaoPenToolbox-<version>-windows-x86_64.zip`
  - `YoudaoPenToolbox-<version>-web.tar.gz`
  - `miniapp_cli-<version>-linux-aarch64-musl`
  - `SHA256SUMS.txt`

---

## 免责声明、开源许可与二进制组件溯源

- **非官方独立声明**：本项目为独立的第三方开源硬件救援与包管理研究工具，与网易有道（NetEase / Youdao）及瑞芯微（Rockchip）无任何隶属、背书或官方授权关系。文中提及的产品名称、型号与商标均归各自权利人所有，仅作设备兼容性说明（Nominative Fair Use）。
- **合规边界与免责声明**：本工具不利用任何固件漏洞、不绕过云端鉴权、不提供 `.amr` 提取导出、双端拦截内置付费应用黑名单（退出码 `52`）。仅供本人合法所有设备的维护、备份与救砖调试，严禁用于侵权传播付费应用、商业收费刷机或未经授权修改他人设备。尽管救援环境全程在内存中运行且核心系统应用已加装卸载保护，涉及分区写操作（如高级模式文件管理、刷写/切换 A/B 槽位）仍存在风险，操作前请先使用「备份救砖」导出关键分区镜像，因使用造成的任何风险由使用者自行承担。
- **开源许可与二进制溯源**：本仓库第一方源码采用 **[MIT License](LICENSE)** 开源发布。预构建的纯内存救援载荷（`profiles/generic-rk356{6,2}/rescue.itb`、`usb471.bin`、`usb472.bin`）仅集成公开上游开源组件（Linux Kernel `6.1.172`、Mainline/Rockchip U-Boot、BusyBox、`adbd`、`e2fsprogs`、`glibc`、`zlib` 等）与公开 `rkbin` SoC 启动固件，**不含任何有道自研闭源二进制或私钥**。完整许可矩阵、上游来源及复现构建脚本见 **[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)**。
