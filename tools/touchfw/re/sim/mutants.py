import json
import os
import sys
import time
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
SIM = HERE.parents[1] / "sim"
sys.path.insert(0, str(SIM))

import core_scenarios
import mutate
from system import load_image, sha256, vendor_system

SYMBOLS = HERE.parent / "symbols.tsv"
FLASH_CODE_END = 0x1604
NOT_CODE = ("vectors", "lit_", "keil_")
CALIBRATION_GROUPS = {"D1 cfg[0xae]": [(0x16B2, 0x16B3)], "D2 cfg[0xb2]": [(0x16B6, 0x16B7)],
                      "D3 branch bytes": [(0x0F71, 0x0F72), (0x0F8B, 0x0F8C)],
                      "D4 hook and call site": [(0x126A, 0x126E), (0x1980, 0x19A4)]}
TRAILER = (0x1DFC, 0x1E00)

WORKER = {}


def flash_functions():
    rows = []
    for line in SYMBOLS.read_text().splitlines()[1:]:
        f = line.split("\t")
        if len(f) > 2 and f[1] == "flash" and "-" not in f[0]:
            rows.append((int(f[0], 16), f[2]))
    rows.sort()
    out = []
    for k, (address, name) in enumerate(rows):
        end = rows[k + 1][0] if k + 1 < len(rows) else FLASH_CODE_END
        if address < FLASH_CODE_END and not name.startswith(NOT_CODE) and end > address:
            out.append((address, min(end, FLASH_CODE_END), name))
    return out


def function_entries(flash):
    import struct
    entries = set()
    for k in range(1, 21):
        v = struct.unpack_from("<I", flash, 4 * k)[0]
        if v & 1 and 0 < v < FLASH_CODE_END:
            entries.add(v & ~1)
    a = 0x54
    while a + 4 <= FLASH_CODE_END:
        hi, lo = struct.unpack_from("<HH", flash, a)
        if hi >> 11 == 0b11110 and lo >> 11 == 0b11111:
            off = ((hi & 0x7FF) << 12) | ((lo & 0x7FF) << 1)
            if off & (1 << 22):
                off -= 1 << 23
            target = a + 4 + off
            if 0x54 <= target < FLASH_CODE_END:
                entries.add(target)
            a += 4
        else:
            a += 2
    for a in range(0x54, FLASH_CODE_END - 3, 2):
        v = struct.unpack_from("<I", flash, a)[0]
        if v & 1 and 0x54 <= (v & ~1) < FLASH_CODE_END and flash[(v & ~1) + 1] in (0xB4, 0xB5) and not a & 3:
            entries.add(v & ~1)
    return sorted(entries)


def live_functions(flash, coverage):
    names = {lo: name for lo, hi, name in flash_functions()}
    entries = function_entries(flash) + [FLASH_CODE_END]
    out = []
    for lo, hi in zip(entries, entries[1:]):
        if any(lo <= a < hi for a in coverage):
            out.append((lo, hi, names.get(lo, f"fn_{lo:04x}")))
    return out


def calibration_images(vendor, s):
    diff = [i for i in range(len(vendor)) if vendor[i] != s[i]]
    covered = set(range(*TRAILER))
    images = []
    for name, ranges in CALIBRATION_GROUPS.items():
        img = bytearray(vendor)
        for lo, hi in ranges:
            img[lo:hi] = s[lo:hi]
            covered.update(range(lo, hi))
        images.append((name, bytes(img)))
    rebuilt = bytearray(vendor)
    for i in covered:
        rebuilt[i] = s[i]
    if bytes(rebuilt) != s or not set(diff) <= covered:
        raise SystemExit("calibration groups do not rebuild S from the vendor image")
    return images


def scenario_reference(image, scenario, options):
    panel, programs, duration = core_scenarios.SCENARIOS[scenario](1)
    make = lambda: vendor_system(image, panel=panel, **options)
    return mutate.Reference(make, programs, duration, deep=True), panel


def init_worker(image, scenarios, options):
    WORKER["refs"] = {sc: scenario_reference(image, sc, options) for sc in scenarios}
    WORKER["options"] = options
    WORKER["flash"] = load_image(image)[0]
    WORKER["rom"] = WORKER["refs"][scenarios[0]][0].system.rom
    WORKER["wiring"] = WORKER["refs"][scenarios[0]][0].system.wiring


