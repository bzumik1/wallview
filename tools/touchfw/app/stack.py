import re
from dataclasses import dataclass

from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs

import rom

STACK_TOP = 0x20000370
RAM_TOP = 0x20000af0
STACK_BYTES = STACK_TOP - 0x20000070
RELOCATING = "reset_handler"
EXCEPTION_FRAME = 32
REALIGN = 4
PRIORITY = {"IRQ0": 0x00, "IRQ1": 0x00, "IRQ2": 0x00, "IRQ3": 0x80, "IRQ4": 0x40}


class StackError(Exception):
    pass


SCAN_ONLY_PRIORITIES = {PRIORITY["IRQ3"]}
NAKED_FRAMES = {"__aeabi_idivmod": 0, "cb_div": 4, "cb_mod": 4, "cb_row": 24, "raised_map_counter": 16, "diff_sums": 20, "common_mode_rows": 32, "trk_smooth_post": 28, "publish": 20, "reset_handler": 0, "int_release": 0, "trk_rule": 20, "irq4_i2c": 20, "cb_edge": 32, "proximity": 20, "irq1_tick": 0, "irq3_afe": 0}
NAKED = re.compile(r"__attribute__\s*\(\([^()]*\bnaked\b[^()]*\)\)[\w\s*]*?\b(\w+)\s*\(")
ASM_SECTION = re.compile(r"\.pushsection\s+\.text\.(\w+)")
TAIL_JUMPS = {"irq3_afe": "rom_irq3_line_done"}
TRANSIENT_FRAMES = {"mode_loop": 36, "irq4_i2c": 16}
CONDITIONS = {"eq", "ne", "hs", "cs", "lo", "cc", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le"}
SP_READ = re.compile(r"add r[0-7], sp, #(0x[0-9a-f]+|\d+)")
SP_IMMEDIATE = re.compile(r"sp,\s*(?:sp,\s*)?#(0x[0-9a-f]+|\d+)$")


@dataclass
class Phase:
    name: str
    total: int
    main: tuple
    levels: list


@dataclass
class Result:
    peak: int
    budget: int
    phases: list
    hardfault: tuple
    rom_used: list
    lines: list

    @property
    def ok(self):
        return self.peak <= self.budget


def parse_su(text):
    frames = {}
    for line in text.splitlines():
        if not line.strip():
            continue
        where, size, qualifier = line.split("\t")
        name = where.rsplit(":", 1)[1]
        if qualifier.strip() != "static":
            raise StackError(f"{name}: stack usage is {qualifier.strip()}, only static frames are allowed")
        frames[name] = int(size)
    return frames


def naked_frames(frames, sources):
    found, plain = set(), set()
    for text in sources:
        found |= set(NAKED.findall(text))
        plain |= set(ASM_SECTION.findall(text))
    unlisted = sorted((found | plain) - set(NAKED_FRAMES))
    if unlisted:
        raise StackError(f"naked functions without a declared frame: {', '.join(unlisted)}")
    out = dict(frames)
    for name in sorted(found):
        if out.get(name) != 0:
            raise StackError(f"{name}: naked, but -fstack-usage reports {out.get(name)!r} instead of 0")
        out[name] = NAKED_FRAMES[name]
    for name in sorted(plain):
        if name in out:
            raise StackError(f"{name}: written in asm, but -fstack-usage reports {out[name]}")
        out[name] = NAKED_FRAMES[name]
    return out


def registers(op_str):
    return [r.strip() for r in op_str.strip("{} ").split(",") if r.strip()]


def target(op_str):
    return int(op_str.strip().lstrip("#"), 0)


def literal(image, ins):
    match = re.fullmatch(r"(r[0-7]), \[pc, #(0x[0-9a-f]+|\d+)\]", ins.op_str)
    if ins.mnemonic != "ldr" or not match:
        return None, None
    where = ((ins.address + 4) & ~3) + int(match.group(2), 0)
    return match.group(1), int.from_bytes(image[where:where + 4], "little")


def branches(mnemonic):
    return mnemonic in ("b", "bx", "blx") or (mnemonic[:1] == "b" and mnemonic[1:] in CONDITIONS)


def loaded_values(image, found):
    register, value = literal(image, found[0]) if found else (None, None)
    if register is None:
        return {}, 1
    values = {register: value}
    if len(found) > 1 and found[1].mnemonic == "ldm" and found[1].op_str.startswith(f"{register}!, "):
        base = value
        loaded = registers(found[1].op_str.split(", ", 1)[1])
        values = {r: int.from_bytes(image[base + 4 * i:base + 4 * i + 4], "little") for i, r in enumerate(loaded)}
        return values, 2
    return values, 1


def relocated_start(image, name, address, end, cs):
    found = list(cs.disasm(bytes(image[address:address + 6]), address, count=3))
    values, loads = loaded_values(image, found)
    move = found[loads] if len(found) > loads else None
    source = move.op_str.split(", ")[1] if move is not None and move.op_str.startswith("sp, ") else None
    if move is None or move.mnemonic != "mov" or values.get(source) != RAM_TOP:
        raise StackError(f"{name}: does not start with sp = {RAM_TOP:#x}")
    pc = move.address + move.size
    pushed = 0
    rom_calls = {a: e for e in rom.ENTRIES for a in (e.address, e.veneer) if a is not None}
    while pc < end and pushed < RAM_TOP - STACK_TOP:
        ins = next(cs.disasm(bytes(image[pc:pc + 4]), pc, count=1), None)
        if ins is None:
            raise StackError(f"{name}: {pc:#06x} does not decode")
        if ins.mnemonic == "bl":
            callee = rom_calls.get(int(ins.op_str.lstrip("#"), 0))
            if callee is None or RAM_TOP - pushed - callee.stack < STACK_TOP:
                raise StackError(f"{name}: bl {ins.op_str} at {pc:#06x} before the stack image is complete")
        elif ins.mnemonic == "push":
            pushed += 4 * len(registers(ins.op_str))
        elif (branches(ins.mnemonic) or ("sp" in ins.op_str and not SP_READ.fullmatch(f"{ins.mnemonic} {ins.op_str}"))
              or ("pc" in ins.op_str and not literal(image, ins)[0])):
            raise StackError(f"{name}: {ins.mnemonic} {ins.op_str} at {pc:#06x} before the stack image is complete")
        pc += ins.size
    if pushed != RAM_TOP - STACK_TOP:
        raise StackError(f"{name}: pushes {pushed} bytes in its stack image, {RAM_TOP - STACK_TOP} expected")
    return pc


def excursion(image, pc, end, cs):
    depth, deepest, inside = 0, 0, []
    while pc < end:
        ins = next(cs.disasm(bytes(image[pc:pc + 4]), pc, count=1), None)
        if ins is None:
            return None
        mnemonic, op_str = ins.mnemonic, ins.op_str
        amount = SP_IMMEDIATE.fullmatch(op_str)
        if mnemonic == "push":
            depth += 4 * len(registers(op_str))
        elif mnemonic == "pop" and "pc" not in registers(op_str):
            depth -= 4 * len(registers(op_str))
        elif mnemonic == "add" and op_str.startswith("sp,") and amount:
            depth -= int(amount.group(1), 0)
        elif branches(mnemonic) or mnemonic == "bl" or "sp" in op_str or "pc" in op_str:
            return None
        if depth < 0:
            return None
        inside.append((pc, depth))
        deepest = max(deepest, depth)
        pc += ins.size
        if depth == 0:
            return pc, deepest, inside
    return None


def decode_frame(image, name, address, size, code):
    return decode_depths(image, name, address, size, code)[0]


def decode_depths(image, name, address, size, code):
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    end = address + size
    seen = {}
    start = relocated_start(image, name, address, end, cs) if name == RELOCATING else address
    work = [(start, 0, False)]
    deepest = 0
    transient = 0
    while work:
        pc, depth, after_call = work.pop()
        if after_call and (pc == end or not any(a <= pc < b for a, b in code)):
            continue
        if pc in seen:
            if seen[pc] != depth:
                raise StackError(f"{name}: {pc:#06x} reached with {seen[pc]} and {depth} bytes on the stack")
            continue
        if not address <= pc < end:
            raise StackError(f"{name}: branch to {pc:#06x} outside the function")
        seen[pc] = depth
        ins = next(cs.disasm(bytes(image[pc:pc + 4]), pc, count=1), None)
        if ins is None:
            raise StackError(f"{name}: {pc:#06x} does not decode")
        mnemonic, op_str, after = ins.mnemonic, ins.op_str, pc + ins.size
        found = excursion(image, pc, end, cs) if mnemonic == "push" else None
        if found:
            after, excursion_depth, inside = found
            for at, extra in inside[1:]:
                seen[at] = depth + extra
            transient = max(transient, depth + excursion_depth)
            work.append((after, depth, after_call))
            continue
        if mnemonic == "push":
            depth += 4 * len(registers(op_str))
        elif mnemonic == "pop":
            depth -= 4 * len(registers(op_str))
            if "pc" in registers(op_str):
                if depth != 0:
                    raise StackError(f"{name}: returns at {pc:#06x} with {depth} bytes left on the stack")
                continue
        elif mnemonic in ("sub", "add") and op_str.startswith("sp,"):
            amount = SP_IMMEDIATE.fullmatch(op_str)
            if not amount:
                raise StackError(f"{name}: {mnemonic} {op_str} at {pc:#06x} moves sp by an unknown amount")
            depth += int(amount.group(1), 0) * (1 if mnemonic == "sub" else -1)
        elif re.match(r"(mov|ldr|ldm|adds|subs|movs)\b", mnemonic) and op_str.startswith("sp"):
            raise StackError(f"{name}: {mnemonic} {op_str} at {pc:#06x} writes sp")
        deepest = max(deepest, depth)
        if depth < 0:
            raise StackError(f"{name}: pops more than it pushed at {pc:#06x}")
        if mnemonic == "bx":
            if depth != 0:
                raise StackError(f"{name}: returns at {pc:#06x} with {depth} bytes left on the stack")
            continue
        if mnemonic == "b":
            work.append((target(op_str), depth, False))
            continue
        if mnemonic == "bl":
            callee = target(op_str)
            if address <= callee < end:
                work.append((callee, depth, False))
            work.append((after, depth, True))
            continue
        if mnemonic[:1] == "b" and mnemonic[1:] in CONDITIONS:
            work.append((target(op_str), depth, False))
            after_call = False
        work.append((after, depth, after_call))
    return deepest, max(deepest, transient)


def frame_problems(image, functions, frames, code):
    problems = []
    for name in sorted(frames):
        if name not in functions:
            continue
        address, size = functions[name]
        try:
            decoded, transient = decode_depths(image, name, address, size, code)
        except StackError as e:
            problems.append(str(e))
            continue
        if decoded != frames[name]:
            problems.append(f"{name}: frame {frames[name]} bytes in the stack table, {decoded} decoded from the code")
        declared = decoded + TRANSIENT_FRAMES.get(name, 0)
        if transient != declared:
            problems.append(f"{name}: straight-line push excursion to {transient} bytes, {declared} declared in "
                            f"TRANSIENT_FRAMES")
    return problems


class Graph:
    def __init__(self, frames, functions, calls, scan_only=False):
        self.scan_only = scan_only
        self.frames = frames
        self.functions = functions
        self.edges = {}
        for caller, callee in calls:
            if caller is None or callee is None:
                raise StackError(f"call {caller!r} -> {callee!r} cannot be attributed to a function")
            self.edges.setdefault(caller, set()).add(callee)
        for caller in TAIL_JUMPS.keys() & functions.keys():
            self.edges.setdefault(caller, set()).add(TAIL_JUMPS[caller])
        self.memo = {}
        self.rom_used = set()

    def depth(self, name, stack=()):
        if name in self.memo:
            return self.memo[name]
        if name in stack:
            raise StackError("recursion: " + " -> ".join(stack + (name,)))
        if name in rom.BY_SYMBOL:
            result = self.rom_depth(name, stack)
        elif name in self.functions:
            if name not in self.frames:
                raise StackError(f"{name}: no -fstack-usage entry")
            best = (0, ())
            for callee in sorted(self.edges.get(name, ())):
                best = max(best, self.depth(callee, stack + (name,)), key=lambda d: d[0])
            result = (self.frames[name] + best[0], (name,) + best[1])
            transient = self.frames[name] + TRANSIENT_FRAMES.get(name, 0)
            if transient > result[0]:
                result = (transient, (f"{name}[transient {transient}]",))
        else:
            raise StackError(f"call to {name!r}, which is neither our code nor a listed ROM entry")
        self.memo[name] = result
        return result

    def rom_depth(self, name, stack):
        entry = rom.BY_SYMBOL[name]
        self.rom_used.add(name)
        missing = [callback for callback in entry.callbacks if callback not in self.functions]
        if missing:
            raise StackError(f"{name}: callback or hook {', '.join(missing)} is not a function of the image")
        if self.scan_only and not entry.scan:
            return 0, ()
        best = (0, ())
        for callback in entry.callbacks:
            best = max(best, self.depth(callback, stack + (name,)), key=lambda d: d[0])
        return entry.stack + best[0], (f"{name}[{entry.stack}]",) + best[1]


def level_costs(graph, handlers, skip=()):
    levels = []
    for priority in sorted({PRIORITY[n] for n in handlers if n in PRIORITY} - set(skip), reverse=True):
        best = None
        for irq in sorted(n for n in handlers if PRIORITY.get(n) == priority):
            depth, path = graph.depth(handlers[irq])
            cost = EXCEPTION_FRAME + REALIGN + depth
            if best is None or cost > best[0]:
                best = (cost, (irq,) + path)
        levels.append((priority, best))
    return levels


def phase(name, main, levels):
    return Phase(name, main[0] + sum(level[1][0] for level in levels), main, levels)


def analyse(frames, functions, calls, handlers):
    graph = Graph(frames, functions, calls)
    scan_graph = Graph(frames, functions, calls, scan_only=True)
    reset = handlers["reset"]
    phases = [
        phase("scan (IRQ3 may preempt)", scan_graph.depth(reset), level_costs(graph, handlers)),
        phase("outside the scan (no IRQ3)", graph.depth(reset), level_costs(graph, handlers, SCAN_ONLY_PRIORITIES)),
    ]
    hardfault = None
    if "HardFault" in handlers:
        depth, path = graph.depth(handlers["HardFault"])
        hardfault = (EXCEPTION_FRAME + REALIGN + depth, ("HardFault",) + path)
    peak = max(p.total for p in phases)
    lines = ["phases as in touch-firmware.md 12.5: IRQ3 runs only while conversions run, i.e. inside the ROM "
             "entries marked scan"]
    for p in phases:
        lines.append(f"{p.name}: {p.total} bytes")
        lines.append(f"  main path {p.main[0]:4d}: " + " -> ".join(p.main[1]))
        for priority, (cost, path) in p.levels:
            lines.append(f"  priority {priority:#04x} {cost:4d}: {path[0]} (frame {EXCEPTION_FRAME} + realign "
                         f"{REALIGN}) " + " -> ".join(path[1:]))
    lines.append(f"peak {peak} of {STACK_BYTES} bytes, margin {STACK_BYTES - peak}")
    if hardfault:
        lines.append(f"HardFault on top (resets the chip, not counted): {hardfault[0]} bytes, "
                     f"{STACK_BYTES - peak - hardfault[0]} left")
    lines.append("ROM entries reached and their stated bounds:")
    for name in sorted(graph.rom_used):
        entry = rom.BY_SYMBOL[name]
        lines.append(f"  {name} {entry.stack}{' scan' if entry.scan else ''}: {entry.basis}")
    return Result(peak, STACK_BYTES, phases, hardfault, sorted(graph.rom_used), lines)
