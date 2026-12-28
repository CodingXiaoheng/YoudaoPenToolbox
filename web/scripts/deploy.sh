#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
REMOTE="${1:-${PEN_WEB_DEPLOY_REMOTE:-}}"
REMOTE_DIR="${2:-${PEN_WEB_DEPLOY_DIR:-/var/www/pentool}}"

if [ -z "${REMOTE}" ]; then
    echo "Usage: PEN_WEB_DEPLOY_REMOTE=user@host $0 [user@host] [/var/www/pentool]" >&2
    exit 1
fi

if [ ! -f "${ROOT_DIR}/dist/web/index.html" ] || [ ! -f "${ROOT_DIR}/dist/web/assets/pen_web_wasm.wasm" ]; then
    echo "[*] dist/web not found; running build_web.py..."
    python3 "${ROOT_DIR}/web/scripts/build_web.py"
fi

echo "[*] Deploying dist/web -> ${REMOTE}:${REMOTE_DIR} ..."
if command -v rsync >/dev/null 2>&1 && ssh -o BatchMode=yes "${REMOTE}" 'command -v rsync >/dev/null 2>&1'; then
    ssh -o BatchMode=yes "${REMOTE}" "mkdir -p '${REMOTE_DIR}'"
    rsync -avz --delete "${ROOT_DIR}/dist/web/" "${REMOTE}:${REMOTE_DIR}/"
else
    tar -C "${ROOT_DIR}/dist/web" -czf - . | ssh -o BatchMode=yes "${REMOTE}" \
        "rm -rf '${REMOTE_DIR}' && mkdir -p '${REMOTE_DIR}' && tar -xzf - -C '${REMOTE_DIR}'"
fi

ssh -o BatchMode=yes "${REMOTE}" "chmod -R a+rX '${REMOTE_DIR}'"
echo "[OK] Deployed to ${REMOTE}:${REMOTE_DIR}"
