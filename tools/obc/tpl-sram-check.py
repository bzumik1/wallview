import os
import re
import struct
import subprocess
import sys

START_SP = 0xFF0E48C0
SRAM_IMAGE_LIMIT = 10240
SECTOR = 512
IDB_MAGIC = 0x0FF0AA55
TPL_TAG = b"RK33"
RC4_KEY = bytes([124, 78, 3, 4, 85, 5, 9, 7, 45, 44, 123, 56, 23, 13, 23, 17])
RESERVE = 1024
FRAME = re.compile(r"(?:stp|str)\s.*\[sp, #-(\d+)\]!|sub\s+sp, sp, #(0x[0-9a-f]+)(, lsl #12)?")


def run(tool, *args):
    prefix = os.environ.get("CROSS_COMPILE", "aarch64-linux-gnu-")
    return subprocess.run([prefix + tool, *args], check=True, capture_output=True, text=True).stdout


def value(text, pattern, what):
    found = re.search(pattern, text, re.M)
    if not found:
        sys.exit(f"tpl-sram-check: no {what}")
    return int(found.group(1), 0)


def functions(dump):
    table, name = {}, None
    for line in dump.splitlines():
        head = re.match(r"[0-9a-f]+ <([^>]+)>:$", line)
        if head:
            name = head.group(1)
            table[name] = [0, set(), None]
            continue
        parts = line.split("\t", 1)
        if name is None or len(parts) != 2 or not re.match(r"\s*[0-9a-f]+:$", parts[0]):
            continue
        code = parts[1].strip()
        op = code.split()[0]
        if op in ("blr", "br") or op.startswith(("blra", "bra")):
            table[name][2] = f"indirect branch in {name}: {code}"
        frame = FRAME.match(code)
        if frame:
            size = int(frame.group(1) or frame.group(2), 0)
            table[name][0] += size << 12 if frame.group(3) else size
        elif re.search(r"\bsp, ", code) and op in ("sub", "and", "mov") and code.split()[1] == "sp," and name != "_main":
            if not re.match(r"mov\s+sp, x29", code) and name != "longjmp":
                table[name][2] = f"stack pointer set in {name}: {code}"
        target = re.search(r"<([^>+]+)(?:\+0x[0-9a-f]+)?>", code)
        if target and (op in ("b", "bl", "cbz", "cbnz", "tbz", "tbnz") or op.startswith("b.")) and target.group(1) != name:
            table[name][1].add(target.group(1))
    return table


def deepest(table, name, path=()):
    if name in path:
        sys.exit(f"tpl-sram-check: recursion: {' '.join(path + (name,))}")
    if name not in table:
        sys.exit(f"tpl-sram-check: no code for {name}")
    size, calls, unknown = table[name]
    if unknown:
        sys.exit(f"tpl-sram-check: {unknown}")
    best = max((deepest(table, c, path + (name,)) for c in calls), default=(0, ()))
    return size + best[0], (name,) + best[1]


def rc4(data):
    s = list(range(256))
    j = 0
    for i in range(256):
        j = (j + s[i] + RC4_KEY[i % len(RC4_KEY)]) & 0xFF
        s[i], s[j] = s[j], s[i]
    i = j = 0
    out = bytearray()
    for c in data:
        i = (i + 1) & 0xFF
        j = (j + s[i]) & 0xFF
        s[i], s[j] = s[j], s[i]
        out.append(c ^ s[(s[i] + s[j]) & 0xFF])
    return bytes(out)


def loaded_tpl(image):
    header = rc4(image[:SECTOR])
    if len(header) != SECTOR or struct.unpack_from("<I", header)[0] != IDB_MAGIC:
        return None, "no ID block header0 in sector 0 of the image"
    if struct.unpack_from("<I", header, 8)[0] != 1:
        return None, "header0 does not set disable_rc4"
    offset, size = struct.unpack_from("<H", header, 12)[0], struct.unpack_from("<H", header, 506)[0]
    payload = image[offset * SECTOR:(offset + size) * SECTOR]
    if not size or len(payload) != size * SECTOR:
        return None, f"the image does not hold init_size {size} sectors at init_offset {offset}"
    return payload, None


