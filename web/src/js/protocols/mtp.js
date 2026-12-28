import { withTimeout } from '../usb-transport.js';

const CONTAINER_COMMAND = 1;
const CONTAINER_DATA = 2;
const CONTAINER_RESPONSE = 3;

const OP_OPEN_SESSION = 0x1002;
const OP_CLOSE_SESSION = 0x1003;
const OP_GET_STORAGE_IDS = 0x1004;
const OP_GET_STORAGE_INFO = 0x1005;
const OP_GET_OBJECT_HANDLES = 0x1007;
const OP_GET_OBJECT_INFO = 0x1008;
const OP_DELETE_OBJECT = 0x100b;
const OP_SEND_OBJECT_INFO = 0x100c;
const OP_SEND_OBJECT = 0x100d;
const OP_GET_PARTIAL_OBJECT_64 = 0x95c1;
const OP_SEND_PARTIAL_OBJECT = 0x95c2;
const OP_TRUNCATE_OBJECT = 0x95c3;
const OP_BEGIN_EDIT_OBJECT = 0x95c4;
const OP_END_EDIT_OBJECT = 0x95c5;
const OP_GET_OBJECT_PROP_VALUE = 0x9803;
const OP_SET_OBJECT_PROP_VALUE = 0x9804;

const PROP_OBJECT_SIZE = 0xdc04;
const PROP_OBJECT_FILE_NAME = 0xdc07;
const FMT_UNDEFINED = 0x3000;
const FMT_ASSOCIATION = 0x3001;
const RESP_OK = 0x2001;
const RESP_SESSION_ALREADY_OPEN = 0x201e;

export const STORAGE_PARTS_ID = 0x00010001;
export const STORAGE_BACKUP_ID = 0x00020001;
export const ROOT_PARENT = 0xffffffff;

const PARTIAL_CHUNK_SIZE = 2 * 1024 * 1024; // 2 MiB bounded chunks for cancel & >4 GiB safety

function encodeMtpStr(str) {
  if (!str) return new Uint8Array([0]);
  const chars = Array.from(str).slice(0, 254);
  const out = new Uint8Array(1 + (chars.length + 1) * 2);
  out[0] = chars.length + 1;
  const dv = new DataView(out.buffer);
  for (let i = 0; i < chars.length; i++) {
    dv.setUint16(1 + i * 2, chars[i].charCodeAt(0), true);
  }
  dv.setUint16(1 + chars.length * 2, 0, true);
  return out;
}

function parseMtpStr(bytes, offset = 0) {
  if (offset >= bytes.length) return '';
  const count = bytes[offset];
  if (count === 0) return '';
  const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let s = '';
  for (let i = 0; i < count; i++) {
    const pos = offset + 1 + i * 2;
    if (pos + 2 > bytes.length) break;
    const ch = dv.getUint16(pos, true);
    if (ch === 0) break;
    s += String.fromCharCode(ch);
  }
  return s;
}

function buildObjectInfoBytes(storageId, parent, format, size, name) {
  const nameBytes = encodeMtpStr(name);
  const emptyStr = new Uint8Array([0]);
  const buf = new Uint8Array(52 + nameBytes.length + emptyStr.length * 3);
  const dv = new DataView(buf.buffer);
  dv.setUint32(0, storageId >>> 0, true);
  dv.setUint16(4, format & 0xffff, true);
  dv.setUint16(6, 0, true); // protection status
  dv.setUint32(8, size >= 0xffffffff ? 0xffffffff : size >>> 0, true);
  dv.setUint32(38, parent >>> 0, true);
  buf.set(nameBytes, 52);
  return buf;
}

export class MtpClient {
  constructor(handle) {
    this.handle = handle;
    this.ifaceNum = null;
    this.epIn = null;
    this.epOut = null;
    this.epOutPacketSize = 512;
    this.txId = 1;
    this.connected = false;
    this._chain = Promise.resolve();
  }

  _runLocked(fn) {
    const p = this._chain.then(fn, fn);
    this._chain = p.then(() => undefined, () => undefined);
    return p;
  }

  _nextTx() {
    const id = this.txId;
    this.txId = (this.txId + 1) >>> 0;
    if (this.txId === 0) this.txId = 1;
    return id;
  }

