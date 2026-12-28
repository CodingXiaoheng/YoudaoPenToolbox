import { withTimeout } from '../usb-transport.js';

const asciiDecoder = new TextDecoder('utf-8');
const asciiEncoder = new TextEncoder();
const FASTBOOT_CHUNK_SIZE = 65536;

async function readStatus(handle, epIn, timeoutMs = 4000) {
  for (let i = 0; i < 64; i++) {
    const buf = await withTimeout(handle.bulkRead(epIn, 256), timeoutMs, 'Fastboot 读取响应');
    const msg = asciiDecoder.decode(buf);
    if (msg.startsWith('OKAY')) {
      return msg.slice(4);
    }
    if (msg.startsWith('DATA')) {
      return msg;
    }
    if (msg.startsWith('FAIL')) {
      throw new Error(`Fastboot FAIL: ${msg.slice(4)}`);
    }
    if (msg.startsWith('INFO') || msg.startsWith('TEXT')) {
      continue;
    }
    throw new Error(`意外的 Fastboot 响应: ${JSON.stringify(msg)}`);
  }
  throw new Error('Fastboot 响应超过最大等待帧数');
}

function findFastbootInterface(handle) {
  return handle.findInterface((i) => i.class === 0xff && i.subclass === 0x42 && i.protocol === 0x03) || handle.interfaces[0] || null;
}

export async function getvar(handle, name) {
  const iface = findFastbootInterface(handle);
  if (!iface) throw new Error('未找到 Fastboot 接口');
  await handle.claimInterface(iface.ifaceNum);
  const eps = handle.endpoints(iface.ifaceNum);
  if (!eps) throw new Error('Fastboot 缺少 Bulk 端点');
  await withTimeout(handle.bulkWrite(eps.epOut, asciiEncoder.encode(`getvar:${name}`)), 3000, `Fastboot getvar:${name}`);
  return (await readStatus(handle, eps.epIn, 3000)).trim();
}

export async function bootImage(handle, fitBytes, onProgress) {
  const iface = findFastbootInterface(handle);
  if (!iface) throw new Error('未找到 Fastboot 接口');
  await handle.claimInterface(iface.ifaceNum);
  const eps = handle.endpoints(iface.ifaceNum);
  if (!eps) throw new Error('Fastboot 缺少 Bulk 端点');

  await withTimeout(handle.bulkWrite(eps.epOut, asciiEncoder.encode('getvar:max-download-size')), 3000, '查询 max-download-size');
  const maxDl = (await readStatus(handle, eps.epIn, 3000)).trim();
  if (maxDl.startsWith('0x') || maxDl.startsWith('0X')) {
    const limit = Number.parseInt(maxDl.slice(2), 16);
    if (Number.isFinite(limit) && limit > 0 && fitBytes.byteLength > limit) {
      throw new Error(`rescue.itb (${fitBytes.byteLength} B) 超过 Fastboot 下载上限 (${limit} B)`);
    }
  }

  const dlCmd = `download:${fitBytes.byteLength.toString(16).padStart(8, '0')}`;
  await withTimeout(handle.bulkWrite(eps.epOut, asciiEncoder.encode(dlCmd)), 3000, 'Fastboot download 握手');
  const ack = await readStatus(handle, eps.epIn, 4000);
  if (!ack.startsWith('DATA')) {
    throw new Error(`Fastboot download 握手失败: ${ack}`);
  }

  const total = fitBytes.byteLength;
  let sent = 0;
  for (let off = 0; off < total; off += FASTBOOT_CHUNK_SIZE) {
    const end = Math.min(off + FASTBOOT_CHUNK_SIZE, total);
    const chunk = fitBytes.subarray(off, end);
    const written = await withTimeout(handle.bulkWrite(eps.epOut, chunk), 10000, 'Fastboot 上传 rescue.itb');
    sent += written;
    if (onProgress) onProgress(sent, total);
  }
  await readStatus(handle, eps.epIn, 12000);

  await withTimeout(handle.bulkWrite(eps.epOut, asciiEncoder.encode('boot')), 5000, '发送 Fastboot boot');
  try {
    await readStatus(handle, eps.epIn, 10000);
  } catch {
    // Some U-Boot builds jump immediately to kernel before replying OKAY.
  }
}
