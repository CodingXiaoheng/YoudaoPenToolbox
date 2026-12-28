import { withTimeout } from '../usb-transport.js';
import { pickDdBlockSize } from '../backup-layout.js';

const ADB_CNXN = 0x4e584e43;
const ADB_AUTH = 0x48545541;
const ADB_OPEN = 0x4e45504f;
const ADB_OKAY = 0x59414b4f;
const ADB_WRTE = 0x45545257;
const ADB_CLSE = 0x45534c43;
const ADB_VERSION = 0x01000000;
const ADB_MAXDATA = 256 * 1024;

const ADB_AUTH_TOKEN = 1;
const ADB_AUTH_SIGNATURE = 2;
const ADB_AUTH_RSAPUBLICKEY = 3;

const ADB_KEY_STORAGE = 'pentoolbox_adb_rsa_jwk_v1';
const SHA1_DER_PREFIX = new Uint8Array([
  0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e,
  0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14,
]);
const RAW_STREAM_MAGIC = new TextEncoder().encode('__RKRAW_STREAM__');

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8');

function b64UrlToBytes(str) {
  const pad = str.length % 4 === 0 ? '' : '='.repeat(4 - (str.length % 4));
  const b64 = str.replace(/-/g, '+').replace(/_/g, '/') + pad;
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

function bytesToBigIntBE(bytes) {
  let x = 0n;
  for (let i = 0; i < bytes.length; i++) {
    x = (x << 8n) | BigInt(bytes[i]);
  }
  return x;
}

function bigIntToBytesBE(x, len) {
  const out = new Uint8Array(len);
  let v = x;
  for (let i = len - 1; i >= 0; i--) {
    out[i] = Number(v & 0xffn);
    v >>= 8n;
  }
  return out;
}

function modPow(base, exp, mod) {
  let result = 1n;
  let b = ((base % mod) + mod) % mod;
  let e = exp;
  while (e > 0n) {
    if (e & 1n) result = (result * b) % mod;
    e >>= 1n;
    b = (b * b) % mod;
  }
  return result;
}

function modInv(a, m) {
  let m0 = m;
  let x0 = 0n;
  let x1 = 1n;
  let aa = ((a % m) + m) % m;
  while (aa > 1n) {
    const q = aa / m;
    let t = m;
    m = aa % m;
    aa = t;
    t = x0;
    x0 = x1 - q * x0;
    x1 = t;
  }
  if (x1 < 0n) x1 += m0;
  return x1;
}

function encodeAndroidRsaPublicKey(nBytes, exponent) {
  // Android struct RSAPublicKey: len(u32=64), n0inv(u32), n[64](u32 LE), rr[64](u32 LE), exponent(u32) = 524 bytes
  const n = bytesToBigIntBE(nBytes);
  const wordCount = 64;
  const r32 = 1n << 32n;
  const n0 = n & 0xffffffffn;
  const n0inv = (r32 - modInv(n0, r32)) & 0xffffffffn;
  const r = 1n << BigInt(wordCount * 32);
  const rr = (r * r) % n;

  const out = new Uint8Array(524);
  const dv = new DataView(out.buffer);
  dv.setUint32(0, wordCount, true);
  dv.setUint32(4, Number(n0inv), true);
  let tn = n;
  for (let i = 0; i < wordCount; i++) {
    dv.setUint32(8 + i * 4, Number(tn & 0xffffffffn), true);
    tn >>= 32n;
  }
  let trr = rr;
  for (let i = 0; i < wordCount; i++) {
    dv.setUint32(8 + 256 + i * 4, Number(trr & 0xffffffffn), true);
    trr >>= 32n;
  }
  dv.setUint32(8 + 512, exponent >>> 0, true);

  let bin = '';
  for (let i = 0; i < out.length; i++) bin += String.fromCharCode(out[i]);
  return textEncoder.encode(`${btoa(bin)} web@youdao-pen-toolbox\0`);
}

export async function getOrCreateAdbSigner() {
  if (typeof crypto === 'undefined' || !crypto.subtle) return null;
  let jwk = null;
  try {
    const saved = typeof localStorage !== 'undefined' ? localStorage.getItem(ADB_KEY_STORAGE) : null;
    if (saved) jwk = JSON.parse(saved);
  } catch {
    jwk = null;
  }
  if (!jwk) {
    const kp = await crypto.subtle.generateKey(
      {
        name: 'RSASSA-PKCS1-v1_5',
        modulusLength: 2048,
        publicExponent: new Uint8Array([1, 0, 1]),
        hash: 'SHA-1',
      },
      true,
      ['sign', 'verify']
    );
    jwk = await crypto.subtle.exportKey('jwk', kp.privateKey);
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.setItem(ADB_KEY_STORAGE, JSON.stringify(jwk));
      }
    } catch {
      // ignore storage quota errors
    }
  }
  const nBytes = b64UrlToBytes(jwk.n);
  const dBytes = b64UrlToBytes(jwk.d);
  const eBytes = b64UrlToBytes(jwk.e);
  const n = bytesToBigIntBE(nBytes);
  const d = bytesToBigIntBE(dBytes);
  const e = Number(bytesToBigIntBE(eBytes));

  return {
    publicKeyAdb: () => encodeAndroidRsaPublicKey(nBytes, e),
    signToken: (token) => {
      // Raw PKCS#1 v1.5 type 1 padding for DigestInfo(SHA-1) || token (20 bytes)
      const k = 256;
      const tLen = SHA1_DER_PREFIX.length + token.length;
      const em = new Uint8Array(k);
      em[0] = 0x00;
      em[1] = 0x01;
      const psLen = k - tLen - 3;
      for (let i = 0; i < psLen; i++) em[2 + i] = 0xff;
      em[2 + psLen] = 0x00;
      em.set(SHA1_DER_PREFIX, 3 + psLen);
      em.set(token, 3 + psLen + SHA1_DER_PREFIX.length);
      const sig = modPow(bytesToBigIntBE(em), d, n);
      return bigIntToBytesBE(sig, k);
    },
  };
}

