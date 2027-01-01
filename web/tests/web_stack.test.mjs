import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

import { PenWasm } from '../src/js/wasm.js';
import { reconstructBcdUsb, classifyUsbDevice } from '../src/js/usb-transport.js';
import { readChipInfo, resetToMaskrom, maskromDownload } from '../src/js/protocols/rockusb.js';
import { bootImage as fastbootBootImage } from '../src/js/protocols/fastboot.js';
import { AdbClient } from '../src/js/protocols/adb.js';
import { MtpClient, STORAGE_BACKUP_ID } from '../src/js/protocols/mtp.js';
import { buildAdbBackupCatalog, pickDdBlockSize } from '../src/js/backup-layout.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '../..');
const WASM_PATH = path.join(ROOT, 'dist/web/assets/pen_web_wasm.wasm');

// Minimal stored (uncompressed) ZIP builder for synthetic .amr / profile.zip fixtures
function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function makeStoredZip(files) {
  const enc = new TextEncoder();
  const localParts = [];
  const centralParts = [];
  let offset = 0;

  for (const [name, raw] of files) {
    const nameBytes = enc.encode(name);
    const data = raw instanceof Uint8Array ? raw : enc.encode(raw);
    const crc = crc32(data);

    const lh = Buffer.alloc(30);
    lh.writeUInt32LE(0x04034b50, 0);
    lh.writeUInt16LE(20, 4);
    lh.writeUInt16LE(0, 6);
    lh.writeUInt16LE(0, 8); // stored
    lh.writeUInt16LE(0, 10);
    lh.writeUInt16LE(0, 12);
    lh.writeUInt32LE(crc, 14);
    lh.writeUInt32LE(data.length, 18);
    lh.writeUInt32LE(data.length, 22);
    lh.writeUInt16LE(nameBytes.length, 26);
    lh.writeUInt16LE(0, 28);
    localParts.push(lh, Buffer.from(nameBytes), Buffer.from(data));

    const ch = Buffer.alloc(46);
    ch.writeUInt32LE(0x02014b50, 0);
    ch.writeUInt16LE(20, 4);
    ch.writeUInt16LE(20, 6);
    ch.writeUInt16LE(0, 8);
    ch.writeUInt16LE(0, 10);
    ch.writeUInt16LE(0, 12);
    ch.writeUInt16LE(0, 14);
    ch.writeUInt32LE(crc, 16);
    ch.writeUInt32LE(data.length, 20);
    ch.writeUInt32LE(data.length, 24);
    ch.writeUInt16LE(nameBytes.length, 28);
    ch.writeUInt16LE(0, 30);
    ch.writeUInt16LE(0, 32);
    ch.writeUInt16LE(0, 34);
    ch.writeUInt16LE(0, 36);
    ch.writeUInt32LE(0, 38);
    ch.writeUInt32LE(offset, 42);
    centralParts.push(ch, Buffer.from(nameBytes));

    offset += lh.length + nameBytes.length + data.length;
  }

  const centralBuf = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(files.length, 8);
  eocd.writeUInt16LE(files.length, 10);
  eocd.writeUInt32LE(centralBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);
  return new Uint8Array(Buffer.concat([...localParts, centralBuf, eocd]));
}

function makeFakeUsbDev({ vid, pid, major = 2, minor = 0, sub = 0, mfg = '', prod = '', serial = '', ifaces = [] }) {
  return {
    vendorId: vid,
    productId: pid,
    usbVersionMajor: major,
    usbVersionMinor: minor,
    usbVersionSubminor: sub,
    manufacturerName: mfg,
    productName: prod,
    serialNumber: serial,
    configuration: {
      interfaces: ifaces.map((it) => ({
        interfaceNumber: it.num,
        alternate: {
          alternateSetting: 0,
          interfaceClass: it.cls,
          interfaceSubclass: it.sub,
          interfaceProtocol: it.proto,
          endpoints: (it.eps || []).map((ep) => ({
            endpointNumber: ep.num,
            direction: ep.dir,
            type: 'bulk',
            packetSize: ep.pkt || 512,
          })),
        },
      })),
    },
  };
}

