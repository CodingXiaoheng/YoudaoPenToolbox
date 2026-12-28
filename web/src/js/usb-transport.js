export const ROCKCHIP_VID = 0x2207;
export const GOOGLE_VID = 0x18d1;

export const USB_FILTERS = [
  { vendorId: ROCKCHIP_VID },
  { vendorId: GOOGLE_VID, productId: 0x4d00 },
  { vendorId: GOOGLE_VID, productId: 0x4ee0 },
  { vendorId: GOOGLE_VID, classCode: 0xff, subclassCode: 0x42, protocolCode: 0x01 },
];

const RK_BOOT_PIDS = new Set([
  0x350a, 0x350d, 0x350b, 0x350e,
  0x330c, 0x320c, 0x320a, 0x310b, 0x310c,
  0x110c, 0x110b,
]);

export const MODE_LABELS = {
  Maskrom: 'BootROM Maskrom',
  Loader: 'Rockusb Loader',
  Fastboot: 'RAM Fastboot',
  RescueMtpAdb: '内存救援模式 (MTP+ADB)',
  StockAdb: '系统态 ADB',
};

export function detectEnvironment() {
  const ua = typeof navigator !== 'undefined' ? (navigator.userAgent || '') : '';
  const platform = typeof navigator !== 'undefined' ? (navigator.platform || '') : '';
  const hasWebUsb = typeof navigator !== 'undefined' && Boolean(navigator.usb && typeof navigator.usb.requestDevice === 'function');
  const isIos = /iPad|iPhone|iPod/.test(ua) || (platform === 'MacIntel' && typeof navigator !== 'undefined' && navigator.maxTouchPoints > 1);
  const isInAppWebView = /MicroMessenger|QQ\/|Weibo|DingTalk|Feishu|ByteLocale|AlipayClient|wv\)/i.test(ua);
  const isAndroid = /Android/i.test(ua);
  const isWindows = /Windows/i.test(ua);
  const isMac = /Macintosh|Mac OS X/i.test(ua) && !isIos;
  const isLinux = /Linux/i.test(ua) && !isAndroid;
  const isSecure = typeof window !== 'undefined' ? window.isSecureContext : true;
  const hasSaveFilePicker = typeof window !== 'undefined' && typeof window.showSaveFilePicker === 'function';
  const hasDirectoryPicker = typeof window !== 'undefined' && typeof window.showDirectoryPicker === 'function';

  let osHint = 'desktop';
  if (isIos) osHint = 'ios';
  else if (isAndroid) osHint = 'android';
  else if (isWindows) osHint = 'windows';
  else if (isMac) osHint = 'macos';
  else if (isLinux) osHint = 'linux';

  return {
    hasWebUsb,
    isIos,
    isInAppWebView,
    isAndroid,
    isWindows,
    isMac,
    isLinux,
    isSecure,
    hasSaveFilePicker,
    hasDirectoryPicker,
    osHint,
  };
}

/**
 * Reconstructs the 16-bit USB descriptor `bcdUSB` value from a WebUSB USBDevice.
 * Rockchip Loader sets bit 0 (`usbVersionSubminor & 1`), e.g. 0x0201 / 0x0301,
 * whereas BootROM Maskrom uses 0x0200 / 0x0300.
 */
export function reconstructBcdUsb(dev) {
  const major = (dev.usbVersionMajor ?? 0) & 0xff;
  const minor = (dev.usbVersionMinor ?? 0) & 0x0f;
  const sub = (dev.usbVersionSubminor ?? 0) & 0x0f;
  return (major << 8) | (minor << 4) | sub;
}

export function extractInterfaces(dev) {
  const cfg = dev.configuration || (dev.configurations && dev.configurations[0]) || null;
  if (!cfg || !Array.isArray(cfg.interfaces)) {
    return [];
  }
  const out = [];
  for (const iface of cfg.interfaces) {
    const alt = iface.alternate || (iface.alternates && iface.alternates.find((a) => a.alternateSetting === 0)) || (iface.alternates && iface.alternates[0]);
    if (!alt) continue;
    let epIn = null;
    let epOut = null;
    let epInPacketSize = 512;
    let epOutPacketSize = 512;
    for (const ep of alt.endpoints || []) {
      if (ep.type !== 'bulk') continue;
      if (ep.direction === 'in' && epIn === null) {
        epIn = ep.endpointNumber;
        epInPacketSize = ep.packetSize || 512;
      } else if (ep.direction === 'out' && epOut === null) {
        epOut = ep.endpointNumber;
        epOutPacketSize = ep.packetSize || 512;
      }
    }
    out.push({
      ifaceNum: iface.interfaceNumber,
      altSetting: alt.alternateSetting ?? 0,
      class: alt.interfaceClass,
      subclass: alt.interfaceSubclass,
      protocol: alt.interfaceProtocol,
      epIn,
      epOut,
      epInPacketSize,
      epOutPacketSize,
    });
  }
  out.sort((a, b) => a.ifaceNum - b.ifaceNum);
  return out;
}

