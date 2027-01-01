"""The smallest Mac library that has an export table."""

import struct


def leb(value):
    out = bytearray()
    while True:
        value, low = value >> 7, value & 0x7F
        out.append(low | (0x80 if value else 0))
        if not value:
            return bytes(out)


def node(names, at):
    """Lay out a trie at an offset, sharing prefixes as Apple's linker does."""
    body = leb(0)
    if "" in names:
        export = leb(0) + leb(0x1000)
        body = leb(len(export)) + export
    groups = {}
    for name in names:
        if name:
            groups.setdefault(name[0], []).append(name)
    edges = []
    for group in groups.values():
        edge = group[0]
        while any(not name.startswith(edge) for name in group):
            edge = edge[:-1]
        edges.append((edge, [name.removeprefix(edge) for name in group]))
    # Offsets are padded to three bytes, which LEB128 allows.
    size = len(body) + 1 + sum(len(edge) + 1 + 3 for edge, _ in edges)
    head, tail = body + bytes([len(edges)]), b""
    for edge, rest in edges:
        target = at + size + len(tail)
        pad = bytes([target & 0x7F | 0x80, target >> 7 & 0x7F | 0x80, target >> 14])
        head += edge.encode() + b"\0" + pad
        tail += node(rest, target)
    return head + tail


def library(*symbols, legacy=False):
    table = node(["_" + name for name in ("cef_initialize", "cef_execute_process", *symbols)], 0)
    size = 48 if legacy else 16
    header = struct.pack("<8I", 0xFEEDFACF, 0x0100000C, 0, 6, 2, size + 24, 0, 0)
    other = struct.pack("<2I", 0x1B, 24) + bytes(16)
    start = len(header) + len(other) + size
    command = (
        struct.pack("<2I", 0x80000022, size) + bytes(32) + struct.pack("<2I", start, len(table))
        if legacy
        else struct.pack("<4I", 0x80000033, size, start, len(table))
    )
    return header + other + command + table


def universal(*images):
    header, body = struct.pack(">2I", 0xCAFEBABE, len(images)), b""
    start = 8 + 20 * len(images)
    for image in images:
        header += struct.pack(">5I", 0x01000007, 0, start + len(body), len(image), 0)
        body += image
    return header + body