function buildAdbPkt(cmd, arg0, arg1, data = new Uint8Array(0)) {
  let csum = 0;
  for (let i = 0; i < data.length; i++) csum = (csum + data[i]) >>> 0;
  const hdr = new Uint8Array(24);
  const dv = new DataView(hdr.buffer);
  dv.setUint32(0, cmd >>> 0, true);
  dv.setUint32(4, arg0 >>> 0, true);
  dv.setUint32(8, arg1 >>> 0, true);
  dv.setUint32(12, data.length >>> 0, true);
  dv.setUint32(16, csum >>> 0, true);
  dv.setUint32(20, (cmd ^ 0xffffffff) >>> 0, true);
  return data.length > 0 ? [hdr, data] : [hdr];
}

test('WASM: blacklist, .amr inspection, CRC16, Maskrom padding, SHA-256, profile zip', async () => {
  assert.ok(fs.existsSync(WASM_PATH), `Missing WASM artifact at ${WASM_PATH}`);
  const wasm = await PenWasm.load(fs.readFileSync(WASM_PATH));

  // Blacklist
  const bl = wasm.listBlacklist();
  assert.ok(Array.isArray(bl) && bl.length >= 1);
  assert.equal(bl[0].appid, '8001782559140681');

  // Normal .amr
  const okAmr = makeStoredZip([
    ['manifest.json', JSON.stringify({ appid: '9001234567890001', appName: '演示应用', version: '1.0.0' })],
  ]);
  const prevOk = wasm.inspectAmrBytes(okAmr);
  assert.equal(prevOk.appid, '9001234567890001');
  assert.equal(prevOk.blacklisted, false);
  assert.equal(prevOk.coreProtected, false);

  // Paid blacklisted .amr
  const paidAmr = makeStoredZip([
    ['manifest.json', JSON.stringify({ appid: '8001782559140681', appName: '学习计划', version: '2.0.0' })],
  ]);
  const prevPaid = wasm.inspectAmrBytes(paidAmr);
  assert.equal(prevPaid.blacklisted, true);

  // Core protected app
  const coreAmr = makeStoredZip([
    ['manifest.json', JSON.stringify({ appid: 'openpen-home', appName: 'Home', version: '1.0.0', category: 'HOME' })],
  ]);
  const prevCore = wasm.inspectAmrBytes(coreAmr);
  assert.equal(prevCore.coreProtected, true);

  // CRC16 & Maskrom 4096 padding
  assert.equal(wasm.crc16Rk(new TextEncoder().encode('123456789')), 0x29b1);
  const edge4094 = new Uint8Array(4094).fill(0xaa);
  const padded = wasm.prepareMaskromPayload(edge4094);
  assert.equal(padded.length, 4098);
  assert.equal(padded[4094], 0);
  assert.equal(padded[4095], 0);

  // Streaming SHA-256
  const hasher = wasm.createSha256();
  hasher.update(new TextEncoder().encode('hel'));
  hasher.update(new TextEncoder().encode('lo'));
  assert.equal(hasher.finalize(), '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824');

  // Profile zip inspect & extract
  const pzip = makeStoredZip([
    ['custom-p5/profile.json', JSON.stringify({ id: 'custom-p5', display_name: 'Custom P5', soc: 'rk3566', extends: 'generic-rk3566', usb471: 'usb471.bin' })],
    ['custom-p5/usb471.bin', new Uint8Array([1, 2, 3, 4, 5])],
  ]);
  const pinfo = wasm.inspectProfileZip(pzip);
  assert.equal(pinfo.profile.id, 'custom-p5');
  assert.equal(pinfo.prefix, 'custom-p5/');
  const extracted = wasm.extractZipEntry(pzip, 'custom-p5/usb471.bin');
  assert.deepEqual(Array.from(extracted), [1, 2, 3, 4, 5]);
});

