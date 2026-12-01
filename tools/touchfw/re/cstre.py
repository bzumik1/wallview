#!/usr/bin/env python3
import argparse
import re
import struct
import sys
from collections import defaultdict
from pathlib import Path

from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
from capstone.arm import (
    ARM_CC_AL,
    ARM_INS_ADR,
    ARM_INS_B,
    ARM_INS_BL,
    ARM_INS_BLX,
    ARM_INS_BX,
    ARM_INS_POP,
    ARM_OP_IMM,
    ARM_OP_MEM,
    ARM_OP_REG,
)

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
FW_DIR = REPO / "local" / "firmware" / "hynitron"
DEFAULT_FLASH = FW_DIR / "cst226se-vendor-0x03000001.bin"
DEFAULT_ROM = FW_DIR / "rom" / "rom.bin"
DEFAULT_SYMBOLS = HERE / "symbols.tsv"
DEFAULT_OUT = REPO / "out" / "touchfw-re"

FLASH_SIZE = 0x1E00
ROM_BASE, ROM_END = 0x8000, 0xE000
CFG_BASE, CFG_END = 0x1604, 0x196C
TRAILER_BASE = 0x1DD4
VECTOR_WORDS = 21
VENEER_BASE, VENEER_END = 0xDF18, 0xDFF0
CFG_POINTER = 0x20000AE8
I2C_RANGES = [(0xD000, 0xD050), (0xD100, 0xD120), (0xD1F0, 0xD213), (0xD220, 0xD240), (0xA000, 0xA214), (0xC000, 0xC3FF)]
ARG_REGS = {"r0", "r1", "r2", "r3", "r12", "lr"}
NAMING_RANGE_LIMIT = 0x400
SYMBOL_COLUMNS = ["address", "region", "name", "role", "confidence", "doc"]


MAX_ALTERNATIVES = 4
ARRAY_GAP = 8


def as_ints(value):
    if isinstance(value, int):
        return [value]
    if isinstance(value, tuple) and value[0] == "alt":
        return sorted(value[1])
    return None


def from_ints(values):
    values = {v & 0xFFFFFFFF for v in values}
    if len(values) == 1:
        return values.pop()
    if len(values) <= MAX_ALTERNATIVES and all(region_of(v) and v >= 0x100 for v in values):
        return ("alt", frozenset(values))
    return None


def pointer_bases(value):
    if isinstance(value, tuple) and value[0] == "ptr":
        return sorted(value[1])
    return as_ints(value)


def merge_values(a, b):
    if a == b:
        return a
    ia, ib = pointer_bases(a), pointer_bases(b)
    if ia is None or ib is None:
        return None
    union = set(ia) | set(ib)
    widen = any(isinstance(v, tuple) and v[0] == "ptr" for v in (a, b))
    if not widen:
        merged = from_ints(union)
        if merged is not None or len(union) <= MAX_ALTERNATIVES:
            return merged
    if not all(region_of(v) and v >= 0x100 for v in union):
        return None
    bases = []
    for v in sorted(union):
        if not bases or v - bases[-1][-1] > ARRAY_GAP:
            bases.append([v])
        else:
            bases[-1].append(v)
    if len(bases) > MAX_ALTERNATIVES:
        return None
    return ("ptr", frozenset(group[0] for group in bases))


def region_of(addr):
    if 0 <= addr < FLASH_SIZE:
        return "flash"
    if ROM_BASE <= addr < ROM_END:
        return "rom"
    if 0x20000000 <= addr < 0x20010000:
        return "ram"
    if 0x40000000 <= addr < 0x40010000 or 0xE000E000 <= addr < 0xE000F000:
        return "mmio"
    return None


def is_code_region(addr):
    return (4 * VECTOR_WORDS <= addr < CFG_BASE) or (CFG_END <= addr < TRAILER_BASE) or (ROM_BASE <= addr < ROM_END)


def hx(v):
    return f"0x{v:04x}" if v < 0x10000 else f"0x{v:08x}"


def parse_address(text):
    text = text.strip()
    if "-" in text:
        lo, hi = text.split("-", 1)
        return int(lo, 16), int(hi, 16)
    v = int(text, 16)
    return v, v


class Symbols:
    def __init__(self, path):
        self.rows = []
        self.exact = {}
        self.ranges = []
        if not path or not Path(path).exists():
            return
        for lineno, line in enumerate(Path(path).read_text().splitlines(), 1):
            if not line.strip() or line.startswith("address\t"):
                continue
            cells = line.split("\t")
            cells += [""] * (len(SYMBOL_COLUMNS) - len(cells))
            row = dict(zip(SYMBOL_COLUMNS, cells))
            row["line"] = lineno
            try:
                lo, hi = parse_address(row["address"])
            except ValueError:
                row["error"] = "bad address"
                self.rows.append(row)
                continue
            row["lo"], row["hi"] = lo, hi
            self.rows.append(row)
            if lo == hi:
                self.exact.setdefault(lo, []).append(row)
            else:
                self.ranges.append(row)
        self.ranges.sort(key=lambda r: r["hi"] - r["lo"])

    def name(self, addr, region=None):
        rows = self.exact.get(addr)
        if rows:
            matching = [r for r in rows if region is None or r["region"] == region] or rows
            return matching[0]["name"]
        for r in self.ranges:
            if r["lo"] <= addr <= r["hi"] and (region is None or r["region"] == region):
                if addr == r["lo"]:
                    return r["name"]
                if r["hi"] - r["lo"] < NAMING_RANGE_LIMIT:
                    return f"{r['name']}+0x{addr - r['lo']:x}"
        return None

    def known(self, addr, region=None):
        if any(region is None or r["region"] == region for r in self.exact.get(addr, [])):
            return True
        return any(r["lo"] <= addr <= r["hi"] and (region is None or r["region"] == region) for r in self.ranges)


class Memory:
    def __init__(self, flash, rom):
        self.flash = flash
        self.rom = rom

    def read(self, addr, n):
        if 0 <= addr and addr + n <= len(self.flash):
            return self.flash[addr:addr + n]
        if self.rom and ROM_BASE <= addr and addr + n <= ROM_BASE + len(self.rom):
            return self.rom[addr - ROM_BASE:addr - ROM_BASE + n]
        return None

    def word(self, addr):
        b = self.read(addr, 4)
        return struct.unpack("<I", b)[0] if b else None

    def byte(self, addr):
        b = self.read(addr, 1)
        return b[0] if b else None