  async connect() {
    return this._runLocked(async () => {
      if (this.connected) return;
      const iface = this.handle.findInterface(
        (i) => i.class === 0x06 && i.subclass === 0x01 && i.protocol === 0x01
      );
      if (!iface) {
        throw new Error('未找到 MTP 接口 (06:01:01)');
      }
      await this.handle.claimInterface(iface.ifaceNum);
      const eps = this.handle.endpoints(iface.ifaceNum);
      if (!eps) {
        throw new Error('MTP 接口缺少 Bulk 端点');
      }
      this.ifaceNum = iface.ifaceNum;
      this.epIn = eps.epIn;
      this.epOut = eps.epOut;
      this.epOutPacketSize = eps.epOutPacketSize || 512;

      try {
        await this._cmdNoData(OP_OPEN_SESSION, [1]);
      } catch (err) {
        if (String(err).includes(`0x${RESP_SESSION_ALREADY_OPEN.toString(16)}`)) {
          await this._cmdNoData(OP_CLOSE_SESSION, []).catch(() => {});
          await this._cmdNoData(OP_OPEN_SESSION, [1]);
        } else {
          throw err;
        }
      }
      this.connected = true;
    });
  }

  async _sendCmd(op, params = []) {
    const tx = this._nextTx();
    const len = 12 + params.length * 4;
    const pkt = new Uint8Array(len);
    const dv = new DataView(pkt.buffer);
    dv.setUint32(0, len, true);
    dv.setUint16(4, CONTAINER_COMMAND, true);
    dv.setUint16(6, op, true);
    dv.setUint32(8, tx, true);
    for (let i = 0; i < params.length; i++) {
      dv.setUint32(12 + i * 4, params[i] >>> 0, true);
    }
    await withTimeout(this.handle.bulkWrite(this.epOut, pkt), 5000, `MTP 命令 0x${op.toString(16)}`);
    return tx;
  }

  async _readResponse(timeoutMs = 10000) {
    let buf = await withTimeout(this.handle.bulkRead(this.epIn, 512), timeoutMs, 'MTP 读取响应');
    if (buf.length === 0) {
      buf = await withTimeout(this.handle.bulkRead(this.epIn, 512), timeoutMs, 'MTP 读取响应');
    }
    if (buf.length < 12) {
      throw new Error(`MTP 响应过短 (${buf.length} B)`);
    }
    const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const kind = dv.getUint16(4, true);
    const code = dv.getUint16(6, true);
    if (kind !== CONTAINER_RESPONSE) {
      throw new Error(`期望 MTP RESPONSE 容器，收到 kind=${kind}`);
    }
    if (code !== RESP_OK) {
      throw new Error(`MTP 错误 0x${code.toString(16).padStart(4, '0')}`);
    }
    const params = [];
    for (let off = 12; off + 4 <= buf.length; off += 4) {
      params.push(dv.getUint32(off, true));
    }
    return params;
  }

  async _sendDataContainer(op, txId, payload) {
    const total = 12 + payload.byteLength;
    const pkt = new Uint8Array(total);
    const dv = new DataView(pkt.buffer);
    dv.setUint32(0, total >>> 0, true);
    dv.setUint16(4, CONTAINER_DATA, true);
    dv.setUint16(6, op, true);
    dv.setUint32(8, txId >>> 0, true);
    pkt.set(payload, 12);
    await withTimeout(this.handle.bulkWrite(this.epOut, pkt), 15000, `MTP 发送数据 0x${op.toString(16)}`);
    if (total % this.epOutPacketSize === 0) {
      await withTimeout(this.handle.bulkWrite(this.epOut, new Uint8Array(0)), 5000, 'MTP 发送 ZLP').catch(() => {});
    }
  }

  async _cmdNoData(op, params = []) {
    await this._sendCmd(op, params);
    return this._readResponse();
  }

  async _cmdDataIn(op, params = [], timeoutMs = 15000) {
    await this._sendCmd(op, params);
    const first = await withTimeout(this.handle.bulkRead(this.epIn, 65536), timeoutMs, `MTP 读取数据 0x${op.toString(16)}`);
    if (first.length < 12) {
      throw new Error(`MTP 数据包过短 (${first.length} B)`);
    }
    const dv = new DataView(first.buffer, first.byteOffset, first.byteLength);
    const total = dv.getUint32(0, true);
    const kind = dv.getUint16(4, true);
    if (kind === CONTAINER_RESPONSE) {
      const code = dv.getUint16(6, true);
      throw new Error(`MTP 操作 0x${op.toString(16)} 失败: 0x${code.toString(16).padStart(4, '0')}`);
    }
    if (kind !== CONTAINER_DATA || total < 12) {
      throw new Error(`意外的 MTP 数据容器 kind=${kind}, total=${total}`);
    }
    const expectedPayload = total - 12;
    const out = new Uint8Array(expectedPayload);
    let got = Math.min(first.length - 12, expectedPayload);
    if (got > 0) {
      out.set(first.subarray(12, 12 + got), 0);
    }
    while (got < expectedPayload) {
      const chunk = await withTimeout(this.handle.bulkRead(this.epIn, 65536), timeoutMs, 'MTP 读取数据分片');
      if (chunk.length === 0) break;
      const take = Math.min(chunk.length, expectedPayload - got);
      out.set(chunk.subarray(0, take), got);
      got += take;
    }
    await this._readResponse(timeoutMs);
    return out;
  }

