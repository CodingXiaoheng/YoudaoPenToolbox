# Youdao X6 Pro (RK3562 / `melon_pro`) PMS & Rescue `adbd` 逆向分析笔记

本文整理了基于 **IDA Pro 9.3 (`idat`)** 与 **实机 (`2207:350d` → `2207:0011`)** 对有道词典笔 X6 Pro（64 位 RK3562，`melon_pro`，固件 `4.3.5` / Buildroot `2021.11`）及救援固件内置 `adbd`（`android-tools-4.2.2+git20130218`）的完整逆向与排障结论，供日后维护、适配新机型和协议调试查阅复用。

---

## 1. X6 Pro (`melon_pro`) 硬件与分区拓扑

### 1.1 `boot_b` FIT DTB 识别信息
从 `03_firmware_without_userdisk.img` 的 `boot_b`（`p7`，扇区 `90112`，偏移 `0x2c00000`）提取的内嵌 FDT（`data-position = 0x800`, `size = 0xe732`）：

- `model = "Rockchip RK3562 MELON LP4 V10 Board"`
- `compatible = "rockchip,rk3562-melon-v10", "rockchip,rk3562"`

### 1.2 eMMC GPT 分区表（64 GB eMMC，`disk_size_bytes = 61865984000`）

| # | 分区名 | 起始扇区 | 大小 | 文件系统 | 说明 |
| :---: | :--- | ---: | ---: | :--- | :--- |
| 1 | `uboot_a` | `16384` | 4 MiB | FIT | U-Boot 槽位 A |
| 2 | `uboot_b` | `24576` | 4 MiB | FIT | U-Boot 槽位 B |
| 3 | `trust_a` | `32768` | 4 MiB | raw | ATF/OP-TEE 槽位 A |
| 4 | `trust_b` | `40960` | 4 MiB | raw | ATF/OP-TEE 槽位 B |
| 5 | `misc` | `49152` | 4 MiB | raw | AVB A/B 元数据（偏移 `0x800`, magic `\0AB0`） |
| 6 | `boot_a` | `57344` | 16 MiB | FIT | 内核+DTB 槽位 A |
| 7 | `boot_b` | `90112` | 16 MiB | FIT | 内核+DTB 槽位 B（示例实机活动槽位 `b`） |
| 8 | `recovery` | `122880` | 64 MiB | FIT | Recovery 镜像 |
| 9 | `system_a` | `253952` | 2.5 GiB | ext4 | 系统根文件系统 A |
| 10 | `system_b` | `5496832` | 2.5 GiB | ext4 | 系统根文件系统 B |
| 11 | `userdata` | `10739712` | 128 MiB | ext4 | 1K 块，**不含 `miniapp/`**（仅 `cfg`/`applog`/`DictPenData`/`recovery`/`shm`/`syslog`/`.activation`/`lib`） |
| 12 | `userdisk` | `11001856` | 52.4 GiB | ext4 | 由 `e2fsprogs 1.46.5` 格式化，存放 `/userdisk/miniapp/...` |

### 1.3 `etc/os-release`、`etc/fstab` 与启动链特征
- `etc/os-release`：
  - `PRETTY_NAME="Buildroot 2021.11"`
  - `BUILD_INFO="... - /data1/hardware/workspace/Melon_pro_Package/RK3562-SDK/buildroot/configs/rockchip_rk3562_defconfig"`
  - `KERNEL="5.10 - rk3562_linux_melon_pro_defconfig"`
- `etc/fstab`：
  - `/dev/block/by-name/userdata` → `/userdata` (`ext4`, `defaults`)
  - `/dev/block/by-name/userdisk` → `/userdisk` (`ext4`, `defaults`)
- `etc/init.d/S21mountall.sh`：若 `userdisk` 非 ext4 会调用 `tune2fs -j` / `tune2fs -O extents,uninit_bg,dir_index` 并 `e2fsck -pf` 后按 `fstab` 挂载。
- `etc/init.d/S50-app-launcher`：调用 `/usr/bin/get_pcba_version` 读取 `/proc/device-tree/model`：
  - 对应音频配置：`/etc/asound.conf.VMelonPro` + `/etc/asound.state.melonpro`（可作为 `device_layout.rs` 无 `rescue_device.json` 时的补充硬件指纹）。
  - 对应 NPU/CPU 策略：performance governor，`800000000` Hz 写入 `/sys/kernel/debug/rknpu/freq`。

