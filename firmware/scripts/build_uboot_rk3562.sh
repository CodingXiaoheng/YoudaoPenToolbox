#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
RK_WORKSPACE="${RK_WORKSPACE:-${HOME}/Documents/rockchip-linux}"
REPO="${RK_WORKSPACE}/u-boot"
WT="${ROOT_DIR}/.build_cache/wt-uboot-rk3562"
OUT="${ROOT_DIR}/profiles/generic-rk3562"

CC_ROOT="${RK_WORKSPACE}/rk3568-laptop/rk3568_linux/prebuilts/gcc/linux-x86/aarch64/gcc-buildroot-9.3.0-2020.03-x86_64_aarch64-rockchip-linux-gnu"
if [ -n "${CROSS_COMPILE:-}" ]; then
    CC_PREFIX="${CROSS_COMPILE}"
elif [ -x "${CC_ROOT}/bin/aarch64-rockchip-linux-gnu-gcc" ]; then
    CC_PREFIX="${CC_ROOT}/bin/aarch64-rockchip-linux-gnu-"
    export LD_LIBRARY_PATH="${CC_ROOT}/lib:${LD_LIBRARY_PATH:-}"
else
    CC_PREFIX="aarch64-linux-gnu-"
fi
KCFLAGS_VAL="-Wno-error -std=gnu11"
HOSTCFLAGS_VAL="-O2 -Wno-error -std=gnu11"
DDR_BIN="${RK_WORKSPACE}/rkbin/bin/rk35/rk3562_ddr_1056MHz_v1.07.bin"
BL31_ELF="${RK_WORKSPACE}/rkbin/bin/rk35/rk3562_bl31_v1.22.elf"
FIT_ADDR=0x000b0000

cleanup() {
    if [ -d "${WT}" ]; then
        git -C "${REPO}" worktree remove --force "${WT}" 2>/dev/null || rm -rf "${WT}"
    fi
}
trap cleanup EXIT

cleanup
mkdir -p "${OUT}" "$(dirname "${WT}")"

echo "[*] Creating detached worktree for Rockchip U-Boot (RK3562)..."
git -C "${REPO}" worktree add --detach "${WT}" HEAD

cd "${WT}"
python3 "${ROOT_DIR}/firmware/scripts/patch_rk_uboot.py" "${FIT_ADDR}" include/configs/rk3562_common.h

# Apply RK3562-specific hardening migrated from RK3566/RV1106 rescue experience:
# 1. Clean DWC3 init (SRST_USB3OTG pulse + u2phy_otg resume), handle_interrupts(int index),
#    and board_usb_cleanup() calling dwc3_uboot_exit() across bootm handoff.
# 2. Anti-hijack & zero-eMMC-touch guards (ignore boot mode reg, misc, keys, UART noise).
# 3. Record U-Boot console breadcrumbs into ramoops pmsg (0x001c0000..0x001f0000).
# 4. Skip SWIG pylibfdt rebuild on modern Python hosts if present.
python3 - <<'PY'
from pathlib import Path

pylib_mk = Path("scripts/dtc/pylibfdt/Makefile")
if pylib_mk.exists():
    mk_src = pylib_mk.read_text()
    for line in ("always += _libfdt.so", "always-y += _libfdt.so"):
        if line in mk_src:
            mk_src = mk_src.replace(line, f"# {line}")
    pylib_mk.write_text(mk_src)

evb_p = Path("board/rockchip/evb_rk3562/evb_rk3562.c")
evb_src = evb_p.read_text()
assert "#include <usb.h>\n" in evb_src, "evb_rk3562.c include anchor missing"
evb_src = evb_src.replace("#include <usb.h>\n", "#include <usb.h>\n#include <asm/io.h>\n", 1)

old_irq = """int usb_gadget_handle_interrupts(void)
{
\tdwc3_uboot_handle_interrupt(0);
\treturn 0;
}"""
new_irq = """int usb_gadget_handle_interrupts(int index)
{
\tdwc3_uboot_handle_interrupt(index);
\treturn 0;
}"""
assert old_irq in evb_src, "evb_rk3562.c usb_gadget_handle_interrupts anchor missing"
evb_src = evb_src.replace(old_irq, new_irq, 1)

