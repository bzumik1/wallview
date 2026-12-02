import shutil
import struct
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[3]
BUILD = REPO / "out" / "touchfw-sim" / "tests"
FLASH_SIZE = 0x1E00
ROM_SIZE = 0x6000
CFLAGS = ["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb", "-Os", "-ffreestanding", "-fno-builtin",
          "-nostdlib", "-fno-unwind-tables", "-fno-asynchronous-unwind-tables", "-fno-pic", "-c"]
R_ARM_ABS32 = 2
R_ARM_THM_CALL = 10
R_ARM_THM_JUMP24 = 30
ORDER = (".vectors", ".text", ".rodata")


class BuildError(Exception):
    pass


def find_clang():
    path = shutil.which("clang")
    if not path:
        raise BuildError("clang with the armv6m-none-eabi target is required for the open test firmware")
    return path


def compile_source(source, name, defines=()):
    BUILD.mkdir(parents=True, exist_ok=True)
    obj = BUILD / f"{name}.o"
    subprocess.run([find_clang(), *CFLAGS, *(f"-D{d}" for d in defines), str(source), "-o", str(obj)], check=True)
    return obj


def parse_elf(data):
    if data[:4] != b"\x7fELF" or data[4] != 1 or data[5] != 1:
        raise BuildError("expected a 32-bit little-endian ELF object")
    shoff, = struct.unpack_from("<I", data, 0x20)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
    secs = [struct.unpack_from("<IIIIIIIIII", data, shoff + i * shentsize) for i in range(shnum)]
    names_at = secs[shstrndx][4]

    def name(off, table):
        return data[table + off:data.index(b"\0", table + off)].decode()

    sections = [{"name": name(s[0], names_at), "type": s[1], "offset": s[4], "size": s[5], "link": s[6],
                 "info": s[7], "align": s[8]} for s in secs]
    symtab = next(s for s in sections if s["type"] == 2)
    strings = sections[symtab["link"]]["offset"]
    symbols = []
    for k in range(symtab["size"] // 16):
        st_name, value, size, info, other, shndx = struct.unpack_from("<IIIBBH", data, symtab["offset"] + 16 * k)
        symbols.append({"name": name(st_name, strings) if st_name else "", "value": value, "type": info & 0xF,
                        "shndx": shndx})
    return sections, symbols


def link(obj_path, symbol_map=None):
    data = obj_path.read_bytes()
    sections, symbols = parse_elf(data)
    placed = {}
    image = bytearray(FLASH_SIZE)
    cursor = 0
    for wanted in ORDER:
        for idx, s in enumerate(sections):
            if s["type"] == 1 and (s["name"] == wanted or s["name"].startswith(wanted + ".")) and s["size"]:
                align = max(4, s["align"])
                cursor = (cursor + align - 1) & ~(align - 1)
                if wanted == ".vectors" and cursor:
                    raise BuildError(".vectors must come first")
                if cursor + s["size"] > FLASH_SIZE:
                    raise BuildError("test firmware does not fit the flash application area")
                image[cursor:cursor + s["size"]] = data[s["offset"]:s["offset"] + s["size"]]
                placed[idx] = cursor
                cursor += s["size"]
    for idx, s in enumerate(sections):
        if s["type"] == 1 and s["size"] and idx not in placed and s["name"].startswith((".data", ".bss")):
            raise BuildError(f"section {s['name']} is not supported: keep state at fixed RAM addresses")
        if s["type"] == 8 and s["size"]:
            raise BuildError(f"section {s['name']} (.bss) is not supported: keep state at fixed RAM addresses")
    for s in sections:
        if s["type"] != 9 or s["info"] not in placed:
            continue
        base = placed[s["info"]]
        for k in range(s["size"] // 8):
            off, info = struct.unpack_from("<II", data, s["offset"] + 8 * k)
            sym = symbols[info >> 8]
            kind = info & 0xFF
            if sym["shndx"] not in placed:
                raise BuildError(f"relocation against undefined or unplaced symbol {sym['name']!r}")
            target = placed[sym["shndx"]] + sym["value"]
            where = base + off
            if kind == R_ARM_ABS32:
                addend, = struct.unpack_from("<I", image, where)
                struct.pack_into("<I", image, where, (target + addend) & 0xFFFFFFFF)
            elif kind in (R_ARM_THM_CALL, R_ARM_THM_JUMP24):
                delta = ((target & ~1) - (where + 4)) >> 1
                hi = 0xF000 | ((delta >> 11) & 0x7FF)
                lo = (0xF800 if kind == R_ARM_THM_CALL else 0xB800) | (delta & 0x7FF)
                struct.pack_into("<HH", image, where, hi, lo)
            else:
                raise BuildError(f"unsupported relocation type {kind} against {sym['name']!r}")
    if symbol_map is not None:
        for sym in symbols:
            if sym["type"] == 2 and sym["shndx"] in placed and sym["name"]:
                symbol_map[sym["name"]] = (placed[sym["shndx"]] + sym["value"]) & ~1
    return bytes(image)


def build(name="testfw", defines=(), symbol_map=None):
    source = HERE / "fw" / f"{name}.c"
    tag = name + "".join("-" + d.replace("=", "_") for d in defines)
    image = link(compile_source(source, tag, defines), symbol_map)
    (BUILD / f"{tag}.bin").write_bytes(image)
    return image, bytes(ROM_SIZE)