### 1.4 `usr/bin/get_pcba_version` 硬件型号矩阵（摘录）

| `/proc/device-tree/model` | `get_pcba_version` 输出 | 平台/机型 |
| :--- | :--- | :--- |
| `Rockchip rk3326 evb lpddr3 v10 board for linux` | `Dictpen2.0_V0` | 词典笔 2 代 |
| `Rockchip rk3326 for Youdao v5 version` | `Dictpen2.0_V4` | 词典笔 2 代 V4 |
| `Rockchip rk3326 for Youdao Cherry V0 version` | `Cherry_V0` | X3 (RK3326) |
| `Rockchip RK3566 Youdao CHERRY ...` | `Cherry-3566_V0` | X3S (RK3566) |
| `Rockchip RK3566 Youdao Almond [V2] Board` | `Almond_V0` | P5 (RK3566) |
| `Rockchip RK3562 MELON LP4 V10 Board` | `RK3562_Melon_V0` | X6 Pro 64位版 (RK3562) |
| `Rockchip RK3562 OLIVE LP4 V10 Board` | `RK3562_Olive_V0` | P6 (RK3562) |
| `Rockchip RK3562 ORANGE LP4 V10 Board` | `RK3562_Orange_V0` | X7 (RK3562) |
| `Rockchip RK3562 POPCORN LP4 V10 Board` | `RK3562_Popcorn_V0` | X7 Pro (RK3562) |
| `Cvitek Cv1826 for Youdao Melon V0 version` | `CV1826_Melon_V0` | X6 Pro 一代 (CV1826) |
| `Cvitek Cv1826 for Youdao Plum V0 version` | `Plum_V0` | CV1826 Plum |
| `Rockchip rk3326 for apollo [pro] version` | `Apollo[_Pro]_V0` | Apollo / Pro (RK3326) |
| `Rockchip rk3326 for hermes version` | `Hermes_V0` | Hermes (RK3326) |

---

## 2. X6P `libfalcon.so` PMS 逆向结果（单层布局确认）

目标文件：X6P `system_b/usr/lib/libfalcon.so`（5.9 MB，ARM64）。

### 2.1 关键函数地址表

| 虚拟地址 | 符号 | 核心行为 |
| :--- | :--- | :--- |
| `0x304078` | `JQuick::createPackageDataDir` | 硬编码 `/userdisk/miniapp/data/mini_app/pkg/<appid>/data/` 并 `MakeDirs` |
| `0x3041b8` | `JQuick::createPackageInstallPath` | 硬编码 `/userdisk/miniapp/data/mini_app/pkg/<appid>/{a,b}/`，先删后建 |
| `0x304338` | `JQuick::verifyPackageInstallPath` | 校验 `/userdisk/miniapp/data/mini_app/pkg/<appid>/{a,b}/` 是否存在 |
| `0x3046a8` | `JQuick::processArchLibs` | 先检查 `libs/arm64-melon_pro`，若存在优先于 `libs/arm64`，再重命名拍平至 `libs/` |
| `0x3056b8` | `chrpathSoFiles` | 遍历 `libs/` 中 `.so`，对非 `libjsapi_*.so` 添加随机 `_%d` 后缀并调用 `patchelf_rpath_deps` |
| `0x305c80` | `JQuick::IotPackageManager::loadInstalledPackages` | 读取硬编码 `/userdisk/miniapp/data/mini_app/pkg/packages.json`，清理非活动槽位 |
| `0x3071c0` | `JQuick::IotPackageManager::getInstalledPackages` | 返回所有 `(flag & 0x1000) == 0` 的已安装包 |
| `0x3073a0` | `JQuick::IotPackageManager::persist` | 序列化 `{ "packages": [...] }` 写入 `/userdisk/miniapp/data/mini_app/pkg/packages.json` |
| `0x307a10` | `JQuick::IotPackageManager::executeRemovePackage` | 若 `(flag & 0x1) != 0` 返回错误码 `51`；若 `(flag & 0x2) != 0` 置 `0x1000` 墓碑位；否则擦除记录并删目录 |
| `0x307d00` | `JQuick::IotPackageManager::executeInstallPackage` | 解压至 `/userdisk/miniapp/data/mini_app/pkg/tmp/` → `verifyAmrContent` (MD5) → `processArchLibs` → A/B 槽翻转 → `chrpathSoFiles` → `persist` |
| `0x35d6b4` | `patchelfSetRpath` | 内部 `patchelf` 封装，修改 ELF `DT_RUNPATH` / `DT_RPATH` |
| `0x35d7c0` | `patchelf_rpath_deps` | 结合 `DT_NEEDED` 映射重写依赖库名与 `RUNPATH` |
| `0x2f5cfc` | `falcon::bootStrap` | 读取 `/etc/miniapp/resources/local_packages.json`，与 `__PRESET__` SharedPreferences 比对版本 |

