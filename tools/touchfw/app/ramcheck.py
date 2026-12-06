import re
from dataclasses import dataclass

DECLARATION = re.compile(r"^#define\s+(\w+)\s+RAM_(U8|U16|U32|BYTES)\((0x[0-9a-fA-F]+)(?:,\s*(\d+|0x[0-9a-fA-F]+))?\)\s*$")
WIDTH = {"U8": 1, "U16": 2, "U32": 4}
REGIONS = (("application variables", 0x20000000, 0x20000070), ("ROM block", 0x20000370, 0x20000AF0))


@dataclass(frozen=True)
class Declaration:
    name: str
    address: int
    size: int


def parse(text):
    out = []
    for line in text.splitlines():
        m = DECLARATION.match(line.strip())
        if not m:
            if re.match(r"^#define\s+\w+\s+RAM_", line.strip()):
                raise ValueError(f"unparsed RAM declaration: {line.strip()}")
            continue
        name, kind, address, count = m.groups()
        if kind == "BYTES":
            if count is None:
                raise ValueError(f"{name}: RAM_BYTES needs a size")
            size = int(count, 0)
        else:
            size = WIDTH[kind]
        out.append(Declaration(name, int(address, 16), size))
    return out


def check(declarations):
    problems = []
    for d in declarations:
        if d.size <= 0:
            problems.append(f"{d.name}: size {d.size}")
        if d.address % min(d.size, 4) and d.size in (2, 4):
            problems.append(f"{d.name} at {d.address:#x} is not aligned for its width")
        if not any(lo <= d.address and d.address + d.size <= hi for _, lo, hi in REGIONS):
            problems.append(f"{d.name} at {d.address:#x}+{d.size} lies outside the allowed RAM regions")
    ordered = sorted(declarations, key=lambda d: d.address)
    for a, b in zip(ordered, ordered[1:]):
        if a.address + a.size > b.address:
            problems.append(f"{a.name} ({a.address:#x}+{a.size}) overlaps {b.name} ({b.address:#x})")
    names = [d.name for d in declarations]
    for name in sorted({n for n in names if names.count(n) > 1}):
        problems.append(f"{name} is declared more than once")
    return problems
