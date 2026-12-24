#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
KOUT="${ROOT_DIR}/.build_cache/kernel_out"

test -s "${KOUT}/Image.gz"
test -s "${KOUT}/initramfs.cpio.gz"

for soc in rk3566 rk3562; do
    DTB="${KOUT}/${soc}-generic-rescue.dtb"
    ITS="${KOUT}/rescue-${soc}.its"
    ITB="${ROOT_DIR}/profiles/generic-${soc}/rescue.itb"
    test -s "${DTB}"

    if [ "${soc}" = "rk3566" ]; then
        KERNEL_LOAD="0x00a80000"
    else
        KERNEL_LOAD="0x00400000"
    fi

    cat > "${ITS}" <<EOF
/dts-v1/;

/ {
	description = "RK_MTP_DebugTool Generic RAM Rescue FIT (${soc})";
	#address-cells = <1>;

	images {
		kernel {
			description = "Linux 6.1.172 Rockchip Rescue Kernel";
			data = /incbin/("${KOUT}/Image.gz");
			type = "kernel";
			arch = "arm64";
			os = "linux";
			compression = "gzip";
			load = <${KERNEL_LOAD}>;
			entry = <${KERNEL_LOAD}>;
			hash-1 {
				algo = "sha256";
			};
		};

		fdt {
			description = "${soc} Generic Rescue DTB";
			data = /incbin/("${DTB}");
			type = "flat_dt";
			arch = "arm64";
			compression = "none";
			load = <0x08300000>;
			hash-1 {
				algo = "sha256";
			};
		};

		ramdisk {
			description = "Rescue Initramfs (MTP + Unauthenticated Root ADB)";
			data = /incbin/("${KOUT}/initramfs.cpio.gz");
			type = "ramdisk";
			arch = "arm64";
			os = "linux";
			compression = "none";
			load = <0x0a200000>;
			hash-1 {
				algo = "sha256";
			};
		};
	};

	configurations {
		default = "conf";
		conf {
			description = "Boot ${soc} Generic RAM Rescue";
			kernel = "kernel";
			fdt = "fdt";
			ramdisk = "ramdisk";
			hash-1 {
				algo = "sha256";
			};
		};
	};
};
EOF

    mkimage -f "${ITS}" "${ITB}"
    mkimage -l "${ITB}"
done

ls -lh "${ROOT_DIR}"/profiles/generic-*/rescue.itb