### 2.2 存储契约与位掩码总结
- **X6 Pro (`melon_pro`) 是单层布局**，并非双层：
  - 注册表：`/userdisk/miniapp/data/mini_app/pkg/packages.json`
  - 安装根目录：`/userdisk/miniapp/data/mini_app/pkg/`
  - 临时解压目录：`/userdisk/miniapp/data/mini_app/pkg/tmp/`
  - 桌面可见性字段（实机 `packages.json`）：`props.addDesktop` 下使用 **`"melon_platform"`** 键（非 `"melon_pro_platform"`），已在 `crates/pen-pm-core/src/pm.rs` 中补充兼容回退。
- `flag` 位掩码语义：
  - `0x1`：核心系统应用，禁止卸载（退出码 `51`）
  - `0x2`：预置包；卸载时仅置 `0x1000` 墓碑位而非删除条目
  - `0x1000`：已卸载/墓碑标记，`getInstalledPackages` 跳过
  - `0x2000`：`manifest.props.Invisible == true` 隐藏标记
  - `0x4000`：第三方 sideload 应用标记
- 槽位翻转：新装落 `a/`（`b: false`），升级自动翻转 `a ↔ b`（`b: !prev_b`），保留 `<appid>/data/`。

---

## 3. 救援 `adbd`（`android-tools-4.2.2+git20130218`）与 AMR 安装失败根因

### 3.1 `adbd` 关键函数地址表（initramfs `/usr/bin/adbd`）

| 虚拟地址 | 函数名 | 关键行为 |
| :--- | :--- | :--- |
| `0x4035f0` | `send_connect` | 发出 `ADB_CNXN`，`arg1 = 4096`（`MAX_PAYLOAD = 0x1000`） |
| `0x408f30` | `check_header` | 若 `msg.data_length > 0x1000` 打印 `%d > MAX_PAYLOAD` 并断开传输 |
| `0x40a280` | `remote_write` | 写 24B header + `msg.data_length` 载荷，**不发送 ZLP** |
| `0x40a3f0` | `remote_read` | 调用 `usb_ffs_read(ep1, hdr, 24)` + `usb_ffs_read(ep1, data, msg.data_length)`，**严格按长度读取，不消费额外 ZLP** |
| `0x411990` | `usb_ffs_kick` | 任意读写错误后调用 `close(ep0); close(ep1); close(ep2);`，**但进程本身不退出** |
| `0x412100` | `usb_ffs_read` | 循环 `read(ep1, buf, len)` 直到读满精确字节 |
| `0x412970` | `usb_ffs_open_thread` | 重新打开 `/dev/usb-ffs/adb/ep0` 并回写 V2/V1 描述符 |

### 3.2 导致「AMR 安装失败 + `adb shell` 永久失联」的三个叠加 Bug

1. **宿主 `adb` 服务与原生 `usbdevfs` 抢占 USB Interface 1**
   - `host/rk-rescue-core/src/protocol/adb_helper.rs` 中：
     - `rescue_shell()` 原先只要 `adb shell` 返回非零退出码（例如 `miniapp_cli` 返回 `51`/`52`/`1`）就误判为 `adb` 不可用并回退到 `usb::open_device(dev)`（`USBDEVFS_DISCONNECT_CLAIM`），直接把 Interface 1 从宿主 `adb` 服务手里强行抢走，打断正在运行的 `ADB_CNXN` 会话。
     - `rescue_push_reader()`（桌面 WebUI `/api/apps/install`、`api_explorer`）、`rescue_sync_list()`、`rescue_sync_pull_to_writer()`、`rescue_pull_block_to_writer()` 更是从未优先尝试宿主 `adb` CLI。
   - **修复**：新增 `base_host_adb_cmd` + `is_host_adb_unavailable`，仅当宿主 `adb` 确实未运行或看不到设备时才走原生 USB；远程非零退出码/文件系统错误直接返回，绝不抢占 Interface 1。

