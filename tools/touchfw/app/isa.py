import re
import sys
from pathlib import Path

from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs

WIDE_ALLOWED = {"bl", "mrs", "dmb", "dsb", "isb"}
FORBIDDEN = {"cbz", "cbnz", "cpsid", "blx", "svc", "bkpt", "udf"}
TAIL_JUMPS = {(".text.irq3_afe", "bx", "sb")}
PC_WRITERS_ALLOWED = {"pop", "bl", "b", "bx"}
RESERVED = {"r8", "r9", "r10", "sb", "sl"}
RESERVED_WRITERS = {".text.reset_handler"}
NOT_WRITING_FIRST = {"cmp", "cmn", "tst", "bx", "blx", "push"}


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
                problem = None if (p.name, mnemonic, op_str) in TAIL_JUMPS else judge(size, mnemonic, op_str)
                if not problem and p.name not in RESERVED_WRITERS and writes_reserved(mnemonic, op_str):
                    problem = "write to r8-r10, which hold the constants of irq3_afe from the reset on"
                if problem:
                    problems.append(f"{address:#06x} {mnemonic} {op_str}: {problem} ({p.name})")
            if decoded != len(code):
                problems.append(f"{at + decoded:#06x}: bytes that do not decode as Thumb ({p.name})")
    return count, problems


def writes_reserved(mnemonic, op_str):
    base = mnemonic.split(".")[0]
    operands = [operand.strip() for operand in op_str.split(",")]
    if base in NOT_WRITING_FIRST or base.startswith("st") or operands[0] not in RESERVED:
        return False
    return not (base == "mov" and operands == [operands[0]] * 2)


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


ACK_WAIT = "ack_wait"
ACK_ADDRESS = 0x20000010
ACK_VALUE = 0xAB
ACK_PASSES = 37500
ACK_PASS_CYCLES = 10
ACK_FETCH_WORDS = 4
ACK_LINE_BYTES = 16
ACK_OTHER = 0xAA
ACK_NEAR = 0xAC
ACK_RUNS = (
    ("without an acknowledge", ACK_OTHER, {}, ACK_PASSES),
    ("with the acknowledge at entry", ACK_VALUE, {}, 1),
    ("with 0xAC from pass 3 and the acknowledge from pass 7", ACK_OTHER, {3: ACK_NEAR, 7: ACK_VALUE}, 7),
)
TAKEN_BRANCH_EXTRA = 2
RAM_BASE = 0x20000000
RAM_SIZE = 0x1000
CODE_MAP_SIZE = 0x10000


def sim_chip():
    sim = str(Path(__file__).resolve().parents[1] / "sim")
    if sim not in sys.path:
        sys.path.insert(0, sim)
    import chip
    return chip


def branch_target(ins):
    return int(ins.op_str.strip().lstrip("#"), 0)


def ack_loop(image, address, size):
    chip = sim_chip()
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    code = list(cs.disasm(bytes(image[address:address + size]), address))
    back = [ins for ins in code if ins.mnemonic in chip.CONDITIONAL and branch_target(ins) <= ins.address]
    if len(back) != 1:
        return None, [f"{ACK_WAIT}: {len(back)} backward conditional branches, expected exactly one loop"]
    head = branch_target(back[0])
    body = [ins for ins in code if head <= ins.address <= back[0].address]
    problems = []
    if not body or body[0].address != head:
        problems.append(f"{ACK_WAIT}: the loop head {head:#06x} is not an instruction of the function")
    for ins in body[:-1]:
        if ins.mnemonic in ("bl", "b", "bx", "blx", "pop", "push") or (
                ins.mnemonic in chip.CONDITIONAL and branch_target(ins) <= back[0].address):
            problems.append(f"{ACK_WAIT}: {ins.mnemonic} {ins.op_str} inside the loop")
    loads = [ins for ins in body if ins.mnemonic.startswith("ldr") or ins.mnemonic.startswith("ldm")]
    stores = [ins for ins in body if ins.mnemonic.startswith("st")]
    if [ins.mnemonic for ins in loads] != ["ldrb"] or stores:
        problems.append(f"{ACK_WAIT}: the loop must load with exactly one ldrb and store nothing, has "
                        f"{[f'{i.mnemonic} {i.op_str}' for i in loads + stores]}")
    cycles = sum(chip.insn_cycles(ins) for ins in body) + TAKEN_BRANCH_EXTRA
    end = back[0].address + back[0].size
    words = (end - 1) // 4 - head // 4 + 1
    if (end - 1) // ACK_LINE_BYTES != head // ACK_LINE_BYTES:
        problems.append(f"{ACK_WAIT}: the loop {head:#06x}-{end - 1:#06x} crosses a {ACK_LINE_BYTES}-byte flash line")
    if cycles != ACK_PASS_CYCLES:
        problems.append(f"{ACK_WAIT}: {cycles} cycles per pass under the simulator's cycle table, "
                        f"expected {ACK_PASS_CYCLES}")
    if words != ACK_FETCH_WORDS:
        problems.append(f"{ACK_WAIT}: the loop spans {words} fetch words, expected {ACK_FETCH_WORDS}")
    exits = [ins for ins in body if ins.mnemonic in chip.CONDITIONAL and branch_target(ins) > back[0].address]
    if end != address + size or any(branch_target(ins) != end for ins in exits):
        problems.append(f"{ACK_WAIT}: the loop must end the symbol and every exit must go to its end {address + size:#06x}")
    loop = {"head": head, "end": end, "cycles": cycles, "words": words,
            "listing": [f"{ins.mnemonic} {ins.op_str}".strip() for ins in body]}
    return loop, problems


