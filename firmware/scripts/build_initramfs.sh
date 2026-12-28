#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
KOUT="${ROOT_DIR}/.build_cache/kernel_out"
STAGE="${ROOT_DIR}/.build_cache/initramfs_stage"
OUT="${KOUT}/initramfs.cpio.gz"

TARGET_BINS="${ROOT_DIR}/.build_cache/target_bins"
DEV_TOOLS="${ROOT_DIR}/firmware/device-tools/target/aarch64-unknown-linux-musl/release"

# Auto-bootstrap kernel, DTBs, and base rootfs binaries from tracked rescue.itb
# so fresh clones and CI runners can rebuild rescue.itb without pre-warmed caches.
need_bootstrap=0
for req in \
    "${KOUT}/Image.gz" \
    "${KOUT}/rk3566-generic-rescue.dtb" \
    "${KOUT}/rk3562-generic-rescue.dtb" \
    "${TARGET_BINS}/bin/busybox" \
    "${TARGET_BINS}/bin/adbd" \
    "${TARGET_BINS}/bin/e2fsck" \
    "${TARGET_BINS}/lib64/libc.so.6"; do
    if [ ! -s "${req}" ]; then
        need_bootstrap=1
        break
    fi
done

if [ "${need_bootstrap}" -eq 1 ]; then
    echo "[*] Bootstrapping .build_cache from tracked profiles/generic-*/rescue.itb..."
    command -v dumpimage >/dev/null 2>&1 || { echo "ERROR: dumpimage is required (install u-boot-tools)" >&2; exit 1; }
    command -v cpio >/dev/null 2>&1 || { echo "ERROR: cpio is required" >&2; exit 1; }
    mkdir -p "${KOUT}" "${TARGET_BINS}/bin" "${TARGET_BINS}/lib64"

    TMP_BOOT="$(mktemp -d)"
    trap 'rm -rf "${TMP_BOOT}"' EXIT

    ITB3566="${ROOT_DIR}/profiles/generic-rk3566/rescue.itb"
    ITB3562="${ROOT_DIR}/profiles/generic-rk3562/rescue.itb"
    test -s "${ITB3566}" || { echo "ERROR: missing ${ITB3566}" >&2; exit 1; }
    test -s "${ITB3562}" || { echo "ERROR: missing ${ITB3562}" >&2; exit 1; }

    [ -s "${KOUT}/Image.gz" ] || dumpimage -T flat_dt -p 0 -o "${KOUT}/Image.gz" "${ITB3566}" >/dev/null
    [ -s "${KOUT}/rk3566-generic-rescue.dtb" ] || dumpimage -T flat_dt -p 1 -o "${KOUT}/rk3566-generic-rescue.dtb" "${ITB3566}" >/dev/null
    [ -s "${KOUT}/rk3562-generic-rescue.dtb" ] || dumpimage -T flat_dt -p 1 -o "${KOUT}/rk3562-generic-rescue.dtb" "${ITB3562}" >/dev/null

    if [ ! -s "${TARGET_BINS}/bin/busybox" ] || [ ! -s "${TARGET_BINS}/bin/adbd" ] || [ ! -s "${TARGET_BINS}/bin/e2fsck" ] || [ ! -s "${TARGET_BINS}/lib64/libc.so.6" ]; then
        dumpimage -T flat_dt -p 2 -o "${TMP_BOOT}/base_initramfs.cpio.gz" "${ITB3566}" >/dev/null
        mkdir -p "${TMP_BOOT}/rootfs"
        (cd "${TMP_BOOT}/rootfs" && gzip -dc "${TMP_BOOT}/base_initramfs.cpio.gz" | cpio -idm --quiet)
        [ -s "${TARGET_BINS}/bin/busybox" ] || cp -f "${TMP_BOOT}/rootfs/bin/busybox" "${TARGET_BINS}/bin/busybox"
        [ -s "${TARGET_BINS}/bin/adbd" ] || cp -f "${TMP_BOOT}/rootfs/usr/bin/adbd" "${TARGET_BINS}/bin/adbd"
        [ -s "${TARGET_BINS}/bin/e2fsck" ] || cp -f "${TMP_BOOT}/rootfs/sbin/e2fsck" "${TARGET_BINS}/bin/e2fsck"
        if [ -d "${TMP_BOOT}/rootfs/lib64" ]; then
            rm -rf "${TARGET_BINS}/lib64"
            mkdir -p "${TARGET_BINS}/lib64"
            cp -a "${TMP_BOOT}/rootfs/lib64/." "${TARGET_BINS}/lib64/"
        fi
        chmod 0755 "${TARGET_BINS}/bin/busybox" "${TARGET_BINS}/bin/adbd" "${TARGET_BINS}/bin/e2fsck"
    fi
    rm -rf "${TMP_BOOT}"
    trap - EXIT