2. **512 字节整数倍载荷附加了多余 0 字节 ZLP**
   - `write_adb_pkt`（`adb_helper.rs`）和 `AdbClient._writePkt`（`web/src/js/protocols/adb.js`）在 `data.len() % 512 == 0` 时额外发送 0 字节 bulk OUT。
   - `adbd` 4.2.2 的 `MAX_PAYLOAD = 4096`（恰为 512 的 8 倍），因此推送大于 4 KiB 的 `.amr` 时每个分片都触发 ZLP；FunctionFS 在收满 8×512B 后立刻返回 `read(ep1, buf, 4096)`，多余的 ZLP 可能污染下一次 24B header 读取。
   - **修复**：移除两端 `write_adb_pkt` / `_writePkt` 的 trailing ZLP，对齐 AOSP `transport_usb.cpp` 精确长度帧格式。

3. **Linux 6.1 ConfigFS 下 `adbd` `usb_ffs_kick` 关闭 `ep0` 后缺少 `UDC` 重绑监督**
   - `adbd` 调用 `usb_ffs_kick` 关闭 `/dev/usb-ffs/adb/ep0` 后进程 PID 依然存活，`init` 原先只检查 `kill -0 "$ADB_PID"`，不会在 `ffs_closed` 解绑 `${GADGET}/UDC` 后自动重新绑定。
   - **修复**：在 `firmware/initramfs_overlay/init` 监督循环中检测 `${GADGET}/UDC` 为空时，等待 `ep1` 重新出现后执行 `rescue-ctl fixup-usb` 并重新写入 `${UDC} > ${GADGET}/UDC`。

4. **兼容细节补充**
   - 救援版 `adbd` 4.2.2 **不支持** `adb shell -T`（返回 `error: device only supports allocating a pty`），但 `adb shell "stty raw -echo 2>/dev/null || true; printf '__RKRAW_STREAM__'; dd ..."` 可无损透传二进制块流（实机已验证与 MTP `misc.img` SHA-256 完全一致）。
   - BusyBox `v1.36.0` 的 `stat -c '%f %s %Y %n'` 可直接返回十六进制 `st_mode`（`41ed`/`81a4`），供宿主 `adb` 模式下实现无冲突的 `rescue_sync_list`。
   - 实机验证中，原厂 `userdisk`（`mmcblk0p12`）与 `userdata`（`mmcblk0p11`）在 Linux 6.1.172 下均直接 `rw` 挂载成功（内核原生完成 journal recovery），无需降级到 initramfs 的 `e2fsck 1.43.9`。

---

## 4. Linux 桌面 `libmtp` (`kiod6` / `gvfsd-mtp`) 重置复合 USB 导致 `adb` 静默掉线

在修复上述三个 Bug 后，实机闲置约 6 分钟（桌面 KDE Dolphin 打开 `mtp:udi=.../usb3/3-2/`，后台 `/usr/lib/kf6/kiod6` 加载 `kmtpd.so` → `/usr/lib/libmtp.so.9.4.0`）再次出现 `adb devices` 变空。

### 4.1 现场日志 (`/tmp/adb.0.log`)
```text
12-28 20:46:55.669 210072 210074 W adb : usb_linux.cpp:694 Netlink: DEVTYPE not found
12-28 20:46:55.669 210072 210077 I adb : transport.cpp:1171 RK-RK3562-GENERIC-RESCUE-524B35620200: connection terminated: read failed
```

### 4.2 IDA Pro 9.3 反编译结论