class Analysis:
    def __init__(self, memory, symbols):
        self.mem = memory
        self.sym = symbols
        self.md = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
        self.md.detail = True
        self.cache = {}
        self.insns = {}
        self.literals = {}
        self.switch_tables = {}
        self.functions = {}
        self.entry_kind = {}
        self.calls = defaultdict(set)
        self.callers = defaultdict(set)
        self.accesses = []
        self.pointer_stores = {}
        self.indirect_calls = []
        self.notes = {}
        self.bad = []
        self.constant_words = {CFG_POINTER: CFG_BASE}

    def decode(self, addr):
        if addr in self.cache:
            return self.cache[addr]
        code = self.mem.read(addr, 4) or self.mem.read(addr, 2)
        insn = None
        if code:
            insn = next(self.md.disasm(code, addr, count=1), None)
        self.cache[addr] = insn
        return insn

    def is_switch_helper(self, addr):
        seq = []
        a = addr
        for _ in range(4):
            i = self.decode(a)
            if not i:
                return False
            seq.append((i.mnemonic, i.op_str))
            a += i.size
        return seq == [("push", "{r4, r5}"), ("mov", "r4, lr"), ("subs", "r4, r4, #1"), ("ldrb", "r5, [r4]")]

    def veneer_target(self, addr):
        a, b, c = self.decode(addr), None, None
        if a and a.mnemonic == "push" and a.op_str == "{r4, lr}":
            b = self.decode(addr + 2)
        if b and b.id == ARM_INS_BL:
            c = self.decode(addr + 6)
        if c and c.mnemonic == "pop" and c.op_str == "{r4, pc}":
            return b.operands[0].imm
        return None

    def add_entry(self, addr, kind):
        if addr not in self.entry_kind and self.mem.read(addr, 2) is not None:
            self.entry_kind[addr] = kind
            self.queue.append(addr)

    def run(self):
        self.queue = []
        for i in range(1, VECTOR_WORDS):
            v = self.mem.word(4 * i)
            if v and v & 1:
                self.add_entry(v & ~1, f"vector {i}")
        if self.mem.rom:
            for a in range(VENEER_BASE, VENEER_END, 8):
                if self.veneer_target(a) is not None:
                    self.add_entry(a, "veneer table")
        while self.queue:
            while self.queue:
                entry = self.queue.pop()
                if entry not in self.functions:
                    self.functions[entry] = self.walk(entry)
            for value in sorted(v for v in set(self.literals.values()) if v is not None):
                self.consider_pointer(value)
        self.live = set(self.functions)
        for row in self.sym.rows:
            addr = row.get("lo")
            if addr is not None and row.get("lo") == row.get("hi") and row["region"] in ("flash", "rom") \
                    and is_code_region(addr) and addr not in self.insns and addr not in self.literals \
                    and any(self.mem.read(addr, 4) or b"") and not row["name"].startswith(("lit_", "tab_", "cfg")):
                self.add_entry(addr, "symbols.tsv only (no live path)")
        while self.queue:
            entry = self.queue.pop()
            if entry not in self.functions:
                self.functions[entry] = self.walk(entry)
        self.dataflow_all()

    def consider_pointer(self, value):
        if value is None or not value & 1:
            return
        target = value & ~1
        if target in self.entry_kind or not is_code_region(target) or self.mem.read(target, 2) is None:
            return
        if self.mem.read(target, 2) == b"\x00\x00" or target in self.insns:
            return
        insn = self.decode(target)
        if insn and insn.mnemonic in ("push", "movs", "ldr", "mov", "adds", "subs", "ldrb", "cmp", "lsls", "b", "bx", "str"):
            self.add_entry(target, "pointer")

    def walk(self, entry):
        body = set()
        work = [entry]
        while work:
            addr = work.pop()
            if addr in body:
                continue
            insn = self.decode(addr)
            if insn is None:
                self.bad.append((entry, addr))
                continue
            body.add(addr)
            self.insns[addr] = insn
            for succ in self.successors(entry, insn):
                if succ not in body:
                    work.append(succ)
        return body

    def successors(self, entry, insn):
        nxt = insn.address + insn.size
        lit = self.literal_address(insn)
        if lit is not None:
            self.literals[lit] = self.mem.word(lit)
        if insn.id == ARM_INS_B:
            target = insn.operands[0].imm
            if insn.cc != ARM_CC_AL:
                return [target, nxt]
            if region_of(target) != region_of(entry):
                self.record_call(insn.address, target, entry, "tail")
                return []
            return [target]
        if insn.id == ARM_INS_BL:
            target = insn.operands[0].imm
            if self.is_switch_helper(target):
                self.record_call(insn.address, target, entry, "switch")
                return self.switch_targets(insn.address, nxt)
            self.record_call(insn.address, target, entry, "call")
            return [nxt]
        if insn.id == ARM_INS_BX:
            return []
        if insn.id == ARM_INS_POP and any(insn.reg_name(op.reg) == "pc" for op in insn.operands if op.type == ARM_OP_REG):
            return []
        if insn.mnemonic == "mov" and insn.op_str.startswith("pc,"):
            return []
        if insn.mnemonic in ("udf", "bkpt"):
            return []
        return [nxt]

    def switch_targets(self, site, table):
        count = self.mem.byte(table)
        if count is None:
            return []
        offsets = self.mem.read(table + 1, count + 1) or b""
        targets = [table + 2 * o for o in offsets]
        self.switch_tables[site] = (table, count, targets)
        return targets

    def record_call(self, site, target, entry, kind):
        self.calls[entry].add((site, target, kind))
        self.callers[target].add((site, entry, kind))
        if target not in self.entry_kind and region_of(target) in ("flash", "rom"):
            self.add_entry(target, kind)

    @staticmethod
    def literal_address(insn):
        if insn.mnemonic.startswith("ldr") and len(insn.operands) == 2 and insn.operands[1].type == ARM_OP_MEM:
            mem = insn.operands[1].mem
            if insn.reg_name(mem.base) == "pc":
                return ((insn.address + 4) & ~3) + mem.disp
        return None

    def function_of(self, addr):
        owners = [e for e, body in self.functions.items() if addr in body]
        return min(owners, key=lambda e: (addr - e) if e <= addr else 1 << 30) if owners else None

    def dataflow_all(self):
        self.owner = {}
        for entry in sorted(self.functions):
            for a in self.functions[entry]:
                self.owner.setdefault(a, entry)
        self.constant_words = {CFG_POINTER: CFG_BASE}
        for _ in range(3):
            self.accesses, self.indirect_calls, self.notes = [], [], {}
            for entry in sorted(self.functions):
                self.dataflow(entry, record=True)
            self.constant_words.update(self.find_constant_words())

    def find_constant_words(self):
        writes = defaultdict(set)
        for _, _, addr, kind, width, value in self.accesses:
            if region_of(addr) == "ram" and kind.startswith("W"):
                writes[addr].add((kind, width, value))
        found = {}
        for addr, ws in writes.items():
            if len(ws) == 1:
                kind, width, value = next(iter(ws))
                if kind == "W" and width == 4 and isinstance(value, int) and region_of(value) in ("flash", "rom", "ram") \
                        and not any(a < addr < a + w for a, w in ((x[2], x[4]) for x in self.accesses if x[3].startswith("W"))):
                    found[addr] = value
        return found

    def preds_succs(self, body):
        succs = {}
        for a in body:
            insn = self.insns[a]
            nxt = a + insn.size
            out = []
            if insn.id == ARM_INS_B:
                t = insn.operands[0].imm
                out = [t, nxt] if insn.cc != ARM_CC_AL else [t]
            elif insn.id == ARM_INS_BL and a in self.switch_tables:
                out = self.switch_tables[a][2]
            elif insn.id == ARM_INS_BL or insn.id == ARM_INS_BLX:
                out = [nxt]
            elif insn.id == ARM_INS_BX or (insn.id == ARM_INS_POP and "pc" in insn.op_str):
                out = []
            else:
                out = [nxt]
            succs[a] = [s for s in out if s in body]
        return succs

    def dataflow(self, entry, record):
        body = self.functions[entry]
        if entry not in body:
            return
        succs = self.preds_succs(body)
        state_in = {entry: {"sp": ("sp", 0)}}
        work = [entry]
        while work:
            a = work.pop()
            out = self.transfer(self.insns[a], dict(state_in[a]), record=False)
            for s in succs[a]:
                if s not in state_in:
                    state_in[s] = dict(out)
                    work.append(s)
                else:
                    merged = {k: merge_values(v, out[k]) for k, v in state_in[s].items() if k in out}
                    merged = {k: v for k, v in merged.items() if v is not None}
                    if merged != state_in[s]:
                        state_in[s] = merged
                        work.append(s)
        if record:
            for a in sorted(body):
                if self.owner.get(a) == entry and a in state_in:
                    self.transfer(self.insns[a], dict(state_in[a]), record=True)

    def note(self, addr, text):
        if text:
            self.notes.setdefault(addr, [])
            if text not in self.notes[addr]:
                self.notes[addr].append(text)

    def stack_transfer(self, insn, st):
        name = insn.reg_name
        ops = insn.operands
        m = insn.mnemonic
        sp = st.get("sp")
        sp = sp[1] if isinstance(sp, tuple) else None
        if m in ("push", "pop"):
            regs = [name(o.reg) for o in ops]
            if sp is None:
                for r in regs:
                    st.pop(r, None)
                return st
            if m == "push":
                sp -= 4 * len(regs)
                for i, r in enumerate(regs):
                    self.set_slot(st, sp + 4 * i, st.get(r))
            else:
                for i, r in enumerate(regs):
                    v = st.get(("slot", sp + 4 * i))
                    if r == "pc":
                        continue
                    if v is None:
                        st.pop(r, None)
                    else:
                        st[r] = v
                sp += 4 * len(regs)
            st["sp"] = ("sp", sp)
            return st
        if m in ("add", "sub", "adds", "subs") and name(ops[0].reg) == "sp" and ops[-1].type == ARM_OP_IMM:
            if sp is not None:
                st["sp"] = ("sp", sp + ops[-1].imm if m.startswith("add") else sp - ops[-1].imm)
            return st
        base = name(ops[1].mem.base) if len(ops) == 2 and ops[1].type == ARM_OP_MEM else None
        base_value = st.get(base) if base else None
        if m.startswith(("ldr", "str")) and base and (base == "sp" or (isinstance(base_value, tuple) and base_value[0] == "stack")) \
                and not ops[1].mem.index:
            reg = name(ops[0].reg)
            origin = sp if base == "sp" else base_value[1]
            if origin is None:
                if m.startswith("ldr"):
                    st.pop(reg, None)
                return st
            off = origin + ops[1].mem.disp
            if m == "ldr":
                v = st.get(("slot", off))
                if v is None:
                    st.pop(reg, None)
                else:
                    st[reg] = v
            elif m.startswith("ldr"):
                st.pop(reg, None)
            elif m == "str":
                self.set_slot(st, off, st.get(reg))
            else:
                self.set_slot(st, off & ~3, None)
            return st
        if any(o.type == ARM_OP_REG and name(o.reg) == "sp" for o in ops[1:]):
            dest = name(ops[0].reg)
            extra = ops[-1].imm if ops[-1].type == ARM_OP_IMM else 0 if len(ops) == 2 or m in ("mov", "movs") else None
            if sp is not None and extra is not None and m in ("add", "adds", "mov", "movs"):
                st[dest] = ("stack", sp + extra)
            else:
                st.pop(dest, None)
            return st
        return None

    @staticmethod
    def set_slot(st, off, value):
        if value is None:
            st.pop(("slot", off), None)
        else:
            st[("slot", off)] = value

    def transfer(self, insn, st, record):
        name = insn.reg_name
        ops = insn.operands
        m = insn.mnemonic
        stacked = self.stack_transfer(insn, st)
        if stacked is not None:
            return stacked
        _, written = insn.regs_access()
        written = {name(r) for r in written}
        result = {}
        lit = self.literal_address(insn)
        if lit is not None:
            value = self.mem.word(lit)
            if value is not None:
                result[name(ops[0].reg)] = value
                if record:
                    self.note(insn.address, f"={self.describe_value(value)}")
                    self.record_value_ref(insn.address, value)
        elif insn.id == ARM_INS_ADR:
            result[name(ops[0].reg)] = ((insn.address + 4) & ~3) + ops[1].imm
        elif m in ("movs", "mov") and len(ops) == 2 and ops[1].type == ARM_OP_IMM:
            result[name(ops[0].reg)] = ops[1].imm
        elif m in ("movs", "mov") and len(ops) == 2 and ops[1].type == ARM_OP_REG:
            src = st.get(name(ops[1].reg))
            if src is not None:
                result[name(ops[0].reg)] = src
        elif m in ("adds", "subs", "add", "sub") and all(o.type in (ARM_OP_REG, ARM_OP_IMM) for o in ops):
            vals = [as_ints(st.get(name(o.reg))) if o.type == ARM_OP_REG else [o.imm] for o in ops]
            if len(ops) == 2:
                vals = [vals[0], vals[0], vals[1]]
            base = st.get(name(ops[1].reg)) if len(ops) == 3 and ops[1].type == ARM_OP_REG else st.get(name(ops[0].reg))
            step = ops[-1].imm if ops[-1].type == ARM_OP_IMM else None
            if isinstance(base, tuple) and base[0] == "ptr" and step is not None:
                result[name(ops[0].reg)] = ("ptr", frozenset((b + step if m.startswith("add") else b - step) & 0xFFFFFFFF for b in base[1]))
            elif vals[1] is not None and vals[2] is not None:
                combined = from_ints(a + b if m.startswith("add") else a - b for a in vals[1] for b in vals[2])
                if combined is not None:
                    result[name(ops[0].reg)] = combined
        elif m in ("lsls", "lsrs") and len(ops) == 3 and ops[2].type == ARM_OP_IMM:
            v = st.get(name(ops[1].reg))
            if isinstance(v, int):
                result[name(ops[0].reg)] = (v << ops[2].imm if m == "lsls" else v >> ops[2].imm) & 0xFFFFFFFF
        elif m.startswith(("ldr", "str")) and len(ops) == 2 and ops[1].type == ARM_OP_MEM:
            addrs = self.effective_addresses(insn, ops[1].mem, st)
            for addr in addrs if addrs and len(addrs) > 1 else ():
                kind = "R" if m.startswith("ldr") else "W"
                width = 1 if m.endswith(("b", "sb")) else 2 if m.endswith(("h", "sh")) else 4
                if record:
                    self.record_access(insn, addr, kind + "?", width, None)
            addr = addrs[0] if addrs and len(addrs) == 1 else None
            if addr is not None:
                kind = "R" if m.startswith("ldr") else "W"
                width = 1 if m.endswith(("b", "sb")) else 2 if m.endswith(("h", "sh")) else 4
                if kind == "R":
                    if width == 4 and addr in self.constant_words:
                        result[name(ops[0].reg)] = self.constant_words[addr]
                    else:
                        result[name(ops[0].reg)] = ("mem", addr)
                if record:
                    value = st.get(name(ops[0].reg)) if kind == "W" else None
                    self.record_access(insn, addr, kind, width, value)
            elif record and isinstance(st.get(name(ops[1].mem.base)), tuple) and st.get(name(ops[1].mem.base))[0] == "ptr":
                kind = ("R" if m.startswith("ldr") else "W") + "+i"
                width = 1 if m.endswith(("b", "sb")) else 2 if m.endswith(("h", "sh")) else 4
                for b in sorted(st.get(name(ops[1].mem.base))[1]):
                    self.record_access(insn, (b + (0 if ops[1].mem.index else ops[1].mem.disp)) & 0xFFFFFFFF, kind, width, None)
            elif record and ops[1].mem.index and not addrs:
                base = as_ints(st.get(name(ops[1].mem.base)))
                index = as_ints(st.get(name(ops[1].mem.index)))
                known = base if base and region_of(base[0]) else index if index and region_of(index[0]) else None
                for k in known or ():
                    kind = ("R" if m.startswith("ldr") else "W") + "+i"
                    width = 1 if m.endswith(("b", "sb")) else 2 if m.endswith(("h", "sh")) else 4
                    self.record_access(insn, k, kind, width, None)
        if insn.id in (ARM_INS_BL, ARM_INS_BLX):
            if record and insn.id == ARM_INS_BLX:
                target = st.get(name(ops[0].reg))
                self.record_indirect(insn, target)
            for r in ("r0", "r1", "r2", "r3"):
                v = st.get(r)
                if isinstance(v, tuple) and v[0] == "stack":
                    self.set_slot(st, v[1], None)
            for r in ({"r3", "lr"} if insn.address in self.switch_tables else ARG_REGS):
                st.pop(r, None)
        for r in written:
            if r != "sp":
                st.pop(r, None)
        st.update(result)
        return st

    def effective_addresses(self, insn, mem, st):
        base = insn.reg_name(mem.base)
        if base in ("pc", "sp"):
            return None
        b = as_ints(st.get(base))
        if b is None:
            return None
        offsets = as_ints(st.get(insn.reg_name(mem.index))) if mem.index else [mem.disp]
        if offsets is None:
            return None
        return sorted({(x + y) & 0xFFFFFFFF for x in b for y in offsets})

    def record_access(self, insn, addr, kind, width, value):
        entry = self.owner.get(insn.address)
        self.accesses.append((insn.address, entry, addr, kind, width, value if isinstance(value, int) else None))
        text = self.describe(addr) if CFG_BASE <= addr < CFG_END else f"[{self.describe(addr)}]"
        if kind.endswith("+i"):
            text += "+index"
        if kind.endswith("?"):
            text += " (one of several)"
        if kind == "W" and isinstance(value, int):
            text += f" <- {self.describe_value(value)}"
            if value & 1 and (value & ~1) in self.functions:
                self.pointer_stores[addr] = value & ~1
        self.note(insn.address, text)

    def record_indirect(self, insn, target):
        if isinstance(target, tuple) and target[0] == "mem":
            slot = target[1]
            fn = self.pointer_stores.get(slot)
            self.indirect_calls.append((insn.address, self.owner.get(insn.address), slot, fn))
            self.note(insn.address, f"via [{self.describe(slot)}]" + (f" -> {self.fname(fn)}" if fn is not None else ""))
        elif isinstance(target, int):
            self.indirect_calls.append((insn.address, self.owner.get(insn.address), None, target & ~1))
            self.note(insn.address, f"-> {self.fname(target & ~1)}")

    def record_value_ref(self, site, value):
        if value & 1 and (value & ~1) in self.functions:
            self.callers[value & ~1].add((site, self.owner.get(site), "pointer"))

    def fname(self, addr):
        if addr is None:
            return "?"
        n = self.sym.name(addr, region_of(addr))
        if n:
            return f"{hx(addr)} {n}"
        vt = self.veneer_target(addr) if VENEER_BASE <= addr < VENEER_END else None
        if vt is not None:
            inner = self.sym.name(vt, "rom")
            return f"{hx(addr)} veneer->{hx(vt)}" + (f" {inner}" if inner else "")
        return hx(addr)

    def describe(self, addr):
        n = self.sym.name(addr, region_of(addr))
        if CFG_BASE <= addr < CFG_END:
            cfg = f"cfg[0x{addr - CFG_BASE:02x}]"
            return f"{cfg} {n}" if n and n != "cfg" and not n.startswith(("cfg+", "cfg[")) else cfg
        return f"{hx(addr)} {n}" if n else hx(addr)

    def describe_value(self, value):
        r = region_of(value)
        if r in ("ram", "mmio") or (r in ("flash", "rom") and value >= 0x100):
            if value & 1 and (value & ~1) in self.functions:
                return f"{hx(value)} &{self.fname(value & ~1)}"
            if CFG_BASE <= value < CFG_END:
                return f"{hx(value)} &{self.describe(value)}"
            return self.describe(value)
        return f"{hx(value)} ({value})" if value > 9 else str(value)


