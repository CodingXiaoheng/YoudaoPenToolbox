<div align="center">

# YoudaoPenToolbox · 有道词典笔工具箱

**简体中文** | [English](README_EN.md)

[![CI](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/ci.yml)
[![Release](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml/badge.svg)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/CodingXiaoheng/YoudaoPenToolbox)](https://github.com/CodingXiaoheng/YoudaoPenToolbox/releases)

基于纯内存 USB 救援环境的**有道词典笔工具箱**（面向 **Android 手机 OTG**，附带 Linux CLI 与离线 `miniapp_cli`）。  
**零 eMMC 引导改动**即可进入救援环境，安全安装/卸载 `.amr` 应用、管理桌面显隐、流式备份固件镜像与切换 A/B 槽位。

</div>

---

## 支持机型与存储拓扑

| SoC | USB Maskrom PID | 覆盖机型 | 原厂 `packages.json` 布局 |
| :--- | :--- | :--- | :--- |
| **RK3566** | `2207:350a` | **有道词典笔 P5** (`almond_platform`)<br>**有道词典笔 X3S** (`x3s_platform`) | 单层：`/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| **RK3562** | `2207:350d` | **有道词典笔 X7 Pro / 长续航版** (`popcorn` / `y02_1`)<br>**有道词典笔 X7** (`orange`)<br>**有道词典笔 X6 Pro 64位版** (`melon_pro`)<br>**有道词典笔 P6** (`olive`) | 双层：`/userdata/miniapp/data/mini_app/pkg/packages.json` + `/userdisk/secondary/miniapp/data/mini_app/pkg/` |

> **说明**：老款非 RK3566/RK3562 平台（如 RK3326 的 X3、CV1826 的 X5/X6P 一代、R3 等）暂不在当前内存救援内核支持范围内。

---

## 核心特性

### 1. Android 手机 OTG 一键内存救援（免 Root）
- 原生 Jetpack Compose + Rust JNI（`arm64-v8a` / `x86_64`），直接通过 Android USB Host OTG 走完 `Loader → Maskrom → 0x0471 DDR → 0x0472 RAM U-Boot → Fastboot → 内存救援系统 (2207:0011, MTP + 免授权 Root ADB)`。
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

## Linux CLI 参考

从 Releases 下载 `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz` 解压即可使用：

```bash
./pen-toolbox status                                   # 查看 USB 设备模式
./pen-toolbox boot                                     # 一键启动内存救援环境
./pen-toolbox amr-blacklist                            # 查看内置付费应用黑名单
./pen-toolbox amr-info ./app.amr                       # 本地预检 .amr 信息与架构
./pen-toolbox amr-list [--include-icons] [--include-hidden]
./pen-toolbox amr-install ./app.amr [--force-arch]     # 上传并离线安装 .amr
./pen-toolbox amr-uninstall <appID> [--purge-data]     # 离线卸载应用
./pen-toolbox mtp-ls                                   # 列出 MTP 分区与备份镜像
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
- Rust (`stable`) 及目标：`aarch64-unknown-linux-musl`、`aarch64-linux-android`、`x86_64-linux-android`
- `u-boot-tools`（`mkimage`、`dumpimage`）、`device-tree-compiler`（`dtc`）、`cpio`
- JDK 21、Android SDK (`compileSdk 36`)、Android NDK（自动探测 `ANDROID_NDK_HOME` 或 `$ANDROID_HOME/ndk/*`）

> 首次在全新环境执行 `make rescue-image` 时，`firmware/scripts/build_initramfs.sh` 会自动使用 `dumpimage` + `cpio` 从仓库内 `profiles/generic-rk356{6,2}/rescue.itb` 提取内核、DTB 与基础组件至 `.build_cache/`，然后编译最新的 `miniapp_cli` / `rescue-ctl` / `mtp-responder` 并重新打包 `rescue.itb`。

```bash
# 运行全部 Rust 单元测试（pen-pm-core + rk-rescue-core + device-tools）
make test

# 重建离线 miniapp_cli 并重打包双机型 rescue.itb
make rescue-image

# 构建 Linux CLI 与 Android Release APK（未设置签名环境变量时自动使用 debug 签名保证可安装）
make host-linux
make android-release   # 产物: dist/android/youdao-pen-toolbox-release.apk
```

### 自定义 Release 签名（可选）
在 GitHub Repository Secrets 或本地环境变量中配置以下项即可为 Release APK 使用正式签名证书：
- `ANDROID_KEYSTORE_BASE64`（CI 自动解码为 `ANDROID_KEYSTORE_PATH`）
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`（可选，默认同 `ANDROID_KEYSTORE_PASSWORD`）

---

## 自动 Release 工作流

- 推送 `v*` 标签（例如 `git tag v0.1.0 && git push origin v0.1.0`）或在 Actions 页面手动触发 **Release** 工作流（填入 `release_tag`），会自动运行单测、构建并发布以下产物与 `SHA256SUMS.txt`：
  - `YoudaoPenToolbox-<version>-android.apk`
  - `YoudaoPenToolbox-<version>-linux-x86_64.tar.gz`
  - `miniapp_cli-<version>-linux-aarch64-musl`
  - `SHA256SUMS.txt`

---

## 免责声明

- 本工具仅用于个人设备维护、应用管理、数据备份与救砖调试，请勿用于侵权传播付费应用或未经授权修改他人设备。
- 尽管救援环境全程在内存中运行且核心系统应用已加装卸载保护，涉及分区写操作（如高级模式文件管理、刷写/切换 A/B 槽位）仍存在风险，操作前请先使用「备份救砖」导出关键分区镜像。