fi

RK_WORKSPACE="${RK_WORKSPACE:-${HOME}/Documents/rockchip-linux}"
if [ -n "${BUSYBOX:-}" ] && [ -x "${BUSYBOX}" ]; then
    :
elif [ -x "${TARGET_BINS}/bin/busybox" ]; then
    BUSYBOX="${TARGET_BINS}/bin/busybox"
elif [ -x "${RK_WORKSPACE}/rk3568-myboard/output/busybox-build/busybox" ]; then
    BUSYBOX="${RK_WORKSPACE}/rk3568-myboard/output/busybox-build/busybox"
elif [ -x "${RK_WORKSPACE}/rk3568-laptop/busybox-aarch64" ]; then
    BUSYBOX="${RK_WORKSPACE}/rk3568-laptop/busybox-aarch64"
else
    echo "ERROR: No executable aarch64 busybox found (set BUSYBOX=/path/to/busybox)" >&2
    exit 1
fi

rm -rf "${STAGE}"
mkdir -p "${STAGE}"/{bin,sbin,usr/bin,usr/sbin,lib,lib64,etc,dev,proc,sys,tmp,run,root,mnt/rescue_root}
mkdir -p "$(dirname "${OUT}")"

cp -f "${BUSYBOX}" "${STAGE}/bin/busybox"
chmod 0755 "${STAGE}/bin/busybox"
ln -sf busybox "${STAGE}/bin/sh"
ln -sf busybox "${STAGE}/bin/ash"
for app in ln mkdir mount umount cat cp rm mv ls grep awk sed tr head tail basename dirname sleep usleep sync kill killall date uname dmesg ip ifconfig watchdog chmod chown mknod stat dd sha256sum md5sum ps id df du find xargs vi less tar gzip zcat; do
    if [ ! -e "${STAGE}/bin/${app}" ]; then
        ln -sf busybox "${STAGE}/bin/${app}"
    fi
done
ln -sf ../bin/busybox "${STAGE}/sbin/init"

cp -f "${DEV_TOOLS}/rescue-ctl" "${STAGE}/usr/bin/rescue-ctl"
cp -f "${DEV_TOOLS}/mtp-responder" "${STAGE}/usr/bin/mtp-responder"
chmod 0755 "${STAGE}/usr/bin/rescue-ctl" "${STAGE}/usr/bin/mtp-responder"

DEFAULT_MOUNT_MODE="ro"
if [ -x "${DEV_TOOLS}/miniapp_cli" ]; then
    cp -f "${DEV_TOOLS}/miniapp_cli" "${STAGE}/usr/bin/miniapp_cli"
    chmod 0755 "${STAGE}/usr/bin/miniapp_cli"
    DEFAULT_MOUNT_MODE="rw"
fi
printf '%s\n' "${RESCUE_MOUNT_MODE:-${DEFAULT_MOUNT_MODE}}" > "${STAGE}/etc/rescue_mount_mode"

cp -f "${TARGET_BINS}/bin/adbd" "${STAGE}/usr/bin/adbd"
cp -f "${TARGET_BINS}/bin/e2fsck" "${STAGE}/sbin/e2fsck"
chmod 0755 "${STAGE}/usr/bin/adbd" "${STAGE}/sbin/e2fsck"
ln -sf e2fsck "${STAGE}/sbin/fsck.ext4"

if [ "${REFRESH_TARGET_LIBS:-0}" = "1" ]; then
    # Copy zero-LSE libraries from target_bins; replace core glibc/libcrypto/libcrypt with
    # ARMv8.0-A (Cortex-A53 compatible) binaries so adbd/e2fsck never hit SIGILL on RK3562.
    for lib in libblkid.so.1 libcom_err.so.2 libe2p.so.2 libext2fs.so.2 libuuid.so.1 libz.so.1; do
        cp -L "${TARGET_BINS}/lib64/${lib}" "${STAGE}/lib64/${lib}"
    done

    for lib in ld-linux-aarch64.so.1 libc.so.6 libpthread.so.0 libdl.so.2 libatomic.so.1; do
        src="$(aarch64-linux-gnu-gcc -print-file-name="${lib}")"
        if [ ! -f "${src}" ]; then
            echo "ERROR: ARMv8.0-A runtime library ${lib} not found (${src})" >&2
            exit 1
        fi
        cp -L "${src}" "${STAGE}/lib64/${lib}"
        aarch64-linux-gnu-strip --strip-debug "${STAGE}/lib64/${lib}"
    done

    STUB_DIR="$(mktemp -d)"
    trap 'rm -rf "${STUB_DIR}"' EXIT

    cat > "${STUB_DIR}/libcrypto_stub.c" <<'EOF'
