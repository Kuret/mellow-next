// MLF1 uses the same socket and writer as ordinary traffic. Only the header
// is JSON. A profile route is outside the private frame on the return trip.
const formRoles = ["Username", "CurrentPassword", "NewPassword", "Confirmation", "Code"];
const formPurposes = ["SignIn", "Username", "CurrentPassword", "NewAccount", "Change", "Code"];
const formId = n => Number.isSafeInteger(n) && n > 0;
const formLimit = n => n === null || (Number.isInteger(n) && n >= 0 && n <= 0xffffffff);

function formFields(fields) {
  return Array.isArray(fields) && fields.length > 0 && fields.length <= 32 &&
    fields.every((f, index) => formId(f.id) && formRoles.includes(f.role) &&
      formLimit(f.min) && formLimit(f.max) && typeof f.patterned === "boolean" &&
      fields.findIndex(other => other.id === f.id) === index);
}

function formBodyLength(header) {
  const keys = Object.keys(header);
  if (keys.length !== 1) return -1;
  const [kind] = keys;
  const data = header[kind];
  if (kind === "Watch")
    return formId(data.generation) && typeof data.forms === "boolean" &&
      typeof data.submits === "boolean" ? 0 : -1;
  if (!formId(data.ticket)) return -1;
  if (["Drop", "InspectUsername", "Take"].includes(kind)) return 0;
  if (!["Prepare", "Fill", "Capture"].includes(kind)) return -1;
  const { target, lengths } = data;
  if (!formId(target.id) || !formId(target.revision) || !formFields(target.fields) ||
      !formPurposes.includes(target.purpose)) return -1;
  if (kind !== "Fill") return 0;
  const roles = [...new Set(target.fields.map(field => field.role))];
  if (!Array.isArray(lengths) || roles.length !== lengths.length) return -1;
  let total = 0;
  for (const [index, pair] of lengths.entries()) {
    if (!Array.isArray(pair) || pair.length !== 2 || pair[0] !== roles[index] ||
        !Number.isInteger(pair[1]) || pair[1] < 1 || pair[1] > 4096) return -1;
    total += pair[1];
  }
  return total;
}

function formPacket(control) {
  const prefix = new DataView(new ArrayBuffer(12));
  let part = new Uint8Array(prefix.buffer), offset = 0, id, header;
  return {
    clear() { part.fill(0); },
    read(bytes) {
      try {
        const size = Math.min(bytes.length, part.length - offset);
        part.set(bytes.subarray(0, size), offset);
        offset += size;
        if (offset < part.length) return size;
        offset = 0;
        if (part.buffer === prefix.buffer) {
          id = prefix.getUint32(4, true);
          const length = prefix.getUint32(8, true);
          if (prefix.getUint32(0) !== 0x4d4c4631 || manager !== !!id ||
              !length || length > 32768) throw 0;
          part = new Uint8Array(length);
          return size;
        }
        if (!header) {
          header = JSON.parse(decode.decode(part));
          const length = formBodyLength(header);
          if (length < 0) throw 0;
          part = new Uint8Array(length);
          if (length) return size;
        }
        // The function cannot be forged by a JSON control. The blocker or
        // a starting window can defer metadata, never a secret for later.
        let body = part;
        const command = { privateForms: receive => receive(header, body) };
        try {
          control(manager ? { Send: { id, command } } : command);
        } finally {
          body.fill(0);
          body = null;
        }
        this.done = true;
        return size;
      } catch {
        part.fill(0);
        throw new Error("Invalid form transfer.");
      }
    },
  };
}

function sendForm(event) {
  const bytes = encode.encode(JSON.stringify(event));
  if (bytes.length > 32768) return;
  const packet = new DataView(new ArrayBuffer(8 + bytes.length));
  packet.setUint32(0, 0x4d4c4631);
  packet.setUint32(4, bytes.length, true);
  new Uint8Array(packet.buffer, 8).set(bytes);
  transmit(packet.buffer);
}