test('USB transport: reconstructBcdUsb and classifyUsbDevice', () => {
  const maskrom = makeFakeUsbDev({
    vid: 0x2207, pid: 0x350a, major: 2, minor: 0, sub: 0,
    ifaces: [{ num: 0, cls: 0xff, sub: 0x06, proto: 0x05, eps: [{ num: 1, dir: 'in' }, { num: 2, dir: 'out' }] }],
  });
  assert.equal(reconstructBcdUsb(maskrom), 0x0200);
  assert.equal(classifyUsbDevice(maskrom), 'Maskrom');

  const loader = makeFakeUsbDev({
    vid: 0x2207, pid: 0x350d, major: 3, minor: 0, sub: 1,
    ifaces: [{ num: 0, cls: 0xff, sub: 0x06, proto: 0x05, eps: [{ num: 1, dir: 'in' }, { num: 2, dir: 'out' }] }],
  });
  assert.equal(reconstructBcdUsb(loader), 0x0301);
  assert.equal(classifyUsbDevice(loader), 'Loader');

  const fb = makeFakeUsbDev({
    vid: 0x2207, pid: 0x0006,
    ifaces: [{ num: 0, cls: 0xff, sub: 0x42, proto: 0x03, eps: [{ num: 1, dir: 'in' }, { num: 1, dir: 'out' }] }],
  });
  assert.equal(classifyUsbDevice(fb), 'Fastboot');

  const stock = makeFakeUsbDev({
    vid: 0x2207, pid: 0x0011, mfg: 'Youdao', prod: 'Pen',
    ifaces: [
      { num: 0, cls: 0x06, sub: 0x01, proto: 0x01, eps: [{ num: 1, dir: 'in' }, { num: 1, dir: 'out' }] },
      { num: 1, cls: 0xff, sub: 0x42, proto: 0x01, eps: [{ num: 2, dir: 'in' }, { num: 2, dir: 'out' }] },
    ],
  });
  assert.equal(classifyUsbDevice(stock), 'StockAdb');

  const rescue = makeFakeUsbDev({
    vid: 0x2207, pid: 0x0019, mfg: 'Rockchip_Rescue', prod: 'Rockchip Generic Rescue',
    ifaces: [
      { num: 0, cls: 0x06, sub: 0x01, proto: 0x01, eps: [{ num: 1, dir: 'in' }, { num: 1, dir: 'out' }] },
      { num: 1, cls: 0xff, sub: 0x42, proto: 0x01, eps: [{ num: 2, dir: 'in' }, { num: 2, dir: 'out' }] },
    ],
  });
  assert.equal(classifyUsbDevice(rescue), 'RescueMtpAdb');

  const legacyRescue = makeFakeUsbDev({
    vid: 0x2207, pid: 0x0011, mfg: 'Rockchip_Rescue', prod: 'Rockchip Generic Rescue',
    ifaces: [
      { num: 0, cls: 0x06, sub: 0x01, proto: 0x01, eps: [{ num: 1, dir: 'in' }, { num: 1, dir: 'out' }] },
      { num: 1, cls: 0xff, sub: 0x42, proto: 0x01, eps: [{ num: 2, dir: 'in' }, { num: 2, dir: 'out' }] },
    ],
  });
  assert.equal(classifyUsbDevice(legacyRescue), 'RescueMtpAdb');
});

test('Rockusb protocol: readChipInfo, resetToMaskrom, maskromDownload', async () => {
  const wasm = await PenWasm.load(fs.readFileSync(WASM_PATH));
  const rx = [
    Buffer.from('6653\0\0\0\0\0\0\0\0\0\0\0\0'),
    Buffer.from('USBS\x44\x33\x22\x11\0\0\0\0\0'),
    Buffer.from('USBS\x88\x77\x66\x55\0\0\0\0\0'),
  ];
  const ctlCalls = [];
  const bulkWrites = [];
  const handle = {
    interfaces: [{ ifaceNum: 0, class: 0xff, subclass: 0x06, protocol: 0x05 }],
    findInterface: (fn) => handle.interfaces.find(fn),
    claimInterface: async () => {},
    endpoints: () => ({ epIn: 1, epOut: 2, epInPacketSize: 512, epOutPacketSize: 512 }),
    bulkWrite: async (ep, data) => {
      assert.equal(ep, 2);
      bulkWrites.push(data.slice());
      return data.length;
    },
    bulkRead: async (ep) => {
      assert.equal(ep, 1);
      return new Uint8Array(rx.shift());
    },
    controlOutVendorDevice: async (req, val, idx, data) => {
      ctlCalls.push({ req, val, idx, len: data.length });
      return data.length;
    },
  };

  const chip = await readChipInfo(handle);
  assert.equal(chip, '3566');
  await resetToMaskrom(handle);
  assert.equal(bulkWrites[1][15], 0xff);
  assert.equal(bulkWrites[1][16], 0x03);

  const big = new Uint8Array(5000).fill(0x42);
  await maskromDownload(handle, 0x0471, big, wasm);
  assert.equal(ctlCalls.length, 2);
  assert.deepEqual(ctlCalls[0], { req: 0x0c, val: 0, idx: 0x0471, len: 4096 });
  assert.deepEqual(ctlCalls[1], { req: 0x0c, val: 0, idx: 0x0471, len: 906 }); // 5000 + 2 CRC - 4096
});

