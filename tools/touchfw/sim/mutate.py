import math
import random
import struct
from dataclasses import dataclass

from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs

import lockstep
from chip import MS

NOP = 0xBF00
INVERT = {0x0: 0x1, 0x1: 0x0, 0x2: 0x3, 0x3: 0x2, 0x4: 0x5, 0x5: 0x4, 0x6: 0x7, 0x7: 0x6, 0x8: 0x9, 0x9: 0x8,
          0xA: 0xB, 0xB: 0xA, 0xC: 0xD, 0xD: 0xC}
NEIGHBOUR = {0xA: 0xC, 0xC: 0xA, 0xB: 0xD, 0xD: 0xB, 0x2: 0x8, 0x8: 0x2, 0x3: 0x9, 0x9: 0x3}
WIDTH_SIGN = {0b110: 0b011, 0b011: 0b110, 0b101: 0b111, 0b111: 0b101, 0b010: 0b001, 0b001: 0b010}
TIMING_ONLY = frozenset()
VERDICTS = ("host", "deep", "timing", "crash", "survived")


@dataclass(frozen=True)
class Mutant:
    address: int
    old: bytes
    new: bytes
    operator: str
    detail: str

    def key(self):
        return f"{self.address:#06x}:{self.operator}:{self.new.hex()}"


def halfword(code, address):
    return struct.unpack_from("<H", code, address)[0]


def hw(value):
    return struct.pack("<H", value & 0xFFFF)


def instruction_mutants(code, address):
    h = halfword(code, address)
    old = hw(h)
    out = []

    def add(new, operator, detail):
        if new != h:
            out.append(Mutant(address, old, hw(new), operator, detail))

    if h >> 12 == 0xD and (h >> 8) & 0xF < 0xE:
        cond = (h >> 8) & 0xF
        add((h & 0xF0FF) | (INVERT[cond] << 8), "condition inversion", f"cond {cond:#x}")
        if cond in NEIGHBOUR:
            add((h & 0xF0FF) | (NEIGHBOUR[cond] << 8), "boundary neighbour", f"cond {cond:#x}")
    elif h >> 13 == 0b001:
        imm = h & 0xFF
        name = ("movs", "cmp", "adds", "subs")[(h >> 11) & 3]
        if imm < 255:
            add((h & 0xFF00) | (imm + 1), "immediate +1", name)
        if imm > 0:
            add((h & 0xFF00) | (imm - 1), "immediate -1", name)
    elif h >> 13 == 0 and (h >> 11) & 3 != 3:
        imm = (h >> 6) & 0x1F
        if imm < 31:
            add((h & ~(0x1F << 6)) | ((imm + 1) << 6), "shift +1", "imm5")
        if imm > 1:
            add((h & ~(0x1F << 6)) | ((imm - 1) << 6), "shift -1", "imm5")
    elif h >> 13 == 0b011 or h >> 12 == 0b1000:
        imm = (h >> 6) & 0x1F
        if imm < 31:
            add((h & ~(0x1F << 6)) | ((imm + 1) << 6), "offset +1 element", "imm5")
        if imm > 0:
            add((h & ~(0x1F << 6)) | ((imm - 1) << 6), "offset -1 element", "imm5")
        if not (h >> 11) & 1:
            add(NOP, "store deleted", "imm offset")
    elif h >> 12 == 0b1001:
        imm = h & 0xFF
        if imm < 255:
            add((h & 0xFF00) | (imm + 1), "offset +1 element", "sp")
        if imm > 0:
            add((h & 0xFF00) | (imm - 1), "offset -1 element", "sp")
        if not (h >> 11) & 1:
            add(NOP, "store deleted", "sp")
    elif h >> 12 == 0b0101:
        opc = (h >> 9) & 7
        if opc in WIDTH_SIGN:
            add((h & ~(7 << 9)) | (WIDTH_SIGN[opc] << 9), "width or sign", f"opc {opc:03b}")
        if opc in (0b000, 0b001, 0b010):
            add(NOP, "store deleted", "reg offset")
    elif h >> 9 == 0b0001101 or h >> 6 == 0b0100001010:
        rm, rn = ((h >> 6) & 7, (h >> 3) & 7) if h >> 9 == 0b0001101 else ((h >> 3) & 7, h & 7)
        if rm != rn:
            if h >> 9 == 0b0001101:
                add((h & ~0x1F8) | (rn << 6) | (rm << 3), "operands swapped", "subs")
            else:
                add((h & ~0x3F) | (rn << 3) | rm, "operands swapped", "cmp")
    elif h == 0xB662:
        add(NOP, "cpsie removed", "")
    if h >> 11 == 0b11110 and address + 4 <= len(code) and halfword(code, address + 2) >> 11 == 0b11111:
        out.append(Mutant(address, code[address:address + 4], hw(NOP) + hw(NOP), "bl removed", ""))
    return out


