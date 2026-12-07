import re
from dataclasses import dataclass

import rom

STACK_BYTES = 0x20000370 - 0x20000070
EXCEPTION_FRAME = 32
REALIGN = 4
PRIORITY = {"IRQ0": 0x00, "IRQ1": 0x00, "IRQ2": 0x00, "IRQ3": 0x80, "IRQ4": 0x40}


class StackError(Exception):
    pass


SCAN_ONLY_PRIORITIES = {PRIORITY["IRQ3"]}
NAKED_FRAMES = {"__aeabi_idivmod": 0, "cb_div": 4, "cb_mod": 4, "cb_row": 24, "raised_map_counter": 16, "diff_sums": 20, "common_mode_rows": 32, "trk_smooth_post": 28, "publish": 20}
NAKED = re.compile(r"__attribute__\(\(naked\)\)\s+[\w ]+?\b(\w+)\s*\(")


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
    found = set()
    for text in sources:
        found |= set(NAKED.findall(text))
    unlisted = sorted(found - set(NAKED_FRAMES))
    if unlisted:
        raise StackError(f"naked functions without a declared frame: {', '.join(unlisted)}")
    out = dict(frames)
    for name in sorted(found):
        if out.get(name) != 0:
            raise StackError(f"{name}: naked, but -fstack-usage reports {out.get(name)!r} instead of 0")
        out[name] = NAKED_FRAMES[name]
    return out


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