def load_analysis(args):
    flash = Path(args.flash).read_bytes()
    rom = Path(args.rom).read_bytes() if args.rom and Path(args.rom).exists() else None
    if rom is None:
        print(f"warning: ROM dump {args.rom} not found, analysing the flash image only", file=sys.stderr)
    analysis = Analysis(Memory(flash, rom), Symbols(args.symbols))
    analysis.run()
    return analysis


def function_header(an, entry):
    lines = [f"; ---- function {an.fname(entry)}   [{region_of(entry)}, entry from {an.entry_kind.get(entry, '?')}]"]
    row = (an.sym.exact.get(entry) or [None])[0]
    if row:
        lines.append(f";      role: {row['role']} {row['confidence']} {row['doc']}".rstrip())
    vt = an.veneer_target(entry) if VENEER_BASE <= entry < VENEER_END else None
    if vt is not None:
        lines.append(f";      veneer to {an.fname(vt)}")
    callers = sorted(an.callers.get(entry, ()))
    if callers:
        lines.append(";      called by: " + ", ".join(f"{hx(s)}({k})" for s, _, k in callers))
    callees = sorted({t for _, t, _ in an.calls.get(entry, ())})
    if callees:
        lines.append(";      calls: " + ", ".join(an.fname(t) for t in callees))
    return lines


