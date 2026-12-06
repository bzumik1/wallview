import struct
from dataclasses import dataclass, field

SHT_PROGBITS = 1
SHT_SYMTAB = 2
SHT_RELA = 4
SHT_NOBITS = 8
SHT_REL = 9
SHF_ALLOC = 2
SHN_UNDEF = 0
SHN_ABS = 0xFFF1
SHN_COMMON = 0xFFF2
STT_OBJECT = 1
STT_FUNC = 2
STT_SECTION = 3

R_ARM_ABS32 = 2
R_ARM_THM_CALL = 10
R_ARM_THM_JUMP24 = 30
BL_MIN = -(1 << 24)
BL_MAX = (1 << 24) - 2

IMAGE_SIZE = 0x1E00
VECTORS = (".vectors", 0x0000, 0x54)
CFG = (".cfg", 0x1604, 0x34C)
TRAILER = (".trailer", 0x1DD4, 0x28)
FIXED = (VECTORS, CFG, TRAILER)
CODE_REGIONS = ((0x0054, 0x1604), (0x1950, 0x1DC0))
CODE_PREFIXES = (".text", ".rodata")
DROPPED_PREFIXES = (".ARM.exidx",)
DATA_PREFIXES = (".data", ".bss", ".sdata", ".sbss", ".tbss", ".tdata")


class LinkError(Exception):
    pass


