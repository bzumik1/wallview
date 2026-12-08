#!/usr/bin/env python3
import argparse
import json
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE))

import isa
import link
import pack
import ramcheck
import rom
import stack

OUT = REPO / "out" / "touchfw-app"
CSTIMG = REPO / "tools" / "touchfw" / "cstimg.py"
CFLAGS = ["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb", "-mfloat-abi=soft", "-Os", "-std=gnu11",
          "-ffreestanding", "-fno-builtin", "-nostdlib", "-ffunction-sections", "-fdata-sections",
          "-fno-unwind-tables", "-fno-asynchronous-unwind-tables", "-fno-pic", "-fno-common", "-fno-jump-tables",
          "-Wall", "-Wextra", "-Werror", "-I", str(HERE / "include"), "-c"]
VARIANTS = {"vendor": (), "S": ("CFG_S",)}
VECTOR_NAMES = {1: "reset", 3: "HardFault", 16: "IRQ0", 17: "IRQ1", 18: "IRQ2", 19: "IRQ3", 20: "IRQ4"}
CFG_ROWS = 0x06
MAP_ROWS = 13
STARTUP_CFG = {"STARTUP_DETECT_THR": 0x00, "STARTUP_SLOTS": 0x0b, "STARTUP_TICK_PERIOD": 0x6b, "STARTUP_INT_PIN": 0x26}


class BuildFailed(Exception):
    pass


def clang():
    path = shutil.which("clang")
    if not path:
        raise BuildFailed("clang with the armv6m-none-eabi target is required")
    return path


def compile_c(source, obj, defines=(), extra=()):
    obj.parent.mkdir(parents=True, exist_ok=True)
    cmd = [clang(), *CFLAGS, *extra, *(f"-D{d}" for d in defines), str(source), "-o", str(obj)]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode:
        raise BuildFailed(f"compile {source.name} failed:\n{r.stderr}")
    return obj


def modules():
    return sorted((HERE / "src").glob("*.c")) + [HERE / "cfg" / "cfg.c"]


def inventory(work, defines):
    per_module = {}
    defined = set()
    for source in modules():
        if source.name == "app.c":
            continue
        data = compile_c(source, work / "modules" / f"{source.stem}.o", defines).read_bytes()
        _, symbols = link.parse_elf(data)
        per_module[source.name] = sorted({s["name"] for s in symbols if s["shndx"] == link.SHN_UNDEF and s["name"]})
        defined |= {s["name"] for s in symbols if s["shndx"] not in (link.SHN_UNDEF,) and s["name"]
                    and s["bind"] == 1}
    rom_symbols = set(rom.BY_SYMBOL)
    helpers = sorted({n for names in per_module.values() for n in names} - defined - rom_symbols)
    return per_module, helpers


def vector_handlers(image, functions):
    by_address = {address: name for name, (address, _) in functions.items()}
    words = struct.unpack_from("<21I", image, 0)
    handlers = {}
    for slot, label in VECTOR_NAMES.items():
        if words[slot]:
            name = by_address.get(words[slot] & ~1)
            if name is None:
                raise BuildFailed(f"{label} vector {words[slot]:#x} is not a function entry")
            handlers[label] = name
    return handlers


def startup_constants():
    text = (HERE / "include" / "startup.h").read_text()
    return {name: int(value, 0) for name, value in re.findall(r"#define (STARTUP_\w+) (\d+)\n", text)}


def cfg_problems(image, cfg_address):
    problems = []
    rows = image[cfg_address + CFG_ROWS]
    if rows > MAP_ROWS:
        problems.append(f"cfg[{CFG_ROWS:#04x}] = {rows} rows, but the map buffers and the cb_row row marks hold {MAP_ROWS}")
    constants = startup_constants()
    for name, offset in STARTUP_CFG.items():
        if constants.get(name) != image[cfg_address + offset]:
            problems.append(f"startup.h: {name} = {constants.get(name)}, but cfg[{offset:#04x}] = "
                            f"{image[cfg_address + offset]} (the start-up RAM image is built from it)")
    return problems


def show_image(path):
    r = subprocess.run([sys.executable, "-B", str(CSTIMG), "show", str(path)], capture_output=True, text=True)
    if r.returncode:
        raise BuildFailed(f"cstimg.py show refused the image: {r.stdout}{r.stderr}")
    return r.stdout.splitlines()[0]