1. **`/usr/lib/libmtp.so.9.4.0` (`close_usb` @ `0x24ba0`)**：
   - `LIBMTP_Release_Device`（`kiod6` / `gvfsd-mtp` 会话空闲超时或关闭时调用）在 `libusb_release_interface` 后检查 `device_flags & 0x10000000`（`DEVICE_FLAG_FORCE_RESET_ON_CLOSE`）。
   - 若该位置位，则对**整个复合 USB 设备**调用 `libusb_reset_device(devh)`（底层 `ioctl(fd, USBDEVFS_RESET)`）。
2. **两个独立触发源都会置位 `0x18008106`（含 `0x10000000`）**：
   - **触发源 1（VID:PID 冲突）**：`libmtp` 内置表（`libmtp.so.9.4.0` 偏移 `0x4f4e8`、`69-libmtp.hwdb`）硬编码了 `0x2207:0x0011`（`"Fuzhou Rockchip Electronics Company SmartTab"`）并赋 `device_flags = 0x18008106`（`DEVICE_FLAGS_ANDROID_BUGS`）。
   - **触发源 2（`VendorExtensionDesc` 含 `"android.com"`）**：`LIBMTP_Open_Raw_Device_Uncached`（`0xf360`）解析 `OP_GET_DEVICE_INFO` 的 `VendorExtensionDesc`；只要任意分号分隔项等于 `"android.com"`，即使 VID:PID 不在表中，也会动态执行 `device_flags |= 0x18008106` 并打印 `"Android device detected, assigning default bug flags"`。
   - 经反编译 `LIBMTP_Check_Capability` 验证，`0x95C1..0x95C5`（部分读写/编辑能力）仅检查 `SUPPORTED_OPS`，不依赖 `VendorExtensionDesc`。
3. **宿主 `/usr/bin/adb` (`37.0.0-android-tools`, `usb_linux.cpp` `device_poll_thread` @ `0x89560`)**：
   - 仅在 `adb server` 启动时扫描一次 `/dev/bus/usb`，之后依赖 `AF_NETLINK` (`NETLINK_KOBJECT_UEVENT`)，且只响应 `SUBSYSTEM=="usb"`、`DEVTYPE=="usb_device"`、`ACTION=="add"`。
   - `USBDEVFS_RESET` 会直接打死 `adb` 正在读的 bulk IN URB 并销毁 USB `atransport`（USB transport 不做自动重连），但内核 `usb_reset_device()` **保留原 `devnum`**，只发送 `DEVTYPE=usb_interface` 的 `unbind`/`bind` uevent（触发 `Netlink: DEVTYPE not found`），导致宿主 `adb` 永久失明直到 `adb kill-server` 或物理重插。

### 4.3 根治方案
- **`firmware/device-tools/mtp-responder/src/protocol.rs`**：将 `build_device_info()` 的 `VendorExtensionDesc` 由 `"microsoft.com: 1.0; android.com: 1.0;"` 改为 `"microsoft.com: 1.0;"`，消除动态 `0x18008106` 触发。
- **`firmware/initramfs_overlay/init` & `profiles/*/profile.json`**：将救援态 `idProduct` 由 `0x0011` 切换为 `0x0019`（不在 `libmtp` / `69-libmtp.hwdb` 异常表中，也不与原厂 `2207:0011` 冲突）。
- **免驱与兼容矩阵保持不变**：Linux 仍由 `69-libmtp.rules` + `mtp-probe` 通过接口描述字符串 `"MTP"` 自动识别，Windows 仍走 `MSFT100`，`adb` 匹配接口类 `FF/42/01`，Android `device_filter.xml` 与 WebUSB 均按 VID `0x2207` 过滤；宿主与 Web 端 `classify_rockchip_device` 同时兼容 `2207:0019` 与旧版 `2207:0011`。

---

## 5. 常用 IDA Pro 9.3 无头批处理复现命令

```bash
# 对 libfalcon.so 的 PMS/BootStrap 函数做批量反编译
/home/xiaoheng/ida-pro-9.3/idat -A -S/path/to/ida_pms_extra.py /tmp/x6p_libfalcon.so

# 注意：e2fsprogs >= 1.47 直接读取复合磁盘镜像中的 ext4 分区偏移（无需 losetup）
SYS_OFF=$((5496832 * 512))
debugfs -R "cat etc/fstab" "/path/to/03_firmware_without_userdisk.img?offset=${SYS_OFF}"
```
