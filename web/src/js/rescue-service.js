import {
  USB_FILTERS,
  WebUsbHandle,
  describeUsbDevice,
  translateUsbError,
} from './usb-transport.js';
import { readChipInfo, resetToMaskrom, maskromDownload } from './protocols/rockusb.js';
import { getvar as fastbootGetvar, bootImage as fastbootBootImage } from './protocols/fastboot.js';
import { AdbClient, getOrCreateAdbSigner, shellQuote } from './protocols/adb.js';
import { MtpClient, STORAGE_PARTS_ID, STORAGE_BACKUP_ID, ROOT_PARENT } from './protocols/mtp.js';
import { buildAdbBackupCatalog } from './backup-layout.js';
import { saveStreamToDisk, saveBatchToDirectory, formatBytes } from './file-saver.js';

const ASSET_CACHE_NAME = 'pentoolbox-assets-v1';
const textDecoder = new TextDecoder('utf-8');
const textEncoder = new TextEncoder();
let uploadSeq = 1;

function parseMiniappJson(rawOut, label) {
  const trimmed = String(rawOut || '').trim();
  if (!trimmed) throw new Error(`${label} 返回空响应`);
  let val = null;
  try {
    val = JSON.parse(trimmed);
  } catch {
    const lines = trimmed.split(/\r?\n/);
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i].trim();
      if (!line) continue;
      try {
        val = JSON.parse(line);
        break;
      } catch {
        // continue
      }
    }
  }
  if (!val || typeof val !== 'object') {
    throw new Error(`${label} 返回了无效 JSON`);
  }
  if (val.ret !== 0) {
    throw new Error(val.message || `${label} 执行失败 (ret=${val.ret})`);
  }
  return val;
}

function joinPosix(base, name) {
  if (!base || base === '/') return `/${name}`;
  return `${base.replace(/\/+$/, '')}/${name}`;
}

export class RescueService {
  constructor(wasm) {
    this.wasm = wasm;
    this.profiles = [];
    this.customProfiles = new Map(); // id -> { profile, assets: Map<rel, Uint8Array> }
    this.activeUsb = null; // described device
    this.handle = null; // WebUsbHandle
    this.adb = null; // AdbClient
    this.mtp = null; // MtpClient (null if OS claimed interface 0)
    this.rescueState = null; // parsed /run/rescue_device.json
    this.dataTransport = 'none'; // 'mtp' | 'adb' | 'none'
    this._bootContext = {
      profileId: null,
      triggeredStockAdb: false,
      triggeredLoader: false,
      uploadedMaskrom: false,
      bootedFastboot: false,
      awaitingStage: null,
    };
  }

  async loadProfiles() {
    const resp = await fetch('./profiles/index.json', { cache: 'no-cache' });
    if (!resp.ok) {
      throw new Error(`加载机型 Profile 列表失败: HTTP ${resp.status}`);
    }
    const idx = await resp.json();
    this.profiles = Array.isArray(idx.profiles) ? idx.profiles : [];
    return this.getAllProfiles();
  }

  getAllProfiles() {
    const customList = Array.from(this.customProfiles.values()).map((c) => c.profile);
    const merged = [...this.profiles];
    for (const cp of customList) {
      const i = merged.findIndex((p) => p.id === cp.id);
      if (i >= 0) merged[i] = cp;
      else merged.push(cp);
    }
    merged.sort((a, b) => a.id.localeCompare(b.id));
    return merged;
  }

  getProfileById(id) {
    if (!id) return null;
    if (this.customProfiles.has(id)) return this.customProfiles.get(id).profile;
    return this.profiles.find((p) => p.id === id) || null;
  }

  matchProfile(described, chipInfo = null) {
    const all = this.getAllProfiles();
    if (chipInfo) {
      const up = chipInfo.toUpperCase();
      const byChip = all.find(
        (p) => !p.extends && Array.isArray(p.chip_info_tokens) && p.chip_info_tokens.some((t) => up.includes(t.toUpperCase()))
      );
      if (byChip) return byChip;
    }
    if (described) {
      const pidHex = `0x${described.pid.toString(16).padStart(4, '0')}`;
      const byPid = all.find(
        (p) => !p.extends && Array.isArray(p.maskrom_pids) && p.maskrom_pids.some((m) => m.toLowerCase() === pidHex)
      );
      if (byPid) return byPid;
    }
    return null;
  }