def render_insn(an, addr):
    insn = an.insns[addr]
    text = f"{addr:05x}  {insn.bytes.hex():<8}  {insn.mnemonic:<6} {insn.op_str}"
    notes = list(an.notes.get(addr, []))
    if insn.id in (ARM_INS_BL, ARM_INS_B) and insn.operands and insn.operands[0].type == ARM_OP_IMM:
        target = insn.operands[0].imm
        if addr in an.switch_tables:
            table, count, targets = an.switch_tables[addr]
            notes.append(f"switch on r3, {count} cases + default, table {hx(table)}: " + " ".join(hx(t) for t in targets))
        elif target in an.functions or insn.id == ARM_INS_BL:
            notes.append(an.fname(target))
    if notes:
        text = f"{text:<44} ; " + "; ".join(notes)
    return text


def render_region(an, lo, hi, out):
    addrs = sorted(a for a in an.insns if lo <= a < hi)
    covered = set()
    for a in addrs:
        covered.update(range(a, a + an.insns[a].size))
    for lit in an.literals:
        if lo <= lit < hi:
            covered.update(range(lit, lit + 4))
    for site, (table, count, _) in an.switch_tables.items():
        if lo <= table < hi:
            covered.update(range(table, table + count + 2))
    events = sorted(set(addrs) | {l for l in an.literals if lo <= l < hi} | {t for t, _, _ in an.switch_tables.values() if lo <= t < hi})
    cursor = lo
    for a in events:
        if a > cursor:
            render_gap(an, cursor, a, covered, out)
        if a in an.functions:
            out.append("")
            out.extend(function_header(an, a))
        if a in an.insns:
            out.append(render_insn(an, a))
            cursor = max(cursor, a + an.insns[a].size)
        elif a in an.literals:
            v = an.literals[a]
            if v is not None:
                out.append(f"{a:05x}  .word {hx(v):<12}               ; {an.describe_value(v)}")
            cursor = max(cursor, a + 4)
        else:
            table = next(t for t in an.switch_tables.values() if t[0] == a)
            out.append(f"{a:05x}  .switch_table count={table[1]}")
            cursor = max(cursor, a + table[1] + 2)
    if cursor < hi:
        render_gap(an, cursor, hi, covered, out)