def code_mutants(code, lo, hi):
    out = []
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    a = lo
    while a < hi:
        ins = next(cs.disasm(code[a:a + 4], a, 1), None)
        size = ins.size if ins is not None else 2
        if ins is not None and ins.mnemonic in (".word", ".short"):
            break
        out += instruction_mutants(code, a)
        a += size
    return out


def data_mutants(code, address, label):
    v = code[address]
    out = []
    for new, op in (((v + 1) & 0xFF, "data +1"), ((v - 1) & 0xFF, "data -1")):
        out.append(Mutant(address, bytes([v]), bytes([new]), op, label))
    for bit in range(8):
        out.append(Mutant(address, bytes([v]), bytes([v ^ (1 << bit)]), "data bit", f"{label} bit {bit}"))
    return out


def stratified(mutants, n, rng):
    by_op = {}
    for m in mutants:
        by_op.setdefault(m.operator, []).append(m)
    ops = sorted(by_op)
    rng.shuffle(ops)
    for op in ops:
        rng.shuffle(by_op[op])
    picked = []
    while len(picked) < n and any(by_op[op] for op in ops):
        for op in ops:
            if by_op[op] and len(picked) < n:
                picked.append(by_op[op].pop())
    return picked


def apply(flash, mutant):
    out = bytearray(flash)
    if bytes(out[mutant.address:mutant.address + len(mutant.old)]) != mutant.old:
        raise ValueError(f"mutant {mutant.key()} does not match the image")
    out[mutant.address:mutant.address + len(mutant.new)] = mutant.new
    return bytes(out)


class Reference:
    def __init__(self, make_system, scenario_programs, duration_ms, deep=False):
        self.make_system, self.programs, self.duration_ms = make_system, scenario_programs, duration_ms
        system = make_system()
        self.start(system)
        self.recorder = lockstep.DeepRecorder(system) if deep else None
        system.run_ms(duration_ms)
        self.events = lockstep.host_events(system)
        self.system = system

    def start(self, system):
        for name, fn, kwargs in self.programs:
            system.host.start(name, fn, **kwargs)


def run_candidate(reference, make_candidate, slice_ms=50, q_ps=lockstep.Q_PS, deep=False):
    system = make_candidate()
    reference.start(system)
    recorder = lockstep.DeepRecorder(system) if deep else None
    end = round(reference.duration_ms * MS)
    t = 0
    ref = reference.events
    early = False
    while t < end and not system.chip.stopped:
        t = min(end, t + round(slice_ms * MS))
        system.run_ms(t / MS)
        a, b, n, late = lockstep.settled_prefixes(ref, lockstep.host_events(system), t, q_ps)
        r = lockstep.compare(a[:n], b[:n], q_ps)
        if r["verdict"] == "host" or late:
            early = True
            break
    events = lockstep.host_events(system)
    if early:
        a, b, n, late = lockstep.settled_prefixes(ref, events, t, q_ps)
        r = lockstep.compare(a, b, q_ps)
    else:
        r = lockstep.compare(ref, events, q_ps)
    r["crashed"] = system.chip.stopped
    r["findings"] = sorted({f["kind"] for f in system.chip.findings})
    if deep and recorder is not None and r["verdict"] == "identical":
        r["deep"] = lockstep.deep_compare(reference.recorder, recorder, {})
    return r


def classify(results, mutant):
    verdicts = [r["verdict"] for r in results]
    if "host" in verdicts:
        kind = "host"
    elif any(r.get("deep") for r in results):
        kind = "deep"
    elif "timing" in verdicts:
        kind = "timing"
    elif any(r["crashed"] for r in results):
        kind = "crash"
    else:
        kind = "survived"
    if mutant.operator in TIMING_ONLY and kind == "host":
        kind = "timing"
    return kind


def wilson_lower(k, n, z=1.96):
    if n == 0:
        return 0.0
    p = k / n
    denom = 1 + z * z / n
    centre = p + z * z / (2 * n)
    spread = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n))
    return (centre - spread) / denom


def gate(counts, equivalents=0, timing_operators=0):
    n = sum(counts.values()) - timing_operators
    host = counts.get("host", 0)
    deep = counts.get("deep", 0)
    timing = counts.get("timing", 0)
    return {
        "population": sum(counts.values()),
        "gated": n,
        "host_kill": round(host / n, 4) if n else None,
        "host_kill_wilson_lower": round(wilson_lower(host, n), 4),
        "host_plus_deep": round((host + deep) / n, 4) if n else None,
        "host_kill_without_timing_only": round(host / (n - timing), 4) if n - timing else None,
        "equivalents": equivalents,
        "timing_only": timing,
        "pass": bool(n) and host / n >= 0.90 and wilson_lower(host, n) >= 0.85 and (host + deep) / n >= 0.97
        and equivalents <= 0.05 * n,
    }


def sample(mutants, n, seed):
    return stratified(mutants, n, random.Random(seed))
