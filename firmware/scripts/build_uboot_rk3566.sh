#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
RK_WORKSPACE="${RK_WORKSPACE:-${HOME}/Documents/rockchip-linux}"
REPO="${RK_WORKSPACE}/u-boot-mainline"
WT="${ROOT_DIR}/.build_cache/wt-uboot-rk3566"
OUT="${ROOT_DIR}/profiles/generic-rk3566"

TPL="${RK_WORKSPACE}/rkbin/bin/rk35/rk3566_ddr_1056MHz_v1.23.bin"
BL31="${RK_WORKSPACE}/rkbin/bin/rk35/rk3568_bl31_v1.45.elf"

cleanup() {
    if [ -d "${WT}" ]; then
        git -C "${REPO}" worktree remove --force "${WT}" 2>/dev/null || rm -rf "${WT}"
    fi
}
trap cleanup EXIT

cleanup
mkdir -p "${OUT}" "$(dirname "${WT}")"

echo "[*] Creating detached worktree for U-Boot 2026.04 (RK3566)..."
git -C "${REPO}" worktree add --detach "${WT}" HEAD

cd "${WT}"
# Host already provides Python 3.14 libfdt; skip in-tree SWIG pylibfdt rebuild against Python 3.14 headers
sed -i 's/^always-y += _libfdt.so libfdt.py/# always-y skipped: using system libfdt/' scripts/dtc/pylibfdt/Makefile

# Enable optional APB pclk on dw-wdt, fix Fastboot exit teardown order, remove ghost dwc3_gadget_run(),
# and record U-Boot console breadcrumbs into ramoops pmsg (0x001c0000) across warm reset/handoff.
python3 - <<'PY'
from pathlib import Path

wdt_p = Path("drivers/watchdog/designware_wdt.c")
wdt_src = wdt_p.read_text()
old_wdt = """\tret = clk_enable(&clk);
\tif (ret)
\t\treturn ret;"""
new_wdt = """\tret = clk_enable(&clk);
\tif (ret)
\t\treturn ret;

\t{
\t\tstruct clk pclk;
\t\tif (!clk_get_by_index(dev, 1, &pclk))
\t\t\tclk_enable(&pclk);
\t}"""
assert old_wdt in wdt_src, "designware_wdt.c anchor not found"
wdt_p.write_text(wdt_src.replace(old_wdt, new_wdt, 1))

fb_p = Path("drivers/usb/gadget/f_fastboot.c")
fb_src = fb_p.read_text()
old_fb = """static void do_bootm_on_complete(struct usb_ep *ep, struct usb_request *req)
{
\tfastboot_boot();
\tdo_exit_on_complete(ep, req);
}"""
new_fb = """static void do_bootm_on_complete(struct usb_ep *ep, struct usb_request *req)
{
\tputs("Fastboot boot requested, detaching USB...\\n");
\tdo_exit_on_complete(ep, req);
}"""
assert old_fb in fb_src, "f_fastboot.c anchor not found"
fb_p.write_text(fb_src.replace(old_fb, new_fb, 1))

dwc_p = Path("drivers/usb/dwc3/core.c")
dwc_src = dwc_p.read_text()
old_dwc = """\tdwc3_set_mode(dwc, DWC3_GCTL_PRTCAP_DEVICE);
\tdwc3_gadget_run(dwc);"""
new_dwc = """\tdwc3_set_mode(dwc, DWC3_GCTL_PRTCAP_DEVICE);"""
assert old_dwc in dwc_src, "dwc3/core.c dwc3_gadget_run anchor not found"
dwc_p.write_text(dwc_src.replace(old_dwc, new_dwc, 1))

cmd_fb_p = Path("cmd/fastboot.c")
cmd_fb_src = cmd_fb_p.read_text()
old_inc = "#include <command.h>\n"
new_inc = "#include <command.h>\n#include <cpu_func.h>\n"
assert old_inc in cmd_fb_src, "cmd/fastboot.c include anchor not found"
cmd_fb_src = cmd_fb_src.replace(old_inc, new_inc, 1)