def render_gap(an, lo, hi, covered, out):
    data = an.mem.read(lo, hi - lo) or b""
    if not data:
        return
    if all(b == 0 for b in data):
        out.append(f";      zero {hx(lo)}-{hx(hi - 1)} ({hi - lo} bytes)")
        return
    if CFG_BASE <= lo < CFG_END:
        out.append(f";      configuration data {hx(lo)}-{hx(hi - 1)} = cfg[0x{lo - CFG_BASE:02x}..0x{hi - 1 - CFG_BASE:02x}]")
        return
    out.append(f";      not reached by any static path {hx(lo)}-{hx(hi - 1)} ({hi - lo} bytes)")


def cmd_listing(args):
    an = load_analysis(args)
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    stem = Path(args.flash).stem
    lines = [f"; CST226SE annotated listing, flash {Path(args.flash).name}" + (f", ROM {Path(args.rom).name}" if an.mem.rom else ""),
             "; generated by tools/touchfw/re/cstre.py; vendor-derived, never commit", ""]
    lines.append("; ==== flash 0x0000-0x1dff")
    render_region(an, 4 * VECTOR_WORDS, FLASH_SIZE, lines)
    if an.mem.rom:
        lines.append("")
        lines.append("; ==== ROM 0x8000-0xdfff")
        render_region(an, ROM_BASE, ROM_BASE + len(an.mem.rom), lines)
    listing = out_dir / f"{stem}.lst"
    listing.write_text("\n".join(lines) + "\n")
    write_tables(an, out_dir, stem)
    print(f"wrote {listing} and {stem}.functions.tsv, {stem}.xrefs.tsv, {stem}.cfg.tsv, {stem}.coverage.txt in {out_dir}")
    print(f"{len(an.functions)} functions, {len(an.insns)} instructions, {len(an.accesses)} resolved memory accesses, "
          f"{len(an.indirect_calls)} indirect calls, {len(an.bad)} undecodable branch targets")


def write_tables(an, out_dir, stem):
    rows = ["entry\tregion\tname\tentry_kind\tinstructions\tcallers\tcallees"]
    for e in sorted(an.functions):
        callers = sorted({hx(s) for s, _, _ in an.callers.get(e, ())})
        callees = sorted({hx(t) for _, t, _ in an.calls.get(e, ())})
        rows.append(f"{hx(e)}\t{region_of(e)}\t{an.sym.name(e, region_of(e)) or ''}\t{an.entry_kind.get(e, '')}\t"
                    f"{len(an.functions[e])}\t{' '.join(callers)}\t{' '.join(callees)}")
    (out_dir / f"{stem}.functions.tsv").write_text("\n".join(rows) + "\n")
    rows = ["site\tsite_region\tfunction\ttarget\ttarget_region\tkind\twidth\tvalue\tname"]
    for site, entry, addr, kind, width, value in sorted(an.accesses):
        rows.append(f"{hx(site)}\t{region_of(site)}\t{hx(entry) if entry is not None else ''}\t{hx(addr)}\t{region_of(addr) or ''}\t"
                    f"{kind}\t{width}\t{hx(value) if value is not None else ''}\t{an.describe(addr)}")
    for target, sites in sorted(an.callers.items()):
        for site, entry, kind in sorted(sites, key=lambda s: s[0]):
            rows.append(f"{hx(site)}\t{region_of(site)}\t{hx(entry) if entry is not None else ''}\t{hx(target)}\t{region_of(target)}\t{kind}\t\t\t{an.fname(target)}")
    for site, entry, slot, fn in an.indirect_calls:
        rows.append(f"{hx(site)}\t{region_of(site)}\t{hx(entry) if entry is not None else ''}\t{hx(fn) if fn is not None else ''}\t"
                    f"{region_of(fn) if fn is not None else ''}\tindirect\t\t{hx(slot) if slot is not None else ''}\t{an.fname(fn) if fn is not None else ''}")
    (out_dir / f"{stem}.xrefs.tsv").write_text("\n".join(rows) + "\n")
    readers = cfg_readers(an)
    rows = ["cfg_index\tfile_offset\tflash_sites\trom_sites"]
    for idx in sorted(readers):
        f = " ".join(sorted(hx(s) for s, _ in readers[idx] if region_of(s) == "flash"))
        r = " ".join(sorted(hx(s) for s, _ in readers[idx] if region_of(s) == "rom"))
        rows.append(f"0x{idx:02x}\t{hx(CFG_BASE + idx)}\t{f}\t{r}")
    (out_dir / f"{stem}.cfg.tsv").write_text("\n".join(rows) + "\n")
    (out_dir / f"{stem}.coverage.txt").write_text("\n".join(coverage_report(an)) + "\n")