old_init = """int board_usb_init(int index, enum usb_init_type init)
{
\treturn dwc3_uboot_init(&dwc3_device_data);
}"""
new_init = """static void usb_reset_otg_controller(void)
{
\t/* SRST_USB3OTG = 266 -> TOP_CRU (0xff100000) + SOFTRST_CON16 (0x0440), bit 10 */
\twritel(0x04000400, 0xff100440);
\tmdelay(1);
\twritel(0x04000000, 0xff100440);
\tmdelay(1);
}

int board_usb_init(int index, enum usb_init_type init)
{
\tusb_reset_otg_controller();
\t/* Resume u2phy_otg in USBPHY_GRF (0xff090000) + 0x0100 */
\twritel(0x01ff0000, 0xff090100);
\tmdelay(1);
\treturn dwc3_uboot_init(&dwc3_device_data);
}"""
assert old_init in evb_src, "evb_rk3562.c board_usb_init anchor missing"
evb_p.write_text(evb_src.replace(old_init, new_init, 1))

# Anti-hijack & zero-eMMC-touch guards
bm_p = Path("arch/arm/mach-rockchip/boot_mode.c")
bm_src = bm_p.read_text()
for anchor, ret in (
    ("int rockchip_get_boot_mode(void)\n{\n", "\treturn BOOT_MODE_NORMAL; /* RAM rescue: ignore boot mode reg / misc */\n"),
    ("int setup_boot_mode(void)\n{\n", "\treturn 0; /* RAM rescue: always run BOOTCOMMAND */\n"),
):
    assert anchor in bm_src, f"boot_mode.c anchor missing: {anchor!r}"
    bm_src = bm_src.replace(anchor, anchor + ret, 1)
bm_p.write_text(bm_src)

rkimg_p = Path("arch/arm/mach-rockchip/boot_rkimg.c")
rkimg_src = rkimg_p.read_text()
anchor = "void setup_download_mode(void)\n{\n"
assert anchor in rkimg_src, "boot_rkimg.c setup_download_mode anchor missing"
rkimg_p.write_text(rkimg_src.replace(anchor, anchor + "\treturn; /* RAM rescue: ignore held keys */\n", 1))

board_p = Path("arch/arm/mach-rockchip/board.c")
board_src = board_p.read_text()
anchor = "static void early_download(void)\n{\n"
assert anchor in board_src, "board.c early_download anchor missing"
board_p.write_text(board_src.replace(anchor, anchor + "\treturn; /* RAM rescue: ignore UART download hotkeys */\n", 1))

spl_p = Path("arch/arm/mach-rockchip/spl.c")
spl_src = spl_p.read_text()
anchor = "static void brom_download(void)\n{\n"
assert anchor in spl_src, "spl.c brom_download anchor missing"
spl_p.write_text(spl_src.replace(anchor, anchor + "\treturn; /* RAM rescue: ignore UART ctrl+b noise */\n", 1))

# CONSOLE_RECORD -> ramoops pmsg (0x001c0000..0x001f0000, size 0x30000)
cmd_fb_p = Path("cmd/fastboot.c")
cmd_fb_src = cmd_fb_p.read_text()
inc_anchor = "#include <console.h>\n"
assert inc_anchor in cmd_fb_src, "cmd/fastboot.c console.h anchor missing"
cmd_fb_src = cmd_fb_src.replace(inc_anchor, inc_anchor + "#include <membuff.h>\n", 1)

