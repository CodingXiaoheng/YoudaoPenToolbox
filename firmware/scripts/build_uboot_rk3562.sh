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
FIT_ADDR=0x00110000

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
\t/* Ungate USB3OTG & USB2PHY clocks before touching DWC3 / USB2PHY MMIO */
\twritel(0x1c030000, 0xff100340); /* ACLK_USB3OTG, CLK_USB3OTG_SUSPEND/REF, ACLK/PCLK_PHP */
\twritel(0x00010000, 0xff13033c); /* PCLK_USB2PHY */
\twritel(0x00300000, 0xff110188); /* CLK_USB2PHY_XIN24M / REF */
\tudelay(20);
\t/* Drop BootROM DWC3_DCTL_RUN_STOP so host sees clean D+ disconnect */
\twritel(readl(0xfe50c704) & ~0x80000000U, 0xfe50c704);
\tmdelay(5);
\t/* Exact RK3562 USB3OTG + USB2PHY POR sequence from rk3562_usbplug_v1.04.bin (0x9474..0x95b0) */
\t/* 1. Assert SRST_USB3OTG (TOP_CRU+0x0440 bit 10) and SRST_USB2PHY_OTG (PERI_CRU+0x043c bit 5) */
\twritel(0x04000400, 0xff100440);
\twritel(0x00200020, 0xff13043c);
\tudelay(20);
\t/* 2. Configure USBPHY_GRF (0xff090100, 0xff090108) */
\twritel(0x000c0004, 0xff090100);
\twritel(0x00030001, 0xff090100);
\twritel(0xc000c000, 0xff090108);
\t/* 3. Pulse SRST_P_USB2PHY (PERI_CRU+0x043c bit 4) */
\twritel(0x00100010, 0xff13043c);
\tudelay(120);
\twritel(0x00100000, 0xff13043c);
\tudelay(30);
\t/* 4. Resume PHY and deassert SRST_USB2PHY_OTG */
\twritel(0x00030000, 0xff090100);
\tmdelay(2);
\twritel(0x00200000, 0xff13043c);
\tmdelay(2);
\t/* 5. Deassert SRST_USB3OTG, force PERI_GRF bvalid/iddig=device, disable USB3 PIPE3 port */
\twritel(0x04000000, 0xff100440);
\twritel(0x400f400f, 0xff040090);
\twritel(0x00800000, 0xff040094);
\twritel(0x00000005, 0xff740004);
\tmdelay(1);
}

int board_usb_init(int index, enum usb_init_type init)
{
\tusb_reset_otg_controller();
\treturn dwc3_uboot_init(&dwc3_device_data);
}"""
assert old_init in evb_src, "evb_rk3562.c board_usb_init anchor missing"
evb_p.write_text(evb_src.replace(old_init, new_init, 1))

# Patch SPL arch_cpu_init() to mark USB3OTG AXI master Non-Secure in SYS_SGRF (0xff02000c),
# clear FIREWALL_DDR MST3 (USB) non-secure bits, configure PERI_GRF USB3OTG defaults,
# set eMMC GPIO1A/1B IOMUX unconditionally, and bypass VO/VI waits in qos_priority_init().
rk3562_p = Path("arch/arm/mach-rockchip/rk3562/rk3562.c")
rk3562_src = rk3562_p.read_text()
qos_anchor = "static void qos_priority_init(void)\n{\n"
assert qos_anchor in rk3562_src, "rk3562.c qos_priority_init anchor missing"
qos_new = qos_anchor + """\t/* RAM rescue: skip PD_VO/PD_VI power-up polling (can hang() on timeout) */
\twritel(QOS_PRIORITY_LEVEL(5, 5), USB2_PRIORITY_REG);
\twritel(QOS_PRIORITY_LEVEL(5, 5), USB3_PRIORITY_REG);
\treturn;
"""
rk3562_src = rk3562_src.replace(qos_anchor, qos_new, 1)

fw_anchor = """\t/* Set the emmc to access ddr memory */
\tval = readl(FIREWALL_DDR_BASE + FW_DDR_MST4_REG);
\twritel(val & 0x0000ffff, FIREWALL_DDR_BASE + FW_DDR_MST4_REG);"""
fw_new = """\t/* Set the usb to access ddr memory (non-secure) */
\tval = readl(FIREWALL_DDR_BASE + FW_DDR_MST3_REG);
\twritel(val & 0x0000ffff, FIREWALL_DDR_BASE + FW_DDR_MST3_REG);