def cfg_readers(an):
    readers = defaultdict(set)
    for site, entry, addr, kind, width, _ in an.accesses:
        if CFG_BASE <= addr < CFG_END:
            for k in range(width):
                if CFG_BASE <= addr + k < CFG_END:
                    readers[addr + k - CFG_BASE].add((site, kind))
    return readers


def uncovered_spans(an, lo, hi, covered):
    spans = []
    a = lo
    while a < hi:
        if a in covered or not an.mem.byte(a):
            a += 1
            continue
        b = a
        zeros = 0
        while b < hi and b not in covered and zeros < 4:
            zeros = zeros + 1 if not an.mem.byte(b) else 0
            b += 1
        end = b - zeros
        if end - a > 1 or an.mem.byte(a):
            spans.append((a, end))
        a = b
    return spans


def coverage_report(an):
    out = []
    for name, lo, hi in (("flash code", 4 * VECTOR_WORDS, CFG_BASE), ("flash padding", CFG_END, TRAILER_BASE), ("ROM", ROM_BASE, ROM_END)):
        covered = set()
        for a, insn in an.insns.items():
            if lo <= a < hi:
                covered.update(range(a, a + insn.size))
        for l in an.literals:
            if lo <= l < hi:
                covered.update(range(l, l + 4))
        for t, n, _ in an.switch_tables.values():
            if lo <= t < hi:
                covered.update(range(t, t + n + 2))
        gaps = uncovered_spans(an, lo, hi, covered)
        out.append(f"{name}: {len(covered)} bytes reached, {len(gaps)} non-zero spans not reached")
        for a, b in gaps:
            out.append(f"  {hx(a)}-{hx(b - 1)} ({b - a} bytes)")
    used = sorted({t for t in an.callers if VENEER_BASE <= t < VENEER_END and any(region_of(s) == "flash" for s, _, _ in an.callers[t])})
    unused = [a for a in range(VENEER_BASE, VENEER_END, 8) if a not in used and an.veneer_target(a) is not None]
    out.append(f"veneers called from flash: {len(used)}; not called from flash: " + " ".join(hx(a) for a in unused))
    for label, group in (("live", an.live), ("dead", set(an.functions) - an.live)):
        direct = sorted({t for e in an.functions if e in group and region_of(e) == "flash" for _, t, _ in an.calls[e]
                         if region_of(t) == "rom" and not VENEER_BASE <= t < VENEER_END})
        out.append(f"ROM addresses called directly from {label} flash code: " + " ".join(hx(t) for t in direct))
    dead = sorted(set(an.functions) - an.live)
    out.append("functions with no live static path (seeded from symbols.tsv or reached only from those): " + " ".join(an.fname(e) for e in dead))
    ram = sorted({addr for _, _, addr, _, _, _ in an.accesses if region_of(addr) == "ram"})
    if ram:
        out.append(f"RAM addresses accessed (resolved statically): {len(ram)}, lowest {hx(ram[0])}, highest {hx(ram[-1])}")
    return out


def cmd_func(args):
    an = load_analysis(args)
    for text in args.address:
        addr = int(text, 16) & ~1
        entry = addr if addr in an.functions else an.function_of(addr)
        if entry is None:
            print(f"{hx(addr)}: not inside any function found statically")
            continue
        print("\n".join(function_header(an, entry)))
        for a in sorted(an.functions[entry]):
            print(render_insn(an, a))
        lits = sorted({an.literal_address(an.insns[a]) for a in an.functions[entry]} - {None})
        for l in lits:
            print(f"{l:05x}  .word {hx(an.literals.get(l) or 0):<12}               ; {an.describe_value(an.literals.get(l) or 0)}")
        print()


def cmd_xref(args):
    an = load_analysis(args)
    for text in args.address:
        addr = int(text, 16)
        print(f"== {an.describe(addr)}")
        for site, entry, kind in sorted(an.callers.get(addr & ~1, ())):
            print(f"  {kind:<8} from {hx(site)} in {an.fname(entry) if entry is not None else '?'}")
        for site, entry, a, kind, width, value in sorted(an.accesses):
            if a <= addr < a + width or (args.block and addr <= a < addr + args.block):
                extra = f" <- {an.describe_value(value)}" if value is not None else ""
                print(f"  {kind}{width}      at {hx(site)} in {an.fname(entry) if entry is not None else '?'} [{an.describe(a)}]{extra}")
        for site, entry, slot, fn in an.indirect_calls:
            if slot == addr or fn == addr:
                print(f"  indirect at {hx(site)} in {an.fname(entry)} via {hx(slot) if slot else '?'}")
        for lit, v in sorted(an.literals.items()):
            if v is not None and (v == addr or (v & ~1) == addr) and v >= 0x100:
                print(f"  literal  {hx(lit)} holds {hx(v)}")


def cmd_cfg(args):
    an = load_analysis(args)
    readers = cfg_readers(an)
    wanted = [int(t, 16) for t in args.index] if args.index else sorted(set(range(0, 0xC8)) | set(readers))
    for idx in wanted:
        sites = sorted(readers.get(idx, ()))
        value = an.mem.byte(CFG_BASE + idx)
        tag = {"R": "", "W": "(W)", "R+i": "(+index)", "W+i": "(W+index)", "R?": "(alt)", "W?": "(W, alt)"}
        where = " ".join(f"{hx(s)}{tag.get(k, k)}@{hx(an.owner.get(s, 0))}" for s, k in sites) or "no static reader found"
        print(f"cfg[0x{idx:02x}] file {hx(CFG_BASE + idx)} = {value:3d}  {where}")


