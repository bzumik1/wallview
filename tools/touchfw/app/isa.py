import re

from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs

WIDE_ALLOWED = {"bl", "mrs", "dmb", "dsb", "isb"}
FORBIDDEN = {"cbz", "cbnz", "cpsid", "blx", "svc", "bkpt", "udf"}
PC_WRITERS_ALLOWED = {"pop", "bl", "b", "bx"}


def mapping_ranges(symbols, shndx, size):
    marks = sorted((s["value"], s["name"][:2]) for s in symbols
                   if s["shndx"] == shndx and s["name"][:2] in ("$t", "$d"))
    out = []
    for k, (start, kind) in enumerate(marks):
        end = marks[k + 1][0] if k + 1 < len(marks) else size
        if kind == "$t" and end > start:
            out.append((start, end))
    return out


def scan(image, sections, symbols, placements):
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    problems = []
    count = 0
    for p in placements:
        if not p.name.startswith(".text"):
            continue
        for start, end in mapping_ranges(symbols, p.index, p.size):
            at = p.address + start
            code = bytes(image[at:p.address + end])
            decoded = 0
            for address, size, mnemonic, op_str in cs.disasm_lite(code, at):
                decoded += size
                count += 1
                problem = judge(size, mnemonic, op_str)
                if problem:
                    problems.append(f"{address:#06x} {mnemonic} {op_str}: {problem} ({p.name})")
            if decoded != len(code):
                problems.append(f"{at + decoded:#06x}: bytes that do not decode as Thumb ({p.name})")
    return count, problems


def writes_pc(op_str):
    registers = op_str.split("{", 1)[1].split("}")[0] if "{" in op_str else ""
    return op_str.split(",")[0].strip() == "pc" or "pc" in registers.replace(" ", "").split(",")


def judge(size, mnemonic, op_str):
    base = mnemonic.split(".")[0]
    if re.fullmatch(r"it[te]{0,3}", base):
        return "IT block is not ARMv6-M"
    if base == "bx" and op_str.strip() != "lr":
        return "indirect branch other than the return bx lr"
    if base in FORBIDDEN:
        return "not allowed in the application (indirect call, interrupt masking or trap)"
    if base == "msr":
        return "special register write (MSP, PSP, CONTROL, PRIMASK): the application needs none"
    if base not in PC_WRITERS_ALLOWED and writes_pc(op_str):
        return "write to pc other than bl, bx lr or pop {..., pc}"
    if size == 4 and mnemonic not in WIDE_ALLOWED:
        return "32-bit encoding that ARMv6-M does not have"
    return None
