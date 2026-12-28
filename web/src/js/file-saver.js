export const BLOB_FALLBACK_MAX_BYTES = 512 * 1024 * 1024; // 512 MiB

export function formatBytes(bytes) {
  const n = Number(bytes || 0);
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(2)} MiB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

function triggerBlobDownload(blob, fileName) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = fileName;
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => {
    URL.revokeObjectURL(url);
    a.remove();
  }, 5000);
}

/**
 * Streams a file directly to disk using `showSaveFilePicker` (zero RAM bloat for >4 GiB images),
 * or falls back to an in-memory Blob download for files <= 512 MiB on browsers without FSA API.
 */
export async function saveStreamToDisk({ suggestedName, totalSize = 0, produce }) {
  const canPick = typeof window !== 'undefined' && typeof window.showSaveFilePicker === 'function';

  if (canPick) {
    let fileHandle;
    try {
      fileHandle = await window.showSaveFilePicker({ suggestedName });
    } catch (err) {
      if (err && err.name === 'AbortError') {
        return { cancelled: true };
      }
      throw err;
    }
    const writable = await fileHandle.createWritable();
    try {
      const result = await produce(async (chunk) => {
        await writable.write(chunk);
      });
      await writable.close();
      return { cancelled: false, ...result };
    } catch (err) {
      try {
        await writable.abort();
      } catch {
        // ignore
      }
      throw err;
    }
  }

  if (totalSize > BLOB_FALLBACK_MAX_BYTES) {
    throw new Error(
      `当前浏览器不支持大文件流式落盘 (showSaveFilePicker)，无法在网页内导出超过 512 MiB 的镜像 (${formatBytes(totalSize)})。请使用桌面版 Chrome / Edge，或下载 Android APK / 桌面 CLI 完成整盘备份。`
    );
  }

  const chunks = [];
  const result = await produce(async (chunk) => {
    chunks.push(chunk.slice());
  });
  const blob = new Blob(chunks, { type: 'application/octet-stream' });
  triggerBlobDownload(blob, suggestedName);
  return { cancelled: false, ...result };
}

export async function saveBatchToDirectory({ items, produceItem }) {
  const canDir = typeof window !== 'undefined' && typeof window.showDirectoryPicker === 'function';
  if (canDir) {
    let dirHandle;
    try {
      dirHandle = await window.showDirectoryPicker({ mode: 'readwrite' });
    } catch (err) {
      if (err && err.name === 'AbortError') {
        return { cancelled: true, results: [] };
      }
      throw err;
    }
    const results = [];
    for (const item of items) {
      const fh = await dirHandle.getFileHandle(item.name, { create: true });
      const writable = await fh.createWritable();
      try {
        const res = await produceItem(item, async (chunk) => {
          await writable.write(chunk);
        });
        await writable.close();
        results.push({ item, ...res });
      } catch (err) {
        try {
          await writable.abort();
        } catch {
          // ignore
        }
        throw err;
      }
    }
    return { cancelled: false, results };
  }

  const totalMax = items.reduce((m, it) => Math.max(m, Number(it.size || 0)), 0);
  if (totalMax > BLOB_FALLBACK_MAX_BYTES) {
    throw new Error('当前浏览器不支持目录流式写入，请改用桌面 Chrome / Edge 或 Android APK 进行批量备份。');
  }

  const results = [];
  for (const item of items) {
    const chunks = [];
    const res = await produceItem(item, async (chunk) => {
      chunks.push(chunk.slice());
    });
    triggerBlobDownload(new Blob(chunks, { type: 'application/octet-stream' }), item.name);
    results.push({ item, ...res });
  }
  return { cancelled: false, results };
}
