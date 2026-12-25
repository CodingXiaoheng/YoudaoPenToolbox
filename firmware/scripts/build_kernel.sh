#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
RK_WORKSPACE="${RK_WORKSPACE:-${HOME}/Documents/rockchip-linux}"
REPO="${RK_WORKSPACE}/rk3568-myboard/sources/kernel"
BUILD="${ROOT_DIR}/.build_cache/rk61_build"
OUT="${ROOT_DIR}/.build_cache/kernel_out"

mkdir -p "${BUILD}" "${OUT}"

if [ ! -s "${BUILD}/.config" ] || [ "${FORCE_KERNEL_CONFIG:-0}" = "1" ]; then
    echo "[*] Configuring Rockchip BSP 6.1.172 minimal rescue kernel (out-of-tree)..."
    make -C "${REPO}" O="${BUILD}" ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- rockchip_linux_defconfig

    "${REPO}/scripts/config" --file "${BUILD}/.config" \
        --disable MODULES \
        --disable CPU_FREQ \
        --disable CPU_IDLE \
        --disable DRM \
        --disable SOUND \
        --disable WIRELESS \
        --disable WLAN \
        --disable WL_ROCKCHIP \
        --disable BCMDHD \
        --disable BT \
        --disable MEDIA_SUPPORT \
        --disable PHY_ROCKCHIP_SAMSUNG_DCPHY \
        --disable MFD_RKX110_X120 \
        --disable ROCKCHIP_SERDES_DRM_PANEL \
        --disable ROCKCHIP_MULTI_RGA \
        --disable IEP \
        --disable ROCKCHIP_MPP_SERVICE \
        --disable ROCKCHIP_RKNPU \
        --disable TEE \
        --disable OPTEE \
        --disable ROCKCHIP_SYSTEM_MONITOR \
        --disable PM_DEVFREQ \
        --disable ROCKCHIP_IPA \
        --disable PSTORE_DEFLATE_COMPRESS \
        --enable BLK_DEV_INITRD \
        --enable RD_GZIP \
        --enable DEVTMPFS \
        --enable DEVTMPFS_MOUNT \
        --enable TMPFS \
        --enable UNIX \
        --enable UNIX98_PTYS \
        --enable INET \
        --enable CONFIGFS_FS \
        --enable DEBUG_FS \
        --enable DEVMEM \
        --disable STRICT_DEVMEM \
        --disable IO_STRICT_DEVMEM \
        --enable PSTORE \
        --enable PSTORE_CONSOLE \
        --enable PSTORE_PMSG \
        --enable PSTORE_RAM \
        --enable WATCHDOG \
        --enable DW_WATCHDOG \
        --enable REBOOT_MODE \
        --enable SYSCON_REBOOT_MODE \
        --enable USB_SUPPORT \
        --enable USB \
        --enable USB_GADGET \
        --enable USB_ROLE_SWITCH \
        --enable USB_DWC3 \
        --enable USB_DWC3_DUAL_ROLE \
        --enable USB_DWC3_OF_SIMPLE \
        --enable USB_XHCI_HCD \
        --enable USB_XHCI_PLATFORM \
        --enable USB_CONFIGFS \
        --enable USB_CONFIGFS_F_FS \
        --enable PHY_ROCKCHIP_INNO_USB2 \
        --enable MMC \
        --enable MMC_BLOCK \
        --enable MMC_DW \
        --enable MMC_DW_ROCKCHIP \
        --enable MMC_SDHCI \
        --enable MMC_SDHCI_PLTFM \
        --enable MMC_SDHCI_OF_DWCMSHC \
        --enable EXT4_FS \
        --enable F2FS_FS \
        --enable VFAT_FS \
        --enable EXFAT_FS \
        --enable SQUASHFS \
        --enable EROFS_FS

    make -C "${REPO}" O="${BUILD}" ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- olddefconfig
else
    echo "[*] Reusing existing ${BUILD}/.config (set FORCE_KERNEL_CONFIG=1 to regenerate)..."
fi

# Assert critical rescue kernel config flags
grep -qx "# CONFIG_CPU_FREQ is not set" "${BUILD}/.config"
grep -qx "CONFIG_DEVMEM=y" "${BUILD}/.config"
grep -qx "# CONFIG_STRICT_DEVMEM is not set" "${BUILD}/.config"
for sym in PSTORE_RAM PSTORE_PMSG USB_ROLE_SWITCH USB_CONFIGFS_F_FS DW_WATCHDOG; do
    grep -qx "CONFIG_${sym}=y" "${BUILD}/.config" || {
        echo "ERROR: CONFIG_${sym}=y missing after olddefconfig" >&2
        exit 1
    }
done

echo "[*] Building Rockchip 6.1.172 Image and scripts_dtc..."
make -C "${REPO}" O="${BUILD}" ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- -j"$(nproc)" Image scripts_dtc

if [ ! -s "${OUT}/Image.gz" ] || [ "${BUILD}/arch/arm64/boot/Image" -nt "${OUT}/Image.gz" ]; then
    gzip -9 -f -k -c "${BUILD}/arch/arm64/boot/Image" > "${OUT}/Image.gz"
fi

for soc in rk3566 rk3562; do
    SRC_DTS="${ROOT_DIR}/firmware/dts/${soc}-generic-rescue.dts"
    PRE_DTS="${BUILD}/${soc}-generic-rescue.dts.tmp"
    OUT_DTB="${OUT}/${soc}-generic-rescue.dtb"

    aarch64-linux-gnu-gcc -E \
        -nostdinc \
        -I "${REPO}/scripts/dtc/include-prefixes" \
        -I "${REPO}/arch/arm64/boot/dts/rockchip" \
        -undef -D__DTS__ -x assembler-with-cpp \
        "${SRC_DTS}" -o "${PRE_DTS}"

    "${BUILD}/scripts/dtc/dtc" -@ -I dts -O dtb -p 8192 -o "${OUT_DTB}" "${PRE_DTS}"

    if dtc -I dtb -O dts "${OUT_DTB}" 2>/dev/null | grep -A10 'device_type = "cpu";' | grep -q "operating-points-v2"; then
        echo "ERROR: operating-points-v2 unexpectedly present in ${OUT_DTB}" >&2
        exit 1
    fi
done

ls -lh "${OUT}/Image.gz" "${OUT}/rk3566-generic-rescue.dtb" "${OUT}/rk3562-generic-rescue.dtb"
