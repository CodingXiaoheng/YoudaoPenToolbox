#!/usr/bin/env python3
"""Patch Rockchip U-Boot 2017.09 worktree for pure-RAM Fastboot + WDT guard."""

from pathlib import Path
import sys


def main() -> None:
    if len(sys.argv) != 3:
        raise SystemExit(f"Usage: {sys.argv[0]} <fit_addr_hex> <common_hdr>")
    fit_addr, common_hdr = sys.argv[1], Path(sys.argv[2])

    # 1. Fix python2 shebangs for modern hosts
    for py_script in (
        Path("arch/arm/mach-rockchip/decode_bl31.py"),
        Path("arch/arm/mach-rockchip/make_fit_atf.py"),
    ):
        src = py_script.read_text()
        if "python2" in src.splitlines()[0]:
            py_script.write_text(src.replace("python2", "python3", 1))

    # 1b. Fix GCC 15/16 cmd_process prototype mismatch
    cmd_hdr = Path("include/command.h")
    cmd_hdr_src = cmd_hdr.read_text()
    old_proto = "int cmd_process(int flag, int argc, char * const argv[],"
    if old_proto in cmd_hdr_src:
        cmd_hdr.write_text(
            cmd_hdr_src.replace(
                "int cmd_process(", "enum command_ret_t cmd_process(", 1
            )
        )

    # 2. Override CONFIG_SPL_LOAD_FIT_ADDRESS cleanly
    hdr_src = common_hdr.read_text()
    target = "#define CONFIG_SPL_LOAD_FIT_ADDRESS"
    idx = hdr_src.rfind(target)
    if idx != -1:
        line_end = hdr_src.find("\n", idx)
        hdr_src = (
            hdr_src[:idx]
            + f"#undef CONFIG_SPL_LOAD_FIT_ADDRESS\n#define CONFIG_SPL_LOAD_FIT_ADDRESS\t{fit_addr}"
            + hdr_src[line_end:]
        )
    else:
        inc_rk = '#include "rockchip-common.h"'
        inc_idx = hdr_src.find(inc_rk)
        assert inc_idx != -1, f"Neither {target} nor {inc_rk} found in {common_hdr}"
        line_end = hdr_src.find("\n", inc_idx)
        hdr_src = (
            hdr_src[:line_end]
            + f"\n#undef CONFIG_SPL_LOAD_FIT_ADDRESS\n#define CONFIG_SPL_LOAD_FIT_ADDRESS\t{fit_addr}"
            + hdr_src[line_end:]
        )
    common_hdr.write_text(hdr_src)

    # 3. Detach USB from endpoint completion handler so do_fastboot() cleans up in normal context
    fb_path = Path("drivers/usb/gadget/f_fastboot.c")
    fb_src = fb_path.read_text()
    old_fn = (
        "static void do_bootm_on_complete(struct usb_ep *ep, struct usb_request *req)\n"
        "{\n"
        "\tchar boot_addr_start[12];\n"
        '\tchar *bootm_args[] = { "bootm", boot_addr_start, NULL };\n\n'
        '\tputs("Booting kernel..\\n");\n\n'
        '\tsprintf(boot_addr_start, "0x%lx", (long)CONFIG_FASTBOOT_BUF_ADDR);\n'
        "\tdo_bootm(NULL, 0, 2, bootm_args);\n\n"
        "\t/* This only happens if image is somehow faulty so we start over */\n"
        "\tdo_reset(NULL, 0, 0, NULL);\n"
        "}"
    )
    new_fn = (
        "static void do_bootm_on_complete(struct usb_ep *ep, struct usb_request *req)\n"
        "{\n"
        '\tputs("Fastboot boot requested..\\n");\n'
        "\tg_dnl_trigger_detach();\n"
        "}"
    )
    assert old_fn in fb_src, "do_bootm_on_complete anchor missing in f_fastboot.c"
    fb_path.write_text(fb_src.replace(old_fn, new_fn, 1))

    # 4. Arm UCLASS_WDT (25s) BEFORE Fastboot starts, disable Ctrl-C abort,
    #    kick WDT for up to 90s while waiting in Fastboot, and refresh 25s on exit.
    cmd_fb_path = Path("cmd/fastboot.c")
    cmd_fb_src = cmd_fb_path.read_text()
    inc_anchor = "#include <sysmem.h>\n"
    assert inc_anchor in cmd_fb_src, "sysmem.h include anchor missing in cmd/fastboot.c"
    if "#include <wdt.h>" not in cmd_fb_src:
        cmd_fb_src = cmd_fb_src.replace(
            inc_anchor, inc_anchor + "#include <dm.h>\n#include <wdt.h>\n", 1
        )
    init_anchor = "\tret = usb_gadget_initialize(controller_index);\n"
    assert init_anchor in cmd_fb_src, "usb_gadget_initialize anchor missing in cmd/fastboot.c"
    pre_fb_wdt = (
        "#ifdef CONFIG_WDT\n"
        "\tstruct udevice *wdt_dev = NULL;\n"
        "\tulong fb_wdt_start = get_timer(0);\n\n"
        "\tif (!uclass_get_device(UCLASS_WDT, 0, &wdt_dev) && wdt_dev)\n"
        "\t\twdt_start(wdt_dev, 25000, 0);\n"
        "#endif\n"
        "\tdisable_ctrlc(1);\n\n"
        + init_anchor
    )
    cmd_fb_src = cmd_fb_src.replace(init_anchor, pre_fb_wdt, 1)

    poll_anchor = "\t\tusb_gadget_handle_interrupts(controller_index);\n"
    assert poll_anchor in cmd_fb_src, "usb_gadget_handle_interrupts anchor missing in cmd/fastboot.c"
    loop_wdt = (
        "#ifdef CONFIG_WDT\n"
        "\t\tif (wdt_dev && get_timer(fb_wdt_start) < 90000)\n"
        "\t\t\twdt_reset(wdt_dev);\n"
        "#endif\n"
        + poll_anchor
    )
    cmd_fb_src = cmd_fb_src.replace(poll_anchor, loop_wdt, 1)

    rel_anchor = "\tusb_gadget_release(controller_index);\n"
    assert rel_anchor in cmd_fb_src, "usb_gadget_release anchor missing in cmd/fastboot.c"
    wdt_snippet = (
        rel_anchor
        + "#ifdef CONFIG_WDT\n"
        + "\tif (wdt_dev)\n"
        + "\t\twdt_start(wdt_dev, 25000, 0);\n"
        + "#endif\n"
    )
    cmd_fb_path.write_text(cmd_fb_src.replace(rel_anchor, wdt_snippet, 1))

    # 4b. Remove ghost dwc3_gadget_run(dwc) on exit so DWC3 stays cleanly stopped across bootm
    dwc_path = Path("drivers/usb/dwc3/core.c")
    dwc_src = dwc_path.read_text()
    old_dwc = "\tdwc3_set_mode(dwc, DWC3_GCTL_PRTCAP_DEVICE);\n\tdwc3_gadget_run(dwc);"
    new_dwc = "\tdwc3_set_mode(dwc, DWC3_GCTL_PRTCAP_DEVICE);"
    assert old_dwc in dwc_src, "dwc3_gadget_run anchor missing in drivers/usb/dwc3/core.c"
    dwc_path.write_text(dwc_src.replace(old_dwc, new_dwc, 1))

    # 5. Ensure Rockchip WDT tclk and optional APB pclk are enabled on probe
    wdt_path = Path("drivers/watchdog/rockchip_wdt.c")
    wdt_src = wdt_path.read_text()
    wdt_anchor = (
        "\t/* Need clk framework support */\n"
        "\tpriv->rate = clk_get_rate(&priv->clk);\n"
        "\tif (priv->rate < 0)\n"
        "\t\treturn -EINVAL;\n\n"
        "\treturn 0;"
    )
    wdt_new = (
        "\t/* Need clk framework support */\n"
        "\tpriv->rate = clk_get_rate(&priv->clk);\n"
        "\tif (priv->rate < 0)\n"
        "\t\treturn -EINVAL;\n\n"
        "\tclk_enable(&priv->clk);\n"
        "\t{\n"
        "\t\tstruct clk pclk;\n"
        "\t\tif (!clk_get_by_index(dev, 1, &pclk))\n"
        "\t\t\tclk_enable(&pclk);\n"
        "\t}\n\n"
        "\treturn 0;"
    )
    assert wdt_anchor in wdt_src, "rockchip_wdt_probe anchor missing in rockchip_wdt.c"
    wdt_path.write_text(wdt_src.replace(wdt_anchor, wdt_new, 1))

    # 6. Serve Microsoft OS 1.0 Descriptors ("MSFT100" -> WINUSB + DeviceInterfaceGUID)
    #    in composite.c so Windows 10/11 binds WinUSB.sys automatically for Fastboot.
    comp_path = Path("drivers/usb/gadget/composite.c")
    comp_src = comp_path.read_text()
    str_anchor = "\t\ts->bLength = 2 * (len + 1);\n\t\treturn s->bLength;\n\t}"
    assert str_anchor in comp_src, "get_string anchor missing in composite.c"
    str_os_patch = (
        str_anchor
        + "\n\n\tif (language == 0 && id == 0xee) {\n"
        + "\t\tstatic const u8 ms_os_str[18] = {\n"
        + "\t\t\t18, USB_DT_STRING,\n"
        + "\t\t\t'M', 0, 'S', 0, 'F', 0, 'T', 0, '1', 0, '0', 0, '0', 0,\n"
        + "\t\t\t0x40, 0x00\n"
        + "\t\t};\n"
        + "\t\tmemcpy(buf, ms_os_str, sizeof(ms_os_str));\n"
        + "\t\treturn sizeof(ms_os_str);\n"
        + "\t}"
    )
    comp_src = comp_src.replace(str_anchor, str_os_patch, 1)

    unk_anchor = "\t\tif (!cdev->config)\n\t\t\tgoto done;"
    assert unk_anchor in comp_src, "unknown setup anchor missing in composite.c"
    unk_os_patch = (
        "\t\tif ((ctrl->bRequestType & (USB_DIR_IN | USB_TYPE_MASK)) == (USB_DIR_IN | USB_TYPE_VENDOR) &&\n"
        "\t\t    ctrl->bRequest == 0x40 && !(w_value >> 8)) {\n"
        "\t\t\tif (w_index == 0x0004) {\n"
        "\t\t\t\tstatic const u8 compat_desc[40] = {\n"
        "\t\t\t\t\t40, 0, 0, 0, 0x00, 0x01, 0x04, 0x00, 0x01,\n"
        "\t\t\t\t\t0, 0, 0, 0, 0, 0, 0,\n"
        "\t\t\t\t\t0x00, 0x01, 'W', 'I', 'N', 'U', 'S', 'B', 0, 0,\n"
        "\t\t\t\t\t0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0\n"
        "\t\t\t\t};\n"
        "\t\t\t\tvalue = min_t(u16, w_length, sizeof(compat_desc));\n"
        "\t\t\t\tmemcpy(req->buf, compat_desc, value);\n"
        "\t\t\t\tbreak;\n"
        "\t\t\t} else if (w_index == 0x0005 && (w_value & 0xff) == 0) {\n"
        "\t\t\t\tstatic const char prop_name[] = \"DeviceInterfaceGUID\";\n"
        "\t\t\t\tstatic const char prop_guid[] = \"{4866319A-F4D6-4374-93B9-DC2DEB361BA9}\";\n"
        "\t\t\t\tu8 *p = req->buf;\n"
        "\t\t\t\tint k;\n"
        "\t\t\t\tmemset(p, 0, 142);\n"
        "\t\t\t\tp[0] = 142; p[4] = 0x00; p[5] = 0x01; p[6] = 0x05; p[8] = 0x01;\n"
        "\t\t\t\tp[10] = 132; p[14] = 0x01; p[18] = 40;\n"
        "\t\t\t\tfor (k = 0; k < 20; k++)\n"
        "\t\t\t\t\tp[20 + k * 2] = (u8)prop_name[k];\n"
        "\t\t\t\tp[60] = 78;\n"
        "\t\t\t\tfor (k = 0; k < 39; k++)\n"
        "\t\t\t\t\tp[64 + k * 2] = (u8)prop_guid[k];\n"
        "\t\t\t\tvalue = min_t(u16, w_length, (u16)142);\n"
        "\t\t\t\tbreak;\n"
        "\t\t\t}\n"
        "\t\t}\n\n"
        + unk_anchor
    )
    comp_src = comp_src.replace(unk_anchor, unk_os_patch, 1)
    comp_path.write_text(comp_src)

    # 7. Bump g_dnl bcdDevice to 0x0230 so Windows usbflags refreshes any cached
    #    negative/failed MSFT100 osvc entry from older 0x0223 builds.
    gdnl_path = Path("drivers/usb/gadget/g_dnl.c")
    gdnl_src = gdnl_path.read_text()
    old_bcd = "__weak int g_dnl_get_board_bcd_device_number(int gcnum)\n{\n\treturn gcnum;\n}"
    new_bcd = "__weak int g_dnl_get_board_bcd_device_number(int gcnum)\n{\n\treturn 0x0230;\n}"
    assert old_bcd in gdnl_src, "g_dnl_get_board_bcd_device_number anchor missing in g_dnl.c"
    gdnl_path.write_text(gdnl_src.replace(old_bcd, new_bcd, 1))


if __name__ == "__main__":
    main()