old_fb_fn = """static int do_fastboot_usb(int argc, char *const argv[],
\t\t\t   uintptr_t buf_addr, size_t buf_size)
{"""
new_fb_fn = """void rk_save_uboot_pmsg(const char *tag)
{
\tstruct {
\t\tu32 sig;
\t\tu32 start;
\t\tu32 size;
\t\tchar data[];
\t} *prz = (void *)0x001c0000UL;
\tu32 off = (prz->sig == 0x43474244U && prz->size < 0x38000U) ? prz->size : 0;
\tchar line[256];
\tint n = snprintf(prz->data + off, 0x3c000U - off, "[UBOOT %s]\\n", tag);

\tif (n > 0)
\t\toff += (u32)n;
\twhile (off + sizeof(line) + 2 < 0x3f000U &&
\t       console_record_readline(line, sizeof(line)) >= 0) {
\t\tint l = snprintf(prz->data + off, 0x3f000U - off, "%s\\n", line);
\t\tif (l > 0)
\t\t\toff += (u32)l;
\t}
\tprz->sig = 0x43474244U;
\tprz->start = off;
\tprz->size = off;
\tflush_dcache_range(0x001c0000UL, 0x00200000UL);
}

static int do_fastboot_usb(int argc, char *const argv[],
\t\t\t   uintptr_t buf_addr, size_t buf_size)
{
\tconsole_record_reset_enable();"""
assert old_fb_fn in cmd_fb_src, "cmd/fastboot.c do_fastboot_usb anchor not found"
cmd_fb_src = cmd_fb_src.replace(old_fb_fn, new_fb_fn, 1)

old_exit = """exit:
\tudc_device_put(udc);
\tg_dnl_unregister();
\tg_dnl_clear_detach();"""
new_exit = """exit:
\tg_dnl_unregister();
\tg_dnl_clear_detach();
\tudc_device_put(udc);
\trk_save_uboot_pmsg("after_fastboot_teardown");"""
assert old_exit in cmd_fb_src, "cmd/fastboot.c exit anchor not found"
cmd_fb_p.write_text(cmd_fb_src.replace(old_exit, new_exit, 1))

arm_bootm_p = Path("arch/arm/lib/bootm.c")
arm_bootm_src = arm_bootm_p.read_text()
old_arm_hdr = "static void announce_and_cleanup(int fake)\n{"
new_arm_hdr = """#if defined(CONFIG_CMD_FASTBOOT) && !defined(CONFIG_XPL_BUILD)
extern void rk_save_uboot_pmsg(const char *tag);
#endif

static void announce_and_cleanup(int fake)
{"""
assert old_arm_hdr in arm_bootm_src, "arch/arm/lib/bootm.c header anchor not found"
arm_bootm_src = arm_bootm_src.replace(old_arm_hdr, new_arm_hdr, 1)

old_cleanup = "\tcleanup_before_linux();"
new_cleanup = """#if defined(CONFIG_CMD_FASTBOOT) && !defined(CONFIG_XPL_BUILD)
\trk_save_uboot_pmsg("starting_kernel");
#endif
\tcleanup_before_linux();"""
assert old_cleanup in arm_bootm_src, "arch/arm/lib/bootm.c cleanup anchor not found"
arm_bootm_p.write_text(arm_bootm_src.replace(old_cleanup, new_cleanup, 1))

cmd_bootm_p = Path("cmd/bootm.c")
cmd_bootm_src = cmd_bootm_p.read_text()
old_cmd_bootm = """\tret = bootm_run(&bmi);

\treturn ret ? CMD_RET_FAILURE : 0;"""
new_cmd_bootm = """\tret = bootm_run(&bmi);
#if defined(CONFIG_CMD_FASTBOOT) && !defined(CONFIG_XPL_BUILD)
\tif (ret) {
\t\textern void rk_save_uboot_pmsg(const char *tag);
\t\trk_save_uboot_pmsg("bootm_failed");
\t}
#endif

\treturn ret ? CMD_RET_FAILURE : 0;"""
assert old_cmd_bootm in cmd_bootm_src, "cmd/bootm.c return anchor not found"
cmd_bootm_p.write_text(cmd_bootm_src.replace(old_cmd_bootm, new_cmd_bootm, 1))

