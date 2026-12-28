#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
UPSTREAM_DIR="${UPSTREAM_DIR:-}"
if [ -z "${UPSTREAM_DIR}" ]; then
    CANDIDATE="$(cd "${ROOT_DIR}/.." && pwd)/RK_MTP_DebugTool"
    if [ -d "${CANDIDATE}" ]; then
        UPSTREAM_DIR="${CANDIDATE}"
    fi
fi

MODE="${1:---check}"
case "${MODE}" in
    --check|--pull|--push) ;;
    -h|--help)
        echo "Usage: $0 [--check|--pull|--push]"
        echo "Environment: UPSTREAM_DIR=/path/to/RK_MTP_DebugTool"
        exit 0
        ;;
    *)
        echo "ERROR: Unknown option '${MODE}' (expected --check, --pull, or --push)" >&2
        exit 1
        ;;
esac

if [ -z "${UPSTREAM_DIR}" ] || [ ! -d "${UPSTREAM_DIR}" ]; then
    if [ "${MODE}" = "--check" ]; then
        echo "[SKIP] Upstream directory not found; skipping cross-repo drift check"
        exit 0
    fi
    echo "ERROR: UPSTREAM_DIR not found (${UPSTREAM_DIR:-unset})" >&2
    exit 1
fi

SHARED_PATHS=(
    ".cargo/config.toml"
    "host/rk-rescue-core"
    "firmware/device-tools/.cargo/config.toml"
    "firmware/device-tools/rescue-ctl"
    "firmware/device-tools/mtp-responder"
    "firmware/dts/rk3566-generic-rescue.dts"
    "firmware/dts/rk3562-generic-rescue.dts"
    "firmware/initramfs_overlay/init"
    "firmware/kernel/rescue_arm64.config"
    "firmware/scripts/build_fit.sh"
    "firmware/scripts/build_initramfs.sh"
    "firmware/scripts/build_kernel.sh"
    "firmware/scripts/build_uboot_rk3562.sh"
    "firmware/scripts/build_uboot_rk3566.sh"
    "firmware/scripts/extract_p5_bins.sh"
    "firmware/scripts/patch_rk_uboot.py"
    "profiles/schema.json"
    "profiles/generic-rk3566/profile.json"
    "profiles/generic-rk3566/usb471.bin"
    "profiles/generic-rk3566/usb472.bin"
    "profiles/generic-rk3562/profile.json"
    "profiles/generic-rk3562/usb471.bin"
    "profiles/generic-rk3562/usb472.bin"
)

copy_entry() {
    local src="$1"
    local dst="$2"
    if [ -d "${src}" ]; then
        rm -rf "${dst}"
        mkdir -p "$(dirname "${dst}")"
        cp -a "${src}" "${dst}"
    else
        mkdir -p "$(dirname "${dst}")"
        cp -a "${src}" "${dst}"
    fi
}

case "${MODE}" in
    --check)
        drift=0
        for rel in "${SHARED_PATHS[@]}"; do
            up="${UPSTREAM_DIR}/${rel}"
            dn="${ROOT_DIR}/${rel}"
            if [ ! -e "${up}" ] || [ ! -e "${dn}" ]; then
                echo "[DRIFT] Missing path: ${rel} (upstream=$(test -e "${up}" && echo ok || echo missing), downstream=$(test -e "${dn}" && echo ok || echo missing))" >&2
                drift=1
                continue
            fi
            if ! diff -ru "${up}" "${dn}"; then
                echo "[DRIFT] ${rel}" >&2
                drift=1
            fi
        done
        if [ "${drift}" -ne 0 ]; then
            echo "ERROR: Shared core drift detected between ${UPSTREAM_DIR} and ${ROOT_DIR}." >&2
            echo "Run '$0 --pull' or '$0 --push' to synchronize." >&2
            exit 1
        fi
        echo "[OK] Shared core is identical between ${UPSTREAM_DIR} and ${ROOT_DIR} (${#SHARED_PATHS[@]} paths)."
        ;;
    --pull)
        for rel in "${SHARED_PATHS[@]}"; do
            copy_entry "${UPSTREAM_DIR}/${rel}" "${ROOT_DIR}/${rel}"
        done
        echo "[OK] Pulled ${#SHARED_PATHS[@]} shared paths from ${UPSTREAM_DIR}."
        ;;
    --push)
        for rel in "${SHARED_PATHS[@]}"; do
            copy_entry "${ROOT_DIR}/${rel}" "${UPSTREAM_DIR}/${rel}"
        done
        echo "[OK] Pushed ${#SHARED_PATHS[@]} shared paths to ${UPSTREAM_DIR}."
        ;;
esac