test('Fastboot protocol: bootImage chunks 64 KiB', async () => {
  const rx = [
    Buffer.from('OKAY0x04000000'),
    Buffer.from('DATA00018000'),
    Buffer.from('OKAY'),
    Buffer.from('OKAY'),
  ];
  const writes = [];
  const handle = {
    interfaces: [{ ifaceNum: 0, class: 0xff, subclass: 0x42, protocol: 0x03 }],
    findInterface: (fn) => handle.interfaces.find(fn),
    claimInterface: async () => {},
    endpoints: () => ({ epIn: 1, epOut: 1 }),
    bulkWrite: async (_ep, data) => {
      writes.push(data.slice());
      return data.length;
    },
    bulkRead: async () => new Uint8Array(rx.shift()),
  };
  const fit = new Uint8Array(98304).fill(7); // 96 KiB -> 64 KiB + 32 KiB
  await fastbootBootImage(handle, fit);
  assert.equal(new TextDecoder().decode(writes[0]), 'getvar:max-download-size');
  assert.equal(new TextDecoder().decode(writes[1]), 'download:00018000');
  assert.equal(writes[2].length, 65536);
  assert.equal(writes[3].length, 32768);
  assert.equal(new TextDecoder().decode(writes[4]), 'boot');
});

test('ADB protocol: CNXN, shell, syncList, syncPush, syncPull, pullBlockSlice', async () => {
  const ADB_CNXN = 0x4e584e43;
  const ADB_OKAY = 0x59414b4f;
  const ADB_WRTE = 0x45545257;
  const ADB_CLSE = 0x45534c43;
  const enc = new TextEncoder();
  const dec = new TextDecoder();

  const rxQueue = [];
  let pendingHdr = null;
  let activeService = '';
  let syncBuf = Buffer.alloc(0);
  let lastLocalId = 1;

  const pushPkts = (...arr) => {
    for (const p of arr) rxQueue.push(p);
  };

  const handle = {
    interfaces: [{ ifaceNum: 1, class: 0xff, subclass: 0x42, protocol: 0x01 }],
    findInterface: (fn) => handle.interfaces.find(fn),
    claimInterface: async () => {},
    endpoints: () => ({ epIn: 2, epOut: 2, epInPacketSize: 512, epOutPacketSize: 512 }),
    bulkWrite: async (_ep, data) => {
      if (pendingHdr) {
        const { cmd, arg0 } = pendingHdr;
        pendingHdr = null;
        if (cmd === ADB_CNXN) {
          pushPkts(...buildAdbPkt(ADB_CNXN, 0x01000000, 4096, enc.encode('device::\0')));
        } else if (cmd === 0x4e45504f /* OPEN */) {
          lastLocalId = arg0;
          activeService = dec.decode(data.subarray(0, data.length - 1));
          syncBuf = Buffer.alloc(0);
          pushPkts(...buildAdbPkt(ADB_OKAY, 99, lastLocalId));
          if (activeService === 'shell:echo hello') {
            pushPkts(...buildAdbPkt(ADB_WRTE, 99, lastLocalId, enc.encode('hello\n')));
            pushPkts(...buildAdbPkt(ADB_CLSE, 99, lastLocalId));
          } else if (activeService.includes('__RKRAW_STREAM__')) {
            const payload = Buffer.from([0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4]);
            pushPkts(...buildAdbPkt(ADB_WRTE, 99, lastLocalId, enc.encode('echo\r\n__RKRAW_STREAM__')));
            pushPkts(...buildAdbPkt(ADB_WRTE, 99, lastLocalId, payload));
            pushPkts(...buildAdbPkt(ADB_CLSE, 99, lastLocalId));
          }
        } else if (cmd === ADB_WRTE && activeService === 'sync:') {
          pushPkts(...buildAdbPkt(ADB_OKAY, 99, lastLocalId));
          syncBuf = Buffer.concat([syncBuf, Buffer.from(data)]);
          const tag = syncBuf.subarray(0, 4).toString('ascii');
          if (tag === 'LIST') {
            const dent = Buffer.alloc(20);
            dent.write('DENT', 0, 'ascii');
            dent.writeUInt32LE(0o100644, 4);
            dent.writeUInt32LE(12, 8);
            dent.writeUInt32LE(0, 12);
            dent.writeUInt32LE(8, 16);
            const done = Buffer.alloc(20);
            done.write('DONE', 0, 'ascii');
            pushPkts(...buildAdbPkt(ADB_WRTE, 99, lastLocalId, Buffer.concat([dent, Buffer.from('boot.log'), done])));
          } else if (tag === 'RECV') {
            const dHdr = Buffer.alloc(8);
            dHdr.write('DATA', 0, 'ascii');
            dHdr.writeUInt32LE(5, 4);
            const done = Buffer.alloc(8);
            done.write('DONE', 0, 'ascii');
            pushPkts(...buildAdbPkt(ADB_WRTE, 99, lastLocalId, Buffer.concat([dHdr, Buffer.from('WORLD'), done])));
          } else if (tag === 'SEND' && syncBuf.includes(Buffer.from('DONE'))) {
            const ok = Buffer.alloc(8);
            ok.write('OKAY', 0, 'ascii');
            pushPkts(...buildAdbPkt(ADB_WRTE, 99, lastLocalId, ok));
          }
        }
      } else if (data.length === 24) {
        const dv = new DataView(data.buffer, data.byteOffset, 24);
        const cmd = dv.getUint32(0, true);
        const arg0 = dv.getUint32(4, true);
        const len = dv.getUint32(12, true);
        if (len > 0) pendingHdr = { cmd, arg0 };
      }
      return data.length;
    },
    bulkRead: async () => {
      const next = rxQueue.shift();
      if (!next) throw new Error('Mock ADB EOF');
      return new Uint8Array(next);
    },
  };

  const adb = new AdbClient(handle);
  await adb.connect(null);
  assert.equal(await adb.shell('echo hello'), 'hello\n');

  const files = await adb.syncList('/run/device_logs');
  assert.equal(files.length, 1);
  assert.equal(files[0].name, 'boot.log');

  const pulled = [];
  const recvLen = await adb.syncPull('/run/device_logs/boot.log', async (c) => pulled.push(...c));
  assert.equal(recvLen, 5);
  assert.equal(Buffer.from(pulled).toString('ascii'), 'WORLD');

  const pushedLen = await adb.syncPush('/tmp/a.bin', enc.encode('ABCDE'), 0o644);
  assert.equal(pushedLen, 5);

  const rawChunks = [];
  const rawLen = await adb.pullBlockSlice('/dev/mmcblk0', 8, async (c) => rawChunks.push(...c));
  assert.equal(rawLen, 8);
  assert.deepEqual(rawChunks, [0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4]);

  // Verify no trailing 0-byte ZLP is emitted on 512/4096-byte ADB_WRTE chunks
  const writeLens = [];
  const origWrite = handle.bulkWrite;
  handle.bulkWrite = async (ep, data) => {
    writeLens.push(data.length);
    return origWrite(ep, data);
  };
  const big = new Uint8Array(5000).fill(0x55);
  const pushedBig = await adb.syncPush('/tmp/big.bin', big, 0o644);
  assert.equal(pushedBig, 5000);
  assert.ok(writeLens.includes(4096), 'expected 4096-byte ADB_WRTE chunk');
  assert.ok(!writeLens.includes(0), `unexpected 0-byte ZLP in bulkWrite lengths: ${writeLens}`);
});