export function classifyUsbDevice(dev) {
  const vid = dev.vendorId;
  const pid = dev.productId;
  const bcdUsb = reconstructBcdUsb(dev);
  const interfaces = extractInterfaces(dev);

  const hasFastboot = interfaces.some((i) => i.class === 0xff && i.subclass === 0x42 && i.protocol === 0x03);
  if (
    hasFastboot ||
    (interfaces.length === 0 &&
      ((vid === ROCKCHIP_VID && pid === 0x0006) ||
        (vid === GOOGLE_VID && (pid === 0x4d00 || pid === 0x4ee0))))
  ) {
    return 'Fastboot';
  }

  const hasMtp = interfaces.some((i) => i.class === 0x06 && i.subclass === 0x01 && i.protocol === 0x01);
  const hasAdb = interfaces.some((i) => i.class === 0xff && i.subclass === 0x42 && i.protocol === 0x01);

  if (vid === ROCKCHIP_VID && hasMtp && hasAdb) {
    const mfg = dev.manufacturerName || '';
    const prod = dev.productName || '';
    if (mfg === 'Rockchip_Rescue' || prod.includes('Rescue')) {
      return 'RescueMtpAdb';
    }
    return 'StockAdb';
  }

  const hasRockusb = interfaces.some((i) => i.class === 0xff && i.subclass === 0x06 && i.protocol === 0x05);
  if (vid === ROCKCHIP_VID && (hasRockusb || RK_BOOT_PIDS.has(pid))) {
    return (bcdUsb & 0x0001) !== 0 ? 'Loader' : 'Maskrom';
  }

  if (hasAdb) {
    return 'StockAdb';
  }

  return null;
}

export function describeUsbDevice(dev) {
  const mode = classifyUsbDevice(dev);
  if (!mode) return null;
  const bcdUsb = reconstructBcdUsb(dev);
  return {
    usbDevice: dev,
    mode,
    modeLabel: MODE_LABELS[mode] || mode,
    vid: dev.vendorId,
    pid: dev.productId,
    vidPidHex: `${hex4(dev.vendorId)}:${hex4(dev.productId)}`,
    bcdUsb,
    bcdUsbHex: `0x${hex4(bcdUsb)}`,
    manufacturer: dev.manufacturerName || null,
    product: dev.productName || null,
    serial: dev.serialNumber || null,
    interfaces: extractInterfaces(dev),
  };
}

export function hex4(n) {
  return (n >>> 0).toString(16).padStart(4, '0');
}

export function translateUsbError(err) {
  const raw = err instanceof Error ? err.message : String(err);
  const name = err && err.name ? err.name : '';
  const lower = raw.toLowerCase();

  if (name === 'NotFoundError') {
    return '未选择 USB 设备';
  }
  if (name === 'SecurityError' || lower.includes('protected interface') || lower.includes('access denied')) {
    return `浏览器拒绝访问该 USB 接口 (${raw})。若在 Linux 下请配置 udev 规则；若在 Windows 下请使用 Zadig 将设备接口切换为 WinUSB。`;
  }
  if (lower.includes('unable to claim interface') || lower.includes('claiminterface') || lower.includes('already claimed')) {
    return `USB 接口被其他程序占用 (${raw})。请先关闭占用设备的应用（如终端中的 adb server、rkdeveloptool、Android Studio 或另一个工具箱网页标签），在 Windows 上若安装了官方 rockusb.sys 驱动请改用 WinUSB 或直接运行桌面版 pen-toolbox.exe。`;
  }
  if (lower.includes('failed to open') || lower.includes('invalid state') || lower.includes('open device')) {
    return `无法打开 USB 设备 (${raw})。Windows 若提示驱动不兼容，请用 Zadig 为该接口安装 WinUSB 驱动；Linux 请添加 2207 udev 规则并重新插拔。`;
  }
  if (lower.includes('transferin') || lower.includes('transferout') || lower.includes('disconnected') || lower.includes('was disconnected')) {
    return `USB 传输中断或设备已断开 (${raw})`;
  }
  return raw;
}