def image_errors(payload, tpl, bss_start, bss_end):
    errors = []
    if len(payload) > SRAM_IMAGE_LIMIT:
        errors.append(f"init_size is {len(payload)} bytes, beyond the {SRAM_IMAGE_LIMIT} bytes of the BootROM's limit")
    if payload[:4] != TPL_TAG or payload[4:len(tpl)] != tpl[4:]:
        errors.append("the image does not hold this tree's TPL")
    if not len(tpl) <= bss_start <= bss_end:
        errors.append(f".bss at bytes {bss_start}-{bss_end} does not follow the TPL's {len(tpl)} bytes")
    if bss_end > len(payload):
        errors.append(f".bss ends {bss_end} bytes into the image, beyond the {len(payload)} bytes of init_size")
    elif payload[bss_start:bss_end].strip(b"\0"):
        errors.append(".bss does not lie in zero padding")
    return errors


def main():
    if len(sys.argv) != 3:
        sys.exit(f"usage: {sys.argv[0]} UBOOT_TREE IDBLOADER")
    tree = sys.argv[1]
    with open(sys.argv[2], "rb") as f:
        payload, broken = loaded_tpl(f.read())
    if broken:
        sys.exit(f"tpl-sram-check: {broken}")
    with open(f"{tree}/tpl/u-boot-tpl.bin", "rb") as f:
        tpl = f.read()
    elf = f"{tree}/tpl/u-boot-tpl"
    config = open(f"{tree}/.config").read()
    offsets = open(f"{tree}/tpl/include/generated/generic-asm-offsets.h").read()
    symbols = {p[2]: int(p[0], 16) for p in (l.split() for l in run("nm", elf).splitlines()) if len(p) == 3}
    table = functions(run("objdump", "-d", "--no-show-raw-insn", elf))

    stack = value(config, r"^CONFIG_TPL_STACK=(\S+)$", "CONFIG_TPL_STACK")
    malloc = value(config, r"^CONFIG_TPL_SYS_MALLOC_F_LEN=(\S+)$", "CONFIG_TPL_SYS_MALLOC_F_LEN")
    gd = value(offsets, r"^#define GENERATED_GBL_DATA_SIZE (\d+)", "GENERATED_GBL_DATA_SIZE")
    start_sp = ((stack & ~15) - malloc - gd) & ~15
    base, bss_start, bss_end = symbols["_start"], symbols["__bss_start"], symbols["__bss_end"]
    depth, path = deepest(table, "_main")
    before, before_path = deepest(table, "tpl_board_init")
    before += table["board_init_f"][0]
    early = ["board_init_f_init_reserve"] + (["debug_uart_init"] if "debug_uart_init" in table else [])
    before = max(before, *(deepest(table, name)[0] for name in early))

    print(f"image 0x{base:x}-0x{bss_start:x}, .bss 0x{bss_start:x}-0x{bss_end:x}")
    print(f"init_size {len(payload)} bytes, TPL {len(tpl)} bytes, .bss at bytes {bss_start - base}-{bss_end - base}")
    print(f"stack from 0x{start_sp:x} down, above it gd {gd} and malloc {malloc} bytes up to 0x{stack & ~15:x}")
    print(f"free between .bss and the start of the stack: {start_sp - bss_end} bytes")
    print(f"deepest stack: {depth} bytes ({' '.join(path)}); before the watchdog runs: {before} bytes")
    print(f"margin at the deepest point: {start_sp - depth - bss_end} bytes")

    errors = []
    if start_sp != START_SP:
        errors.append(f"the stack starts at 0x{start_sp:x}, not at 0x{START_SP:x} as in the TPL that ran on the panel")
    if value("\n".join(run("objdump", "-d", "--no-show-raw-insn", "--disassemble=board_init_f_alloc_reserve", elf).splitlines()),
             r"sub\s+x0, x0, #(0x[0-9a-f]+)", "reserve in board_init_f_alloc_reserve") != malloc + gd:
        errors.append("board_init_f_alloc_reserve does not reserve malloc + gd")
    if start_sp - depth - bss_end < RESERVE:
        errors.append(f"under {RESERVE} bytes between .bss and the deepest stack")
    errors += image_errors(payload, tpl, bss_start - base, bss_end - base)
    for error in errors:
        print(f"FAIL {error}")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