  async listStorages() {
    return this._runLocked(async () => {
      const raw = await this._cmdDataIn(OP_GET_STORAGE_IDS, []);
      if (raw.length < 4) return [];
      const dv = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
      const cnt = dv.getUint32(0, true);
      const out = [];
      for (let i = 0; i < cnt; i++) {
        if (4 + i * 4 + 4 > raw.length) break;
        const sid = dv.getUint32(4 + i * 4, true);
        const info = await this._cmdDataIn(OP_GET_STORAGE_INFO, [sid]);
        const idv = new DataView(info.buffer, info.byteOffset, info.byteLength);
        const maxCap = info.length >= 14 ? Number(idv.getBigUint64(6, true)) : 0;
        const free = info.length >= 22 ? Number(idv.getBigUint64(14, true)) : 0;
        const desc = info.length > 26 ? parseMtpStr(info, 26) : '';
        out.push({ storageId: sid, description: desc, maxCapacity: maxCap, freeSpace: free });
      }
      return out;
    });
  }

  async listChildren(storageId, parentHandle = ROOT_PARENT) {
    return this._runLocked(async () => {
      const raw = await this._cmdDataIn(OP_GET_OBJECT_HANDLES, [storageId, 0, parentHandle]);
      if (raw.length < 4) return [];
      const dv = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
      const cnt = dv.getUint32(0, true);
      const out = [];
      for (let i = 0; i < cnt; i++) {
        if (4 + i * 4 + 4 > raw.length) break;
        const h = dv.getUint32(4 + i * 4, true);
        const info = await this._cmdDataIn(OP_GET_OBJECT_INFO, [h]);
        if (info.length < 53) continue;
        const idv = new DataView(info.buffer, info.byteOffset, info.byteLength);
        const fmt = idv.getUint16(4, true);
        const protection = idv.getUint16(6, true);
        const size32 = idv.getUint32(8, true);
        const isDir = fmt === FMT_ASSOCIATION;
        const readOnly = protection !== 0 || storageId === STORAGE_BACKUP_ID;
        const name = parseMtpStr(info, 52);
        let size = size32;
        if (size32 === 0xffffffff && !isDir) {
          const pv = await this._cmdDataIn(OP_GET_OBJECT_PROP_VALUE, [h, PROP_OBJECT_SIZE]);
          if (pv.length >= 8) {
            size = Number(new DataView(pv.buffer, pv.byteOffset, 8).getBigUint64(0, true));
          }
        }
        out.push({
          source: 'mtp',
          handle: h,
          storageId,
          parent: parentHandle,
          isDir,
          readOnly,
          name,
          fullPath: name,
          size,
        });
      }
      return out;
    });
  }

  async pullObjectStreaming(handle, totalSize, onChunk, signal = null) {
    return this._runLocked(async () => {
      let offset = 0;
      const effTotal = Number(totalSize || 0);
      if (effTotal === 0) return 0;

      while (offset < effTotal) {
        if (signal && signal.aborted) {
          throw new Error('已取消导出');
        }
        const chunkLen = Math.min(PARTIAL_CHUNK_SIZE, effTotal - offset);
        const lo = offset >>> 0;
        const hi = Math.floor(offset / 0x100000000) >>> 0;
        const data = await this._cmdDataIn(OP_GET_PARTIAL_OBJECT_64, [handle, lo, hi, chunkLen], 20000);
        if (data.length === 0) {
          break;
        }
        await onChunk(data);
        offset += data.length;
        if (data.length < chunkLen) {
          break;
        }
      }
      return offset;
    });
  }