int RSA_verify(void) { return 0; }
EOF
    cat > "${STUB_DIR}/libcrypto.map" <<'EOF'
OPENSSL_1_1_0 { global: RSA_verify; local: *; };
EOF
    aarch64-linux-gnu-gcc -march=armv8-a -mno-outline-atomics -O2 -shared -fPIC -s \
        -Wl,-soname,libcrypto.so.1.1 \
        -Wl,--version-script="${STUB_DIR}/libcrypto.map" \
        "${STUB_DIR}/libcrypto_stub.c" -o "${STAGE}/lib64/libcrypto.so.1.1"

    cat > "${STUB_DIR}/libcrypt_stub.c" <<'EOF'
char *crypt(const char *k, const char *s) { (void)k; (void)s; return 0; }
char *crypt_r(const char *k, const char *s, void *d) { (void)k; (void)s; (void)d; return 0; }
EOF
    cat > "${STUB_DIR}/libcrypt.map" <<'EOF'
GLIBC_2.17 { global: crypt; crypt_r; local: *; };
EOF
    aarch64-linux-gnu-gcc -march=armv8-a -mno-outline-atomics -O2 -shared -fPIC -s \
        -Wl,-soname,libcrypt.so.1 \
        -Wl,--version-script="${STUB_DIR}/libcrypt.map" \
        "${STUB_DIR}/libcrypt_stub.c" -o "${STAGE}/lib64/libcrypt.so.1"

    rm -rf "${STUB_DIR}"
    trap - EXIT
else
    cp -a "${TARGET_BINS}/lib64/"* "${STAGE}/lib64/"
fi

chmod 0755 "${STAGE}/lib64/"* || true
for libpath in "${STAGE}/lib64/"*; do
    libname="$(basename "${libpath}")"
    ln -sf "../lib64/${libname}" "${STAGE}/lib/${libname}"
done

# Convenience wrapper commands for adb shell users
cat > "${STAGE}/usr/bin/reboot-normal" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl reboot normal
EOF
cat > "${STAGE}/usr/bin/reboot-loader" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl reboot loader
EOF
cat > "${STAGE}/usr/bin/reboot-recovery" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl reboot recovery
EOF
cat > "${STAGE}/usr/bin/remount-rw" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl remount rw "${1:-all}"
EOF
cat > "${STAGE}/usr/bin/remount-ro" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl remount ro "${1:-all}"
EOF
cat > "${STAGE}/usr/bin/slot-info" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl slot-info
EOF
cat > "${STAGE}/usr/bin/switch-slot" <<'EOF'
#!/bin/sh
exec /usr/bin/rescue-ctl switch-slot "$@"
EOF
chmod 0755 "${STAGE}/usr/bin/"{reboot-normal,reboot-loader,reboot-recovery,remount-rw,remount-ro,slot-info,switch-slot}

cat > "${STAGE}/etc/passwd" <<'EOF'
root:x:0:0:root:/root:/bin/sh
EOF
cat > "${STAGE}/etc/group" <<'EOF'
root:x:0:
EOF
cat > "${STAGE}/etc/profile" <<'EOF'
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export HOME=/root
export PS1='[rescue:\w]# '
EOF

cp -f "${ROOT_DIR}/firmware/initramfs_overlay/init" "${STAGE}/init"
chmod 0755 "${STAGE}/init"

if command -v qemu-aarch64 >/dev/null 2>&1; then
    echo "[*] Verifying initramfs binaries on qemu-aarch64 -cpu cortex-a53..."
    (
        ulimit -c 0
        qemu-aarch64 -cpu cortex-a53 -L "${STAGE}" "${STAGE}/sbin/e2fsck" -V >/dev/null
        if [ -x "${STAGE}/usr/bin/miniapp_cli" ]; then
            qemu-aarch64 -cpu cortex-a53 -L "${STAGE}" "${STAGE}/usr/bin/miniapp_cli" blacklist --json >/dev/null
        fi
    )
    if [ -x "${STAGE}/usr/bin/miniapp_cli" ]; then
        echo "[OK] e2fsck and miniapp_cli verified on ARMv8.0-A Cortex-A53"
    else
        echo "[OK] e2fsck verified on ARMv8.0-A Cortex-A53"
    fi
fi

echo "[*] Packing initramfs -> ${OUT} (mount_mode=$(cat "${STAGE}/etc/rescue_mount_mode"))..."
(cd "${STAGE}" && find . -print0 | cpio --null -o -H newc --owner root:root 2>/dev/null) | gzip -n -9 > "${OUT}"
ls -lh "${OUT}"