  async importProfileZipFile(file) {
    const bytes = new Uint8Array(await file.arrayBuffer());
    const info = this.wasm.inspectProfileZip(bytes);
    const raw = info.profile;
    const base = raw.extends ? this.getProfileById(raw.extends) : null;
    const assets = new Map();
    const resolvedAssets = { ...(base && base.assets ? base.assets : {}) };

    for (const key of ['usb471', 'usb472', 'rescue_itb']) {
      const rel = raw[key] || (base ? base[key] : null);
      if (rel && info.entries.includes(rel)) {
        const entryBytes = this.wasm.extractZipEntry(bytes, `${info.prefix}${rel}`);
        assets.set(rel, entryBytes);
        resolvedAssets[key] = { customLocal: true, rel, size: entryBytes.byteLength };
      }
    }

    const profile = {
      id: raw.id,
      display_name: raw.display_name,
      soc: raw.soc,
      extends: raw.extends || null,
      maskrom_pids: raw.maskrom_pids && raw.maskrom_pids.length ? raw.maskrom_pids : (base ? base.maskrom_pids : []),
      chip_info_tokens: raw.chip_info_tokens && raw.chip_info_tokens.length ? raw.chip_info_tokens : (base ? base.chip_info_tokens : []),
      board_compatibles: raw.board_compatibles || [],
      usb471: raw.usb471 || (base ? base.usb471 : null),
      usb472: raw.usb472 || (base ? base.usb472 : null),
      rescue_itb: raw.rescue_itb || (base ? base.rescue_itb : null),
      notes: raw.notes || null,
      assets: resolvedAssets,
      isCustom: true,
    };

    this.customProfiles.set(profile.id, { profile, assets });
    return profile;
  }