comp_p = Path("drivers/usb/gadget/composite.c")
comp_src = comp_p.read_text()
old_os_desc = """\t\t\tswitch (ctrl->bRequestType & USB_RECIP_MASK) {
\t\t\tcase USB_RECIP_DEVICE:
\t\t\t\tif (w_index != 0x4 || (w_value >> 8))
\t\t\t\t\tbreak;
\t\t\t\tbuf[6] = w_index;
\t\t\t\tif (w_length == 0x10) {
\t\t\t\t\t/* Number of ext compat interfaces */
\t\t\t\t\tcount = count_ext_compat(os_desc_cfg);
\t\t\t\t\tbuf[8] = count;
\t\t\t\t\tcount *= 24; /* 24 B/ext compat desc */
\t\t\t\t\tcount += 16; /* header */
\t\t\t\t\tput_unaligned_le32(count, buf);
\t\t\t\t\tvalue = w_length;
\t\t\t\t} else {
\t\t\t\t\t/* "extended compatibility ID"s */
\t\t\t\t\tcount = count_ext_compat(os_desc_cfg);
\t\t\t\t\tbuf[8] = count;
\t\t\t\t\tcount *= 24; /* 24 B/ext compat desc */
\t\t\t\t\tcount += 16; /* header */
\t\t\t\t\tput_unaligned_le32(count, buf);
\t\t\t\t\tbuf += 16;
\t\t\t\t\tfill_ext_compat(os_desc_cfg, buf);
\t\t\t\t\tvalue = w_length;
\t\t\t\t}
\t\t\t\tbreak;
\t\t\tcase USB_RECIP_INTERFACE:
\t\t\t\tif (w_index != 0x5 || (w_value >> 8))
\t\t\t\t\tbreak;
\t\t\t\tinterface = w_value & 0xFF;
\t\t\t\tbuf[6] = w_index;
\t\t\t\tif (w_length == 0x0A) {
\t\t\t\t\tcount = count_ext_prop(os_desc_cfg,
\t\t\t\t\t\tinterface);
\t\t\t\t\tput_unaligned_le16(count, buf + 8);
\t\t\t\t\tcount = len_ext_prop(os_desc_cfg,
\t\t\t\t\t\tinterface);
\t\t\t\t\tput_unaligned_le32(count, buf);

\t\t\t\t\tvalue = w_length;
\t\t\t\t} else {
\t\t\t\t\tcount = count_ext_prop(os_desc_cfg,
\t\t\t\t\t\tinterface);
\t\t\t\t\tput_unaligned_le16(count, buf + 8);
\t\t\t\t\tcount = len_ext_prop(os_desc_cfg,
\t\t\t\t\t\tinterface);
\t\t\t\t\tput_unaligned_le32(count, buf);
\t\t\t\t\tbuf += 10;
\t\t\t\t\tvalue = fill_ext_prop(os_desc_cfg,
\t\t\t\t\t\t\t      interface, buf);
\t\t\t\t\tif (value < 0)
\t\t\t\t\t\treturn value;

\t\t\t\t\tvalue = w_length;
\t\t\t\t}
\t\t\t\tbreak;
\t\t\t}"""
new_os_desc = """\t\t\tswitch (ctrl->bRequestType & USB_RECIP_MASK) {
\t\t\tcase USB_RECIP_DEVICE:
\t\t\t\tif (w_index == 0x4 && !(w_value >> 8)) {
\t\t\t\t\tbuf[6] = w_index;
\t\t\t\t\tcount = count_ext_compat(os_desc_cfg);
\t\t\t\t\tbuf[8] = count;
\t\t\t\t\tcount = count * 24 + 16;
\t\t\t\t\tput_unaligned_le32(count, buf);
\t\t\t\t\tif (w_length > 0x10)
\t\t\t\t\t\tfill_ext_compat(os_desc_cfg, buf + 16);
\t\t\t\t\tvalue = min_t(u16, w_length, count);
\t\t\t\t\tbreak;
\t\t\t\t}
\t\t\t\tfallthrough;
\t\t\tcase USB_RECIP_INTERFACE:
\t\t\t\tif (w_index != 0x5 || (w_value >> 8))
\t\t\t\t\tbreak;
\t\t\t\tinterface = w_value & 0xFF;
\t\t\t\tif (interface >= MAX_CONFIG_INTERFACES || !os_desc_cfg->interface[interface])
\t\t\t\t\tbreak;
\t\t\t\tbuf[6] = w_index;
\t\t\t\tcount = count_ext_prop(os_desc_cfg, interface);
\t\t\t\tput_unaligned_le16(count, buf + 8);
\t\t\t\tcount = len_ext_prop(os_desc_cfg, interface);
\t\t\t\tput_unaligned_le32(count, buf);
\t\t\t\tif (w_length > 0x0A) {
\t\t\t\t\tvalue = fill_ext_prop(os_desc_cfg, interface, buf + 10);
\t\t\t\t\tif (value < 0)
\t\t\t\t\t\treturn value;
\t\t\t\t}
\t\t\t\tvalue = min_t(u16, w_length, count);
\t\t\t\tbreak;
\t\t\t}"""
assert old_os_desc in comp_src, "composite.c os_desc anchor not found"
comp_p.write_text(comp_src.replace(old_os_desc, new_os_desc, 1))

