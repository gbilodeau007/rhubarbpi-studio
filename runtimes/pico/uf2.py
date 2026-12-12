#!/usr/bin/env python3
"""Convert the firmware ELF to UF2, for copying onto the Pico's BOOTSEL drive.

    python3 uf2.py target/thumbv6m-none-eabi/release/plc-runtime-pico plc-runtime-pico.uf2
    python3 uf2.py target/thumbv8m.main-none-eabihf/release/plc-runtime-pico plc-runtime-pico2.uf2
"""
import struct, sys

FLASH = (0x10000000, 0x11000000)

def segments(elf):
    if elf[:4] != b"\x7fELF" or elf[4] != 1:
        sys.exit("not a 32-bit ELF file")
    phoff, = struct.unpack_from("<I", elf, 0x1C)
    phentsize, phnum = struct.unpack_from("<HH", elf, 0x2A)
    for i in range(phnum):
        ptype, off, vaddr, paddr, filesz, memsz, flags, align = struct.unpack_from("<8I", elf, phoff + i * phentsize)
        if ptype == 1 and filesz and FLASH[0] <= paddr < FLASH[1]:
            yield paddr, elf[off:off + filesz]

def family(elf):
    # Tag_CPU_arch is awkward to read; the float ABI flag tells the two chips apart.
    eflags, = struct.unpack_from("<I", elf, 0x24)
    return 0xE48BFF59 if eflags & 0x400 else 0xE48BFF56

def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    elf = open(sys.argv[1], "rb").read()
    pages = {}
    for addr, data in segments(elf):
        for i, b in enumerate(data):
            a = addr + i
            pages.setdefault(a & ~0xFF, bytearray(b"\xff" * 256))[a & 0xFF] = b
    fam = family(elf)
    out = bytearray()
    for n, base in enumerate(sorted(pages)):
        block = struct.pack("<8I", 0x0A324655, 0x9E5D5157, 0x2000, base, 256, n, len(pages), fam)
        block += pages[base] + b"\0" * (476 - 256) + struct.pack("<I", 0x0AB16F30)
        out += block
    open(sys.argv[2], "wb").write(out)
    print(f"{sys.argv[2]}: {len(pages)} blocks, {'RP2350' if fam == 0xE48BFF59 else 'RP2040'}")

main()
