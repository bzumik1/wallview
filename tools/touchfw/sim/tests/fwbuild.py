import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[3]
sys.path.insert(0, str(REPO / "tools" / "touchfw" / "app"))

from link import LinkError, parse_elf, relocate, relocations

BUILD = REPO / "out" / "touchfw-sim" / "tests"
FLASH_SIZE = 0x1E00
ROM_SIZE = 0x6000
CFLAGS = ["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb", "-Os", "-ffreestanding", "-fno-builtin",
          "-nostdlib", "-fno-unwind-tables", "-fno-asynchronous-unwind-tables", "-fno-pic", "-c"]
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


def link(obj_path, symbol_map=None):
    data = obj_path.read_bytes()
    try:
        sections, symbols = parse_elf(data)
    except LinkError as e:
        raise BuildError(str(e)) from e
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
        for off, sym_index, kind in relocations(data, s):
            sym = symbols[sym_index]
            if sym["shndx"] not in placed:
                raise BuildError(f"relocation against undefined or unplaced symbol {sym['name']!r}")
            try:
                relocate(image, base + off, kind, placed[sym["shndx"]] + sym["value"], sym["name"])
            except LinkError as e:
                raise BuildError(str(e)) from e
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