fn_anchor = "static int do_fastboot(cmd_tbl_t *cmdtp, int flag, int argc, char *const argv[])\n{"
assert fn_anchor in cmd_fb_src, "cmd/fastboot.c do_fastboot anchor missing"
pmsg_helper = """DECLARE_GLOBAL_DATA_PTR;

void rk_save_uboot_pmsg(const char *tag)
{
#ifdef CONFIG_CONSOLE_RECORD
\tstruct {
\t\tu32 sig;
\t\tu32 start;
\t\tu32 size;
\t\tchar data[];
\t} *prz = (void *)0x001c0000UL;
\tconst u32 max_data = 0x2f000U;
\tu32 off = (prz->sig == 0x43474244U && prz->size < 0x28000U) ? prz->size : 0;
\tint n = snprintf(prz->data + off, max_data - off, "[UBOOT %s]\\n", tag);
\tint ch;

\tif (n > 0 && off + (u32)n < max_data)
\t\toff += (u32)n;
\twhile (off + 1 < max_data &&
\t       (ch = membuff_getbyte((struct membuff *)&gd->console_out)) >= 0) {
\t\tprz->data[off++] = (char)ch;
\t}
\tprz->sig = 0x43474244U;
\tprz->start = off;
\tprz->size = off;
\tflush_dcache_range(0x001c0000UL, 0x001f0000UL);
#endif
}

""" + fn_anchor + """
#ifdef CONFIG_CONSOLE_RECORD
\tconsole_record_reset_enable();
#endif"""
cmd_fb_src = cmd_fb_src.replace(fn_anchor, pmsg_helper, 1)

exit_anchor = "\tif (wdt_dev)\n\t\twdt_start(wdt_dev, 25000, 0);\n#endif\n"
assert exit_anchor in cmd_fb_src, "cmd/fastboot.c WDT exit anchor missing"
cmd_fb_p.write_text(
    cmd_fb_src.replace(
        exit_anchor,
        exit_anchor + '\trk_save_uboot_pmsg("after_fastboot_teardown");\n',
        1,
    )
)

arm_bootm_p = Path("arch/arm/lib/bootm.c")
arm_bootm_src = arm_bootm_p.read_text()
hdr_anchor = "static void announce_and_cleanup(bootm_headers_t *images, int fake)\n{"
hdr_new = """#if defined(CONFIG_CONSOLE_RECORD) && !defined(CONFIG_SPL_BUILD)
extern void rk_save_uboot_pmsg(const char *tag);
#endif

""" + hdr_anchor
assert hdr_anchor in arm_bootm_src, "arch/arm/lib/bootm.c header anchor missing"
arm_bootm_src = arm_bootm_src.replace(hdr_anchor, hdr_new, 1)

cleanup_anchor = "\tcleanup_before_linux();"
cleanup_new = """#if defined(CONFIG_CONSOLE_RECORD) && !defined(CONFIG_SPL_BUILD)
\trk_save_uboot_pmsg("starting_kernel");
#endif
\tcleanup_before_linux();"""
assert cleanup_anchor in arm_bootm_src, "arch/arm/lib/bootm.c cleanup anchor missing"
arm_bootm_p.write_text(arm_bootm_src.replace(cleanup_anchor, cleanup_new, 1))

cmd_bootm_p = Path("cmd/bootm.c")
cmd_bootm_src = cmd_bootm_p.read_text()
old_bootm_ret = """\treturn do_bootm_states(cmdtp, flag, argc, argv, BOOTM_STATE_START |
\t\tBOOTM_STATE_FINDOS | BOOTM_STATE_FINDOTHER |
\t\tBOOTM_STATE_LOADOS |
#ifdef CONFIG_SYS_BOOT_RAMDISK_HIGH
\t\tBOOTM_STATE_RAMDISK |
#endif
#if defined(CONFIG_PPC) || defined(CONFIG_MIPS)
\t\tBOOTM_STATE_OS_CMDLINE |
#endif
\t\tBOOTM_STATE_OS_PREP | BOOTM_STATE_OS_FAKE_GO |
\t\tBOOTM_STATE_OS_GO, &images, 1);"""
new_bootm_ret = """\t{
\t\tint ret = do_bootm_states(cmdtp, flag, argc, argv, BOOTM_STATE_START |
\t\t\tBOOTM_STATE_FINDOS | BOOTM_STATE_FINDOTHER |
\t\t\tBOOTM_STATE_LOADOS |
#ifdef CONFIG_SYS_BOOT_RAMDISK_HIGH
\t\t\tBOOTM_STATE_RAMDISK |
#endif
#if defined(CONFIG_PPC) || defined(CONFIG_MIPS)
\t\t\tBOOTM_STATE_OS_CMDLINE |
#endif
\t\t\tBOOTM_STATE_OS_PREP | BOOTM_STATE_OS_FAKE_GO |
\t\t\tBOOTM_STATE_OS_GO, &images, 1);
#if defined(CONFIG_CONSOLE_RECORD) && !defined(CONFIG_SPL_BUILD)
\t\tif (ret) {
\t\t\textern void rk_save_uboot_pmsg(const char *tag);
\t\t\trk_save_uboot_pmsg("bootm_failed");
\t\t}
#endif
\t\treturn ret;
\t}"""
assert old_bootm_ret in cmd_bootm_src, "cmd/bootm.c return anchor missing"
cmd_bootm_p.write_text(cmd_bootm_src.replace(old_bootm_ret, new_bootm_ret, 1))
print("[*] Patched evb_rk3562.c, anti-hijack guards, and ramoops pmsg breadcrumbs")
PY