def cmd_diff(args):
    a = Path(args.base).read_bytes()
    b = Path(args.other).read_bytes()
    an = load_analysis(args) if args.rom else None
    spans = []
    i = 0
    while i < min(len(a), len(b)):
        if a[i] != b[i]:
            j = i
            while j < len(a) and a[j] != b[j]:
                j += 1
            spans.append((i, j))
            i = j
        else:
            i += 1
    for lo, hi in spans:
        if CFG_BASE <= lo < CFG_END:
            where = f"cfg[0x{lo - CFG_BASE:02x}]"
        elif lo >= 0x1DF8:
            where = "trailer (version/checksum)"
        elif an and any(a in an.insns and a <= lo < a + an.insns[a].size for a in range(lo - 3, lo + 1)):
            insn_at = next(a for a in range(lo - 3, lo + 1) if a in an.insns and a <= lo < a + an.insns[a].size)
            where = f"code at {hx(insn_at)} in {an.fname(an.owner.get(insn_at))}: {an.insns[insn_at].mnemonic} {an.insns[insn_at].op_str}"
        else:
            where = "flash"
        print(f"{hx(lo)}-{hx(hi - 1)} {where}: {a[lo:hi].hex()} -> {b[lo:hi].hex()}")


ADDR_TOKEN = re.compile(r"(?<![\w\[+])0x([0-9A-Fa-f]{3,8})\b(?!\])")
RANGE_TOKEN = re.compile(r"0x([0-9A-Fa-f]{3,8})\s*(?:–|-|\.\.)\s*(?:0x)?([0-9A-Fa-f]{3,8})\b")
CFG_TOKEN = re.compile(r"cfg\[0x([0-9A-Fa-f]+)(?:\s*\+\s*0x([0-9A-Fa-f]+))?\]")
GAP_TOKEN = re.compile(r"\b(G-[A-Z0-9]+-\d+|FW-\d\d)\b")
VENEER_TOKEN = re.compile(r"\b(df[0-9a-f]{2})\s*(?:→|->)\s*([0-9a-f]{4})\b")


def classify(an, value, endpoint=False, hint=None):
    sym = an.sym
    if value >= 1 << 32:
        return "skip", ""
    region = region_of(value)
    if region in ("ram", "mmio"):
        if sym.known(value, region):
            return "ok", sym.name(value, region)
        if endpoint:
            return "ok", f"{region} range endpoint"
        seen = any(a == value for _, _, a, _, _, _ in an.accesses)
        return "unknown", f"{region} address not in symbols.tsv" + ("" if seen else ", no static access found")
    if region is None and ROM_END <= value < 0x10000:
        return "skip", ""
    if region == "rom":
        if sym.known(value, "i2c") and not sym.known(value, "rom"):
            return "ok", f"i2c {sym.name(value, 'i2c')}"
        in_i2c = any(lo <= value <= hi for lo, hi in I2C_RANGES)
        if in_i2c and value not in an.insns:
            return "ok", "i2c register range"
        status, detail = check_code(an, value, endpoint)
        if in_i2c and not sym.known(value, "rom") and not endpoint and hint != "rom":
            return "ambiguous", f"I2C register range and ROM code ({detail}); name it in symbols.tsv or write the region"
        return status, detail
    if region == "flash":
        mmio = None if value < 0x100 else next((base + value for base in (0x40000000,) if sym.known(base + value, "mmio")), None)
        if mmio is not None and not endpoint and hint != "flash":
            flash_name = sym.name(value, "flash")
            return "ambiguous", (f"short form of MMIO {hx(mmio)} {sym.name(mmio, 'mmio')}? reads as flash"
                                 f"{' ' + flash_name if flash_name else ''}; write the full address")
        if CFG_BASE <= value < CFG_END:
            return "ok", f"cfg[0x{value - CFG_BASE:02x}]"
        if value >= TRAILER_BASE or (CFG_END <= value < TRAILER_BASE and not any(an.mem.read(value, 2) or b"")):
            return "ok", "trailer/padding"
        if value < 0x54:
            return "ok", "vector table"
        return check_code(an, value, endpoint)
    return "skip", ""


def check_code(an, value, endpoint):
    if endpoint and value not in an.insns:
        return "ok", "range endpoint"
    if value & 1 and (value & ~1) not in an.functions and region_of(value) == "flash":
        return "skip", ""
    target = value & ~1 if value & 1 and (value & ~1) in an.insns else value
    if target in an.insns:
        entry = an.owner.get(target)
        label = "function entry" if target in an.functions else f"in {an.fname(entry)}"
        if entry is not None and entry not in an.live:
            label += ", no live static path"
        return "ok", f"{label}" + (" (Thumb pointer)" if target != value else "")
    if endpoint:
        return "ok", "range endpoint"
    if value in an.literals:
        return "ok", "literal pool word"
    if any(t <= value < t + n + 2 for t, n, _ in an.switch_tables.values()):
        return "ok", "switch table"
    inside = [a for a in an.insns if a < value < a + an.insns[a].size]
    if inside:
        return "inconsistent", f"middle of the instruction at {hx(inside[0])}"
    if an.sym.known(value, region_of(value)):
        return "ok", f"named data {an.sym.name(value, region_of(value))}"
    if not any(an.mem.read(value, 2) or b""):
        return "ok", "zero padding"
    if value & 1:
        return "inconsistent", "odd address that is not a known Thumb function pointer"
    return "unreached", "not an instruction reached by static analysis (data, dead code, or wrong address)"