  async fetchProfileAsset(profile, kind, onProgress) {
    const customEntry = this.customProfiles.get(profile.id);
    const meta = profile.assets && profile.assets[kind];
    if (customEntry && meta && meta.customLocal && customEntry.assets.has(meta.rel)) {
      return customEntry.assets.get(meta.rel);
    }
    if (!meta || !meta.url) {
      // Fallback to base profile if extends is present
      if (profile.extends) {
        const base = this.getProfileById(profile.extends);
        if (base) return this.fetchProfileAsset(base, kind, onProgress);
      }
      throw new Error(`Profile ${profile.id} 缺少资源 ${kind}`);
    }

    const url = new URL(meta.url, window.location.href).href;
    const expectedSha = (meta.sha256 || '').toLowerCase();

    let cache = null;
    if (typeof caches !== 'undefined') {
      try {
        cache = await caches.open(ASSET_CACHE_NAME);
        const cached = await cache.match(url);
        if (cached) {
          const buf = new Uint8Array(await cached.arrayBuffer());
          if (!expectedSha || this.wasm.sha256Hex(buf) === expectedSha) {
            if (onProgress) onProgress(buf.byteLength, buf.byteLength, true);
            return buf;
          }
          await cache.delete(url);
        }
      } catch {
        cache = null;
      }
    }

    const resp = await fetch(url);
    if (!resp.ok) {
      throw new Error(`下载 ${meta.url} 失败: HTTP ${resp.status}`);
    }
    const total = Number(resp.headers.get('content-length') || meta.size || 0);
    let bytes;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let received = 0;
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        received += value.byteLength;
        if (onProgress) onProgress(received, total || received, false);
      }
      bytes = new Uint8Array(received);
      let off = 0;
      for (const c of chunks) {
        bytes.set(c, off);
        off += c.byteLength;
      }
    } else {
      bytes = new Uint8Array(await resp.arrayBuffer());
      if (onProgress) onProgress(bytes.byteLength, bytes.byteLength, false);
    }

    if (expectedSha) {
      const actual = this.wasm.sha256Hex(bytes);
      if (actual !== expectedSha) {
        throw new Error(`资源校验失败 (${meta.url}): SHA-256 不匹配`);
      }
    }

    if (cache) {
      try {
        await cache.put(url, new Response(bytes, { headers: { 'Content-Type': 'application/octet-stream' } }));
      } catch {
        // ignore cache quota errors
      }
    }
    return bytes;
  }

  async _detachCurrentHandle() {
    this.adb = null;
    this.mtp = null;
    this.rescueState = null;
    this.dataTransport = 'none';
    if (this.handle) {
      await this.handle.close();
      this.handle = null;
    }
  }

  async scanAuthorizedDevices() {
    if (!navigator.usb || typeof navigator.usb.getDevices !== 'function') return [];
    const devs = await navigator.usb.getDevices();
    const described = devs.map((d) => describeUsbDevice(d)).filter(Boolean);
    const rank = { Maskrom: 0, Fastboot: 1, Loader: 2, RescueMtpAdb: 3, StockAdb: 4 };
    described.sort((a, b) => (rank[a.mode] ?? 9) - (rank[b.mode] ?? 9));
    return described;
  }

  /**
   * Must be called synchronously from a user gesture (click handler) with no preceding await!
   */
  async requestDeviceInteractive() {
    if (!navigator.usb) {
      throw new Error('当前浏览器不支持 WebUSB');
    }
    try {
      const dev = await navigator.usb.requestDevice({ filters: USB_FILTERS });
      const desc = describeUsbDevice(dev);
      if (!desc) {
        throw new Error(`不支持的 USB 设备 ${dev.vendorId.toString(16)}:${dev.productId.toString(16)}`);
      }
      await this.attachDevice(desc);
      return desc;
    } catch (err) {
      throw new Error(translateUsbError(err));
    }
  }

  async attachDevice(described) {
    if (this.activeUsb && this.activeUsb.usbDevice === described.usbDevice && this.handle && this.handle.usbDevice.opened) {
      this.activeUsb = described;
      return described;
    }
    await this._detachCurrentHandle();
    const handle = new WebUsbHandle(described.usbDevice);
    await handle.open();
    this.activeUsb = described;
    this.handle = handle;

    if (described.mode === 'RescueMtpAdb') {
      await this._initRescueSession();
    }
    return described;
  }

  async _initRescueSession() {
    const adb = new AdbClient(this.handle);
    await adb.connect(null);
    this.adb = adb;

    // Probe /run/rescue_device.json over ADB (always works on Windows/macOS/Linux)
    try {
      const raw = await adb.shell('cat /run/rescue_device.json 2>/dev/null');
      const trimmed = raw.trim();
      if (trimmed.startsWith('{')) {
        this.rescueState = JSON.parse(trimmed);
      }
    } catch {
      this.rescueState = null;
    }

    // Try claiming MTP Interface 0 for direct MTP access; if OS holds it, transparently fall back to ADB.
    try {
      const mtp = new MtpClient(this.handle);
      await mtp.connect();
      this.mtp = mtp;
      this.dataTransport = 'mtp';
    } catch {
      this.mtp = null;
      this.dataTransport = 'adb';
    }
  }

  resetBootContext(explicitProfileId = null) {
    this._bootContext = {
      profileId: explicitProfileId || null,
      triggeredStockAdb: false,
      triggeredLoader: false,
      uploadedMaskrom: false,
      bootedFastboot: false,
      awaitingStage: null,
    };
  }

  async _waitForNextAuthorized(expectedModes, timeoutMs = 4500) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const list = await this.scanAuthorizedDevices();
      const hit = list.find((d) => expectedModes.includes(d.mode));
      if (hit) return hit;
      await new Promise((r) => setTimeout(r, 350));
    }
    return null;
  }

  /**
   * Drives the boot state machine from whichever stage is currently connected.
   * Returns `{ status: 'ready', profile }` or `{ status: 'need_auth', nextStageLabel, expectedModes, percent }`.
   */
  async advanceBoot({ explicitProfileId = null, fresh = false, onProgress = () => {} } = {}) {
    if (fresh) {
      this.resetBootContext(explicitProfileId);
    } else if (explicitProfileId && !this._bootContext.profileId) {
      this._bootContext.profileId = explicitProfileId;
    }

    const ctx = this._bootContext;

    while (true) {
      // Pick active or authorized device
      let dev = this.activeUsb;
      if (!dev || !this.handle || !this.handle.usbDevice.opened) {
        const list = await this.scanAuthorizedDevices();
        dev = list[0] || null;
        if (dev) {
          await this.attachDevice(dev);
        }
      }

      if (!dev) {
        let nextStageLabel = '词典笔设备（Loader / Maskrom / Fastboot / 救援模式）';
        let expectedModes = ['Maskrom', 'Loader', 'Fastboot', 'RescueMtpAdb', 'StockAdb'];
        let percent = 5;
        if (ctx.bootedFastboot) {
          nextStageLabel = '内存救援系统 (2207:0019)';
          expectedModes = ['RescueMtpAdb'];
          percent = 94;
        } else if (ctx.uploadedMaskrom) {
          nextStageLabel = 'RAM Fastboot (2207:0006)';
          expectedModes = ['Fastboot', 'RescueMtpAdb'];
          percent = 64;
        } else if (ctx.triggeredLoader) {
          nextStageLabel = 'BootROM Maskrom (2207:350a / 350d)';
          expectedModes = ['Maskrom'];
          percent = 28;
        } else if (ctx.triggeredStockAdb) {
          nextStageLabel = 'Rockusb Loader';
          expectedModes = ['Loader', 'Maskrom'];
          percent = 16;
        }
        ctx.awaitingStage = nextStageLabel;
        return { status: 'need_auth', nextStageLabel, expectedModes, percent };
      }

      if (dev.mode === 'RescueMtpAdb') {
        if (!this.adb || !this.adb.connected) {
          await this._initRescueSession();
        }
        const prof = this.getProfileById(ctx.profileId) || this.matchProfile(dev, null) || this.profiles[0] || null;
        onProgress(100, `内存救援模式已就绪 (${dev.vidPidHex}, 通道: ${this.dataTransport.toUpperCase()})`);
        ctx.awaitingStage = null;
        return { status: 'ready', profile: prof };
      }

      if (dev.mode === 'StockAdb' && ctx.bootedFastboot) {
        throw new Error('设备未进入救援模式，已重启回原系统');
      }
      if (dev.mode === 'Loader' && ctx.bootedFastboot) {
        throw new Error('设备未进入救援模式，已重启回 Rockusb Loader');
      }

      if (dev.mode === 'StockAdb' && !ctx.triggeredStockAdb) {
        ctx.triggeredStockAdb = true;
        onProgress(12, `检测到系统态 ADB (${dev.vidPidHex})，正在发送 reboot:loader...`);
        const adb = new AdbClient(this.handle);
        const signer = await getOrCreateAdbSigner();
        await adb.connect(signer);
        await adb.reboot('loader');
        await this._detachCurrentHandle();
        this.activeUsb = null;
        onProgress(18, '已发送重启至 Loader 指令，等待 USB 重新枚举...');
        await new Promise((r) => setTimeout(r, 1200));
        const next = await this._waitForNextAuthorized(['Loader', 'Maskrom'], 4000);
        if (next) {
          await this.attachDevice(next);
          continue;
        }
        return { status: 'need_auth', nextStageLabel: 'Rockusb Loader', expectedModes: ['Loader', 'Maskrom'], percent: 18 };
      }

      if (dev.mode === 'Loader' && !ctx.triggeredLoader) {
        ctx.triggeredLoader = true;
        let chipInfo = null;
        try {
          chipInfo = await readChipInfo(this.handle);
        } catch {
          chipInfo = null;
        }
        if (!ctx.profileId) {
          const m = this.matchProfile(dev, chipInfo);
          if (m) ctx.profileId = m.id;
        }
        onProgress(24, `Rockusb Loader 已连接 (chip=${chipInfo || 'unknown'})，正在切入 Maskrom...`);
        await resetToMaskrom(this.handle);
        await this._detachCurrentHandle();
        this.activeUsb = null;
        onProgress(28, '已切入 Maskrom，等待 USB 重新枚举...');
        await new Promise((r) => setTimeout(r, 1200));
        const next = await this._waitForNextAuthorized(['Maskrom'], 4000);
        if (next) {
          await this.attachDevice(next);
          continue;
        }
        return { status: 'need_auth', nextStageLabel: 'BootROM Maskrom (2207:350a / 350d)', expectedModes: ['Maskrom'], percent: 28 };
      }

      if (dev.mode === 'Maskrom' && !ctx.uploadedMaskrom) {
        const prof = this.getProfileById(ctx.profileId) || this.matchProfile(dev, null);
        if (!prof) {
          throw new Error(`未找到匹配 Maskrom 设备 ${dev.vidPidHex} 的机型 Profile`);
        }
        ctx.profileId = prof.id;

        onProgress(32, `正在准备 ${prof.display_name} 的 DDR 与 U-Boot 载荷...`);
        const usb471 = await this.fetchProfileAsset(prof, 'usb471', (got, total, fromCache) => {
          if (!fromCache) onProgress(33, `下载 usb471.bin: ${formatBytes(got)} / ${formatBytes(total)}`);
        });
        const usb472 = await this.fetchProfileAsset(prof, 'usb472', (got, total, fromCache) => {
          if (!fromCache) onProgress(38, `下载 usb472.bin: ${formatBytes(got)} / ${formatBytes(total)}`);
        });

        onProgress(40, `Maskrom ${dev.vidPidHex} -> 上传 0x0471 DDR (${formatBytes(usb471.byteLength)}) [${prof.id}]...`);
        await maskromDownload(this.handle, 0x0471, usb471, this.wasm);
        await new Promise((r) => setTimeout(r, 1000));

        onProgress(50, `上传 0x0472 RAM U-Boot (${formatBytes(usb472.byteLength)})...`);
        await maskromDownload(this.handle, 0x0472, usb472, this.wasm, (sent, total) => {
          const pct = 50 + Math.floor((sent / Math.max(1, total)) * 10);
          onProgress(pct, `上传 0x0472 RAM U-Boot: ${formatBytes(sent)} / ${formatBytes(total)}`);
        });
        ctx.uploadedMaskrom = true;
        await this._detachCurrentHandle();
        this.activeUsb = null;
        onProgress(62, 'RAM U-Boot 已启动，等待 Fastboot 设备枚举...');
        await new Promise((r) => setTimeout(r, 1200));
        const next = await this._waitForNextAuthorized(['Fastboot', 'RescueMtpAdb'], 5000);
        if (next) {
          await this.attachDevice(next);
          continue;
        }
        return { status: 'need_auth', nextStageLabel: 'RAM Fastboot (2207:0006)', expectedModes: ['Fastboot', 'RescueMtpAdb'], percent: 62 };
      }

      if (dev.mode === 'Fastboot' && !ctx.bootedFastboot) {
        let prof = this.getProfileById(ctx.profileId);
        if (!prof) {
          let fbProd = null;
          try {
            fbProd = await fastbootGetvar(this.handle, 'product');
          } catch {
            fbProd = null;
          }
          prof = this.matchProfile(dev, fbProd) || this.getProfileById('generic-rk3566') || this.profiles[0];
        }
        if (!prof) {
          throw new Error('没有可用的 rescue.itb 机型 Profile');
        }
        ctx.profileId = prof.id;

        onProgress(66, `正在获取 rescue.itb [${prof.id}]...`);
        const itb = await this.fetchProfileAsset(prof, 'rescue_itb', (got, total, fromCache) => {
          if (!fromCache) {
            const pct = 66 + Math.floor((got / Math.max(1, total)) * 6);
            onProgress(pct, `下载 rescue.itb: ${formatBytes(got)} / ${formatBytes(total)}`);
          }
        });

        onProgress(73, `Fastboot 就绪 (${dev.vidPidHex}) -> 推送 rescue.itb (${formatBytes(itb.byteLength)})...`);
        await fastbootBootImage(this.handle, itb, (sent, total) => {
          const pct = 73 + Math.floor((sent / Math.max(1, total)) * 17);
          onProgress(pct, `Fastboot 推送 rescue.itb: ${formatBytes(sent)} / ${formatBytes(total)}`);
        });
        ctx.bootedFastboot = true;
        await this._detachCurrentHandle();
        this.activeUsb = null;
        onProgress(92, '救援内核已在内存中启动，等待 MTP+ADB (2207:0019) 就绪...');
        await new Promise((r) => setTimeout(r, 1500));
        const next = await this._waitForNextAuthorized(['RescueMtpAdb'], 12000);
        if (next) {
          await this.attachDevice(next);
          continue;
        }
        return { status: 'need_auth', nextStageLabel: '内存救援系统 (2207:0019)', expectedModes: ['RescueMtpAdb'], percent: 94 };
      }

      throw new Error(`当前设备状态 (${dev.mode}) 无法自动推进，请重新连接或刷新状态`);
    }
  }

  _requireAdb() {
    if (!this.adb || !this.adb.connected) {
      throw new Error('尚未进入内存救援模式 (2207:0019)');
    }
    return this.adb;
  }

  // ---- Rescue Quick Controls ----

  async getSlotInfo() {
    return this._requireAdb().shell('rescue-ctl slot-info');
  }

  async switchSlot(target) {
    return this._requireAdb().shell(`rescue-ctl switch-slot ${shellQuote(target)}`);
  }

  async remountAll(mode) {
    return this._requireAdb().shell(`rescue-ctl remount ${shellQuote(mode)} all`);
  }

  async rebootDevice(mode = 'normal') {
    const adb = this._requireAdb();
    try {
      await adb.shell(`rescue-ctl reboot ${shellQuote(mode)}`, { timeoutMs: 4000 });
    } catch {
      // Device resets immediately
    }
    await this._detachCurrentHandle();
    this.activeUsb = null;
  }

  // ---- App Manager (Always ADB + miniapp_cli) ----

  async listInstalledApps({ includeIcons = true, includeHidden = false } = {}) {
    const adb = this._requireAdb();
    let cmd = 'miniapp_cli list --json';
    if (includeIcons) cmd += ' --include-icons';
    if (includeHidden) cmd += ' --include-hidden';
    const out = await adb.shell(cmd);
    return parseMiniappJson(out, 'miniapp_cli list');
  }

  async installAmrFile(file, { forceArch = false, onProgress = null } = {}) {
    const adb = this._requireAdb();
    const raw = new Uint8Array(await file.arrayBuffer());
    const preview = this.wasm.inspectAmrBytes(raw);
    if (preview.blacklisted) {
      throw new Error(preview.blacklistReason || `付费应用 ${preview.appid} 命中内置黑名单，禁止安装`);
    }
    if (preview.coreProtected) {
      throw new Error(preview.coreProtectedReason || `核心系统应用 ${preview.appid} 受保护，禁止覆盖安装`);
    }

    const pickDirCmd =
      'for d in /mnt/rescue_root/userdisk /mnt/rescue_root/userdata /tmp; do if [ -d "$d" ] && mkdir -p "$d/.pentoolbox_tmp" 2>/dev/null && [ -w "$d/.pentoolbox_tmp" ]; then printf \'%s\\n\' "$d/.pentoolbox_tmp"; exit 0; fi; done; rescue-ctl remount rw all >/dev/null 2>&1 || true; for d in /mnt/rescue_root/userdisk /mnt/rescue_root/userdata /tmp; do if [ -d "$d" ] && mkdir -p "$d/.pentoolbox_tmp" 2>/dev/null && [ -w "$d/.pentoolbox_tmp" ]; then printf \'%s\\n\' "$d/.pentoolbox_tmp"; exit 0; fi; done; exit 1';
    const stageDir = (await adb.shell(pickDirCmd)).trim();
    if (!stageDir.startsWith('/')) {
      throw new Error('救援设备上未找到可写临时目录');
    }
    const remotePath = `${stageDir}/web_upload_${Date.now()}_${uploadSeq++}.amr`;
    await adb.syncPush(remotePath, raw, 0o644, onProgress);

    const forceFlag = forceArch ? ' --force-arch' : '';
    const installCmd = `miniapp_cli install --json${forceFlag} ${shellQuote(remotePath)}; rc=$?; rm -f ${shellQuote(remotePath)}; exit $rc`;
    const out = await adb.shell(installCmd, { timeoutMs: 120000 });
    return parseMiniappJson(out, 'offline install');
  }

  async uninstallApp(appid, purgeData = false) {
    const adb = this._requireAdb();
    const flag = purgeData ? ' --purge-data' : '';
    const out = await adb.shell(`miniapp_cli uninstall --json${flag} ${shellQuote(appid)}`);
    return parseMiniappJson(out, 'offline uninstall');
  }

  async setDesktopVisibility(appid, show) {
    const adb = this._requireAdb();
    const out = await adb.shell(`miniapp_cli set-desktop --json ${shellQuote(appid)} ${show ? 'on' : 'off'}`);
    return parseMiniappJson(out, 'set-desktop');
  }

  // ---- Backup & Logs (MTP preferred, transparent ADB fallback) ----

  async listBackupCatalog() {
    this._requireAdb();
    if (this.mtp) {
      try {
        const rootEntries = await this.mtp.listChildren(STORAGE_BACKUP_ID, ROOT_PARENT);
        const wholeImages = [];
        const logs = [];
        const partImages = [];
        for (const item of rootEntries) {
          if (!item.isDir) {
            if (item.name.endsWith('.img')) wholeImages.push(item);
            else logs.push(item);
          } else if (item.name === '00_Device_Logs') {
            const kids = await this.mtp.listChildren(STORAGE_BACKUP_ID, item.handle);
            for (const k of kids) {
              if (!k.isDir) logs.push({ ...k, fullPath: `00_Device_Logs/${k.name}` });
            }
          } else if (item.name === 'Partitions') {
            const kids = await this.mtp.listChildren(STORAGE_BACKUP_ID, item.handle);
            for (const k of kids) {
              if (!k.isDir) partImages.push({ ...k, fullPath: `Partitions/${k.name}` });
            }
          }
        }
        return { logs, wholeImages, partImages, transport: 'MTP' };
      } catch {
        this.mtp = null;
        this.dataTransport = 'adb';
      }
    }

    if (!this.rescueState) {
      const raw = await this.adb.shell('cat /run/rescue_device.json 2>/dev/null');
      if (raw.trim().startsWith('{')) {
        this.rescueState = JSON.parse(raw.trim());
      }
    }
    let logFiles = [];
    try {
      logFiles = await this.adb.syncList('/run/device_logs');
    } catch {
      logFiles = [];
    }
    return buildAdbBackupCatalog(this.rescueState, logFiles);
  }

  async _streamEntryChunks(item, onChunk, signal) {
    if (item.source === 'adb-virtual' && item.virtualBytes) {
      await onChunk(item.virtualBytes);
      return item.virtualBytes.byteLength;
    }
    if (item.source === 'mtp' && this.mtp) {
      return this.mtp.pullObjectStreaming(item.handle, item.size, onChunk, signal);
    }
    if (item.isBlock && item.devPath) {
      return this.adb.pullBlockSlice(item.devPath, item.size, onChunk, signal);
    }
    if (item.remotePath) {
      return this.adb.syncPull(item.remotePath, onChunk, signal);
    }
    throw new Error(`无法导出条目: ${item.name}`);
  }

  async exportBackupItem(item, { onProgress, signal } = {}) {
    const startMs = Date.now();
    return saveStreamToDisk({
      suggestedName: item.name,
      totalSize: item.size || 0,
      produce: async (writeChunk) => {
        const hasher = this.wasm.createSha256();
        let transferred = 0;
        let lastEmit = 0;
        try {
          await this._streamEntryChunks(
            item,
            async (chunk) => {
              hasher.update(chunk);
              await writeChunk(chunk);
              transferred += chunk.byteLength;
              const now = Date.now();
              if (onProgress && (now - lastEmit >= 120 || transferred >= (item.size || 0))) {
                lastEmit = now;
                const elapsed = Math.max(0.001, (now - startMs) / 1000);
                onProgress(transferred, item.size || transferred, Math.floor(transferred / elapsed));
              }
            },
            signal
          );
          const sha256 = hasher.finalize();
          return { bytes: transferred, sha256 };
        } catch (err) {
          hasher.drop();
          throw err;
        }
      },
    });
  }

  async exportBackupBatch(items, { onProgress, signal } = {}) {
    return saveBatchToDirectory({
      items,
      produceItem: async (item, writeChunk) => {
        const startMs = Date.now();
        const hasher = this.wasm.createSha256();
        let transferred = 0;
        let lastEmit = 0;
        try {
          await this._streamEntryChunks(
            item,
            async (chunk) => {
              hasher.update(chunk);
              await writeChunk(chunk);
              transferred += chunk.byteLength;
              const now = Date.now();
              if (onProgress && (now - lastEmit >= 120 || transferred >= (item.size || 0))) {
                lastEmit = now;
                const elapsed = Math.max(0.001, (now - startMs) / 1000);
                onProgress(item.name, transferred, item.size || transferred, Math.floor(transferred / elapsed));
              }
            },
            signal
          );
          const sha256 = hasher.finalize();
          return { bytes: transferred, sha256 };
        } catch (err) {
          hasher.drop();
          throw err;
        }
      },
    });
  }

  async readTextItem(item, maxBytes = 1024 * 1024) {
    if (item.source === 'adb-virtual' && item.virtualBytes) {
      return textDecoder.decode(item.virtualBytes.subarray(0, maxBytes));
    }
    const chunks = [];
    let got = 0;
    const ac = new AbortController();
    try {
      await this._streamEntryChunks(
        item,
        async (chunk) => {
          const remain = maxBytes - got;
          if (remain <= 0) {
            ac.abort();
            return;
          }
          const slice = chunk.length > remain ? chunk.subarray(0, remain) : chunk;
          chunks.push(slice.slice());
          got += slice.length;
          if (got >= maxBytes) ac.abort();
        },
        ac.signal
      );
    } catch (err) {
      if (!ac.signal.aborted) throw err;
    }
    const out = new Uint8Array(got);
    let off = 0;
    for (const c of chunks) {
      out.set(c, off);
      off += c.length;
    }
    return textDecoder.decode(out);
  }

  // ---- Partition File Explorer (MTP preferred, transparent ADB fallback) ----

  async listExplorerDir(node) {
    // node: { label, parentHandle, remotePath }
    this._requireAdb();
    if (this.mtp) {
      try {
        const list = await this.mtp.listChildren(STORAGE_PARTS_ID, node.parentHandle);
        list.sort((a, b) => (b.isDir - a.isDir) || a.name.localeCompare(b.name));
        return list.map((e) => ({
          ...e,
          remotePath: joinPosix(node.remotePath || '/mnt/rescue_root', e.name),
        }));
      } catch {
        this.mtp = null;
        this.dataTransport = 'adb';
      }
    }

    const remoteDir = node.remotePath || '/mnt/rescue_root';
    const rawList = await this.adb.syncList(remoteDir);
    // Determine RO/RW mounts from /proc/mounts once
    let roSet = new Set();
    try {
      const mounts = await this.adb.shell('cat /proc/mounts');
      for (const line of mounts.split('\n')) {
        const parts = line.trim().split(/\s+/);
        if (parts.length >= 4 && parts[1].startsWith('/mnt/rescue_root/')) {
          const opts = parts[3].split(',');
          if (opts.includes('ro')) roSet.add(parts[1]);
        }
      }
    } catch {
      roSet = new Set();
    }
    const isUnderRo = (fullPath) => {
      for (const mp of roSet) {
        if (fullPath === mp || fullPath.startsWith(`${mp}/`)) return true;
      }
      return false;
    };

    const items = rawList.map((e) => {
      const full = joinPosix(remoteDir, e.name);
      return {
        source: 'adb',
        handle: 0,
        storageId: STORAGE_PARTS_ID,
        parent: node.parentHandle,
        isDir: e.isDir,
        isSymlink: e.isSymlink,
        mode: e.mode,
        readOnly: isUnderRo(full),
        name: e.name,
        fullPath: full,
        remotePath: full,
        size: e.size,
      };
    });
    items.sort((a, b) => (b.isDir - a.isDir) || a.name.localeCompare(b.name));
    return items;
  }

  async writeExplorerText(entry, content) {
    const bytes = textEncoder.encode(content);
    if (entry.source === 'mtp' && this.mtp && entry.handle) {
      await this.mtp.editObjectBytes(entry.handle, bytes);
      return;
    }
    const adb = this._requireAdb();
    let mode = entry.mode ? entry.mode & 0o777 : 0o644;
    if (!entry.mode) {
      try {
        const st = await adb.syncStat(entry.remotePath);
        if (st.mode) mode = st.mode & 0o777;
      } catch {
        mode = 0o644;
      }
    }
    await adb.syncPush(entry.remotePath, bytes, mode);
  }

  async uploadExplorerFile(dirNode, file, onProgress, signal) {
    if (this.mtp && dirNode.parentHandle) {
      try {
        await this.mtp.uploadObject(STORAGE_PARTS_ID, dirNode.parentHandle, file.name, file, onProgress, signal);
        return;
      } catch {
        this.mtp = null;
        this.dataTransport = 'adb';
      }
    }
    const target = joinPosix(dirNode.remotePath || '/mnt/rescue_root', file.name);
    await this._requireAdb().syncPush(target, file, 0o644, onProgress, signal);
  }

  async mkdirExplorer(dirNode, dirName) {
    const clean = dirName.trim();
    if (!clean || clean.includes('/')) throw new Error('无效的文件夹名称');
    if (this.mtp && dirNode.parentHandle) {
      try {
        await this.mtp.mkdir(STORAGE_PARTS_ID, dirNode.parentHandle, clean);
        return;
      } catch {
        this.mtp = null;
        this.dataTransport = 'adb';
      }
    }
    const target = joinPosix(dirNode.remotePath, clean);
    await this._requireAdb().shell(`mkdir -p ${shellQuote(target)}`);
  }

  async renameExplorer(entry, newName) {
    const clean = newName.trim();
    if (!clean || clean.includes('/')) throw new Error('无效的新名称');
    if (entry.source === 'mtp' && this.mtp && entry.handle) {
      await this.mtp.renameObject(entry.handle, clean);
      return;
    }
    const idx = entry.remotePath.lastIndexOf('/');
    const parent = idx > 0 ? entry.remotePath.slice(0, idx) : '/';
    const target = joinPosix(parent, clean);
    await this._requireAdb().shell(`mv ${shellQuote(entry.remotePath)} ${shellQuote(target)}`);
  }

  async deleteExplorer(entry) {
    if (entry.source === 'mtp' && this.mtp && entry.handle) {
      await this.mtp.deleteObject(entry.handle);
      return;
    }
    await this._requireAdb().shell(`rm -rf ${shellQuote(entry.remotePath)}`);
  }

  // ---- Root Terminal ----

  async execTerminalCommand(cwd, command) {
    const adb = this._requireAdb();
    const wrapped = `cd ${shellQuote(cwd || '/')} 2>/dev/null || cd /; ${command}; printf '\\n__RK_CWD__:%s\\n' "$(pwd)"`;
    const resp = await adb.shell(wrapped, { timeoutMs: 60000 });
    const idx = resp.lastIndexOf('__RK_CWD__:');
    if (idx >= 0) {
      const body = resp.slice(0, idx).replace(/\r?\n$/, '');
      const nextCwd = resp.slice(idx + '__RK_CWD__:'.length).trim() || cwd;
      return { output: body, cwd: nextCwd };
    }
    return { output: resp, cwd };
  }
}