test('MTP protocol: OP_GET_PARTIAL_OBJECT_64 chunked pull & backup-layout catalog', async () => {
  const rx = [];
  const makeResp = (code = 0x2001, params = []) => {
    const b = Buffer.alloc(12 + params.length * 4);
    b.writeUInt32LE(b.length, 0);
    b.writeUInt16LE(3, 4);
    b.writeUInt16LE(code, 6);
    b.writeUInt32LE(1, 8);
    params.forEach((p, i) => b.writeUInt32LE(p, 12 + i * 4));
    return b;
  };
  const makeData = (op, payload) => {
    const b = Buffer.alloc(12 + payload.length);
    b.writeUInt32LE(b.length, 0);
    b.writeUInt16LE(2, 4);
    b.writeUInt16LE(op, 6);
    b.writeUInt32LE(1, 8);
    Buffer.from(payload).copy(b, 12);
    return b;
  };

  const payloadSize = 2 * 1024 * 1024 + 123;
  const fullData = Buffer.alloc(payloadSize, 0x5a);
  const ops = [];
  const handle = {
    interfaces: [{ ifaceNum: 0, class: 0x06, subclass: 0x01, protocol: 0x01 }],
    findInterface: (fn) => handle.interfaces.find(fn),
    claimInterface: async () => {},
    endpoints: () => ({ epIn: 1, epOut: 1, epOutPacketSize: 512 }),
    bulkWrite: async (_ep, pkt) => {
      const dv = new DataView(pkt.buffer, pkt.byteOffset, pkt.byteLength);
      const op = dv.getUint16(6, true);
      ops.push(op);
      if (op === 0x1002) {
        rx.push(makeResp());
      } else if (op === 0x95c1) {
        const lo = dv.getUint32(16, true);
        const hi = dv.getUint32(20, true);
        const reqLen = dv.getUint32(24, true);
        const off = lo + hi * 0x100000000;
        rx.push(makeData(0x95c1, fullData.subarray(off, off + reqLen)));
        rx.push(makeResp(0x2001, [reqLen]));
      }
      return pkt.length;
    },
    bulkRead: async () => new Uint8Array(rx.shift()),
  };

  const mtp = new MtpClient(handle);
  await mtp.connect();
  let gotBytes = 0;
  await mtp.pullObjectStreaming(7, payloadSize, async (c) => { gotBytes += c.length; });
  assert.equal(gotBytes, payloadSize);
  assert.equal(ops.filter((o) => o === 0x95c1).length, 2);

  // Backup layout catalog parity with storage.rs
  const cat = buildAdbBackupCatalog(
    {
      disk_dev: '/dev/mmcblk0',
      disk_size_bytes: 16 * 1024 * 1024 * 1024,
      partitions: [
        { name: 'boot_a', dev_name: 'mmcblk0p4', start_sector: 8192, sectors: 65536, size_bytes: 32 * 1024 * 1024 },
        { name: 'system_a', dev_name: 'mmcblk0p8', start_sector: 262144, sectors: 2097152, size_bytes: 1024 * 1024 * 1024 },
        { name: 'userdisk', dev_name: 'mmcblk0p12', start_sector: 4194304, sectors: 29360128, size_bytes: 14 * 1024 * 1024 * 1024 },
      ],
      boot_parts: [{ dev_name: 'mmcblk0boot0', size_bytes: 4 * 1024 * 1024 }],
    },
    [{ name: 'rk_rescue_boot.log', size: 1234, isDir: false }]
  );
  assert.equal(cat.transport, 'ADB');
  assert.ok(cat.logs.some((l) => l.name === '00_backup_manifest.json'));
  assert.ok(cat.logs.some((l) => l.fullPath === '00_Device_Logs/rk_rescue_boot.log'));
  assert.deepEqual(
    cat.wholeImages.map((w) => w.name),
    ['01_gpt_and_loader_4MB.img', '02_bootchain_backup.img', '03_firmware_without_userdisk.img', '04_full_emmc_raw.img']
  );
  assert.deepEqual(
    cat.partImages.map((p) => p.name),
    ['boot_a.img', 'system_a.img', 'userdisk.img', 'mmcblk0boot0.img']
  );
  assert.deepEqual(pickDdBlockSize(4 * 1024 * 1024), { bs: 1048576, count: 4 });
  assert.ok(STORAGE_BACKUP_ID === 0x00020001);
});