function buildAdbHeader(cmd, arg0, arg1, data) {
  let csum = 0;
  for (let i = 0; i < data.length; i++) {
    csum = (csum + data[i]) >>> 0;
  }
  const hdr = new Uint8Array(24);
  const dv = new DataView(hdr.buffer);
  dv.setUint32(0, cmd >>> 0, true);
  dv.setUint32(4, arg0 >>> 0, true);
  dv.setUint32(8, arg1 >>> 0, true);
  dv.setUint32(12, data.length >>> 0, true);
  dv.setUint32(16, csum >>> 0, true);
  dv.setUint32(20, (cmd ^ 0xffffffff) >>> 0, true);
  return hdr;
}

class ByteQueue {
  constructor() {
    this._chunks = [];
    this._offset = 0;
    this.length = 0;
  }

  push(bytes) {
    if (!bytes || bytes.length === 0) return;
    this._chunks.push(bytes instanceof Uint8Array ? bytes.slice() : new Uint8Array(bytes));
    this.length += bytes.length;
  }

  take(n) {
    const out = new Uint8Array(n);
    let pos = 0;
    while (pos < n && this._chunks.length > 0) {
      const head = this._chunks[0];
      const avail = head.length - this._offset;
      const take = Math.min(avail, n - pos);
      out.set(head.subarray(this._offset, this._offset + take), pos);
      pos += take;
      this._offset += take;
      this.length -= take;
      if (this._offset >= head.length) {
        this._chunks.shift();
        this._offset = 0;
      }
    }
    return out;
  }

  peekIndexOf(needle) {
    if (this.length < needle.length) return -1;
    // Linearize only when small enough (magic header lookup)
    const flat = this.toUint8Array();
    outer: for (let i = 0; i <= flat.length - needle.length; i++) {
      for (let j = 0; j < needle.length; j++) {
        if (flat[i + j] !== needle[j]) continue outer;
      }
      return i;
    }
    return -1;
  }

  toUint8Array() {
    if (this._chunks.length === 0) return new Uint8Array(0);
    const out = new Uint8Array(this.length);
    let pos = 0;
    for (let i = 0; i < this._chunks.length; i++) {
      const c = this._chunks[i];
      const start = i === 0 ? this._offset : 0;
      out.set(c.subarray(start), pos);
      pos += c.length - start;
    }
    return out;
  }

  drainAll() {
    const out = this.toUint8Array();
    this._chunks = [];
    this._offset = 0;
    this.length = 0;
    return out;
  }
}

