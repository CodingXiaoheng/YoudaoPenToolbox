#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${ROOT_DIR}/.build_cache/target_bins"
mkdir -p "${OUT}/bin" "${OUT}/lib64"

echo "[*] Pulling adbd and e2fsck from connected device via adb..."
adb pull /usr/bin/adbd "${OUT}/bin/adbd"
adb pull /sbin/e2fsck "${OUT}/bin/e2fsck"
chmod +x "${OUT}/bin/adbd" "${OUT}/bin/e2fsck"

# Recursively resolve DT_NEEDED shared libraries and pull them from /lib64 or /usr/lib64 or /lib or /usr/lib
python3 - "${OUT}" <<'PY'
import os, re, subprocess, sys

out = sys.argv[1]
lib_dir = os.path.join(out, "lib64")
seen = set()
queue = [os.path.join(out, "bin", "adbd"), os.path.join(out, "bin", "e2fsck")]

def dt_needed(path):
    res = subprocess.run(["aarch64-linux-gnu-readelf", "-d", path], capture_output=True, text=True, check=True)
    return re.findall(r"\(NEEDED\)\s+Shared library:\s+\[([^\]]+)\]", res.stdout)

while queue:
    cur = queue.pop(0)
    for lib in dt_needed(cur):
        if lib in seen:
            continue
        seen.add(lib)
        dst = os.path.join(lib_dir, lib)
        if not os.path.exists(dst):
            pulled = False
            for remote_dir in ("/lib64", "/usr/lib64", "/lib", "/usr/lib"):
                r = subprocess.run(["adb", "pull", f"{remote_dir}/{lib}", dst], capture_output=True, text=True)
                if r.returncode == 0 and os.path.exists(dst):
                    print(f"[+] Pulled {remote_dir}/{lib}")
                    pulled = True
                    break
            if not pulled:
                raise RuntimeError(f"Failed to pull shared library {lib}")
        queue.append(dst)

# Pull dynamic linker ld-linux-aarch64.so.1 -> ld-2.29.so
ld_dst = os.path.join(lib_dir, "ld-linux-aarch64.so.1")
if not os.path.exists(ld_dst):
    subprocess.run(["adb", "pull", "/lib/ld-linux-aarch64.so.1", ld_dst], check=True)
    print("[+] Pulled /lib/ld-linux-aarch64.so.1")
PY

chmod 0755 "${OUT}/lib64/"*

echo "[*] Extracted binaries & libs into ${OUT}:"
ls -lh "${OUT}/bin" "${OUT}/lib64"