def run_one(label, flash, mutant_info):
    from system import System
    t0 = time.time()
    results = []
    for scenario, (ref, panel) in WORKER["refs"].items():
        make = lambda: System(flash, WORKER["rom"], WORKER["wiring"], panel=panel, **WORKER["options"])
        try:
            r = mutate.run_candidate(ref, make, deep=True)
        except Exception as err:
            r = {"verdict": "error", "crashed": True, "reason": f"{type(err).__name__}: {err}", "findings": []}
        r["scenario"] = scenario
        results.append(r)
        if r["verdict"] == "host":
            break
    return label, mutant_info, results, round(time.time() - t0, 1)


def summarise(label, info, results):
    m = mutate.Mutant(**info) if info else None
    if any(r["verdict"] == "error" for r in results):
        kind = "crash"
    else:
        kind = mutate.classify(results, m) if m else mutate.classify(results, mutate.Mutant(0, b"", b"", "", ""))
    first = next((r for r in results if r["verdict"] == "host"), results[-1])
    return {"label": label, "verdict": kind, "scenario": first["scenario"], "reason": first.get("reason"),
            "crashed": any(r.get("crashed") for r in results), "findings": first.get("findings"),
            "host_event": first.get("candidate")}


def run(args, out_path):
    image = "vendor"
    options = {}
    vendor = load_image("vendor")[0]
    jobs = []
    if args.population == "calibration":
        s = load_image("S")[0]
        for name, img in calibration_images(vendor, s):
            jobs.append((name, img, None))
        for p in sorted(Path(os.environ.get("TOUCHFW_LOCAL", SIM.parents[2] / "local" / "firmware" /
                                             "hynitron")).glob("sweep-*.bin")):
            data = p.read_bytes()
            if len(data) == len(vendor) and sum(1 for x, y in zip(data, vendor) if x != y) <= 6:
                jobs.append((p.stem, data, None))
    else:
        ref_sys, _ = scenario_reference(image, "standard", options)
        coverage = set(ref_sys.system.chip.coverage)
        live = live_functions(vendor, coverage)
        if args.functions:
            live = [f for f in live if f[2] in args.functions]
        dead = dead_ranges()
        for lo, hi, name in live:
            pool = [m for m in mutate.code_mutants(vendor, lo, hi)
                    if not any(a <= m.address < b for a, b, _ in dead)]
            for m in mutate.sample(pool, args.per_function, args.seed):
                info = {"address": m.address, "old": m.old, "new": m.new, "operator": m.operator,
                        "detail": f"{name}: {m.detail}"}
                jobs.append((f"{name} {m.key()}", mutate.apply(vendor, m), info))
    rows = []
    t0 = time.time()
    with ProcessPoolExecutor(max_workers=args.jobs, initializer=init_worker,
                             initargs=(image, args.scenarios, options)) as pool:
        futures = [pool.submit(run_one, label, img, info) for label, img, info in jobs]
        for fut in futures:
            label, info, results, wall = fut.result()
            row = summarise(label, info, results)
            row["wall_s"] = wall
            if info:
                row["operator"] = info["operator"]
            rows.append(row)
            print(f"{row['verdict']:<9} {label:<60} {row['scenario']:<9} {row['reason'] or ''} ({wall} s)", flush=True)
    counts = Counter(r["verdict"] for r in rows)
    summary = {"population": args.population, "image_sha256": sha256(vendor), "scenarios": args.scenarios,
               "counts": dict(counts), "gate": mutate.gate(counts), "wall_s": round(time.time() - t0, 1),
               "mutants": rows}
    if out_path:
        Path(out_path).write_text(json.dumps(summary, indent=1, default=str))
    print(json.dumps({k: summary[k] for k in ("population", "counts", "gate", "wall_s")}, indent=1))
    if args.population == "calibration":
        return 0 if all(r["verdict"] == "host" for r in rows) else 1
    return 0


DEAD_WORDS = ("unreachable", "unreferenced", "never enabled", "no caller", "never used")
GATED = [(0x0978, 0x09E8, "gesture path: gesture_state 0x20000a71 is never set in this firmware "
                          "(touch-firmware-config.md section 2, alg section 15)")]


def dead_ranges():
    rows = []
    for line in SYMBOLS.read_text().splitlines()[1:]:
        f = line.split("\t")
        if len(f) > 3 and f[1] == "flash" and "-" not in f[0]:
            rows.append((int(f[0], 16), f[2], f[3]))
    rows.sort()
    out = []
    for k, (address, name, role) in enumerate(rows):
        if any(w in role for w in DEAD_WORDS):
            end = rows[k + 1][0] if k + 1 < len(rows) else FLASH_CODE_END
            out.append((address, end, name))
    return out