\t/* Set emmc GPIO1A/1B IOMUX unconditionally so Linux Rescue sees eMMC from Maskrom */
\twritel(0xffff1111, GPIO1_IOC_BASE + GPIO1A_IOMUX_SEL_L);
\twritel(0xffff1111, GPIO1_IOC_BASE + GPIO1A_IOMUX_SEL_H);
\twritel(0xffff1111, GPIO1_IOC_BASE + GPIO1B_IOMUX_SEL_L);

\t/* SYS_SGRF: mark USB3OTG AXI master Non-Secure (bits [9:8] = 0, matching rk3562_usbplug) */
\twritel(0x03000000, 0xff02000c);

\t/* PERI_GRF: force utmi_vbusvalid/bvalid/iddig=device and disable USB3 PIPE3 port */
\twritel(0x400f400f, 0xff040090);
\twritel(0x00800000, 0xff040094);

\t/* Arm ~22.4s hardware WDTNS (0xffa60000) in SPL so any early hang auto-resets */
\twritel(0x00030000, 0xff100358); /* ungate PCLK_WDTNS & CLK_WDTNS */
\twritel(0x00030000, 0xff100458); /* deassert SRST_P_WDTNS & SRST_WDTNS */
\twritel(0x00030000, 0xff0200a4); /* SYS_SGRF WDTNS global reset enable */
\twritel(0x00020002, 0xff020040); /* match BL31 WDT first-global-reset config */
\tdsb();
\t(void)readl(0xff100458);
\t(void)readl(0xff010220);
\twritel(0xdd, 0xffa60004);       /* WDT_TORR: 2^29 / 24MHz = ~22.4s */
\twritel(0x76, 0xffa6000c);       /* WDT_CRR kick */
\twritel(0x1d, 0xffa60000);       /* WDT_CR: 256-pclk reset pulse, RMOD=0, WDT_EN=1 */
\tdsb();

""" + fw_anchor
assert fw_anchor in rk3562_src, "rk3562.c FW_DDR_MST4_REG anchor missing"
rk3562_p.write_text(rk3562_src.replace(fw_anchor, fw_new, 1))

# Force fdtgrep on u-boot.dtb (dt.dtb) even with USING_KERNEL_DTB disabled
# so u-boot.dtb shrinks from ~68 KB to ~7.5 KB (matching stock U-Boot).
dts_mk_p = Path("dts/Makefile")
dts_mk_src = dts_mk_p.read_text()
dts_mk_anchor = "ifneq ($(CONFIG_USING_KERNEL_DTB)$(CONFIG_SUPPORT_USBPLUG),)"
assert dts_mk_anchor in dts_mk_src, "dts/Makefile fdtgrep anchor missing"
dts_mk_p.write_text(dts_mk_src.replace(dts_mk_anchor, "ifneq (always_fdtgrep_rescue,)", 1))

# Bypass U-Boot Proper SCMI ARMCLK rate change (SPL already set APLL_HZ directly)
clk_p = Path("drivers/clk/rockchip/clk_rk3562.c")
clk_src = clk_p.read_text()
old_scmi_arm = """\t\tstruct clk clk;

\t\tret = rockchip_get_scmi_clk(&clk.dev);
\t\tif (ret) {
\t\t\tprintf("Failed to get scmi clk dev\\n");
\t\t\treturn;
\t\t}

