#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${1:-$(git -C "${ROOT_DIR}" describe --tags --always --dirty 2>/dev/null | sed 's/^v//' || echo dev)}"
OUT_DIR="${2:-${ROOT_DIR}/dist/release}"

case "${OUT_DIR}" in
    /*) ;;
    *) OUT_DIR="${ROOT_DIR}/${OUT_DIR}" ;;
esac

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

mkdir -p "${OUT_DIR}" "${STAGE_DIR}/YoudaoPenToolbox-linux" "${STAGE_DIR}/YoudaoPenToolbox-win"
rm -f "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-android.apk" \
      "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-linux-x86_64.tar.gz" \
      "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-windows-x86_64.zip" \
      "${OUT_DIR}/miniapp_cli-${VERSION}-linux-aarch64-musl" \
      "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-web.tar.gz" \
      "${OUT_DIR}/SHA256SUMS.txt"

APK="${ROOT_DIR}/dist/android/youdao-pen-toolbox-release.apk"
LINUX_DIR="${ROOT_DIR}/dist/linux-x86_64"
WIN_DIR="${ROOT_DIR}/dist/windows-x86_64"
MINIAPP_CLI="${ROOT_DIR}/firmware/device-tools/target/aarch64-unknown-linux-musl/release/miniapp_cli"
WEB_DIR="${ROOT_DIR}/dist/web"

for req in "${APK}" "${LINUX_DIR}/pen-toolbox" "${WIN_DIR}/pen-toolbox.exe" "${MINIAPP_CLI}" "${WEB_DIR}/index.html"; do
    test -s "${req}" || { echo "ERROR: missing release input: ${req}" >&2; exit 1; }
done

cp -f "${APK}" "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-android.apk"

mkdir -p "${STAGE_DIR}/linux/YoudaoPenToolbox"
cp -a "${LINUX_DIR}/." "${STAGE_DIR}/linux/YoudaoPenToolbox/"
tar -czf "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-linux-x86_64.tar.gz" \
    -C "${STAGE_DIR}/linux" YoudaoPenToolbox

mkdir -p "${STAGE_DIR}/windows/YoudaoPenToolbox"
cp -a "${WIN_DIR}/." "${STAGE_DIR}/windows/YoudaoPenToolbox/"
(cd "${STAGE_DIR}/windows" && zip -rq "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-windows-x86_64.zip" YoudaoPenToolbox)

cp -f "${MINIAPP_CLI}" "${OUT_DIR}/miniapp_cli-${VERSION}-linux-aarch64-musl"

tar -czf "${OUT_DIR}/YoudaoPenToolbox-${VERSION}-web.tar.gz" \
    -C "${ROOT_DIR}/dist" web

(cd "${OUT_DIR}" && sha256sum \
    "YoudaoPenToolbox-${VERSION}-android.apk" \
    "YoudaoPenToolbox-${VERSION}-linux-x86_64.tar.gz" \
    "YoudaoPenToolbox-${VERSION}-windows-x86_64.zip" \
    "miniapp_cli-${VERSION}-linux-aarch64-musl" \
    "YoudaoPenToolbox-${VERSION}-web.tar.gz" > SHA256SUMS.txt)

echo "[OK] Packaged release assets into ${OUT_DIR}:"
ls -lh "${OUT_DIR}"
cat "${OUT_DIR}/SHA256SUMS.txt"
