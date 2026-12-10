import re
import struct
import sys

HEADER_SIZE = 0x40
ENTRY = 0x00800000
VALUE = 0xFFFF0000
EXPECTED = {0xFF2B0200 + 4 * i for i in range(18)} | {0xFF2BC080, 0xFF2BC084}
FORBIDDEN = {"x0", "x1", "x2", "x3", "w0", "w1", "w2", "w3", "sp", "wsp", "x29", "x30", "w29", "w30"}


def fail(message):
    print(f"FAIL: {message}")
    sys.exit(1)


def check_header(data):
    if len(data) < HEADER_SIZE:
        fail("shorter than the arm64 Image header")
    code0, code1, text_offset, image_size, flags, res2, res3, res4 = struct.unpack_from("<IIQQQQQQ", data, 0)
    magic = data[56:60]
    res5 = struct.unpack_from("<I", data, 60)[0]
    if code0 != 0x14000000 | (HEADER_SIZE // 4):
        fail(f"code0 {code0:#010x} is not a branch to {HEADER_SIZE:#x}")
    if (code1, text_offset, res2, res3, res4, res5) != (0, 0, 0, 0, 0, 0):
        fail("code1, text_offset or a reserved header field is not 0")
    if image_size != 0x200000:
        fail(f"image_size {image_size:#x} is not 0x200000")
    if flags != 0xA:
        fail(f"flags {flags:#x} are not 0xa (little endian, 4 KiB pages, anywhere)")
    if magic != b"ARMd":
        fail("no ARMd magic")
    if len(data) > image_size:
        fail("larger than image_size")


def parse_imm(text):
    match = re.fullmatch(r"#(0x[0-9a-f]+|\d+)(?:, lsl #(\d+))?", text)
    if not match:
        fail(f"unexpected immediate {text}")
    value = int(match.group(1), 0)
    return value << int(match.group(2) or 0)


def instructions(dis, data):
    found = {}
    for line in dis.splitlines():
        match = re.match(r"^\s*([0-9a-f]+):\t([0-9a-f]{8}) \t(\S+)(?:\t(.*))?$", line)
        if match:
            found[int(match.group(1), 16)] = (int(match.group(2), 16), match.group(3), (match.group(4) or "").split("//")[0].strip())
    code = []
    for address in range(HEADER_SIZE, len(data), 4):
        if address not in found:
            fail(f"no disassembly at {address:#x}")
        word, mnemonic, operands = found[address]
        if word != struct.unpack_from("<I", data, address)[0]:
            fail(f"{address:#x}: the disassembly word {word:#010x} is not the word in the binary")
        code.append((address, mnemonic, operands))
    return code


def run(code):
    regs = {}
    stores = []
    tail = []
    for address, mnemonic, operands in code:
        args = [a.strip() for a in re.split(r",(?![^\[]*\])", operands)] if operands else []
        if tail and mnemonic not in ("isb", "br"):
            fail(f"{address:#x}: {mnemonic} after the barrier")
        if args and args[0] in FORBIDDEN:
            fail(f"{address:#x}: writes {args[0]}")
        if mnemonic == "mov" and len(args) == 2 and args[1].startswith("#"):
            regs[args[0][1:]] = parse_imm(args[1]) & (0xFFFFFFFF if args[0][0] == "w" else 0xFFFFFFFFFFFFFFFF)
        elif mnemonic == "movk" and len(args) >= 2:
            imm = parse_imm(", ".join(args[1:]))
            shift = int(re.search(r"lsl #(\d+)", operands).group(1)) if "lsl" in operands else 0
            reg = args[0][1:]
            if reg not in regs:
                fail(f"{address:#x}: movk on an unset register")
            regs[reg] = (regs[reg] & ~(0xFFFF << shift)) | imm
        elif mnemonic == "str" and len(args) == 2:
            match = re.fullmatch(r"\[x(\d+)(?:, #(0x[0-9a-f]+|\d+))?\]", args[1])
            if not match or not args[0].startswith("w"):
                fail(f"{address:#x}: unexpected store {operands}")
            base = regs.get(match.group(1))
            value = regs.get(args[0][1:])
            if base is None or value is None:
                fail(f"{address:#x}: store from an unset register")
            stores.append((base + int(match.group(2) or "0", 0), value))
        elif mnemonic == "dsb" and operands == "sy" and not tail:
            tail.append("dsb")
        elif mnemonic == "isb" and tail == ["dsb"]:
            tail.append("isb")
        elif mnemonic == "br" and tail == ["dsb", "isb"]:
            target = regs.get(args[0][1:]) if args else None
            if target != ENTRY:
                fail(f"{address:#x}: br to {target!r}, not {ENTRY:#x}")
            if address != code[-1][0]:
                fail(f"{address:#x}: br is not the last instruction")
            return stores
        else:
            fail(f"{address:#x}: unexpected instruction {mnemonic} {operands}")
    fail("no dsb sy; isb; br at the end")


def main():
    if len(sys.argv) != 3:
        print("usage: kexec-shim-check.py SHIM_BIN OBJDUMP_D_OUTPUT", file=sys.stderr)
        sys.exit(2)
    data = open(sys.argv[1], "rb").read()
    check_header(data)
    if len(data) % 4:
        fail("size is not a multiple of 4")
    stores = run(instructions(open(sys.argv[2]).read(), data))
    addresses = [a for a, _ in stores]
    if sorted(addresses) != sorted(EXPECTED) or len(set(addresses)) != len(addresses):
        fail("the stores are not exactly CRU_CLKGATE_CON0-17 and PMUCRU_CLKGATE_CON0-1, once each")
    if any(v != VALUE for _, v in stores):
        fail("a store does not write 0xffff0000")
    print(f"shim ok: arm64 Image header, {len(stores)} stores of {VALUE:#x} to the CRU and PMUCRU gates, dsb sy, isb, br to {ENTRY:#010x}, x0-x3, sp, x29 and x30 untouched, disassembly matches the binary")


main()