def executed_instructions(image, scenarios, options):
    covered = {}
    for scenario in scenarios:
        panel, programs, duration = core_scenarios.SCENARIOS[scenario](1)
        system = vendor_system(image, panel=panel, **options)
        for name, fn, kwargs in programs:
            system.host.start(name, fn, **kwargs)
        system.run_ms(duration)
        for block in system.chip.blocks.values():
            for ins in block.insns:
                covered.setdefault(ins.address, scenario)
    return covered


class PostState:
    def __init__(self, chip, address, limit):
        self.chip, self.address, self.limit = chip, address, limit
        self.armed = False
        self.states = []
        chip.insn_listeners.append(self.on_insn)

    def on_insn(self, pc):
        if self.armed:
            self.armed = False
            regs = tuple(self.chip.reg(r) for r in ("r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r12", "sp", "lr"))
            self.states.append((pc, regs, self.chip.reg("xpsr") >> 28))
            if len(self.states) >= self.limit:
                self.chip.stopped = True
        if pc == self.address:
            self.armed = True


def infection(flash_ref, flash_mut, address, scenario, limit=300):
    from system import System
    panel, programs, duration = core_scenarios.SCENARIOS[scenario](1)
    out = []
    for flash in (flash_ref, flash_mut):
        system = System(flash, load_rom_cached(), WIRING_CACHE[0], panel=panel, take_point="instr")
        for name, fn, kwargs in programs:
            system.host.start(name, fn, **kwargs)
        probe = PostState(system.chip, address, limit)
        system.run_ms(duration)
        out.append(probe.states)
    a, b = out
    n = min(len(a), len(b))
    first = next((k for k in range(n) if a[k] != b[k]), None)
    return {"executions": n, "first_difference": first}


WIRING_CACHE = []
ROM_CACHE = []


def load_rom_cached():
    if not ROM_CACHE:
        from system import load_rom
        ROM_CACHE.append(load_rom())
    return ROM_CACHE[0]


def triage_one(row, covered, vendor):
    from system import load_vendor_params
    if not WIRING_CACHE:
        WIRING_CACHE.append(load_vendor_params()["wiring"])
    info = row["info"]
    address = info["address"]
    dead = next((name for lo, hi, name in dead_ranges() if lo <= address < hi), None)
    if dead:
        return {**row, "triage": "equivalent: dead code", "where": dead}
    gated = next((why for lo, hi, why in GATED if lo <= address < hi), None)
    if gated and address not in covered:
        return {**row, "triage": "equivalent: unreachable in this firmware", "where": gated}
    if address not in covered:
        return {**row, "triage": "not reached by the scenarios"}
    mutant = bytearray(vendor)
    mutant[address:address + len(info["new"])] = info["new"]
    inf = infection(vendor, bytes(mutant), address, covered[address])
    if inf["first_difference"] is None:
        return {**row, "triage": "reached, never infected", "scenario": covered[address], **inf}
    return {**row, "triage": "reached, infected, masked", "scenario": covered[address], **inf}


def triage(args, out_path):
    data = json.loads(Path(args.triage).read_text())
    vendor = load_image("vendor")[0]
    covered = executed_instructions("vendor", args.scenarios, {})
    rows = []
    for r in data["mutants"]:
        if r["verdict"] == "host":
            continue
        label = r["label"]
        addr_s, rest = label.split(" ", 1)[1].split(":", 1)
        operator, new_hex = rest.rsplit(":", 1)
        address = int(addr_s, 16)
        new = bytes.fromhex(new_hex)
        rows.append({"label": label, "verdict": r["verdict"], "operator": operator,
                     "info": {"address": address, "new": new}})
    with ProcessPoolExecutor(max_workers=args.jobs) as pool:
        results = list(pool.map(triage_one, rows, [covered] * len(rows), [vendor] * len(rows)))
    counts = Counter((r["verdict"], r["triage"]) for r in results)
    for r in results:
        r["info"] = {"address": f"{r['info']['address']:#06x}", "new": r["info"]["new"].hex()}
        print(f"{r['verdict']:<9} {r['triage']:<30} {r['label']}")
    summary = {"counts": {f"{v} / {t}": n for (v, t), n in sorted(counts.items())}, "mutants": results}
    if out_path:
        Path(out_path).write_text(json.dumps(summary, indent=1, default=str))
    print(json.dumps(summary["counts"], indent=1))
    return 0