export function shellQuote(str) {
  return `'${String(str).replace(/'/g, `'\\''`)}'`;
}

function concatBytes(a, b) {
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
}

export class AdbClient {
  constructor(handle) {
    this.handle = handle;
    this.ifaceNum = null;
    this.epIn = null;
    this.epOut = null;
    this.epInPacketSize = 512;
    this.epOutPacketSize = 512;
    this.maxPayload = 4096;
    this.connected = false;
    this._nextLocalId = 1;
    this._rxQueue = new ByteQueue();
    this._chain = Promise.resolve();
  }

  _runLocked(fn) {
    const p = this._chain.then(fn, fn);
    this._chain = p.then(() => undefined, () => undefined);
    return p;
  }

  async connect(signer = null) {
    return this._runLocked(async () => {
      if (this.connected) return;
      const iface = this.handle.findInterface(
        (i) => i.class === 0xff && i.subclass === 0x42 && i.protocol === 0x01
      );
      if (!iface) {
        throw new Error('未找到 ADB USB 接口 (FF:42:01)');
      }
      await this.handle.claimInterface(iface.ifaceNum);
      const eps = this.handle.endpoints(iface.ifaceNum);
      if (!eps) {
        throw new Error('ADB USB 接口缺少 Bulk 端点');
      }
      this.ifaceNum = iface.ifaceNum;
      this.epIn = eps.epIn;
      this.epOut = eps.epOut;
      this.epInPacketSize = eps.epInPacketSize || 512;
      this.epOutPacketSize = eps.epOutPacketSize || 512;
      this._rxQueue = new ByteQueue();

      await this._writePkt(ADB_CNXN, ADB_VERSION, ADB_MAXDATA, textEncoder.encode('host::youdao-pen-web\0'), 4000);
      let pkt = await this._readPkt(5000);

      if (pkt.cmd === ADB_AUTH && pkt.arg0 === ADB_AUTH_TOKEN) {
        if (!signer) {
          throw new Error('设备需要 ADB RSA 授权。建议关机后按住【功能键】插线直接进入 Loader 模式。');
        }
        const sig = signer.signToken(pkt.data);
        await this._writePkt(ADB_AUTH, ADB_AUTH_SIGNATURE, 0, sig, 4000);
        pkt = await this._readPkt(5000);

        if (pkt.cmd === ADB_AUTH && pkt.arg0 === ADB_AUTH_TOKEN) {
          const pubkey = signer.publicKeyAdb();
          await this._writePkt(ADB_AUTH, ADB_AUTH_RSAPUBLICKEY, 0, pubkey, 4000);
          const deadline = Date.now() + 30000;
          while (pkt.cmd !== ADB_CNXN) {
            if (Date.now() > deadline) {
              throw new Error('等待设备确认 ADB 授权超时');
            }
            pkt = await this._readPkt(4000);
          }
        }
      }

      if (pkt.cmd !== ADB_CNXN) {
        throw new Error(`ADB 握手失败: 意外命令 0x${pkt.cmd.toString(16)}`);
      }
      const peerMax = pkt.arg1 >>> 0;
      this.maxPayload = peerMax === 0 ? 4096 : Math.max(1024, Math.min(peerMax, ADB_MAXDATA));
      this.connected = true;
    });
  }

  async _writePkt(cmd, arg0, arg1, data = new Uint8Array(0), timeoutMs = 10000) {
    const payload = data instanceof Uint8Array ? data : new Uint8Array(data);
    const hdr = buildAdbHeader(cmd, arg0, arg1, payload);
    await withTimeout(this.handle.bulkWrite(this.epOut, hdr), timeoutMs, 'ADB 发送包头');
    if (payload.length > 0) {
      // ADB framing is exact-length (`data_length` in header); do NOT append a trailing ZLP
      // when payload is a multiple of wMaxPacketSize (e.g. 4096B chunks), or FunctionFS adbd
      // can leave an unsolicited 0-byte packet queued ahead of the next 24-byte header read.
      await withTimeout(this.handle.bulkWrite(this.epOut, payload), timeoutMs, 'ADB 发送载荷');
    }
  }

  async _readExact(n, timeoutMs) {
    const deadline = Date.now() + timeoutMs;
    while (this._rxQueue.length < n) {
      const remain = Math.max(200, deadline - Date.now());
      if (Date.now() > deadline) {
        throw new Error(`ADB 读取超时 (${timeoutMs}ms)`);
      }
      const readLen = Math.max(this.epInPacketSize, Math.min(65536, Math.max(n - this._rxQueue.length, 4096)));
      const chunk = await withTimeout(this.handle.bulkRead(this.epIn, readLen), remain, 'ADB 读取数据');
      if (chunk.length > 0) {
        this._rxQueue.push(chunk);
      }
    }
    return this._rxQueue.take(n);
  }

  async _readPkt(timeoutMs = 10000) {
    const hdr = await this._readExact(24, timeoutMs);
    const dv = new DataView(hdr.buffer, hdr.byteOffset, 24);
    const cmd = dv.getUint32(0, true);
    const arg0 = dv.getUint32(4, true);
    const arg1 = dv.getUint32(8, true);
    const len = dv.getUint32(12, true);
    const data = len > 0 ? await this._readExact(len, timeoutMs) : new Uint8Array(0);
    return { cmd, arg0, arg1, data };
  }

  async _openStream(service, timeoutMs = 5000) {
    const localId = this._nextLocalId++;
    if (this._nextLocalId > 0x7fffffff) this._nextLocalId = 1;
    await this._writePkt(ADB_OPEN, localId, 0, textEncoder.encode(`${service}\0`), timeoutMs);
    while (true) {
      const pkt = await this._readPkt(timeoutMs);
      if (pkt.cmd === ADB_OKAY && pkt.arg1 === localId) {
        return { localId, remoteId: pkt.arg0 };
      }
      if (pkt.cmd === ADB_CLSE && pkt.arg1 === localId) {
        throw new Error(`ADB 服务被设备拒绝: ${service}`);
      }
      // Drain stray WRTE/CLSE packets from previous cancelled stream
      if (pkt.cmd === ADB_WRTE && pkt.arg1 !== localId) {
        await this._writePkt(ADB_CLSE, pkt.arg1, pkt.arg0, new Uint8Array(0), 1500).catch(() => {});
      }
    }
  }

  async _closeStream(localId, remoteId) {
    await this._writePkt(ADB_CLSE, localId, remoteId, new Uint8Array(0), 2000).catch(() => {});
  }

  async shell(command, { timeoutMs = 60000 } = {}) {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const { localId, remoteId } = await this._openStream(`shell:${command}`, 8000);
      const chunks = [];
      let total = 0;
      const MAX_BYTES = 16 * 1024 * 1024;
      while (true) {
        const pkt = await this._readPkt(timeoutMs);
        if (pkt.cmd === ADB_WRTE && pkt.arg1 === localId) {
          if (total < MAX_BYTES) {
            const take = Math.min(pkt.data.length, MAX_BYTES - total);
            chunks.push(pkt.data.subarray(0, take));
            total += take;
          }
          await this._writePkt(ADB_OKAY, localId, pkt.arg0, new Uint8Array(0), 3000);
        } else if (pkt.cmd === ADB_CLSE && pkt.arg1 === localId) {
          await this._closeStream(localId, pkt.arg0);
          break;
        } else if (pkt.cmd === ADB_OKAY) {
          continue;
        }
      }
      const out = new Uint8Array(total);
      let off = 0;
      for (const c of chunks) {
        out.set(c, off);
        off += c.length;
      }
      return textDecoder.decode(out);
    });
  }

  async reboot(target = 'loader') {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const localId = this._nextLocalId++;
      await this._writePkt(ADB_OPEN, localId, 0, textEncoder.encode(`reboot:${target}\0`), 3000);
      try {
        const pkt = await this._readPkt(2500);
        if (pkt.cmd === ADB_CLSE) {
          await this._closeStream(localId, pkt.arg0);
        }
      } catch {
        // Device disconnects immediately on reboot.
      }
      this.connected = false;
    });
  }

  async _syncSendAndWaitOkay(localId, remoteId, payload, rxQueue) {
    let off = 0;
    while (off < payload.length) {
      const end = Math.min(off + this.maxPayload, payload.length);
      await this._writePkt(ADB_WRTE, localId, remoteId, payload.subarray(off, end), 12000);
      off = end;
      while (true) {
        const pkt = await this._readPkt(15000);
        if (pkt.cmd === ADB_OKAY && pkt.arg1 === localId) {
          break;
        }
        if (pkt.cmd === ADB_WRTE && pkt.arg1 === localId) {
          rxQueue.push(pkt.data);
          await this._writePkt(ADB_OKAY, localId, pkt.arg0, new Uint8Array(0), 3000);
          const failMsg = this._parseSyncFail(rxQueue);
          if (failMsg) {
            await this._closeStream(localId, remoteId);
            throw new Error(failMsg);
          }
        } else if (pkt.cmd === ADB_CLSE && pkt.arg1 === localId) {
          const failMsg = this._parseSyncFail(rxQueue);
          if (failMsg) throw new Error(failMsg);
          throw new Error('ADB sync 流提前关闭');
        }
      }
    }
  }

  _parseSyncFail(rxQueue) {
    if (rxQueue.length < 8) return null;
    const flat = rxQueue.toUint8Array();
    if (flat[0] === 0x46 && flat[1] === 0x41 && flat[2] === 0x49 && flat[3] === 0x4c) {
      const len = new DataView(flat.buffer, flat.byteOffset, 8).getUint32(4, true);
      if (flat.length >= 8 + len) {
        return `ADB sync 失败: ${textDecoder.decode(flat.subarray(8, 8 + len))}`;
      }
    }
    return null;
  }

  async _syncReadMore(localId, rxQueue, timeoutMs = 20000) {
    while (true) {
      const pkt = await this._readPkt(timeoutMs);
      if (pkt.cmd === ADB_WRTE && pkt.arg1 === localId) {
        rxQueue.push(pkt.data);
        await this._writePkt(ADB_OKAY, localId, pkt.arg0, new Uint8Array(0), 3000);
        return false;
      }
      if (pkt.cmd === ADB_OKAY) {
        continue;
      }
      if (pkt.cmd === ADB_CLSE && pkt.arg1 === localId) {
        return true;
      }
    }
  }

  async syncStat(remotePath) {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const { localId, remoteId } = await this._openStream('sync:', 5000);
      const rx = new ByteQueue();
      try {
        const pathBytes = textEncoder.encode(remotePath);
        const req = new Uint8Array(8 + pathBytes.length);
        req.set(textEncoder.encode('STAT'), 0);
        new DataView(req.buffer).setUint32(4, pathBytes.length, true);
        req.set(pathBytes, 8);
        await this._syncSendAndWaitOkay(localId, remoteId, req, rx);
        while (rx.length < 16) {
          const closed = await this._syncReadMore(localId, rx);
          if (closed && rx.length < 16) throw new Error('ADB sync STAT 响应不完整');
        }
        const buf = rx.take(16);
        const dv = new DataView(buf.buffer, buf.byteOffset, 16);
        return {
          mode: dv.getUint32(4, true),
          size: dv.getUint32(8, true),
          mtime: dv.getUint32(12, true),
        };
      } finally {
        await this._closeStream(localId, remoteId);
      }
    });
  }

  async syncList(remoteDir) {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const { localId, remoteId } = await this._openStream('sync:', 5000);
      const rx = new ByteQueue();
      const entries = [];
      try {
        const pathBytes = textEncoder.encode(remoteDir);
        const req = new Uint8Array(8 + pathBytes.length);
        req.set(textEncoder.encode('LIST'), 0);
        new DataView(req.buffer).setUint32(4, pathBytes.length, true);
        req.set(pathBytes, 8);
        await this._syncSendAndWaitOkay(localId, remoteId, req, rx);

        let closed = false;
        while (true) {
          while (rx.length < 4 && !closed) {
            closed = await this._syncReadMore(localId, rx);
          }
          if (rx.length < 4) break;
          const head = rx.take(4);
          const tag = textDecoder.decode(head);
          if (tag === 'DONE') {
            while (rx.length < 16 && !closed) closed = await this._syncReadMore(localId, rx);
            if (rx.length >= 16) rx.take(16);
            break;
          }
          if (tag === 'DENT') {
            while (rx.length < 16 && !closed) closed = await this._syncReadMore(localId, rx);
            const meta = rx.take(16);
            const dv = new DataView(meta.buffer, meta.byteOffset, 16);
            const mode = dv.getUint32(0, true);
            const size = dv.getUint32(4, true);
            const mtime = dv.getUint32(8, true);
            const nameLen = dv.getUint32(12, true);
            while (rx.length < nameLen && !closed) closed = await this._syncReadMore(localId, rx);
            const name = textDecoder.decode(rx.take(nameLen));
            if (name === '.' || name === '..') continue;
            const fileType = mode & 0xf000;
            entries.push({
              name,
              mode,
              size,
              mtime,
              isDir: fileType === 0x4000,
              isSymlink: fileType === 0xa000,
            });
          } else if (tag === 'FAIL') {
            while (rx.length < 4 && !closed) closed = await this._syncReadMore(localId, rx);
            const msgLen = new DataView(rx.take(4).buffer).getUint32(0, true);
            while (rx.length < msgLen && !closed) closed = await this._syncReadMore(localId, rx);
            throw new Error(`ADB sync LIST 失败: ${textDecoder.decode(rx.take(msgLen))}`);
          } else {
            break;
          }
        }
        return entries;
      } finally {
        await this._closeStream(localId, remoteId);
      }
    });
  }

  async syncPush(remotePath, dataOrBlob, mode = 0o644, onProgress = null, signal = null) {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const { localId, remoteId } = await this._openStream('sync:', 5000);
      const rx = new ByteQueue();
      const total = dataOrBlob instanceof Uint8Array ? dataOrBlob.byteLength : dataOrBlob.size;
      let txBuf = new Uint8Array(0);
      let closed = false;

      const flush = async (all) => {
        while (txBuf.length >= this.maxPayload || (all && txBuf.length > 0)) {
          if (signal && signal.aborted) {
            throw new Error('已取消上传');
          }
          const take = Math.min(txBuf.length, this.maxPayload);
          const chunk = txBuf.subarray(0, take);
          txBuf = txBuf.subarray(take);
          await this._syncSendAndWaitOkay(localId, remoteId, chunk, rx);
        }
      };

      try {
        const fileMode = 0o100000 | ((mode || 0o644) & 0o777);
        const spec = textEncoder.encode(`${remotePath},${fileMode}`);
        const sendHdr = new Uint8Array(8 + spec.length);
        sendHdr.set(textEncoder.encode('SEND'), 0);
        new DataView(sendHdr.buffer).setUint32(4, spec.length, true);
        sendHdr.set(spec, 8);
        txBuf = concatBytes(txBuf, sendHdr);
        await flush(false);

        const CHUNK = 32 * 1024;
        let sent = 0;
        const pushDataChunk = async (bytes) => {
          const dataHdr = new Uint8Array(8 + bytes.length);
          dataHdr.set(textEncoder.encode('DATA'), 0);
          new DataView(dataHdr.buffer).setUint32(4, bytes.length, true);
          dataHdr.set(bytes, 8);
          txBuf = concatBytes(txBuf, dataHdr);
          await flush(false);
          sent += bytes.length;
          if (onProgress) onProgress(sent, total);
        };

        if (dataOrBlob instanceof Uint8Array) {
          for (let off = 0; off < dataOrBlob.byteLength; off += CHUNK) {
            if (signal && signal.aborted) throw new Error('已取消上传');
            await pushDataChunk(dataOrBlob.subarray(off, Math.min(off + CHUNK, dataOrBlob.byteLength)));
          }
        } else {
          for (let off = 0; off < dataOrBlob.size; off += CHUNK) {
            if (signal && signal.aborted) throw new Error('已取消上传');
            const ab = await dataOrBlob.slice(off, Math.min(off + CHUNK, dataOrBlob.size)).arrayBuffer();
            await pushDataChunk(new Uint8Array(ab));
          }
        }

        const done = new Uint8Array(8);
        done.set(textEncoder.encode('DONE'), 0);
        txBuf = concatBytes(txBuf, done);
        await flush(true);

        while (true) {
          const failMsg = this._parseSyncFail(rx);
          if (failMsg) throw new Error(failMsg);
          if (rx.length >= 8) {
            const tag = textDecoder.decode(rx.take(4));
            const len = new DataView(rx.take(4).buffer).getUint32(0, true);
            if (tag === 'OKAY') {
              return sent;
            }
            if (tag === 'FAIL') {
              while (rx.length < len && !closed) closed = await this._syncReadMore(localId, rx);
              throw new Error(`ADB sync 失败: ${textDecoder.decode(rx.take(len))}`);
            }
            throw new Error(`意外的 ADB sync 响应: ${tag}`);
          }
          if (closed) {
            throw new Error('ADB sync 流在返回状态前关闭');
          }
          closed = await this._syncReadMore(localId, rx);
        }
      } finally {
        await this._closeStream(localId, remoteId);
      }
    });
  }

  async syncPull(remotePath, onChunk, signal = null) {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const { localId, remoteId } = await this._openStream('sync:', 5000);
      const rx = new ByteQueue();
      let received = 0;
      try {
        const pathBytes = textEncoder.encode(remotePath);
        const req = new Uint8Array(8 + pathBytes.length);
        req.set(textEncoder.encode('RECV'), 0);
        new DataView(req.buffer).setUint32(4, pathBytes.length, true);
        req.set(pathBytes, 8);
        await this._syncSendAndWaitOkay(localId, remoteId, req, rx);

        let closed = false;
        while (true) {
          if (signal && signal.aborted) throw new Error('已取消下载');
          while (rx.length < 8 && !closed) {
            closed = await this._syncReadMore(localId, rx);
          }
          if (rx.length < 8) break;
          const head = rx.take(8);
          const tag = textDecoder.decode(head.subarray(0, 4));
          const len = new DataView(head.buffer, head.byteOffset + 4, 4).getUint32(0, true);
          if (tag === 'DATA') {
            let need = len;
            while (need > 0) {
              if (signal && signal.aborted) throw new Error('已取消下载');
              if (rx.length === 0) {
                if (closed) throw new Error('ADB sync RECV 数据流提前结束');
                closed = await this._syncReadMore(localId, rx);
                continue;
              }
              const take = Math.min(rx.length, need);
              const chunk = rx.take(take);
              await onChunk(chunk);
              received += take;
              need -= take;
            }
          } else if (tag === 'DONE') {
            break;
          } else if (tag === 'FAIL') {
            while (rx.length < len && !closed) closed = await this._syncReadMore(localId, rx);
            throw new Error(`ADB sync RECV 失败: ${textDecoder.decode(rx.take(len))}`);
          } else {
            throw new Error(`意外的 ADB sync RECV 标签: ${tag}`);
          }
        }
        return received;
      } finally {
        await this._closeStream(localId, remoteId);
      }
    });
  }

  /**
   * Streams a raw block device slice (starting at offset 0) over ADB shell using raw TTY mode
   * and magic framing so backup stays 100% binary-safe even when MTP Interface 0 is claimed by the OS.
   */
  async pullBlockSlice(devPath, sizeBytes, onChunk, signal = null) {
    return this._runLocked(async () => {
      if (!this.connected) throw new Error('ADB 未连接');
      const { bs, count } = pickDdBlockSize(sizeBytes);
      const cmd = `stty raw -echo 2>/dev/null || true; printf '__RKRAW_STREAM__'; dd if=${shellQuote(devPath)} bs=${bs} count=${count} status=none 2>/dev/null`;
      const { localId, remoteId } = await this._openStream(`shell:${cmd}`, 8000);
      const prefixBuf = new ByteQueue();
      let magicFound = false;
      let received = 0;

      try {
        while (true) {
          if (signal && signal.aborted) throw new Error('已取消导出');
          const pkt = await this._readPkt(30000);
          if (pkt.cmd === ADB_WRTE && pkt.arg1 === localId) {
            await this._writePkt(ADB_OKAY, localId, pkt.arg0, new Uint8Array(0), 3000);
            if (!magicFound) {
              prefixBuf.push(pkt.data);
              const idx = prefixBuf.peekIndexOf(RAW_STREAM_MAGIC);
              if (idx >= 0) {
                prefixBuf.take(idx + RAW_STREAM_MAGIC.length);
                magicFound = true;
                const rest = prefixBuf.drainAll();
                if (rest.length > 0) {
                  const take = Math.min(rest.length, sizeBytes - received);
                  if (take > 0) {
                    await onChunk(rest.subarray(0, take));
                    received += take;
                  }
                }
              } else if (prefixBuf.length > 4096) {
                throw new Error('ADB 块设备流未返回预期起始标记');
              }
            } else if (received < sizeBytes) {
              const take = Math.min(pkt.data.length, sizeBytes - received);
              if (take > 0) {
                await onChunk(pkt.data.subarray(0, take));
                received += take;
              }
            }
          } else if (pkt.cmd === ADB_CLSE && pkt.arg1 === localId) {
            break;
          } else if (pkt.cmd === ADB_OKAY) {
            continue;
          }
        }
      } finally {
        await this._closeStream(localId, remoteId);
      }

      if (!magicFound) {
        throw new Error('ADB 块设备流未检测到数据起始标记');
      }
      if (received !== sizeBytes) {
        throw new Error(`ADB 块设备导出字节数不匹配: 实际 ${received} B != 期望 ${sizeBytes} B`);
      }
      return received;
    });
  }
}
