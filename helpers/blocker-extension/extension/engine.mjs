const encode = new TextEncoder();
const decode = new TextDecoder("utf-8", { fatal: true });

export async function engine(wasm, library) {
  const {
    instance: { exports: core },
  } = await WebAssembly.instantiate(wasm, {});
  function put(bytes, extra = 0) {
    const ptr = core.reserve(bytes.length + extra);
    const target = new Uint8Array(
      core.memory.buffer,
      ptr,
      bytes.length + extra,
    );
    target.set(bytes);
    return target;
  }
  put(library);
  if (!core.library()) throw Error("library");
  let current,
    serial = 0;
  return {
    get bytes() {
      return core.memory.buffer.byteLength;
    },
    async policy({ base, overlay }, read) {
      if (!/^[0-9a-f]{64}$/.test(base)) throw Error("digest");
      if (current !== base) {
        const bytes = await read(base);
        const hash = Uint8Array.from(base.match(/../g), (b) => parseInt(b, 16));
        put(bytes, 32).set(hash, bytes.length);
        current = null;
        if (!core.base()) throw Error("base");
        current = base;
      }
      const id = ++serial;
      put(encode.encode(JSON.stringify(overlay)));
      if (!core.install(id)) throw Error("overlay");
      function call(op, arg) {
        put(encode.encode(typeof arg === "string" ? arg : JSON.stringify(arg)));
        const len = core.call(id, op);
        if (!len) throw Error("query");
        return JSON.parse(
          decode.decode(new Uint8Array(core.memory.buffer, core.output(), len)),
        );
      }
      return {
        check: (q) => call(0, q),
        active: (top) => call(1, top),
        document: (url, top) => call(2, { url, top }),
        selectors: (url, top, classes, ids) =>
          call(3, { url, top, classes, ids }),
        free: () => core.release(id),
      };
    },
  };
}