  async mkdir(storageId, parentHandle, name) {
    return this._runLocked(async () => {
      const info = buildObjectInfoBytes(storageId, parentHandle, FMT_ASSOCIATION, 0, name);
      const tx = await this._sendCmd(OP_SEND_OBJECT_INFO, [storageId, parentHandle]);
      await this._sendDataContainer(OP_SEND_OBJECT_INFO, tx, info);
      const rp = await this._readResponse();
      return rp[2] ?? 0;
    });
  }

  async deleteObject(handle) {
    return this._runLocked(async () => {
      await this._cmdNoData(OP_DELETE_OBJECT, [handle]);
    });
  }

  async renameObject(handle, newName) {
    return this._runLocked(async () => {
      const tx = await this._sendCmd(OP_SET_OBJECT_PROP_VALUE, [handle, PROP_OBJECT_FILE_NAME]);
      await this._sendDataContainer(OP_SET_OBJECT_PROP_VALUE, tx, encodeMtpStr(newName));
      await this._readResponse();
    });
  }

  async uploadObject(storageId, parentHandle, name, dataOrBlob, onProgress = null, signal = null) {
    return this._runLocked(async () => {
      const size = dataOrBlob instanceof Uint8Array ? dataOrBlob.byteLength : dataOrBlob.size;
      const info = buildObjectInfoBytes(storageId, parentHandle, FMT_UNDEFINED, size, name);
      const tx = await this._sendCmd(OP_SEND_OBJECT_INFO, [storageId, parentHandle]);
      await this._sendDataContainer(OP_SEND_OBJECT_INFO, tx, info);
      const rp = await this._readResponse();
      const newHandle = rp[2] ?? 0;

      const tx2 = await this._sendCmd(OP_SEND_OBJECT, []);
      const totalU32 = size + 12 < 0xffffffff ? (size + 12) >>> 0 : 0xffffffff;
      const hdr = new Uint8Array(12);
      const dv = new DataView(hdr.buffer);
      dv.setUint32(0, totalU32, true);
      dv.setUint16(4, CONTAINER_DATA, true);
      dv.setUint16(6, OP_SEND_OBJECT, true);
      dv.setUint32(8, tx2 >>> 0, true);

      const CHUNK = 65536;
      let sent = 0;
      if (size === 0) {
        await withTimeout(this.handle.bulkWrite(this.epOut, hdr), 10000, 'MTP 上传空文件');
      } else {
        let first = true;
        while (sent < size) {
          if (signal && signal.aborted) throw new Error('已取消上传');
          const take = Math.min(first ? CHUNK - 12 : CHUNK, size - sent);
          let part;
          if (dataOrBlob instanceof Uint8Array) {
            part = dataOrBlob.subarray(sent, sent + take);
          } else {
            part = new Uint8Array(await dataOrBlob.slice(sent, sent + take).arrayBuffer());
          }
          if (first) {
            const combined = new Uint8Array(12 + part.length);
            combined.set(hdr, 0);
            combined.set(part, 12);
            await withTimeout(this.handle.bulkWrite(this.epOut, combined), 15000, 'MTP 上传首包');
            first = false;
          } else {
            await withTimeout(this.handle.bulkWrite(this.epOut, part), 15000, 'MTP 上传分片');
          }
          sent += part.length;
          if (onProgress) onProgress(sent, size);
        }
        if ((size + 12) % this.epOutPacketSize === 0) {
          await withTimeout(this.handle.bulkWrite(this.epOut, new Uint8Array(0)), 5000, 'MTP 发送 ZLP').catch(() => {});
        }
      }
      await this._readResponse(20000);
      return newHandle;
    });
  }

  async editObjectBytes(handle, bytes) {
    return this._runLocked(async () => {
      const payload = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
      await this._cmdNoData(OP_BEGIN_EDIT_OBJECT, [handle]);
      try {
        await this._cmdNoData(OP_TRUNCATE_OBJECT, [handle, 0, 0]);
        let off = 0;
        const CHUNK = 512 * 1024;
        while (off < payload.length) {
          const end = Math.min(off + CHUNK, payload.length);
          const part = payload.subarray(off, end);
          const lo = off >>> 0;
          const hi = Math.floor(off / 0x100000000) >>> 0;
          const tx = await this._sendCmd(OP_SEND_PARTIAL_OBJECT, [handle, lo, hi]);
          await this._sendDataContainer(OP_SEND_PARTIAL_OBJECT, tx, part);
          await this._readResponse();
          off = end;
        }
      } finally {
        await this._cmdNoData(OP_END_EDIT_OBJECT, [handle]);
      }
    });
  }
}
