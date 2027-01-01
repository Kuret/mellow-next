const limit = 128 * 1024 * 1024;
async function valid(base, bytes) {
  if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > limit)
    return false;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return (
    Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("") === base
  );
}

// Only the compiled list is cacheable. The overlay never passes this boundary.
export function transfer(cache, send) {
  let pending;
  function abort() {
    if (!pending) return;
    clearTimeout(pending.timer);
    pending.reject(Error("transfer"));
    pending = null;
  }
  return {
    abort,
    async read(base) {
      if (!/^[a-f0-9]{64}$/.test(base)) throw Error("digest");
      const cached = await cache.get(base);
      if (await valid(base, cached)) return cached;
      const bytes = await new Promise((resolve, reject) => {
        abort();
        pending = {
          base,
          resolve,
          reject,
          parts: [],
          size: 0,
          timer: setTimeout(abort, 30000),
        };
        send({ type: "need", base });
      });
      if (!(await valid(base, bytes))) throw Error("checksum");
      await cache.set(base, bytes);
      return bytes;
    },
    chunk({ base, index, data, last }) {
      if (!pending || pending.base !== base) return;
      if (
        index !== pending.parts.length ||
        index >= 2048 ||
        typeof last !== "boolean" ||
        typeof data !== "string" ||
        !data.length ||
        data.length > 256 * 1024
      )
        return abort();
      try {
        const part = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
        pending.size += part.length;
        if (!part.length || pending.size > limit) return abort();
        pending.parts.push(part);
        if (!last) return;
        const bytes = new Uint8Array(pending.size);
        let at = 0;
        for (const piece of pending.parts) {
          bytes.set(piece, at);
          at += piece.length;
        }
        clearTimeout(pending.timer);
        pending.resolve(bytes);
        pending = null;
      } catch {
        abort();
      }
    },
  };
}

export function diskCache() {
  // A single atomic record suffices: every context shares the same mobile base.
  const opened = new Promise((resolve, reject) => {
    const req = indexedDB.open("mellow-base", 1);
    req.onupgradeneeded = () => req.result.createObjectStore("base");
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  }).catch(() => null);
  async function access(key, value) {
    const db = await opened;
    if (!db) return;
    return new Promise((resolve, reject) => {
      const tx = db.transaction("base", value ? "readwrite" : "readonly");
      const store = tx.objectStore("base");
      if (value) store.clear();
      const request = value ? store.put(value, key) : store.get(key);
      tx.oncomplete = () => resolve(request.result);
      tx.onabort = () => reject(tx.error);
    }).catch(() => undefined);
  }
  return { get: access, set: access };
}