def build(variant="vendor", out=None):
    defines = VARIANTS[variant]
    work = Path(out or OUT / variant)
    work.mkdir(parents=True, exist_ok=True)
    report = [f"variant {variant}", f"compiler {compiler_version()}"]
    problems = []

    declarations = ramcheck.parse((HERE / "include" / "ram.h").read_text())
    problems += [f"ram.h: {p}" for p in ramcheck.check(declarations)]
    report.append(f"ram.h: {len(declarations)} declarations, no overlap, all in allowed regions"
                  if not problems else "ram.h: problems")

    per_module, helpers = inventory(work, defines)
    report.append("undefined symbols per module (helper inventory):")
    for name, symbols in per_module.items():
        report.append(f"  {name}: {' '.join(symbols) or '-'}")
    report.append(f"runtime helpers needed: {' '.join(helpers) or 'none'}")

    obj = compile_c(HERE / "src" / "app.c", work / "app.o", defines,
                    ("-fstack-usage",))
    data = obj.read_bytes()
    linked = link.link_object(data, rom.symbols())
    sections, symbols = link.parse_elf(data)
    (work / "app.map").write_text(link.map_text(linked))
    code_ranges = [(p.address, p.address + p.size) for p in linked.placements if p.name.startswith(".text")]
    image = pack.pack(bytes(linked.image))
    problems += pack.check_image(image, code_ranges)

    problems += cfg_problems(image, linked.symbols["cfg"])
    count, isa_problems = isa.scan(image, sections, symbols, linked.placements)
    problems += isa_problems
    report.append(f"instructions checked: {count}, ARMv6-M only, no blx, cpsid, PRIMASK write, svc or bkpt"
                  if not isa_problems else f"instructions checked: {count}, problems")

    loop_lines, loop_problems = isa.ack_wait_check(image, linked.functions)
    problems += loop_problems
    report += loop_lines

    frames = stack.naked_frames(stack.parse_su((work / "app.su").read_text()),
                                [source.read_text() for source in modules()])
    code = [(p.address + start, p.address + end) for p in linked.placements if p.name.startswith(".text")
            for start, end in isa.mapping_ranges(symbols, p.index, p.size)]
    frame_problems = stack.frame_problems(image, linked.functions, frames, code)
    problems += frame_problems
    report.append(f"stack frames decoded from the code: {len(frames)} functions, all equal to the table"
                  if not frame_problems else "stack frames decoded from the code: problems")
    result = stack.analyse(frames, linked.functions, linked.calls, vector_handlers(image, linked.functions))
    report += ["stack check:"] + [f"  {line}" for line in result.lines]
    if not result.ok:
        problems.append(f"stack peak {result.peak} exceeds {result.budget}")

    report += layout_lines(linked)
    path = work / "app.bin"
    path.write_bytes(image)
    report.append("cstimg.py show: " + show_image(path))
    report += [f"PROBLEM: {p}" for p in problems]
    report.append("result: " + ("PASS" if not problems else "FAIL"))
    (work / "checks.txt").write_text("\n".join(report) + "\n")
    summary = {"variant": variant, "image": str(path), "pass": not problems, "problems": problems,
               "stack_peak": result.peak, "stack_budget": result.budget,
               "code_used": sum(p.size for p in linked.placements if p.name.startswith((".text", ".rodata"))),
               "free": [[a, b - a] for a, b in linked.free]}
    (work / "summary.json").write_text(json.dumps(summary, indent=1) + "\n")
    return summary, report


def layout_lines(linked):
    lines = ["layout:"]
    for start, end in link.CODE_REGIONS:
        used = sum(p.size for p in linked.placements
                   if start <= p.address < end and p.name.startswith((".text", ".rodata")))
        free = sum(b - a for a, b in linked.free if start <= a < end)
        lines.append(f"  code region {start:#06x}-{end - 1:#06x}: {end - start} bytes, {used} in sections, "
                     f"{free} free")
    return lines


def compiler_version():
    r = subprocess.run([clang(), "--version"], capture_output=True, text=True)
    return r.stdout.splitlines()[0] if r.returncode == 0 else "unknown"


def main():
    p = argparse.ArgumentParser(description="build the CST226SE route A application image")
    p.add_argument("--cfg", default="vendor", choices=sorted(VARIANTS))
    p.add_argument("--out")
    args = p.parse_args()
    try:
        summary, report = build(args.cfg, args.out)
    except (BuildFailed, link.LinkError, pack.PackError, stack.StackError, ValueError) as e:
        print(f"build failed: {e}", file=sys.stderr)
        return 1
    print("\n".join(report))
    return 0 if summary["pass"] else 1


if __name__ == "__main__":
    sys.exit(main())