export class WebUsbHandle {
  constructor(usbDevice) {
    this.usbDevice = usbDevice;
    this.claimedInterfaces = new Set();
    this.interfaces = [];
  }

  async open() {
    try {
      if (!this.usbDevice.opened) {
        await this.usbDevice.open();
      }
      if (!this.usbDevice.configuration) {
        const firstCfg = (this.usbDevice.configurations && this.usbDevice.configurations[0]) || null;
        if (firstCfg) {
          await this.usbDevice.selectConfiguration(firstCfg.configurationValue);
        } else {
          await this.usbDevice.selectConfiguration(1);
        }
      }
      this.interfaces = extractInterfaces(this.usbDevice);
    } catch (err) {
      throw new Error(translateUsbError(err));
    }
  }

  findInterface(predicate) {
    return this.interfaces.find(predicate) || null;
  }

  async claimInterface(ifaceNum) {
    try {
      if (!this.claimedInterfaces.has(ifaceNum)) {
        await this.usbDevice.claimInterface(ifaceNum);
        this.claimedInterfaces.add(ifaceNum);
      }
      this.interfaces = extractInterfaces(this.usbDevice);
    } catch (err) {
      throw new Error(translateUsbError(err));
    }
  }

  async releaseInterface(ifaceNum) {
    if (!this.claimedInterfaces.has(ifaceNum)) return;
    try {
      await this.usbDevice.releaseInterface(ifaceNum);
    } catch {
      // ignore if device already reset/disconnected
    } finally {
      this.claimedInterfaces.delete(ifaceNum);
    }
  }

  endpoints(ifaceNum) {
    const iface = this.interfaces.find((i) => i.ifaceNum === ifaceNum);
    if (!iface || iface.epIn === null || iface.epOut === null) {
      return null;
    }
    return {
      epIn: iface.epIn,
      epOut: iface.epOut,
      epInPacketSize: iface.epInPacketSize || 512,
      epOutPacketSize: iface.epOutPacketSize || 512,
    };
  }

  async controlOutVendorDevice(request, value, index, data) {
    try {
      const payload = data instanceof Uint8Array ? data : new Uint8Array(data);
      const res = await this.usbDevice.controlTransferOut(
        {
          requestType: 'vendor',
          recipient: 'device',
          request,
          value,
          index,
        },
        payload
      );
      if (res.status !== 'ok') {
        throw new Error(`USB controlTransferOut status=${res.status}`);
      }
      return res.bytesWritten;
    } catch (err) {
      throw new Error(translateUsbError(err));
    }
  }

  async bulkWrite(epOut, data) {
    try {
      const payload = data instanceof Uint8Array ? data : new Uint8Array(data);
      const res = await this.usbDevice.transferOut(epOut, payload);
      if (res.status !== 'ok') {
        throw new Error(`USB transferOut status=${res.status}`);
      }
      return res.bytesWritten;
    } catch (err) {
      throw new Error(translateUsbError(err));
    }
  }

  async bulkRead(epIn, length) {
    try {
      const res = await this.usbDevice.transferIn(epIn, length);
      if (res.status !== 'ok') {
        throw new Error(`USB transferIn status=${res.status}`);
      }
      if (!res.data || res.data.byteLength === 0) {
        return new Uint8Array(0);
      }
      return new Uint8Array(res.data.buffer, res.data.byteOffset, res.data.byteLength);
    } catch (err) {
      throw new Error(translateUsbError(err));
    }
  }

  async close() {
    for (const num of Array.from(this.claimedInterfaces)) {
      await this.releaseInterface(num);
    }
    try {
      if (this.usbDevice.opened) {
        await this.usbDevice.close();
      }
    } catch {
      // ignore close errors after disconnect/reset
    }
  }
}

export function withTimeout(promise, ms, label = '操作') {
  let timer;
  const timeoutPromise = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${label}超时 (${ms}ms)`)), ms);
  });
  return Promise.race([promise, timeoutPromise]).finally(() => clearTimeout(timer));
}
