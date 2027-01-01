"""Memastikan exe hanya memakai fungsi yang ada di Windows 7.

Windows menolak membuka exe yang mengimpor satu saja fungsi yang tidak dikenalnya.
`impor.txt` berisi yang sudah diperiksa di dokumentasi Microsoft. Yang baru harus
diperiksa dulu ("Minimum supported client"), lalu ditambahkan dengan `--tulis`.

    python packaging/win7/impor.py FalDesk-Win7.exe [--tulis]
"""
import pathlib
import struct
import sys

LIST = pathlib.Path(__file__).with_name("impor.txt")


def imports(path):
    b = pathlib.Path(path).read_bytes()
    u16 = lambda at: struct.unpack_from("<H", b, at)[0]
    u32 = lambda at: struct.unpack_from("<I", b, at)[0]
    u64 = lambda at: struct.unpack_from("<Q", b, at)[0]
    pe = u32(0x3C)
    opt = pe + 24
    assert u16(opt) == 0x20B, "bukan exe 64-bit"
    table = opt + u16(pe + 20)
    parts = [struct.unpack_from("<IIII", b, table + n * 40 + 8) for n in range(u16(pe + 6))]
    system = u16(opt + 48), u16(opt + 50)

    def at(rva):
        return next(rva - va + raw for size, va, rawsize, raw in parts if va <= rva < va + max(size, rawsize))

    def text(rva):
        start = at(rva)
        return b[start:b.index(0, start)].decode()

    def names(dll, thunks):
        while value := u64(thunks):
            yield f"{dll} #{value & 0xFFFF}" if value >> 63 else f"{dll} {text((value & 0x7FFFFFFF) + 2)}"
            thunks += 8

    now, late = [], []
    entry = u32(opt + 112 + 8)
    while entry and u32(at(entry) + 12):
        first = u32(at(entry)) or u32(at(entry) + 16)
        now += names(text(u32(at(entry) + 12)).lower(), at(first))
        entry += 20
    # Yang dimuat belakangan tidak menghalangi exe-nya dibuka.
    entry = u32(opt + 112 + 13 * 8)
    while entry and u32(at(entry) + 4):
        late.append(text(u32(at(entry) + 4)).lower())
        entry += 32
    return system, set(now), late


system, found, late = imports(sys.argv[1])
if "--tulis" in sys.argv:
    LIST.write_text("\n".join(sorted(found)) + "\n", encoding="utf8", newline="\n")
new = sorted(found - set(LIST.read_text(encoding="utf8").split("\n")))
if system > (6, 1):
    sys.exit(f"Exe ini meminta Windows {system[0]}.{system[1]}; Windows 7 adalah 6.1")
if new:
    sys.exit("Belum pernah diperiksa untuk Windows 7:\n  " + "\n  ".join(new))
print(f"{len(found)} impor, semuanya ada di Windows 7. Dimuat belakangan: {', '.join(late) or 'tidak ada'}")