\t\tclk.id = ARMCLK;
\t\tret = clk_set_rate(&clk, CPU_PVTPLL_HZ);
\t\tif (ret < 0) {
\t\t\tprintf("Failed to set scmi cpu %dhz\\n", CPU_PVTPLL_HZ);
\t\t\treturn;
\t\t} else {
\t\t\tpriv->armclk_init_hz = CPU_PVTPLL_HZ;
\t\t}"""
new_scmi_arm = "\t\t/* RAM rescue: SPL already configured APLL_HZ; skip SCMI ARMCLK SMC */\n\t\tpriv->armclk_init_hz = priv->armclk_enter_hz;"
assert old_scmi_arm in clk_src, "clk_rk3562.c SCMI ARMCLK anchor missing"
clk_p.write_text(clk_src.replace(old_scmi_arm, new_scmi_arm, 1))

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
for anchor, ret in (
    ("static void early_download(void)\n{\n", "\treturn; /* RAM rescue: ignore UART download hotkeys */\n"),
    ("static void board_debug_init(void)\n{\n", "\treturn; /* RAM rescue: skip unclocked UART debug init */\n"),
    ("int board_late_init(void)\n{\n", "\treturn 0; /* RAM rescue: jump straight to fastboot usb 0 */\n"),
):
    assert anchor in board_src, f"board.c anchor missing: {anchor!r}"
    board_src = board_src.replace(anchor, anchor + ret, 1)
board_p.write_text(board_src)

spl_p = Path("arch/arm/mach-rockchip/spl.c")
spl_src = spl_p.read_text()
anchor = "static void brom_download(void)\n{\n"
assert anchor in spl_src, "spl.c brom_download anchor missing"
spl_src = spl_src.replace(anchor, anchor + "\treturn; /* RAM rescue: ignore UART ctrl+b noise */\n", 1)
print_anchor = '\tprintascii("U-Boot SPL board init");'
assert print_anchor in spl_src, "spl.c printascii anchor missing"
spl_p.write_text(spl_src.replace(print_anchor, "\t/* skip unclocked UART in RAM rescue */", 1))

# Bypass serial UART hardware probing completely in SPL and U-Boot Proper
# (DDR binary uses UART0 0xff210000 while rk3562-u-boot.dtsi points stdout-path to unclocked UART2 0xff680000)
ser_p = Path("drivers/serial/serial-uclass.c")
ser_src = ser_p.read_text()
ser_anchor = "int serial_init(void)\n{\n"
assert ser_anchor in ser_src, "serial-uclass.c serial_init anchor missing"
ser_p.write_text(
    ser_src.replace(
        ser_anchor,
        ser_anchor + "\tgd->flags |= (GD_FLG_SERIAL_READY | GD_FLG_DISABLE_CONSOLE);\n\treturn 0;\n",
        1,
    )
)

# Fix bootrom.c early bounce-to-BROM bug: when entering Maskrom via RKUSB_RESET(0x03),
# BROM sets BROM_DOWNLOAD_MASK (0x80) in BROM_BOOTSOURCE_ID_ADDR while BOOT_BROM_DOWNLOAD
# remains in 0xff010220. Set BOOT_MODE_REG to BOOT_LOADER (0x5242c301) so any early WDT
# reset returns straight to Rockusb Loader, and arm ~11.2s WDTNS right at SPL entry.
brom_p = Path("arch/arm/mach-rockchip/bootrom.c")
brom_src = brom_p.read_text()
old_brom_fn = "static bool check_back_to_brom_dnl_flag(void)\n{\n"
assert old_brom_fn in brom_src, "bootrom.c check_back_to_brom_dnl_flag anchor missing"
new_brom_guard = old_brom_fn + """\t/* RAM rescue: route early WDT reset back to Rockusb Loader and arm ~11.2s WDTNS */
\tif (CONFIG_ROCKCHIP_BOOT_MODE_REG)
\t\twritel(0x5242c301, CONFIG_ROCKCHIP_BOOT_MODE_REG);
\twritel(0x00030000, 0xff100358); /* ungate PCLK_WDTNS & CLK_WDTNS */
\twritel(0x00030000, 0xff100458); /* deassert SRST_P_WDTNS & SRST_WDTNS */
\twritel(0x00030000, 0xff0200a4); /* SYS_SGRF WDTNS global reset enable */
\twritel(0x00020002, 0xff020040); /* match BL31 WDT first-global-reset config */
\tdsb();
\t(void)readl(0xff100458);
\t(void)readl(0xff010220);
\twritel(0xcc, 0xffa60004);       /* WDT_TORR: 2^28 / 24MHz = ~11.2s */
\twritel(0x76, 0xffa6000c);       /* WDT_CRR kick */
\twritel(0x1d, 0xffa60000);       /* WDT_CR: 256-pclk reset pulse, RMOD=0, WDT_EN=1 */
\tdsb();
\treturn false;
"""
brom_p.write_text(brom_src.replace(old_brom_fn, new_brom_guard, 1))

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
cmd_fb_src = cmd_fb_src.replace(
    exit_anchor,
    exit_anchor + '\trk_save_uboot_pmsg("after_fastboot_teardown");\n',
    1,
)
old_sm = """\tif (!sysmem_alloc_base(MEM_FASTBOOT,
\t\t\t       CONFIG_FASTBOOT_BUF_ADDR,
\t\t\t       CONFIG_FASTBOOT_BUF_SIZE)) {
\t\tprintf("The fastboot memory space is unusable!\\n");
\t\treturn CMD_RET_FAILURE;
\t}
\tsysmem_free(CONFIG_FASTBOOT_BUF_ADDR);"""
assert old_sm in cmd_fb_src, "cmd/fastboot.c sysmem_alloc_base anchor missing"
cmd_fb_p.write_text(
    cmd_fb_src.replace(old_sm, "\t/* RAM rescue: fixed 0x0c000000 buffer */", 1)
)

arm_bootm_p = Path("arch/arm/lib/bootm.c")
arm_bootm_src = arm_bootm_p.read_text()
if "#include <asm/io.h>" not in arm_bootm_src:
    arm_bootm_src = arm_bootm_src.replace("#include <common.h>\n", "#include <common.h>\n#include <asm/io.h>\n", 1)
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
\t/* RAM rescue: keep BOOT_LOADER (0x5242c301) armed across kernel boot for hands-free panic/WDT recovery */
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

# Directly invoke fastboot usb 0 -> bootm 0x0c000000 in run_main_loop()
# (U-Boot 2017.09 Kconfig lacks USE_BOOTCOMMAND / BOOTCOMMAND, so olddefconfig dropped them)
br_p = Path("common/board_r.c")
br_src = br_p.read_text()
old_ml = "static int run_main_loop(void)\n{"
assert old_ml in br_src, "common/board_r.c run_main_loop anchor missing"
ml_patch = (
    old_ml
    + '\n\tenv_set("fdt_high", "0x0bffffff");\n'
    + '\tenv_set("initrd_high", "0x0bffffff");\n'
    + '\trun_command("fastboot usb 0", 0);\n'
    + '\trun_command("bootm 0x0c000000", 0);\n'
    + '\tdo_reset(NULL, 0, 0, NULL);\n'
    + '\treturn 0;\n'
)
br_p.write_text(br_src.replace(old_ml, ml_patch, 1))

# Also override CONFIG_BOOTCOMMAND in include/configs/rk3562_common.h
rk_hdr_p = Path("include/configs/rk3562_common.h")
rk_hdr_src = rk_hdr_p.read_text()
end_idx = rk_hdr_src.rfind("#endif")
assert end_idx != -1, "rk3562_common.h #endif missing"
rk_hdr_p.write_text(
    rk_hdr_src[:end_idx]
    + '#undef CONFIG_BOOTCOMMAND\n#define CONFIG_BOOTCOMMAND "fastboot usb 0; bootm 0x0c000000; reset"\n'
    + rk_hdr_src[end_idx:]
)

print("[*] Patched evb_rk3562.c, anti-hijack guards, run_main_loop(), and ramoops pmsg breadcrumbs")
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
	u-boot,dm-pre-reloc;
	status = "okay";
};

&usbdrd_dwc3 {
	u-boot,dm-pre-reloc;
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

./scripts/config --help >/dev/null 2>&1 || cp -f ${RK_WORKSPACE}/u-boot-mainline/scripts/config scripts/config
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
    --enable DISABLE_CONSOLE \
    --disable REQUIRE_SERIAL_CONSOLE \
    --enable CONSOLE_RECORD \
    --set-val CONSOLE_RECORD_OUT_SIZE 0x8000 \
    --set-val CONSOLE_RECORD_IN_SIZE 0x100 \
    --enable WDT \
    --enable ROCKCHIP_WATCHDOG \
    --disable USING_KERNEL_DTB \
    --disable USING_KERNEL_DTB_V2 \
    --disable OF_LIVE \
    --disable ROCKCHIP_FIT_IMAGE \
    --disable ROCKCHIP_FIT_IMAGE_PACK \
    --disable CMD_BOOT_FIT \
    --disable SPL_ROCKCHIP_SECURE_OTP \
    --disable ROCKCHIP_OTP \
    --disable BOARD_RNG_SEED \
    --disable DM_RNG \
    --disable RNG_ROCKCHIP \
    --enable LIB_RAND \
    --disable DM_PMIC \
    --disable PMIC_RK8XX \
    --disable REGULATOR_RK8XX \
    --disable DM_FUEL_GAUGE \
    --disable POWER_FG_RK817 \
    --disable PHY_ROCKCHIP_NANENG_COMBOPHY \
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

DTB_SZ="$(stat -c%s u-boot.dtb)"
echo "[*] u-boot.dtb size: ${DTB_SZ} bytes"
test "${DTB_SZ}" -lt 20000
grep -qa "fastboot usb 0" u-boot-nodtb.bin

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
if fit_off < 0x110000:
    raise RuntimeError(f"fit_off {hex(fit_off)} must be >= 0x110000 to avoid BL31 and scmi-shmem@10f000")
if fit_off + len(itb) > 0x001fe000:
    raise RuntimeError(f"FIT end {hex(fit_off + len(itb))} overlaps ATAGS_PHYS_BASE at 0x001fe000")
with open(out_path, "wb") as f:
    f.write(spl)
    f.write(b"\x00" * (fit_off - len(spl)))
    f.write(itb)
print(f"Assembled {out_path}: SPL={len(spl)} bytes ({hex(len(spl))}), FIT@{hex(fit_off)}={len(itb)} bytes, end={hex(fit_off+len(itb))}")
PY

ls -lh "${OUT}/usb471.bin" "${OUT}/usb472.bin"