test('Embedded local WebUI assets: JS syntax check and session token placeholder', () => {
  const htmlPath = path.join(ROOT, 'web/webui/index.html');
  const jsPath = path.join(ROOT, 'web/webui/app.js');
  assert.ok(fs.existsSync(htmlPath), `Missing ${htmlPath}`);
  assert.ok(fs.existsSync(jsPath), `Missing ${jsPath}`);

  const html = fs.readFileSync(htmlPath, 'utf8');
  assert.ok(
    html.includes('<meta name="pen-token" content="__PEN_WEBUI_TOKEN__"'),
    'web/webui/index.html must include __PEN_WEBUI_TOKEN__ meta placeholder'
  );
  execFileSync(process.execPath, ['--check', jsPath], { stdio: 'pipe' });
});

test('Legal notices, MIT LICENSE, and prominent disclaimer banners are present in Web editions', () => {
  const distLic = path.join(ROOT, 'dist/web/LICENSE');
  const distNotices = path.join(ROOT, 'dist/web/THIRD_PARTY_NOTICES.md');
  assert.ok(fs.existsSync(distLic), `Missing ${distLic}`);
  assert.ok(fs.existsSync(distNotices), `Missing ${distNotices}`);
  assert.ok(fs.readFileSync(distLic, 'utf8').includes('MIT License'), 'dist/web/LICENSE must contain MIT License');
  assert.ok(
    fs.readFileSync(distNotices, 'utf8').includes('开源溯源'),
    'dist/web/THIRD_PARTY_NOTICES.md must contain provenance section'
  );

  for (const rel of ['web/src/index.html', 'web/webui/index.html', 'dist/web/index.html']) {
    const html = fs.readFileSync(path.join(ROOT, rel), 'utf8');
    assert.ok(html.includes('id="btn-open-legal"'), `${rel} must include #btn-open-legal`);
    assert.ok(html.includes('class="legal-banner"'), `${rel} must include .legal-banner`);
    assert.ok(html.includes('MIT License'), `${rel} must mention MIT License`);
    assert.ok(html.includes('非网易有道官方'), `${rel} must include non-affiliation disclaimer`);
    assert.ok(html.includes('class="risk-warning-banner"'), `${rel} must include .risk-warning-banner`);
    for (const phrase of [
      '非官方第三方软件未经设备原厂商测试认证',
      '改变设备原有体验',
      '增加耗电',
      '影响官方保修',
      '设备所有权人知情自愿操作',
      '变砖',
    ]) {
      assert.ok(html.includes(phrase), `${rel} missing risk warning phrase: ${phrase}`);
    }
  }

  for (const rel of ['web/src/js/app.js', 'web/webui/app.js']) {
    const js = fs.readFileSync(path.join(ROOT, rel), 'utf8');
    assert.ok(js.includes('risk-warning-inline'), `${rel} must include risk-warning-inline notice`);
    assert.ok(
      js.includes('非官方第三方软件未经设备原厂商测试认证'),
      `${rel} must include core risk warning text`
    );
  }
});