# Force USB OTG peripheral high-speed, disable storage nodes (zero eMMC touch), and enable WDT in rk3562-evb.dts
cat >> arch/arm/dts/rk3562-evb.dts <<'EOF'

&sdhci {
	status = "disabled";
};

&sdmmc0 {
	status = "disabled";
};

&sfc {
	status = "disabled";
};

&usbdrd30 {
	status = "okay";
};

&usbdrd_dwc3 {
	dr_mode = "peripheral";
	maximum-speed = "high-speed";
	phys = <&u2phy_otg>;
	phy-names = "usb2-phy";
	snps,dis_u2_susphy_quirk;
	snps,usb2-lpm-disable;
	status = "okay";
};

&wdt {
	u-boot,dm-pre-reloc;
	status = "okay";
};
EOF

ln -sf "${BL31_ELF}" bl31.elf

make ARCH=arm CROSS_COMPILE="${CC_PREFIX}" KCFLAGS="${KCFLAGS_VAL}" HOSTCFLAGS="${HOSTCFLAGS_VAL}" rk3562_defconfig

./scripts/config --help >/dev/null 2>&1 || cp -f "${RK_WORKSPACE}/u-boot-mainline/scripts/config" scripts/config
./scripts/config --file .config \
    --enable SPL_RAM_SUPPORT \
    --enable SPL_RAM_DEVICE \
    --enable FASTBOOT \
    --enable USB_FUNCTION_FASTBOOT \
    --enable CMD_FASTBOOT \
    --disable FASTBOOT_FLASH \
    --set-val FASTBOOT_BUF_ADDR 0x0c000000 \
    --set-val FASTBOOT_BUF_SIZE 0x04000000 \
    --set-val FASTBOOT_USB_DEV 0 \
    --set-val USB_GADGET_VENDOR_NUM 0x2207 \
    --set-val USB_GADGET_PRODUCT_NUM 0x0006 \
    --enable CMD_BOOTM \
    --enable FIT \
    --enable GZIP \
    --enable LZ4 \
    --enable CONSOLE_RECORD \
    --set-val CONSOLE_RECORD_OUT_SIZE 0x8000 \
    --set-val CONSOLE_RECORD_IN_SIZE 0x100 \
    --enable WDT \
    --enable ROCKCHIP_WATCHDOG \
    --disable USING_KERNEL_DTB \
    --disable USING_KERNEL_DTB_V2 \
    --disable ANDROID_AB \
    --disable ANDROID_BOOT_IMAGE \
    --disable ANDROID_BOOTLOADER \
    --disable ANDROID_AVB \
    --disable AVB_LIBAVB \
    --disable AVB_LIBAVB_AB \
    --disable AVB_LIBAVB_ATX \
    --disable AVB_LIBAVB_USER \
    --disable RK_AVB_LIBAVB_USER \
    --disable CMD_BOOT_ANDROID \
    --disable ENV_IS_IN_MMC \
    --enable ENV_IS_NOWHERE \
    --disable ROCKCHIP_VENDOR_PARTITION \
    --disable DM_ETH \
    --disable CMD_NET \
    --disable DM_KEY \
    --disable ADC_KEY \
    --disable RK8XX_PWRKEY \
    --disable MTD \
    --disable MTD_BLK \
    --disable MTD_DEVICE \
    --disable MTD_SPI_NAND \
    --disable CMD_MTD \
    --disable CMD_MTD_BLK \
    --disable CMD_SF \
    --disable CMD_SPI \
    --disable SPI_FLASH \
    --disable ROCKCHIP_SFC \
    --disable SPL_MMC_WRITE \
    --disable SPL_MTD_SUPPORT \
    --disable SPL_MTD_WRITE \
    --disable SPL_SPI_FLASH_SUPPORT \
    --disable SPL_SPI_SUPPORT \
    --disable OPTEE_CLIENT \
    --disable OPTEE_V2 \
    --disable OPTEE_ALWAYS_USE_SECURITY_PARTITION \
    --disable DM_VIDEO \
    --disable LCD \
    --disable DISPLAY \
    --disable DRM_ROCKCHIP \
    --disable DM_CHARGE_DISPLAY \
    --disable CHARGE_ANIMATION \
    --disable FIT_SIGNATURE \
    --disable SPL_FIT_SIGNATURE \
    --disable FIT_IMAGE_POST_PROCESS \
    --disable FIT_HW_CRYPTO \
    --disable SPL_FIT_IMAGE_POST_PROCESS \
    --disable SPL_FIT_HW_CRYPTO \
    --disable SPL_RSA \
    --disable SPL_DM_CRYPTO \
    --disable SPL_ROCKCHIP_CRYPTO_V2 \
    --disable SPL_AB \
    --disable USB_XHCI_HCD \
    --disable USB_XHCI_DWC3 \
    --disable USB_DWC3_GENERIC \
    --disable USB_EHCI_HCD \
    --disable USB_OHCI_HCD \
    --disable CMD_USB \
    --disable CMD_USB_MASS_STORAGE \
    --set-val BOOTDELAY 0 \
    --enable USE_BOOTCOMMAND \
    --set-str BOOTCOMMAND "fastboot usb 0; bootm 0x0c000000; reset"

