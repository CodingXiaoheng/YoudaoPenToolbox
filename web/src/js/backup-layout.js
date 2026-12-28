const BACKUP_DIR_LOGS = '00_Device_Logs';
const BACKUP_DIR_PARTS = 'Partitions';
const MANIFEST_NAME = '00_backup_manifest.json';

/**
 * Builds the exact same Storage 2 backup catalog exposed by device-side
 * `firmware/device-tools/mtp-responder/src/storage.rs` so ADB fallback works
 * seamlessly whenever Windows/macOS claims MTP Interface 0.
 */
export function buildAdbBackupCatalog(state, logFiles = []) {
  const logs = [];
  const wholeImages = [];
  const partImages = [];
  const manifestEntries = [];

  for (const lf of logFiles) {
    if (!lf || !lf.name || lf.isDir) continue;
    logs.push({
      source: 'adb',
      name: lf.name,
      fullPath: `${BACKUP_DIR_LOGS}/${lf.name}`,
      remotePath: `/run/device_logs/${lf.name}`,
      size: lf.size ?? 0,
      isBlock: false,
      readOnly: true,
    });
  }

  if (state && typeof state === 'object') {
    const diskDev = state.disk_dev || '/dev/mmcblk0';
    const diskSize = Number(state.disk_size_bytes || 0);
    const partitions = Array.isArray(state.partitions) ? state.partitions : [];
    const bootParts = Array.isArray(state.boot_parts) ? state.boot_parts : [];

    const addSlice = (collection, relPath, name, devPath, len) => {
      if (!len || len <= 0) return;
      collection.push({
        source: 'adb',
        name,
        fullPath: relPath,
        devPath,
        size: len,
        isBlock: true,
        readOnly: true,
      });
      manifestEntries.push({
        path: relPath,
        source: devPath,
        offset: 0,
        size_bytes: len,
      });
    };

    const headLen = Math.min(diskSize, 4 * 1024 * 1024);
    if (headLen > 0) {
      addSlice(wholeImages, '01_gpt_and_loader_4MB.img', '01_gpt_and_loader_4MB.img', diskDev, headLen);
    }

    const sysPart = partitions.find((p) => ['system_a', 'system', 'rootfs', 'super'].includes(p.name));
    const bootchainEndSec = sysPart ? Number(sysPart.start_sector || 0) : 262144;
    const bootchainLen = Math.min(bootchainEndSec * 512, diskSize);
    if (bootchainLen > headLen) {
      addSlice(wholeImages, '02_bootchain_backup.img', '02_bootchain_backup.img', diskDev, bootchainLen);
    }

    const nonUserdiskEndSec = partitions
      .filter((p) => p.name !== 'userdisk')
      .reduce((max, p) => Math.max(max, Number(p.start_sector || 0) + Number(p.sectors || 0)), 0);
    const noUdLen = Math.min(
      nonUserdiskEndSec > 0 ? nonUserdiskEndSec * 512 : Math.floor(diskSize / 512) * 512,
      diskSize
    );
    if (noUdLen > 0 && noUdLen < diskSize) {
      addSlice(wholeImages, '03_firmware_without_userdisk.img', '03_firmware_without_userdisk.img', diskDev, noUdLen);
    }

    if (diskSize > 0) {
      addSlice(wholeImages, '04_full_emmc_raw.img', '04_full_emmc_raw.img', diskDev, diskSize);
    }

    for (const p of partitions) {
      if (!p || !p.name || !p.dev_name) continue;
      const fname = `${p.name}.img`;
      addSlice(partImages, `${BACKUP_DIR_PARTS}/${fname}`, fname, `/dev/${p.dev_name}`, Number(p.size_bytes || 0));
    }

    for (const bp of bootParts) {
      if (!bp || !bp.dev_name) continue;
      const fname = `${bp.dev_name}.img`;
      addSlice(partImages, `${BACKUP_DIR_PARTS}/${fname}`, fname, `/dev/${bp.dev_name}`, Number(bp.size_bytes || 0));
    }

    const manifestJson = JSON.stringify(manifestEntries, null, 2);
    const manifestBytes = new TextEncoder().encode(manifestJson);
    logs.unshift({
      source: 'adb-virtual',
      name: MANIFEST_NAME,
      fullPath: MANIFEST_NAME,
      virtualBytes: manifestBytes,
      size: manifestBytes.byteLength,
      isBlock: false,
      readOnly: true,
    });
  }

  return { logs, wholeImages, partImages, transport: 'ADB' };
}

export function pickDdBlockSize(sizeBytes) {
  const candidates = [1048576, 524288, 262144, 131072, 65536, 32768, 16384, 8192, 4096, 512];
  for (const bs of candidates) {
    if (sizeBytes >= bs && sizeBytes % bs === 0) {
      return { bs, count: sizeBytes / bs };
    }
  }
  return { bs: 512, count: Math.ceil(sizeBytes / 512) };
}