def parse_elf(data):
    if data[:4] != b"\x7fELF" or data[4] != 1 or data[5] != 1:
        raise LinkError("expected a 32-bit little-endian ELF object")
    shoff, = struct.unpack_from("<I", data, 0x20)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
    raw = [struct.unpack_from("<IIIIIIIIII", data, shoff + i * shentsize) for i in range(shnum)]
    names_at = raw[shstrndx][4]

    def name(off, table):
        return data[table + off:data.index(b"\0", table + off)].decode()

    sections = [{"name": name(s[0], names_at), "type": s[1], "flags": s[2], "offset": s[4], "size": s[5],
                 "link": s[6], "info": s[7], "align": s[8]} for s in raw]
    symtab = next(s for s in sections if s["type"] == SHT_SYMTAB)
    strings = sections[symtab["link"]]["offset"]
    symbols = []
    for k in range(symtab["size"] // 16):
        st_name, value, size, info, other, shndx = struct.unpack_from("<IIIBBH", data, symtab["offset"] + 16 * k)
        symbols.append({"name": name(st_name, strings) if st_name else "", "value": value, "size": size,
                        "type": info & 0xF, "bind": info >> 4, "shndx": shndx})
    return sections, symbols


def relocations(data, section):
    if section["type"] == SHT_RELA:
        raise LinkError(f"{section['name']}: RELA relocations are not supported")
    for k in range(section["size"] // 8):
        off, info = struct.unpack_from("<II", data, section["offset"] + 8 * k)
        yield off, info >> 8, info & 0xFF


def thumb_call_addend(image, where):
    hi, lo = struct.unpack_from("<HH", image, where)
    s = (hi >> 10) & 1
    i1 = 1 ^ ((lo >> 13) & 1) ^ s
    i2 = 1 ^ ((lo >> 11) & 1) ^ s
    value = (s << 24) | (i1 << 23) | (i2 << 22) | ((hi & 0x3FF) << 12) | ((lo & 0x7FF) << 1)
    return value - (1 << 25) if s else value


def encode_thumb_call(offset):
    if offset & 1 or not BL_MIN <= offset <= BL_MAX:
        raise LinkError(f"bl offset {offset:#x} out of range")
    s = 1 if offset < 0 else 0
    i1 = (offset >> 23) & 1
    i2 = (offset >> 22) & 1
    j1 = (1 ^ i1) ^ s
    j2 = (1 ^ i2) ^ s
    hi = 0xF000 | (s << 10) | ((offset >> 12) & 0x3FF)
    lo = 0xD000 | (j1 << 13) | (j2 << 11) | ((offset >> 1) & 0x7FF)
    return hi, lo


def relocate(image, where, kind, target, name, base=0):
    at = where - base
    if not 0 <= at <= len(image) - 4:
        raise LinkError(f"relocation against {name!r} at {where:#x} lies outside the image")
    if kind == R_ARM_ABS32:
        addend, = struct.unpack_from("<I", image, at)
        struct.pack_into("<I", image, at, (target + addend) & 0xFFFFFFFF)
    elif kind == R_ARM_THM_CALL:
        offset = (target & ~1) + thumb_call_addend(image, at) - where
        struct.pack_into("<HH", image, at, *encode_thumb_call(offset))
    elif kind == R_ARM_THM_JUMP24:
        raise LinkError(f"R_ARM_THM_JUMP24 against {name!r}: b.w does not exist on ARMv6-M")
    else:
        raise LinkError(f"unsupported relocation type {kind} against {name!r}")


@dataclass
class Placement:
    name: str
    index: int
    address: int
    size: int


@dataclass
class Linked:
    image: bytearray
    placements: list
    symbols: dict
    functions: dict
    calls: list
    dropped: list
    absolute: dict
    free: list = field(default_factory=list)


def classify(section):
    name = section["name"]
    for fixed_name, address, size in FIXED:
        if name == fixed_name:
            return "fixed", (address, size)
    if name.startswith(DROPPED_PREFIXES):
        return "dropped", None
    if name.startswith(DATA_PREFIXES) or section["type"] == SHT_NOBITS:
        return "data", None
    if any(name == p or name.startswith(p + ".") for p in CODE_PREFIXES):
        return "code", None
    return "unknown", None


def fit(free, size, align):
    for k, (start, end) in enumerate(free):
        at = (start + align - 1) & ~(align - 1)
        if at + size <= end:
            free[k:k + 1] = [r for r in ((start, at), (at + size, end)) if r[1] > r[0]]
            return at
    return None


def place(sections, regions=CODE_REGIONS, required=FIXED):
    placements = []
    dropped = []
    code = []
    for idx, s in enumerate(sections):
        if not s["flags"] & SHF_ALLOC or (not s["size"] and s["type"] != SHT_NOBITS):
            continue
        kind, fixed = classify(s)
        if kind == "fixed":
            address, size = fixed
            if s["size"] != size:
                raise LinkError(f"{s['name']} is {s['size']:#x} bytes, the layout needs exactly {size:#x}")
            placements.append(Placement(s["name"], idx, address, size))
        elif kind == "dropped":
            dropped.append(s["name"])
        elif kind == "data":
            raise LinkError(f"section {s['name']} is not supported: declare RAM in include/ram.h")
        elif kind == "unknown":
            raise LinkError(f"allocated section {s['name']} has no place in the layout")
        else:
            code.append((idx, s))
    check_fixed(placements, required)
    free = list(regions)
    for idx, s in sorted(code, key=lambda item: (-item[1]["size"], item[1]["name"])):
        at = fit(free, s["size"], max(4, s["align"]))
        if at is None:
            raise LinkError(f"{s['name']} ({s['size']} bytes) does not fit the free code space")
        placements.append(Placement(s["name"], idx, at, s["size"]))
    return sorted(placements, key=lambda p: p.address), dropped, free


def check_fixed(placements, required):
    for name, _, _ in FIXED:
        count = sum(1 for p in placements if p.name == name)
        if count > 1 or (count == 0 and any(name == r[0] for r in required)):
            raise LinkError(f"{name} placed {count} times, the layout needs it exactly once")


def function_at(functions_by_section, shndx, offset):
    for name, value, size in functions_by_section.get(shndx, ()):
        start = value & ~1
        if start <= offset < start + max(size, 1):
            return name
    return None


def link_object(data, absolute, regions=CODE_REGIONS, image_size=IMAGE_SIZE, required=FIXED):
    sections, symbols = parse_elf(data)
    for sym in symbols:
        if sym["shndx"] == SHN_COMMON:
            raise LinkError(f"COMMON symbol {sym['name']!r} is not supported: declare RAM in include/ram.h")
    placements, dropped, free = place(sections, regions, required)
    at = {p.index: p.address for p in placements}
    image = bytearray(image_size)
    for p in placements:
        s = sections[p.index]
        if s["type"] == SHT_NOBITS:
            raise LinkError(f"section {s['name']} is not supported: declare RAM in include/ram.h")
        image[p.address:p.address + p.size] = data[s["offset"]:s["offset"] + s["size"]]
    undefined = sorted({s["name"] for s in symbols if s["shndx"] == SHN_UNDEF and s["name"]} - set(absolute))
    if undefined:
        raise LinkError(f"undefined symbols: {', '.join(undefined)}")
    defined = {}
    functions = {}
    by_section = {}
    for sym in symbols:
        if sym["type"] in (STT_FUNC, STT_OBJECT) and sym["name"] and sym["shndx"] in at:
            address = at[sym["shndx"]] + sym["value"]
            defined[sym["name"]] = address
            if sym["type"] == STT_FUNC:
                functions[sym["name"]] = (address & ~1, sym["size"])
                by_section.setdefault(sym["shndx"], []).append((sym["name"], sym["value"], sym["size"]))
    calls = []
    for s in sections:
        if s["type"] not in (SHT_REL, SHT_RELA) or s["info"] not in at:
            continue
        base = at[s["info"]]
        for off, sym_index, kind in relocations(data, s):
            sym = symbols[sym_index]
            target = resolve(sym, at, absolute)
            relocate(image, base + off, kind, target, sym["name"] or sections[sym["shndx"]]["name"])
            check_target(kind, target, sym, sections, absolute, image_size)
            if kind == R_ARM_THM_CALL:
                caller = function_at(by_section, s["info"], off)
                callee = sym["name"] if sym["type"] != STT_SECTION else function_at(
                    by_section, sym["shndx"], thumb_call_addend(data, sections[s["info"]]["offset"] + off) + 4)
                calls.append((caller, callee))
    return Linked(image, placements, defined, functions, calls, dropped, dict(absolute), free)


def resolve(sym, at, absolute):
    if sym["shndx"] == SHN_UNDEF:
        if sym["name"] not in absolute:
            raise LinkError(f"relocation against undefined symbol {sym['name']!r}")
        return absolute[sym["name"]]
    if sym["shndx"] == SHN_ABS:
        return sym["value"]
    if sym["shndx"] not in at:
        raise LinkError(f"relocation against unplaced symbol {sym['name']!r}")
    return at[sym["shndx"]] + sym["value"]


def check_target(kind, target, sym, sections, absolute, image_size):
    if kind != R_ARM_THM_CALL:
        return
    if sym["shndx"] == SHN_UNDEF:
        return
    if sym["type"] == STT_FUNC and not target & 1:
        raise LinkError(f"bl to {sym['name']!r}, which is not Thumb code")
    name = sections[sym["shndx"]]["name"] if sym["shndx"] < len(sections) else ""
    if not name.startswith(".text") or not 0 <= target < image_size:
        raise LinkError(f"bl to {sym['name'] or name!r}, which is not code in the image")


def map_text(linked):
    lines = ["sections"]
    for p in linked.placements:
        lines.append(f"  {p.address:#06x}-{p.address + p.size - 1:#06x} {p.size:5d} {p.name}")
    lines.append("free code space")
    for start, end in linked.free:
        lines.append(f"  {start:#06x}-{end - 1:#06x} {end - start:5d}")
    if linked.dropped:
        lines.append("dropped (not loaded): " + " ".join(sorted(linked.dropped)))
    lines.append("symbols")
    for name, address in sorted(linked.symbols.items(), key=lambda kv: (kv[1] & ~1, kv[0])):
        lines.append(f"  {address & ~1:#06x} {name}{' (thumb)' if address & 1 else ''}")
    used = {callee for _, callee in linked.calls}
    lines.append("absolute symbols called")
    for name, address in sorted(linked.absolute.items(), key=lambda kv: kv[1]):
        if name in used:
            lines.append(f"  {address:#06x} {name}")
    return "\n".join(lines) + "\n"
