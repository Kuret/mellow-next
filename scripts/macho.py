"""Look up exported symbols in a Mac library, on any host.

A dynamic library lists its exports in a trie of shared prefixes, so a search
for the plain text of a name can miss it. Apple's nm only runs on a Mac.
"""

import struct

FAT = (0xCAFEBABE, 0xCAFEBABF)
THIN = 0xFEEDFACF
SYMTABLESS = "This is not a 64-bit Mac library with an export table."
DYLD_INFO = (0x22, 0x80000022)
EXPORTS_TRIE = 0x80000033


def number(data, at):
    """Read an unsigned LEB128 value. Return it with the next offset."""
    value = shift = 0
    while True:
        byte = data[at]
        value |= (byte & 0x7F) << shift
        at += 1
        shift += 7
        if byte < 0x80:
            return value, at


def images(data):
    """The library for each processor."""
    if len(data) < 32:
        raise ValueError(SYMTABLESS)
    magic, count = struct.unpack_from(">II", data)
    if magic in FAT:
        wide = magic == FAT[1]
        for index in range(count):
            at = 8 + index * (32 if wide else 20)
            offset, size = struct.unpack_from(">QQ" if wide else ">II", data, at + 8)
            yield data[offset:offset + size]
    else:
        yield data


def trie(image):
    magic, _, _, _, count = struct.unpack_from("<5I", image)
    if magic != THIN:
        raise ValueError(SYMTABLESS)
    at = 32
    for _ in range(count):
        command, size = struct.unpack_from("<II", image, at)
        if command in DYLD_INFO or command == EXPORTS_TRIE:
            start, length = struct.unpack_from("<II", image, at + (40 if command in DYLD_INFO else 8))
            if length:
                return image[start:start + length]
        at += size
    raise ValueError(SYMTABLESS)


def contains(table, symbol):
    rest, at = symbol.encode(), 0
    while True:
        size, body = number(table, at)
        if not rest:
            return size != 0
        at = body + size
        children, at = table[at], at + 1
        for _ in range(children):
            end = table.index(0, at)
            edge = bytes(table[at:end])
            node, at = number(table, end + 1)
            if rest.startswith(edge):
                rest, at = rest[len(edge):], node
                break
        else:
            return False


def exports(data, symbols):
    """Return the given C symbols that every processor's library exports."""
    try:
        tables = [trie(image) for image in images(memoryview(data))]
        return {
            name for name in symbols
            if all(contains(bytes(table), "_" + name) for table in tables)
        }
    except (struct.error, IndexError) as error:
        raise ValueError(SYMTABLESS) from error
