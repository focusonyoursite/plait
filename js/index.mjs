/**
 * Browser- & Node-safe ESM wrapper for plait-wasm.
 */

const DEFAULT_WASM_URL = new URL("../wasm/plait.wasm", import.meta.url);

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

let cachedEnginePromise = null;

class PlaitEngine {
  constructor(instance) {
    this.exports = instance.exports;
    this.memory = instance.exports.memory;
  }

  _withUtf8(str, fn) {
    const bytes = encoder.encode(str ?? "");
    const ptr = this.exports.plait_alloc(bytes.length);
    try {
      if (bytes.length > 0) {
        new Uint8Array(this.memory.buffer, ptr, bytes.length).set(bytes);
      }
      return fn(ptr, bytes.length);
    } finally {
      this.exports.plait_dealloc(ptr, bytes.length);
    }
  }

  _readResultBytes() {
    const ptr = this.exports.plait_result_ptr();
    const len = this.exports.plait_result_len();
    const isErr = this.exports.plait_result_is_err() !== 0;
    const copy = new Uint8Array(this.memory.buffer, ptr, len).slice();
    if (len > 65536 && typeof this.exports.plait_result_clear === "function") {
      this.exports.plait_result_clear();
    }
    if (isErr) {
      throw new Error(decoder.decode(copy));
    }
    return copy;
  }

  _readResultString() {
    return decoder.decode(this._readResultBytes());
  }

  spec({ gbnf = false } = {}) {
    this.exports.plait_spec(gbnf ? 1 : 0);
    return this._readResultString();
  }

  specTopic(topic) {
    this._withUtf8(topic ?? "", (ptr, len) => {
      this.exports.plait_spec_topic(ptr, len);
    });
    return this._readResultString();
  }

  createSession() {
    return new PlaitSession(this, this.exports.plait_session_new());
  }
}

export class PlaitSession {
  constructor(engine, id) {
    this._engine = engine;
    this._id = id;
    this._freed = false;
  }

  _checkOpen() {
    if (this._freed) {
      throw new Error("PlaitSession has been freed");
    }
  }

  eval(code, { strict = true } = {}) {
    this._checkOpen();
    this._engine._withUtf8(code, (ptr, len) => {
      this._engine.exports.plait_session_eval(this._id, ptr, len, strict ? 1 : 0);
    });
    return JSON.parse(this._engine._readResultString());
  }

  inspect() {
    this._checkOpen();
    this._engine.exports.plait_session_inspect(this._id);
    return JSON.parse(this._engine._readResultString());
  }

  tx(action, tag = "default") {
    this._checkOpen();
    return this._engine._withUtf8(action, (ap, al) =>
      this._engine._withUtf8(tag, (tp, tl) => {
        this._engine.exports.plait_session_tx(this._id, ap, al, tp, tl);
        return this._engine._readResultString();
      })
    );
  }

  exportBytes(format, { target = "", size = 512, bundle = false } = {}) {
    this._checkOpen();
    return this._engine._withUtf8(format, (ep, el) =>
      this._engine._withUtf8(target || "", (tp, tl) => {
        this._engine.exports.plait_session_export(
          this._id,
          ep,
          el,
          tp,
          tl,
          size >>> 0,
          bundle ? 1 : 0
        );
        return this._engine._readResultBytes();
      })
    );
  }

  free() {
    if (!this._freed) {
      this._freed = true;
      this._engine.exports.plait_session_free(this._id);
    }
  }
}

export async function loadPlait(wasmSource = DEFAULT_WASM_URL) {
  if (wasmSource === DEFAULT_WASM_URL && cachedEnginePromise) {
    return cachedEnginePromise;
  }
  const loader = (async () => {
    let bytes;
    if (wasmSource instanceof Uint8Array || wasmSource instanceof ArrayBuffer) {
      bytes = wasmSource;
    } else {
      const { readFile } = await import("node:fs/promises");
      bytes = await readFile(wasmSource);
    }
    const { instance } = await WebAssembly.instantiate(bytes, {});
    return new PlaitEngine(instance);
  })().catch((err) => {
    if (wasmSource === DEFAULT_WASM_URL) {
      cachedEnginePromise = null;
    }
    throw err;
  });
  if (wasmSource === DEFAULT_WASM_URL) {
    cachedEnginePromise = loader;
  }
  return loader;
}
