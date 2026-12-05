"""Build tiny synthetic Windows PE files for the tests: just headers, one section,
an import table and a delay-load import table. They do not run; pe_imports.py
only reads them."""

from __future__ import annotations

import struct

SECTION_RVA = 0x1000
SECTION_FILE = 0x200


def make_pe(imports=(), delay_imports=(), pe32=False, extra: bytes = b"", old_style_delay=False) -> bytes:
    image_base = 0x140000000 if not pe32 else 0x400000
    n_imp, n_del = len(imports), len(delay_imports)
    imp_size = 20 * (n_imp + 1)
    del_size = 32 * (n_del + 1)
    names_off = imp_size + del_size
    names = b""
    name_rvas = []
    for name in list(imports) + list(delay_imports):
        name_rvas.append(SECTION_RVA + names_off + len(names))
        names += name.encode("ascii") + b"\0"
    body = b""
    for i in range(n_imp):
        # OriginalFirstThunk, TimeDateStamp, ForwarderChain, Name, FirstThunk (thunks unused here)
        body += struct.pack("<IIIII", 1, 0, 0, name_rvas[i], 1)
    body += b"\0" * 20
    for i in range(n_del):
        rva = name_rvas[n_imp + i]
        attrs, name_field = (0, rva + image_base) if old_style_delay else (1, rva)
        body += struct.pack("<IIIIIIII", attrs, name_field, 0, 0, 0, 0, 0, 0)
    body += b"\0" * 32
    body += names + extra
    section = body + b"\0" * (-len(body) % 0x200)

    dos = bytearray(0x40)
    dos[0:2] = b"MZ"
    struct.pack_into("<I", dos, 0x3C, 0x40)
    if pe32:
        opt = bytearray(96 + 16 * 8)
        struct.pack_into("<H", opt, 0, 0x10B)
        struct.pack_into("<I", opt, 28, image_base)
        struct.pack_into("<I", opt, 92, 16)
        dirs = 96
    else:
        opt = bytearray(112 + 16 * 8)
        struct.pack_into("<H", opt, 0, 0x20B)
        struct.pack_into("<Q", opt, 24, image_base)
        struct.pack_into("<I", opt, 108, 16)
        dirs = 112
    if n_imp:
        struct.pack_into("<II", opt, dirs + 8 * 1, SECTION_RVA, imp_size)
    if n_del:
        struct.pack_into("<II", opt, dirs + 8 * 13, SECTION_RVA + imp_size, del_size)
    coff = struct.pack("<HHIIIHH", 0x8664 if not pe32 else 0x14C, 1, 0, 0, 0, len(opt), 0x2022)
    sec = struct.pack("<8sIIIIIIHHI", b".idata", len(section), SECTION_RVA, len(section), SECTION_FILE, 0, 0, 0, 0, 0xC0000040)
    head = bytes(dos) + b"PE\0\0" + coff + bytes(opt) + sec
    assert len(head) <= SECTION_FILE
    return head + b"\0" * (SECTION_FILE - len(head)) + section