print("[*] Patched dw-wdt, f_fastboot, dwc3/core.c, cmd/fastboot.c, bootm.c, composite.c for Route A + MS OS Descriptors")
PY

make ARCH=arm CROSS_COMPILE=aarch64-linux-gnu- generic-rk3568_defconfig

./scripts/config --file .config \
    --enable ROCKCHIP_MASKROM_IMAGE \
    --enable ROCKCHIP_EXTERNAL_TPL \
    --enable FASTBOOT \
    --enable USB_FUNCTION_FASTBOOT \
    --enable USB_GADGET_OS_DESCRIPTORS \
    --enable CMD_FASTBOOT \
    --disable FASTBOOT_FLASH \
    --set-val FASTBOOT_BUF_ADDR 0x0c000000 \
    --set-val FASTBOOT_BUF_SIZE 0x04000000 \
    --set-val SYS_BOOTM_LEN 0x04000000 \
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
    --enable WATCHDOG \
    --enable DESIGNWARE_WATCHDOG \
    --enable CMD_WDT \
    --set-val WATCHDOG_TIMEOUT_MSECS 25000 \
    --set-val BOOTDELAY 0 \
    --enable USE_BOOTCOMMAND \
    --set-str BOOTCOMMAND "wdt dev watchdog@fe600000; wdt start 25000; fastboot usb 0; bootm 0x0c000000; reset"

make ARCH=arm CROSS_COMPILE=aarch64-linux-gnu- olddefconfig

echo "[*] Building generic-rk3566 RAM Fastboot U-Boot..."
ROCKCHIP_TPL="${TPL}" BL31="${BL31}" make ARCH=arm CROSS_COMPILE=aarch64-linux-gnu- -j"$(nproc)"

test -s u-boot-rockchip-usb471.bin
test -s u-boot-rockchip-usb472.bin

cp -f u-boot-rockchip-usb471.bin "${OUT}/usb471.bin"
cp -f u-boot-rockchip-usb472.bin "${OUT}/usb472.bin"

ls -lh "${OUT}/usb471.bin" "${OUT}/usb472.bin"
