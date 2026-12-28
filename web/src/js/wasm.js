const textDecoder = new TextDecoder('utf-8');
const textEncoder = new TextEncoder();

export class PenWasm {
  constructor(instance) {
    this._exports = instance.exports;
    this._memory = this._exports.memory;
  }

  static async load(source = './assets/pen_web_wasm.wasm') {
    let instance;
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      const mod = await WebAssembly.instantiate(source, {});
      instance = mod.instance;
    } else if (typeof WebAssembly.instantiateStreaming === 'function') {
      const resp = await fetch(source);
      if (!resp.ok) {
        throw new Error(`加载 WASM 模块失败: HTTP ${resp.status}`);
      }
      try {
        const mod = await WebAssembly.instantiateStreaming(resp.clone(), {});
        instance = mod.instance;
      } catch {
        const buf = await resp.arrayBuffer();
        const mod = await WebAssembly.instantiate(buf, {});
        instance = mod.instance;
      }
    } else {
      const resp = await fetch(source);
      if (!resp.ok) {
        throw new Error(`加载 WASM 模块失败: HTTP ${resp.status}`);
      }
      const buf = await resp.arrayBuffer();
      const mod = await WebAssembly.instantiate(buf, {});
      instance = mod.instance;
    }
    return new PenWasm(instance);
  }

  _withBytes(bytes, fn) {
    const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    const len = view.byteLength;
    const ptr = this._exports.pen_wasm_alloc(len);
    if (!ptr && len > 0) {
      throw new Error('WASM 内存分配失败');
    }
    try {
      if (len > 0) {
        new Uint8Array(this._memory.buffer, ptr, len).set(view);
      }
      return fn(ptr, len);
    } finally {
      this._exports.pen_wasm_free(ptr, len);
    }
  }

  _readResultBytes() {
    const ptr = this._exports.pen_wasm_result_ptr();
    const len = this._exports.pen_wasm_result_len();
    if (!len) return new Uint8Array(0);
    return new Uint8Array(this._memory.buffer, ptr, len).slice();
  }

  _readResultJson() {
    const bytes = this._readResultBytes();
    const text = textDecoder.decode(bytes);
    const parsed = JSON.parse(text);
    if (!parsed.ok) {
      throw new Error(parsed.error || 'WASM 调用失败');
    }
    return parsed.data;
  }

  inspectAmrBytes(bytes) {
    this._withBytes(bytes, (ptr, len) => {
      this._exports.pen_wasm_inspect_amr(ptr, len);
    });
    return this._readResultJson();
  }

  listBlacklist() {
    this._exports.pen_wasm_list_blacklist();
    return this._readResultJson();
  }

  crc16Rk(bytes) {
    return this._withBytes(bytes, (ptr, len) => this._exports.pen_wasm_crc16_rk(ptr, len) >>> 0);
  }

  prepareMaskromPayload(bytes) {
    this._withBytes(bytes, (ptr, len) => {
      this._exports.pen_wasm_prepare_maskrom(ptr, len);
    });
    return this._readResultBytes();
  }

  inspectProfileZip(bytes) {
    this._withBytes(bytes, (ptr, len) => {
      this._exports.pen_wasm_inspect_profile_zip(ptr, len);
    });
    return this._readResultJson();
  }

  extractZipEntry(zipBytes, entryPath) {
    const entryBytes = textEncoder.encode(entryPath);
    const ok = this._withBytes(zipBytes, (zPtr, zLen) =>
      this._withBytes(entryBytes, (ePtr, eLen) =>
        this._exports.pen_wasm_extract_zip_entry(zPtr, zLen, ePtr, eLen)
      )
    );
    const res = this._readResultBytes();
    if (!ok) {
      throw new Error(textDecoder.decode(res) || `提取 ZIP 条目失败: ${entryPath}`);
    }
    return res;
  }

  createSha256() {
    return new WasmSha256(this);
  }

  sha256Hex(bytes) {
    const h = this.createSha256();
    h.update(bytes);
    return h.finalize();
  }
}

export class WasmSha256 {
  constructor(wasm) {
    this._wasm = wasm;
    this._exports = wasm._exports;
    this._id = this._exports.pen_wasm_sha256_new() >>> 0;
    this._done = false;
  }

  update(bytes) {
    if (this._done) {
      throw new Error('SHA-256 hasher already finalized');
    }
    const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    if (view.byteLength === 0) return;
    // Process in <= 4 MiB chunks to keep temporary WASM heap allocations bounded.
    const CHUNK = 4 * 1024 * 1024;
    for (let off = 0; off < view.byteLength; off += CHUNK) {
      const sub = view.subarray(off, Math.min(off + CHUNK, view.byteLength));
      const rc = this._wasm._withBytes(sub, (ptr, len) =>
        this._exports.pen_wasm_sha256_update(this._id, ptr, len)
      );
      if (!rc) throw new Error('WASM SHA-256 update failed');
    }
  }

  finalize() {
    if (this._done) {
      throw new Error('SHA-256 hasher already finalized');
    }
    this._done = true;
    const rc = this._exports.pen_wasm_sha256_finalize(this._id);
    if (!rc) throw new Error('WASM SHA-256 finalize failed');
    return textDecoder.decode(this._wasm._readResultBytes());
  }

  drop() {
    if (!this._done) {
      this._done = true;
      this._exports.pen_wasm_sha256_drop(this._id);
    }
  }
}