def run_ack_wait(image, entry, head, end, initial, changes):
    from unicorn import (UC_ARCH_ARM, UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MODE_MCLASS,
                         UC_MODE_THUMB, Uc, UcError)
    from unicorn import arm_const
    mu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    mu.mem_map(0, CODE_MAP_SIZE)
    mu.mem_write(0, bytes(image))
    mu.mem_map(RAM_BASE, RAM_SIZE)
    mu.mem_write(ACK_ADDRESS, bytes([initial]))
    mu.reg_write(arm_const.UC_ARM_REG_SP, RAM_BASE + RAM_SIZE)
    mu.reg_write(arm_const.UC_ARM_REG_R7, ACK_ADDRESS)
    state = {"reads": [], "writes": [], "passes": 0, "reads_per_pass": set(), "in_pass": 0}

    def on_code(uc, address, size, data):
        if state["passes"]:
            state["reads_per_pass"].add(state["in_pass"])
        state["passes"] += 1
        state["in_pass"] = 0
        if state["passes"] in changes:
            uc.mem_write(ACK_ADDRESS, bytes([changes[state["passes"]]]))

    def on_read(uc, access, address, size, value, data):
        if RAM_BASE <= address < RAM_BASE + RAM_SIZE:
            state["reads"].append((address, size))
            state["in_pass"] += 1

    def on_write(uc, access, address, size, value, data):
        state["writes"].append((address, size))

    mu.hook_add(UC_HOOK_CODE, on_code, begin=head, end=head)
    mu.hook_add(UC_HOOK_MEM_READ, on_read)
    mu.hook_add(UC_HOOK_MEM_WRITE, on_write)
    try:
        mu.emu_start(entry | 1, end, count=(ACK_PASSES + 10) * ACK_PASS_CYCLES)
    except UcError as e:
        return state, f"stopped with {e}"
    state["reads_per_pass"].add(state["in_pass"])
    if mu.reg_read(arm_const.UC_ARM_REG_PC) != end:
        return state, "did not leave the loop within the instruction limit"
    return state, None


def ack_wait_check(image, functions):
    if ACK_WAIT not in functions:
        return [], [f"{ACK_WAIT}: not a function of the image"]
    address, size = functions[ACK_WAIT]
    loop, problems = ack_loop(image, address, size)
    if loop is None:
        return [], problems
    for label, initial, changes, passes in ACK_RUNS:
        state, failure = run_ack_wait(image, address, loop["head"], loop["end"], initial, changes)
        if failure:
            problems.append(f"{ACK_WAIT} {label}: {failure}")
            continue
        if state["writes"]:
            problems.append(f"{ACK_WAIT} {label}: writes memory {state['writes'][:3]}")
        if set(state["reads"]) != {(ACK_ADDRESS, 1)}:
            problems.append(f"{ACK_WAIT} {label}: RAM reads {sorted(set(state['reads']))[:3]}, expected only the "
                            f"byte {ACK_ADDRESS:#x}")
        if state["reads_per_pass"] != {1}:
            problems.append(f"{ACK_WAIT} {label}: {sorted(state['reads_per_pass'])} reads per pass, expected 1")
        if len(state["reads"]) != passes or state["passes"] != passes:
            problems.append(f"{ACK_WAIT} {label}: {len(state['reads'])} reads in {state['passes']} passes, "
                            f"expected {passes}")
    lines = [f"{ACK_WAIT} loop {loop['head']:#06x}-{loop['end'] - 1:#06x}: {'; '.join(loop['listing'])}",
             f"  {loop['cycles']} cycles per pass (simulator cycle table, taken branch +{TAKEN_BRANCH_EXTRA}), "
             f"{loop['words']} fetch words, one ldrb of {ACK_ADDRESS:#x} per pass, {ACK_PASSES} reads at {ACK_OTHER:#x}, "
             f"1 with the acknowledge at entry, 7 with {ACK_NEAR:#x} from pass 3 and the acknowledge from pass 7" + ("" if not problems else ": problems")]
    return lines, problems