make ARCH=arm CROSS_COMPILE="${CC_PREFIX}" KCFLAGS="${KCFLAGS_VAL}" HOSTCFLAGS="${HOSTCFLAGS_VAL}" olddefconfig

echo "[*] Building generic-rk3562 RAM Fastboot U-Boot (SPL + u-boot.itb)..."
make ARCH=arm CROSS_COMPILE="${CC_PREFIX}" KCFLAGS="${KCFLAGS_VAL}" HOSTCFLAGS="${HOSTCFLAGS_VAL}" -j"$(nproc)" spl/u-boot-spl.bin u-boot-nodtb.bin u-boot.dtb dts/dt.dtb

MKIMAGE_BIN="./tools/mkimage"
if [ ! -x "${MKIMAGE_BIN}" ]; then
    MKIMAGE_BIN="$(command -v mkimage)"
fi
./arch/arm/mach-rockchip/make_fit_atf.sh > u-boot.its
"${MKIMAGE_BIN}" -f u-boot.its -E u-boot.itb

cp -f "${DDR_BIN}" "${OUT}/usb471.bin"
python3 - spl/u-boot-spl.bin u-boot.itb "${OUT}/usb472.bin" $((FIT_ADDR)) <<'PY'
import sys
spl_path, itb_path, out_path, fit_off = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
spl = open(spl_path, "rb").read()
itb = open(itb_path, "rb").read()
if len(spl) > 0x40000:
    raise RuntimeError(f"SPL size {len(spl)} overlaps BL31 at 0x40000")
if len(spl) > fit_off:
    raise RuntimeError(f"SPL size {len(spl)} exceeds fit_off {fit_off}")
if fit_off + len(itb) > 0x200000:
    raise RuntimeError(f"FIT end {hex(fit_off + len(itb))} overlaps CONFIG_SYS_TEXT_BASE 0x200000")
with open(out_path, "wb") as f:
    f.write(spl)
    f.write(b"\x00" * (fit_off - len(spl)))
    f.write(itb)
print(f"Assembled {out_path}: SPL={len(spl)} bytes ({hex(len(spl))}), FIT@{hex(fit_off)}={len(itb)} bytes, end={hex(fit_off+len(itb))}")
PY

ls -lh "${OUT}/usb471.bin" "${OUT}/usb472.bin"