test('SEO assets, JSON-LD, robots.txt, sitemap.xml, manifest, and gzip sidecars', () => {
  const distDir = path.join(ROOT, 'dist/web');
  const appJsPath = path.join(ROOT, 'web/src/js/app.js');
  execFileSync(process.execPath, ['--check', appJsPath], { stdio: 'pipe' });

  // robots.txt
  const robotsPath = path.join(distDir, 'robots.txt');
  assert.ok(fs.existsSync(robotsPath), 'Missing dist/web/robots.txt');
  const robots = fs.readFileSync(robotsPath, 'utf8');
  assert.ok(robots.includes('Sitemap: https://pentool.codingxiaoheng.me/sitemap.xml'), 'robots.txt missing Sitemap');
  assert.ok(robots.includes('Disallow: /profiles/*.bin'), 'robots.txt should disallow .bin payloads');
  assert.ok(robots.includes('Disallow: /profiles/*.itb'), 'robots.txt should disallow .itb payloads');
  assert.ok(!/Disallow:\s*\/js\/?/i.test(robots), 'robots.txt must not block /js/');
  assert.ok(!/Disallow:\s*\/assets\/?/i.test(robots), 'robots.txt must not block /assets/');

  // sitemap.xml
  const sitemapPath = path.join(distDir, 'sitemap.xml');
  assert.ok(fs.existsSync(sitemapPath), 'Missing dist/web/sitemap.xml');
  const sitemap = fs.readFileSync(sitemapPath, 'utf8');
  assert.ok(sitemap.includes('<loc>https://pentool.codingxiaoheng.me/</loc>'), 'sitemap.xml missing canonical loc');

  // site.webmanifest
  const manifestPath = path.join(distDir, 'site.webmanifest');
  assert.ok(fs.existsSync(manifestPath), 'Missing dist/web/site.webmanifest');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  assert.ok(Array.isArray(manifest.icons) && manifest.icons.length >= 2, 'manifest must declare icons');

  // Static icons and social card
  for (const name of [
    'favicon.ico',
    'favicon-48x48.png',
    'apple-touch-icon.png',
    'icon-192.png',
    'icon-512.png',
    'og-image.png',
  ]) {
    const p = path.join(distDir, name);
    assert.ok(fs.existsSync(p) && fs.statSync(p).size > 0, `Missing or empty dist/web/${name}`);
  }

  // Pre-compressed gzip sidecars
  for (const rel of [
    'index.html.gz',
    'styles.css.gz',
    'assets/pen_web_wasm.wasm.gz',
    'profiles/index.json.gz',
  ]) {
    const p = path.join(distDir, rel);
    assert.ok(fs.existsSync(p) && fs.statSync(p).size > 0, `Missing or empty dist/web/${rel}`);
  }

  // index.html SEO tags, visible docs, and JSON-LD validation
  const html = fs.readFileSync(path.join(distDir, 'index.html'), 'utf8');
  assert.ok(html.includes('<link rel="canonical" href="https://pentool.codingxiaoheng.me/">'), 'missing canonical link');
  assert.ok(html.includes('property="og:title"'), 'missing og:title');
  assert.ok(html.includes('property="og:image"'), 'missing og:image');
  assert.ok(html.includes('name="twitter:card"'), 'missing twitter:card');
  assert.match(html, /href="\.\/styles\.css\?v=[0-9a-f]{8}"/, 'styles.css should have 8-hex cache-busting query');
  assert.ok(!html.includes('__APP_VERSION__'), 'index.html must not leave __APP_VERSION__ placeholder');

  for (const kw of ['RK3566', 'RK3562', 'X7 Pro', 'P5', 'X3S', 'P6', 'X6 Pro']) {
    assert.ok(html.includes(kw), `index.html missing supported device keyword: ${kw}`);
  }

  const ldMatch = html.match(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/);
  assert.ok(ldMatch, 'missing JSON-LD script block');
  const ld = JSON.parse(ldMatch[1]);
  assert.ok(Array.isArray(ld['@graph']), 'JSON-LD must contain @graph array');
  const types = new Set(ld['@graph'].map((n) => n['@type']));
  assert.ok(types.has('WebSite'), 'JSON-LD missing WebSite');
  const webApp = ld['@graph'].find((n) => n['@type'] === 'WebApplication');
  assert.ok(webApp, 'JSON-LD missing WebApplication');
  assert.ok(webApp.softwareVersion && !webApp.softwareVersion.includes('__APP_VERSION__'), 'invalid softwareVersion');
  const faq = ld['@graph'].find((n) => n['@type'] === 'FAQPage');
  assert.ok(faq && Array.isArray(faq.mainEntity) && faq.mainEntity.length >= 5, 'JSON-LD FAQPage must have >= 5 items');
});
