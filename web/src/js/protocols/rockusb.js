import { withTimeout } from '../usb-transport.js';

const RKUSB_GET_CHIP_INFO = 0x1b;
const RKUSB_RESET = 0xff;
const MASKROM_CHUNK_SIZE = 4096;

function buildCbw(tag, xferLen, flags, opcode, subcode) {
  const buf = new Uint8Array(31);
  const dv = new DataView(buf.buffer);
  buf[0] = 0x55; // U
  buf[1] = 0x53; // S
  buf[2] = 0x42; // B
  buf[3] = 0x43; // C
  dv.setUint32(4, tag >>> 0, true);
  dv.setUint32(8, xferLen >>> 0, true);
  buf[12] = flags;
  buf[13] = 0; // LUN
  buf[14] = 6; // CDB len
  buf[15] = opcode;
  buf[16] = subcode;
  return buf;
}

function isValidCsw(buf) {
  return buf.length >= 13 && buf[0] === 0x55 && buf[1] === 0x53 && buf[2] === 0x42 && buf[3] === 0x53;
}

function findRockusbInterface(handle) {
  return handle.findInterface((i) => i.class === 0xff && i.subclass === 0x06 && i.protocol === 0x05) || handle.interfaces[0] || null;
}

export async function readChipInfo(handle) {
  const iface = findRockusbInterface(handle);
  if (!iface) {
    throw new Error('未找到 Rockusb Loader 接口');
  }
  await handle.claimInterface(iface.ifaceNum);
  const eps = handle.endpoints(iface.ifaceNum);
  if (!eps) {
    throw new Error('Rockusb Loader 缺少 Bulk 端点');
  }

  const cbw = buildCbw(0x11223344, 16, 0x80, RKUSB_GET_CHIP_INFO, 0x00);
  await withTimeout(handle.bulkWrite(eps.epOut, cbw), 2500, '发送读取芯片信息指令');

  const chip = await withTimeout(handle.bulkRead(eps.epIn, 16), 2500, '读取芯片信息');
  if (chip.length < 4) {
    throw new Error(`芯片信息响应过短 (${chip.length} B)`);
  }

  const csw = await withTimeout(handle.bulkRead(eps.epIn, 13), 2500, '读取 CSW');
  if (!isValidCsw(csw)) {
    throw new Error('无效的 Rockusb CSW 签名');
  }

  let ascii = '';
  for (let i = chip.length - 1; i >= 0; i--) {
    const b = chip[i];
    if ((b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5a) || (b >= 0x61 && b <= 0x7a)) {
      ascii += String.fromCharCode(b);
    }
  }
  if (ascii.length > 0) return ascii;
  return Array.from(chip, (b) => b.toString(16).padStart(2, '0')).join('');
}

export async function resetToMaskrom(handle) {
  const iface = findRockusbInterface(handle);
  if (!iface) {
    throw new Error('未找到 Rockusb Loader 接口');
  }
  await handle.claimInterface(iface.ifaceNum);
  const eps = handle.endpoints(iface.ifaceNum);
  if (!eps) {
    throw new Error('Rockusb Loader 缺少 Bulk 端点');
  }

  const cbw = buildCbw(0x55667788, 0, 0x00, RKUSB_RESET, 0x03);
  await withTimeout(handle.bulkWrite(eps.epOut, cbw), 2500, '发送切入 Maskrom 指令');
  try {
    await withTimeout(handle.bulkRead(eps.epIn, 13), 1500, '读取 Reset CSW');
  } catch {
    // Device frequently drops off USB immediately on reset-to-maskrom.
  }
}

export async function maskromDownload(handle, code, rawBytes, wasm, onProgress) {
  const iface = handle.interfaces[0];
  if (iface) {
    try {
      await handle.claimInterface(iface.ifaceNum);
    } catch {
      // Some OS/Browser combinations expose vendor control transfers without claiming; keep going and let controlTransferOut report any real block.
    }
  }
  const payload = wasm.prepareMaskromPayload(rawBytes);
  const total = payload.byteLength;
  for (let off = 0; off < total; off += MASKROM_CHUNK_SIZE) {
    const end = Math.min(off + MASKROM_CHUNK_SIZE, total);
    const chunk = payload.subarray(off, end);
    const written = await withTimeout(
      handle.controlOutVendorDevice(0x0c, 0, code, chunk),
      5000,
      `Maskrom 0x${code.toString(16).padStart(4, '0')} 传输`
    );
    if (written !== chunk.byteLength) {
      throw new Error(`Maskrom 0x${code.toString(16).padStart(4, '0')} 短写: ${written}/${chunk.byteLength}`);
    }
    if (onProgress) onProgress(end, total);
  }
}