def cmd_check_docs(args):
    an = load_analysis(args)
    files = [Path(f) if Path(f).exists() else REPO / f for f in args.files] if args.files else sorted((REPO / "docs").glob("touch-*.md"))
    readers = cfg_readers(an)
    gaps_path = REPO / "docs" / "touch-firmware-gaps.md"
    gap_ids = set(re.findall(r"^(?:### |\| )(G-[A-Z0-9]+-\d+)", gaps_path.read_text(), re.M)) if gaps_path.exists() else set()
    problems = 0
    for path in files:
        text = path.read_text()
        findings = []
        for lineno, line in enumerate(text.splitlines(), 1):
            for m in GAP_TOKEN.finditer(line):
                gid = m.group(1)
                if gid.startswith("FW-") and path.resolve() != gaps_path.resolve():
                    findings.append((lineno, gid, "inconsistent", "withdrawn ID, see the mapping in touch-firmware-gaps.md"))
                elif gid.startswith("G-") and gap_ids and gid not in gap_ids:
                    findings.append((lineno, gid, "unknown", "gap ID not in touch-firmware-gaps.md"))
            endpoints = set()
            for m in RANGE_TOKEN.finditer(line):
                lo = int(m.group(1), 16)
                hi_text = m.group(2)
                hi = int(hi_text, 16)
                if len(hi_text) < len(m.group(1)):
                    hi = int(m.group(1)[: len(m.group(1)) - len(hi_text)] + hi_text, 16)
                endpoints.update({lo, hi})
            for m in ADDR_TOKEN.finditer(line):
                value = int(m.group(1), 16)
                before = line[max(0, m.start() - 12):m.start()].lower()
                hint = "flash" if re.search(r"flash\W{0,2}$", before) else "rom" if re.search(r"rom\W{0,2}$", before) else None
                status, detail = classify(an, value, endpoint=value in endpoints, hint=hint)
                if status != "skip":
                    findings.append((lineno, hx(value), status, detail))
            for m in CFG_TOKEN.finditer(line):
                idx = int(m.group(1), 16) + (int(m.group(2), 16) if m.group(2) else 0)
                if CFG_BASE + idx >= CFG_END:
                    findings.append((lineno, f"cfg[0x{idx:02x}]", "inconsistent", "beyond the configuration area"))
                else:
                    n = len(readers.get(idx, ()))
                    findings.append((lineno, f"cfg[0x{idx:02x}]", "ok" if n else "noreader",
                                     f"{n} static read sites" if n else "no static reader found (indexed access is not resolved)"))
            for m in VENEER_TOKEN.finditer(line):
                veneer, claimed = int(m.group(1), 16), int(m.group(2), 16)
                actual = an.veneer_target(veneer) if an.mem.rom else None
                if actual is None:
                    findings.append((lineno, f"{m.group(1)}->{m.group(2)}", "inconsistent", "not a veneer"))
                elif actual != claimed:
                    findings.append((lineno, f"{m.group(1)}->{m.group(2)}", "inconsistent", f"veneer goes to {hx(actual)}"))
                else:
                    findings.append((lineno, f"{m.group(1)}->{m.group(2)}", "ok", "veneer target matches"))
        shown = [f for f in findings if args.all or f[2] != "ok" and (args.noreader or f[2] != "noreader")]
        bad = [f for f in findings if f[2] in ("unknown", "inconsistent", "unreached")]
        problems += len(bad)
        counts = defaultdict(int)
        for f in findings:
            counts[f[2]] += 1
        print(f"== {path.relative_to(REPO) if path.is_relative_to(REPO) else path}: " + ", ".join(f"{k} {v}" for k, v in sorted(counts.items())))
        seen = set()
        for lineno, token, status, detail in shown:
            key = (token, status, detail) if not args.all else (lineno, token)
            if key in seen and not args.all:
                continue
            seen.add(key)
            print(f"  {path.name}:{lineno}: {token:<12} {status:<12} {detail}")
    print(f"{problems} findings to check (unknown, inconsistent, unreached); ambiguous ones are listed but not counted")
    return 1 if problems and args.strict else 0


def cmd_check_symbols(args):
    an = load_analysis(args)
    problems = 0
    by_addr = defaultdict(list)
    for row in an.sym.rows:
        if "error" in row:
            print(f"symbols.tsv:{row['line']}: {row['error']}: {row['address']}")
            problems += 1
            continue
        by_addr[(row["lo"], row["hi"], row["region"])].append(row)
        if row["region"] not in ("flash", "rom", "ram", "mmio", "i2c"):
            print(f"symbols.tsv:{row['line']}: unknown region {row['region']!r}")
            problems += 1
        tags = re.findall(r"\[([A-Z]+)\]", row["confidence"])
        if not tags or any(t not in ("C", "I", "U") for t in tags):
            print(f"symbols.tsv:{row['line']}: confidence {row['confidence']!r} needs [C], [I] or [U] tags")
            problems += 1
        if row["region"] in ("flash", "rom") and row["lo"] == row["hi"]:
            status, detail = classify(an, row["lo"], hint=row["region"])
            if status not in ("ok", "skip"):
                print(f"symbols.tsv:{row['line']}: {row['address']} {row['name']}: {status}: {detail}")
                problems += 1
        if row["region"] in ("ram", "mmio") and region_of(row["lo"]) != row["region"]:
            print(f"symbols.tsv:{row['line']}: {row['address']} is not in region {row['region']}")
            problems += 1
    for (lo, hi, region), rows in sorted(by_addr.items()):
        names = {r["name"] for r in rows}
        if len(names) > 1:
            print(f"{hx(lo)} ({region}): different names on lines " + ", ".join(f"{r['line']} {r['name']!r}" for r in rows))
            problems += 1
    referenced = sorted(t for t in an.functions if not an.sym.known(t, region_of(t)) and (len(an.callers.get(t, ())) >= args.min_callers))
    print(f"{len(an.sym.rows)} rows, {problems} problems; {len(referenced)} functions without a name "
          f"(with at least {args.min_callers} callers): " + " ".join(hx(t) for t in referenced[:80]))
    return 1 if problems and args.strict else 0


def main():
    p = argparse.ArgumentParser(description="CST226SE flash/ROM analysis (output stays in git-ignored paths)")
    p.add_argument("--flash", default=str(DEFAULT_FLASH), help="flash image (7680 bytes)")
    p.add_argument("--rom", default=str(DEFAULT_ROM), help="ROM dump of 0x8000-0xdfff")
    p.add_argument("--symbols", default=str(DEFAULT_SYMBOLS))
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("listing", help="write the annotated listing and xref tables")
    s.add_argument("--out", default=str(DEFAULT_OUT))
    s.set_defaults(func=cmd_listing)
    s = sub.add_parser("func", help="print the annotated function containing each address")
    s.add_argument("address", nargs="+")
    s.set_defaults(func=cmd_func)
    s = sub.add_parser("xref", help="print every static reference to each address")
    s.add_argument("address", nargs="+")
    s.add_argument("--block", type=lambda t: int(t, 0), default=0, help="also list accesses to address..address+BLOCK")
    s.set_defaults(func=cmd_xref)
    s = sub.add_parser("cfg", help="print the static readers of configuration bytes")
    s.add_argument("index", nargs="*")
    s.set_defaults(func=cmd_cfg)
    s = sub.add_parser("diff", help="list the bytes in which two flash images differ, with context")
    s.add_argument("base")
    s.add_argument("other")
    s.set_defaults(func=cmd_diff)
    s = sub.add_parser("check-docs", help="check every address in docs/touch-*.md against symbols.tsv and the binaries")
    s.add_argument("files", nargs="*")
    s.add_argument("--all", action="store_true", help="also print addresses that check out")
    s.add_argument("--noreader", action="store_true", help="also print cfg indices without a static reader")
    s.add_argument("--strict", action="store_true", help="exit 1 when anything needs checking")
    s.set_defaults(func=cmd_check_docs)
    s = sub.add_parser("check-symbols", help="check symbols.tsv for conflicts and against the binaries")
    s.add_argument("--min-callers", type=int, default=3)
    s.add_argument("--strict", action="store_true")
    s.set_defaults(func=cmd_check_symbols)
    args = p.parse_args()
    if args.cmd == "diff":
        args.flash = args.base
    if not Path(args.flash).exists():
        sys.exit(f"{args.flash}: not found (vendor material lives in the git-ignored local/firmware/hynitron/, see README.md)")
    sys.exit(args.func(args) or 0)


if __name__ == "__main__":
    main()
