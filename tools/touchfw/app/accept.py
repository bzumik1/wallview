#!/usr/bin/env python3
import argparse
import datetime
import hashlib
import json
import platform
import re
import struct
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SIM = REPO / "tools" / "touchfw" / "sim"
ATTESTATIONS = HERE / "attestation"
HASHED = ("tools/touchfw/app", "tools/touchfw/sim", "tools/touchfw/cstimg.py")
SKIPPED = ("tools/touchfw/app/attestation/", "tools/touchfw/sim/attestation/")
RAM_POLICIES = ("zero", "kept", "random")
CFG_BASE = 0x1604
CFG_FRAME_PERIOD = CFG_BASE + 0x6B
CFG_SECONDARY_SCAN = CFG_BASE + 0x21
MS_PS = 10 ** 9
STEPS = ("step0", "step1", "step2", "step3", "step4")
IRQ3_EXCEPTION = 16 + 3
AFE_IRQ_STATUS = 0x40001084
STACK_TOP = 0x20000370
STACK_BOTTOM = 0x20000070
CALLBACK_SLOTS = 0x20000AB4
CALLBACK_NAMES = ("cb_div", "cb_mod", "cb_edge", "cb_row", "cb_afe_loader")
FRAME_ENTRIES = ("frame_start", "prescan_setup", "recal", "secondary_scan", "noise_listen", "main_scan",
                 "ref_minus_raw", "publish_hook")
DEPTH_ENTRIES = ("prescan_setup", "recal", "secondary_scan", "noise_listen", "main_scan", "ref_minus_raw")
STEP1_SCENARIOS = ("idle", "recal")
SECONDARY_SCAN_MS = 1500
SECONDARY_MODEL_GAPS = {"afe_duration"}
STACK_CHECK = "step1 stack high-water (idle and recal, every instruction)"
SECONDARY_CHECK = "step1 cfg[0x21] = 1: depth below rom_secondary_scan"
INT_PORT = 0x40001000
RECAL_MARK = 0x20000065
MODE_BYTE = 0x20000AB2
MODE_COMMAND_MS = 70
MODE_RUN_MS = 1200
MODE_RUNS = (
    {"name": "2 (D108 during the calibration frame)", "command": 0x08, "mode": 2, "hook_nonzero": False},
    {"name": "3 (D10B during the calibration frame)", "command": 0x0B, "mode": 3, "hook_nonzero": True},
)
STEP0_COUNTER_START_MS = 410
STEP2_FUNCTIONS = ("row_spread_stat", "raised_map_counter", "noise_stat_cm", "int_release", "proximity")
STEP2_ORDER = ["frame_start", "prescan_setup", "recal", "row_spread_stat", "noise_listen", "main_scan",
               "raised_map_counter", "ref_minus_raw", "noise_stat_cm", "int_release", "proximity"]
STEP2_TOUCH_SCENARIOS = ("standard", "palm")
STEP4_MULTI_SCENARIOS = ("targeted",)
MULTI_LIVE_MIN = 3
STEP2_STACK_SCENARIOS = ("idle", "recal", "palm")
STEP2_STACK_CHECK = "step2 stack high-water (idle, recal, palm, every instruction)"
STEP2_PROXIMITY_CHECK = "step2 proximity (D04B written, hover near rows 0-3)"
ROW_SPREAD = 0x20000001
PALM_HOLDOFF = 0x20000002
RAISED_FRAMES = 0x20000005
NEG_PEAK = 0x20000008
PROXIMITY_STATE = 0x2000005B
PROX_PULSE_MS = (0.2, 0.8)
PROX_ENABLE_MS = 400
PROX_RUN_MS = 3000
PROX_FINGERS = ((1000, 1600, 1.5, 3.5, 120, 2.0), (2200, 2500, 1.0, 3.0, 120, 2.0))
STEP3_ENTRIES = ("baseline_drift", "key_handler", "detect", "frame_period")
STEP3_ORDER = STEP2_ORDER + list(STEP3_ENTRIES) + ["publish"]
STEP3_SKIPPED_ORDER = ["frame_start", "prescan_setup", "recal", "row_spread_stat", "secondary_scan", "publish"]
CAND_COUNT = 0x20000A1F
TICK_PERIOD = 0x20000A1E
CFG_EDGE_OFFSETS = CFG_BASE + 0x5B
TOUCH_MS = (700, 1100)
TOUCH_RUN_MS = 1500
TOUCH_AMPLITUDE = 150
TOUCH_PLACES = (
    ("corner row 0 col 0", 0.0, 0.0, {0, 1}), ("corner row 0 col 7", 0.0, 7.0, {0, 1}),
    ("corner row 12 col 0", 12.0, 0.0, {0, 1}), ("corner row 12 col 7", 12.0, 7.0, {0, 1}),
    ("edge row 0 col 3", 0.0, 3.0, {1}), ("edge row 6 col 0", 6.0, 0.0, {0}),
    ("edge row 6 col 7", 6.0, 7.0, {0}), ("edge row 12 col 3", 12.0, 3.0, {1}),
    ("middle row 6 col 3", 6.0, 3.0, set()),
)
SKIP_CFG21 = 0x10
SKIP_RUN_MS = 4000
STEP3_SKIP_CHECK = f"step3 cfg[0x21] = {SKIP_CFG21:#04x}: scan-skipped frames (section 5 step 8)"
STEP4_FUNCTIONS = ("tracker", "gesture_post")
STEP4_ORDER = STEP3_ORDER[:-1] + list(STEP4_FUNCTIONS) + ["publish"]
TRACK_ENTRIES = ("trk_cost", "trk_assign", "trk_update", "smooth")
TOUCH_COUNT = 0x20000A23
NO_CAND_FRAMES = 0x20000006
SLOT_RECORDS = 0x2000093E
SLOT_BYTES = 36
SLOTS = 6
CFG_MAX_X = CFG_BASE + 0xA0
STEP4_STACK_CHECK = "step4 stack (standard, every instruction): high-water and depth below the tracker ROM entries"
STEP4_MODE5_CHECK = "step4 mode 5 (D10D during a touch): tracker skipped, gesture_post kept"
MODE5_COMMAND_MS = 900
MODE5_RUN_MS = 1500
TRACK_SETTLE_FRAMES = 3
TRACK_POSITION_SPREAD = 40
RELEASE_FRAMES = 5
LIFT_SEQUENCE = [(0, []), (0, []), (1, [3]), (1, [0]), (0, [])]


def source_files(repo=REPO):
    out = []
    for top in HASHED:
        root = repo / top
        paths = [root] if root.is_file() else sorted(root.rglob("*"))
        for path in paths:
            rel = path.relative_to(repo).as_posix()
            if (not path.is_file() or rel.startswith(SKIPPED) or "__pycache__" in path.parts
                    or path.name.startswith(".") or path.suffix == ".pyc"):
                continue
            out.append(rel)
    return out


def source_hash(repo=REPO):
    h = hashlib.sha256()
    for rel in source_files(repo):
        h.update(f"{rel}\0{hashlib.sha256((repo / rel).read_bytes()).hexdigest()}\n".encode())
    return h.hexdigest()


def check(step, repo=REPO):
    path = repo / "tools" / "touchfw" / "app" / "attestation" / f"{step}.json"
    if not path.is_file():
        print(f"no attestation for {step}; run tools/touchfw/app/accept.py run --step {step} locally")
        return 1
    att = json.loads(path.read_text())
    problems = []
    tree = source_hash(repo)
    if att.get("source_sha256") != tree:
        problems.append(f"source hash {tree[:16]} does not match the attested {str(att.get('source_sha256'))[:16]}")
    if att.get("step") != step:
        problems.append(f"the attestation is for {att.get('step')!r}, not {step!r}")
    names = [c.get("name") for c in att.get("checks", [])]
    missing = [n for n in expected_names(step) if n not in names]
    if missing:
        problems.append("checks missing from the attestation: " + ", ".join(missing))
    failed = [c["name"] for c in att.get("checks", []) if not c.get("pass")]
    if failed:
        problems.append("failed in the attestation: " + ", ".join(failed))
    if not att.get("checks"):
        problems.append("the attestation lists no checks")
    problems += image_problems(att)
    for p in problems:
        print(p)
    print(f"{step} attestation of {att.get('date')}: {'matches the tree' if not problems else 'NOT valid'}")
    return 1 if problems else 0


def expected_names(step):
    if step == "step0":
        return ([f"{s} ram={p}" for p in RAM_POLICIES for s in ("idle", "i2c")]
                + ["step0 probe", "record twin reset (info rows)"])
    if step == "step1":
        return ([f"step1 {s} ram={p}" for p in RAM_POLICIES for s in STEP1_SCENARIOS]
                + [f"step1 mode {m['name']}" for m in MODE_RUNS] + [STACK_CHECK, SECONDARY_CHECK])
    if step == "step2":
        return ([f"step2 {s} ram={p}" for p in RAM_POLICIES for s in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS]
                + [STEP2_PROXIMITY_CHECK, STEP2_STACK_CHECK])
    if step == "step3":
        return ([f"step3 {s} ram={p}" for p in RAM_POLICIES for s in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS]
                + [f"step3 touch {place[0]}" for place in TOUCH_PLACES] + [STEP3_SKIP_CHECK])
    if step == "step4":
        return ([f"step4 {s} ram={p}" for p in RAM_POLICIES
                 for s in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS + STEP4_MULTI_SCENARIOS]
                + [f"step4 touch {place[0]}" for place in TOUCH_PLACES] + [STEP4_STACK_CHECK, STEP4_MODE5_CHECK])
    return []


def image_problems(att):
    sys.path.insert(0, str(HERE))
    import build
    compiler = build.compiler_version()
    if compiler != att.get("compiler"):
        print(f"image not rebuilt: this compiler ({compiler}) is not the attested one ({att.get('compiler')})")
        return []
    with tempfile.TemporaryDirectory() as tmp:
        summary, _ = build.build(att.get("variant", "vendor"), tmp)
        image = Path(summary["image"]).read_bytes()
    digest = hashlib.sha256(image).hexdigest()
    if digest != att.get("image_sha256"):
        return [f"a fresh build gives image {digest[:16]}, the attested image is {str(att.get('image_sha256'))[:16]}"]
    print(f"a fresh build reproduces the attested image {digest[:16]}")
    return []


def sim_imports():
    sys.path.insert(0, str(SIM))
    import chip
    import core_scenarios
    import recording
    import system
    return chip, core_scenarios, recording, AlignedSystem(system)


class AlignedSystem:
    def __init__(self, module):
        self.module = module

    def __getattr__(self, name):
        return getattr(self.module, name)

    def vendor_system(self, path, **options):
        return self.module.vendor_system(path, **{"alignment_check": True, **options})


def run_scenario(image_path, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets]
    return sim, resets


def scenario_check(image_path, name, ram_policy, expected_resets):
    sim, resets = run_scenario(image_path, name, ram_policy)
    causes = sorted({cause for _, cause in resets})
    unexpected = [r for r in resets if r[1] not in expected_resets]
    ok = not sim.chip.findings and not unexpected and sim.timer.reload_count > 0
    return {"name": f"{name} ram={ram_policy}", "pass": ok, "frames": sim.timer.reload_count,
            "findings": [f["kind"] for f in sim.chip.findings[:10]], "reset_causes": causes,
            "unexpected_resets": unexpected, "host_errors": len(sim.host.errors),
            "host_content_digest": sim.host_digest(False)}


def step0_probe(runner, prog, out):
    MS = 10 ** 9

    def read(reg, n):
        tr = yield ("xfer", [("w", [reg >> 8, reg & 0xFF]), ("r", n)])
        return bytes(tr["reads"][0]) if tr["ok"] and tr["reads"] else None

    def write(*data):
        tr = yield ("xfer", [("w", list(data))])
        return tr

    yield ("reset", 10 * MS)
    yield ("sleep", 60 * MS)
    out["d101"] = (yield from write(0xD1, 0x01))["ok"]
    yield ("sleep", 10 * MS)
    out["d1f0"] = yield from read(0xD1F0, 32)
    out["d220"] = yield from read(0xD220, 33)
    out["outside_d300"] = yield from read(0xD300, 4)
    out["outside_1234"] = yield from read(0x1234, 4)
    yield ("until", STEP0_COUNTER_START_MS * MS)
    out["block1"] = yield from read(0xD040, 13)
    yield ("sleep", 100 * MS)
    out["block2"] = yield from read(0xD040, 6)
    yield from write(0xD0, 0x4B, 0x01)
    out["d04b_written"] = yield from read(0xD04B, 1)
    yield from write(0xD0, 0x4B, 0x00)
    out["d109"] = (yield from write(0xD1, 0x09))["ok"]
    yield ("sleep", 50 * MS)
    out["before_halt"] = yield from read(0xD040, 6)
    tr = yield from write(0xD1, 0x0E)
    out["d10e"] = tr["ok"]
    out["d10e_t_ps"] = tr["t1"]
    yield ("sleep", 100 * MS)
    out["after_halt"] = yield from read(0xD040, 6)


def counter(block):
    if block is None or len(block) < 6:
        return None, False
    value = int.from_bytes(block[:4], "big")
    return value, ((sum(block[:4]) + 0xA5) & 0xFFFF) == int.from_bytes(block[4:6], "big")


def probe_check(image_path):
    chip, _, _, system = sim_imports()
    image = image_path.read_bytes()
    sim = system.vendor_system(str(image_path))
    out = {}
    prog = sim.host.start("step0", step0_probe, out=out)
    while not prog.done and sim.chip.t < 2000 * chip.MS:
        sim.run_ms(sim.chip.t / chip.MS + 50)
    c1, ok1 = counter(out.get("block1"))
    c2, ok2 = counter(out.get("block2"))
    c3, ok3 = counter(out.get("before_halt"))
    c4, ok4 = counter(out.get("after_halt"))
    block1 = out.get("block1") or bytes(13)
    second = int.from_bytes(block1[7:11], "little")
    halt_t = out.get("d10e_t_ps") or 0
    watchdog = [t for t, cause in sim.chip.resets if cause == "watchdog" and t >= halt_t]
    reset_after_ms = (watchdog[0] - halt_t) / chip.MS if watchdog else None
    per_100ms = (c2 - c1) if c1 is not None and c2 is not None else None
    expected_per_100ms = 100 / (image[CFG_FRAME_PERIOD] * 0.993 + 0.15)
    items = {
        "D101 accepted": out.get("d101") is True,
        "D1F0-D20F equal image 0x1de0-0x1dff": out.get("d1f0") == image[0x1DE0:0x1E00],
        "D220-D240 equal image 0x1dc0-0x1de0": out.get("d220") == image[0x1DC0:0x1DE1],
        "D040 check bytes valid": ok1 and ok2 and ok3 and ok4,
        "D040 counter rate": per_100ms is not None and abs(per_100ms - expected_per_100ms) <= 2,
        "D046 = 2, D04B = 0, D04C = 0xa8": block1[6] == 2 and block1[11] == 0 and block1[12] == 0xA8,
        "D047-D04A second counter next to D040": c1 is not None and abs(second - c1) <= 1,
        "A5 filler outside the windows": out.get("outside_d300") == b"\xa5" * 4
                                         and out.get("outside_1234") == b"\xa5" * 4,
        "D04B writable": out.get("d04b_written") == b"\x01",
        "D109 accepted": out.get("d109") is True,
        "D10E resets through the watchdog within 3 ms": out.get("d10e") is True and reset_after_ms is not None
                                                         and reset_after_ms <= 3.0,
        "counter restarts after the D10E reset": c4 is not None and c3 is not None and c4 < c3 and c4 < 20,
        "no findings": not sim.chip.findings,
    }
    return {"name": "step0 probe", "pass": all(items.values()), "items": items,
            "d040_per_100ms": per_100ms, "expected_per_100ms": round(expected_per_100ms, 2),
            "d10e_reset_after_ms": None if reset_after_ms is None else round(reset_after_ms, 3),
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def record_check(image_path):
    _, _, recording, system = sim_imports()
    sim = system.vendor_system(str(image_path))
    tool = recording.run_batch(sim, [("reset",)])
    rcs = [r["rc"] for r in tool.runs]
    return {"name": "record twin reset (info rows)", "pass": rcs == [0] and not sim.chip.findings, "rc": rcs,
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def step0_checks(image_path):
    checks = []
    for policy in RAM_POLICIES:
        checks.append(scenario_check(image_path, "idle", policy, {"reset line"}))
        checks.append(scenario_check(image_path, "i2c", policy, {"reset line", "watchdog"}))
    checks.append(probe_check(image_path))
    checks.append(record_check(image_path))
    return checks


def map_symbols(map_path):
    out = {}
    for line in map_path.read_text().splitlines():
        m = re.fullmatch(r"\s+0x([0-9a-f]+) (\w+)(?: \(thumb\))?", line)
        if m:
            out[m.group(2)] = int(m.group(1), 16)
    return out


def rom_veneers(names=FRAME_ENTRIES + ("irq3_line_done",)):
    sys.path.insert(0, str(HERE))
    import rom
    return {name: rom.BY_SYMBOL["rom_" + name].target for name in names}


class Window:
    def __init__(self, on_entry, on_return):
        self.entry, self.ret = on_entry, on_return

    def on_entry(self, chip):
        return self.entry(chip)

    def on_return(self, chip, token):
        self.ret(chip, token)


class Step1Probe:
    def __init__(self, sim, symbols, image):
        self.sim, self.chip = sim, sim.chip
        self.veneers = rom_veneers()
        self.calls = []
        self.irq3_entries = 0
        self.irq3_rom_calls = 0
        self.irq3_first = []
        self.irq3_waiting = False
        self.afe_calls = []
        self.afe_depth = None
        self.ref_minus_raw_returns = []
        self.expected_afe = expected_afe_writes(image)
        self.callbacks = [symbols[n] | 1 for n in CALLBACK_NAMES]
        chip = self.chip
        chip.listen(self.on_event)
        chip.mmio_listeners.append(self.on_write)
        for name in FRAME_ENTRIES:
            chip.add_call_watch(self.veneers[name], Window(lambda c, n=name: self.calls.append((c.now(), n)),
                                                           lambda c, tok: None))
        chip.add_call_watch(self.veneers["ref_minus_raw"],
                            Window(lambda c: True, lambda c, tok: self.ref_minus_raw_returns.append(c.now())))
        chip.add_call_watch(self.veneers["irq3_line_done"], Window(self.on_irq3_rom, lambda c, tok: None))
        chip.add_call_watch(symbols["cb_afe_loader"], Window(self.afe_entry, self.afe_return))

    def on_event(self, event, t, data):
        if event == "exception" and data.get("exc") == IRQ3_EXCEPTION:
            self.irq3_entries += 1
            self.irq3_waiting = True

    def on_irq3_rom(self, chip):
        self.irq3_rom_calls += 1
        if self.irq3_waiting:
            self.irq3_first.append(("rom call before the acknowledge",))
            self.irq3_waiting = False

    def on_write(self, address, size, value):
        chip = self.chip
        if self.irq3_waiting and chip.active and chip.active[-1][0] == IRQ3_EXCEPTION:
            self.irq3_waiting = False
            if not (address == AFE_IRQ_STATUS and size == 2 and value & 0x80):
                self.irq3_first.append((hex(address), size, hex(value)))
        if self.afe_depth is not None and len(chip.active) == self.afe_depth:
            self.afe_calls[-1].append((address, size, value))

    def afe_entry(self, chip):
        self.afe_depth = len(chip.active)
        self.afe_calls.append([])
        return True

    def afe_return(self, chip, token):
        self.afe_depth = None

    def frames(self):
        out = []
        for t, name in self.calls:
            if name == "frame_start" or not out:
                out.append([])
            out[-1].append(name)
        return out

    def evaluate(self):
        sim = self.sim
        frames = self.frames()
        expected = ["frame_start", "prescan_setup", "recal", "noise_listen", "main_scan", "ref_minus_raw"]
        wrong_order = [k for k, f in enumerate(frames[:-1]) if f != expected]
        edges = [(t, level) for t, level in sim.int_edges]
        starts = sorted(t for t, n in self.calls if n == "frame_start")
        int_problems = []
        if not edges or edges[0][1] != 0:
            int_problems.append("no start-up release (first INT edge is not low)")
        for k, (t, level) in enumerate(edges):
            if level != (0 if k % 2 == 0 else 1):
                int_problems.append(f"edge {k} at {t / 1e9:.3f} ms does not alternate")
        for (t_low, _), (t_high, _) in zip(edges[0::2], edges[1::2]):
            between = [s for s in starts if t_low < s < t_high]
            if len(between) != 1:
                int_problems.append(f"INT low {t_low / 1e9:.3f}-{t_high / 1e9:.3f} ms spans {len(between)} frame starts")
            elif not any(between[0] < r <= t_high for r in self.ref_minus_raw_returns):
                int_problems.append(f"INT high at {t_high / 1e9:.3f} ms before ref_minus_raw of its frame")
        slots = list(struct.unpack("<5I", self.chip.read_ram(CALLBACK_SLOTS, 20)))
        afe_bad = [calls for calls in self.afe_calls if calls != self.expected_afe]
        release_reads = [line for line in sim.host.lines if line[0] == "D" and is_release(bytes.fromhex(line[-1]))]
        periods = [(b - a) / 1e9 for a, b in zip(starts[10:], starts[11:])]
        items = {
            "frame steps in vendor order (frame_start .. ref_minus_raw), every frame": not wrong_order
                                                                                    and len(frames) > 2,
            "INT: low with the release report, high after ref_minus_raw of the next frame": not int_problems,
            "host read the start-up release report": bool(release_reads),
            "IRQ3: acknowledge 0x40001084 |= 0x80 first, then rom_irq3_line_done, every entry":
                not self.irq3_first and self.irq3_entries > 0 and abs(self.irq3_entries - self.irq3_rom_calls) <= 1,
            "cb_afe_loader writes 108a, 1082, 1086, 1088, 106e in that order": bool(self.afe_calls) and not afe_bad,
            "callback slots 0x20000ab4-0x20000ac4": slots == self.callbacks,
        }
        info = {"int_edges_ms": [[round(t / 1e9, 3), level] for t, level in edges[:6]], "int_edge_count": len(edges),
                "first_frame_ms": round(starts[0] / 1e9, 3) if starts else None,
                "mean_period_ms": round(sum(periods) / len(periods), 3) if periods else None,
                "irq3_entries": self.irq3_entries, "afe_loader_calls": len(self.afe_calls),
                "frame_order_problems": wrong_order[:5], "int_problems": int_problems[:5],
                "irq3_problems": self.irq3_first[:5]}
        return items, info


def is_release(report):
    return len(report) > 6 and report[0] == 0 and report[5] == 0 and report[6] == 0xAB


def expected_afe_writes(image):
    c = lambda n: image[CFG_BASE + n]
    return [(0x4000108A, 2, (c(0x9C) << 8) | c(0x65)), (0x40001082, 2, 0x122 if c(0x9C) else 0x102),
            (0x40001086, 2, c(0xB4) | (c(0xB5) << 8)), (0x40001088, 2, (c(0x66) << 8) | c(0x64)),
            (0x4000106E, 2, (c(0x68) << 8) | c(0x67))]


def step1_scenario(image_path, symbols, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    probe = Step1Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets]
    unexpected = [r for r in resets if r[1] != "reset line"]
    items, info = probe.evaluate()
    items["no finding, fault or unexpected reset"] = not sim.chip.findings and not unexpected
    return {"name": f"step1 {name} ram={ram_policy}", "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "reset_causes": sorted({c for _, c in resets}), "unexpected_resets": unexpected,
            "host_errors": len(sim.host.errors), "host_content_digest": sim.host_digest(False), **info}


class StackProbe:
    def __init__(self, sim, entries):
        from unicorn import arm_const
        self.chip = sim.chip
        self.sp_reg = arm_const.UC_ARM_REG_SP
        self.lowest = STACK_TOP
        self.open = {}
        self.depth = {name: None for name in entries}
        self.calls = {name: 0 for name in entries}
        veneers = rom_veneers(entries)
        for name in entries:
            self.chip.add_call_watch(veneers[name], Window(lambda c, n=name: self.enter(n),
                                                           lambda c, tok, n=name: self.leave(n)))
        self.chip.insn_listeners.append(self.step)

    def enter(self, name):
        self.calls[name] += 1
        sp = self.chip.mu.reg_read(self.sp_reg)
        self.open[name] = [sp, sp, len(self.chip.active)]
        return True

    def leave(self, name):
        entry = self.open.pop(name, None)
        if entry:
            depth = entry[0] - entry[1]
            if self.depth[name] is None or depth > self.depth[name]:
                self.depth[name] = depth

    def step(self, address):
        sp = self.chip.mu.reg_read(self.sp_reg)
        if sp < self.lowest:
            self.lowest = sp
        if self.open:
            level = len(self.chip.active)
            for entry in self.open.values():
                if level == entry[2] and sp < entry[1]:
                    entry[1] = sp


def stack_run(image_path, name, entries, duration_ms=None, label=None):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy="zero", take_point="instr")
    probe = StackProbe(sim, entries)
    sim.run_ms(duration_ms or duration)
    resets = [cause for _, cause in sim.chip.resets if cause != "reset line"]
    return sim, probe, resets


def stack_check(image_path, budget):
    out = {"name": STACK_CHECK, "high_water": {},
           "entry_depth": {}}
    ok = True
    for name in STEP1_SCENARIOS:
        sim, probe, resets = stack_run(image_path, name, DEPTH_ENTRIES)
        used = STACK_TOP - probe.lowest
        out["high_water"][name] = used
        for entry, depth in probe.depth.items():
            if depth is not None:
                out["entry_depth"][entry] = max(depth, out["entry_depth"].get(entry, 0))
        ok = ok and not sim.chip.findings and not resets and used <= budget
    out["static_peak"] = budget
    out["static_bounds"] = {entry: static_depth(image_path, "rom_" + entry) for entry in out["entry_depth"]}
    out["items"] = {f"high-water {v} bytes in {k} within the static peak {budget}": v <= budget
                    for k, v in out["high_water"].items()}
    out["items"]["depth below each measured ROM entry within its static bound (rom.py bound plus our callbacks)"] = all(
        depth <= out["static_bounds"][entry] for entry, depth in out["entry_depth"].items())
    out["pass"] = ok and all(out["items"].values())
    return out


def secondary_scan_check(image_path, bound):
    image = bytearray(image_path.read_bytes())
    sys.path.insert(0, str(REPO / "tools" / "touchfw"))
    import cstimg
    image[CFG_SECONDARY_SCAN] = 1
    image[-4:] = cstimg.checksum(bytes(image)).to_bytes(4, "little")
    patched = REPO / "out" / "touchfw-app" / "app-cfg21.bin"
    patched.parent.mkdir(parents=True, exist_ok=True)
    patched.write_bytes(bytes(image))
    sim, probe, resets = stack_run(patched, "idle", DEPTH_ENTRIES, SECONDARY_SCAN_MS)
    depth = probe.depth["secondary_scan"]
    other = sorted({f["kind"] for f in sim.chip.findings} - SECONDARY_MODEL_GAPS)
    items = {
        "no reset other than the reset line": not resets,
        f"no finding other than the simulator model gap {sorted(SECONDARY_MODEL_GAPS)}": not other,
        "secondary_scan called with cfg[0x21] = 1": probe.calls["secondary_scan"] > 0 and depth is not None,
        f"depth below rom_secondary_scan within the stated bound {bound}": depth is not None and depth <= bound,
    }
    return {"name": SECONDARY_CHECK, "pass": all(items.values()),
            "items": items, "secondary_scan_calls": probe.calls["secondary_scan"], "depth": depth,
            "high_water": STACK_TOP - probe.lowest, "entry_depth": {k: v for k, v in probe.depth.items()
                                                                     if v is not None},
            "findings": [f["kind"] for f in sim.chip.findings[:10]], "unexpected_resets": resets,
            "frames": sim.timer.reload_count, "ms": SECONDARY_SCAN_MS}


def mode_host(runner, prog, command):
    yield ("reset", 10 * MS_PS)
    yield ("until", MODE_COMMAND_MS * MS_PS)
    tr = yield ("xfer", [("w", [0xD1, command])])
    runner.log("K", tr["t0"] // 1000, f"d1{command:02x}", int(tr["ok"]))


def mode_check(image_path, symbols, run):
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel
    image = image_path.read_bytes()
    sim = system.vendor_system(str(image_path), panel=AffinePanel(seed=1))
    probe = Step1Probe(sim, symbols, image)
    int_bit = 1 << image[CFG_BASE + 0x26]
    port_writes = []
    sim.chip.mmio_listeners.append(lambda a, s, v: port_writes.append((sim.chip.now(), v & int_bit))
                                   if a == INT_PORT else None)
    hook_calls = []
    sim.chip.add_call_watch(probe.veneers["publish_hook"], Window(lambda c: True,
                                                                  lambda c, tok: hook_calls.append(c.now())))
    sim.host.start("mode", mode_host, command=run["command"])
    sim.run_ms(MODE_RUN_MS)
    frames = probe.frames()
    starts = sorted(t for t, n in probe.calls if n == "frame_start")
    edges = list(sim.int_edges)
    mode = sim.chip.read_ram(MODE_BYTE, 1)[0]
    mark = sim.chip.read_ram(RECAL_MARK, 1)[0]
    accepted = any(line[0] == "K" and line[-1] == 1 for line in sim.host.lines)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    frame_of = lambda moment: sum(1 for s in starts if s < moment)
    items = {
        f"D1{run['command']:02X} accepted, mode byte {run['mode']}": accepted and mode == run["mode"],
        "publish_hook called once per frame": len(hook_calls) >= len(frames) - 1 > 2,
        "no finding, fault or unexpected reset": not sim.chip.findings and not resets,
    }
    if run["hook_nonzero"]:
        items["publish_hook non-zero: no release report, recal mark 0x55 kept, INT never moves"] = (
            mark == 0x55 and not edges)
    else:
        lows = [t for t, level in edges if level == 0]
        highs = [t for t, level in edges if level == 1]
        items["mode 2: release report in frame 1 drives INT high (int_signal in a non-zero mode)"] = (
            mark == 0 and len(highs) == 1 and frame_of(highs[0]) == 1
            and any(r < highs[0] and frame_of(r) == 1 for r in probe.ref_minus_raw_returns))
        items["mode 2: frame step 14 drives INT low after ref_minus_raw, frames 1 and 2 only"] = (
            [frame_of(t) for t in lows] == [1, 2] and edges[-1][1] == 0
            and all(any(r < t and frame_of(r) == frame_of(t) for r in probe.ref_minus_raw_returns) for t in lows))
    return {"name": f"step1 mode {run['name']}", "pass": all(items.values()), "items": items,
            "int_edges_ms": [[round(t / 1e9, 3), level] for t, level in edges[:6]],
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


class Step2Probe(Step1Probe):
    def __init__(self, sim, symbols, image):
        super().__init__(sim, symbols, image)
        self.returns = {name: [] for name in STEP2_FUNCTIONS}
        self.after_proximity = []
        for name in STEP2_FUNCTIONS:
            self.chip.add_call_watch(symbols[name], Window(lambda c, n=name: self.calls.append((c.now(), n)) or True,
                                                           lambda c, tok, n=name: self.returned(c, n)))

    def returned(self, chip, name):
        self.returns[name].append(chip.now())
        if name == "proximity":
            ram = lambda a, n=1: int.from_bytes(chip.read_ram(a, n), "little")
            self.after_proximity.append((chip.now(), ram(PROXIMITY_STATE), ram(PALM_HOLDOFF), ram(RAISED_FRAMES),
                                         ram(ROW_SPREAD), ram(NEG_PEAK, 2)))

    def order_problems(self):
        frames = self.frames()
        return [k for k, f in enumerate(frames[:-1]) if f != STEP2_ORDER], len(frames)

    def int_rise_problems(self):
        edges = list(self.sim.int_edges)
        starts = sorted(t for t, n in self.calls if n == "frame_start")
        problems = []
        for (t_low, _), (t_high, _) in zip(edges[0::2], edges[1::2]):
            frame = [s for s in starts if s < t_high]
            if not frame or not any(frame[-1] < r <= t_high for r in self.returns["noise_stat_cm"]):
                problems.append(f"INT high at {t_high / 1e9:.3f} ms before noise_stat_cm of its frame")
        return problems

    def statistics(self):
        last = self.after_proximity[-1] if self.after_proximity else None
        first_spread = self.returns["row_spread_stat"][:1]
        first_diff = self.ref_minus_raw_returns[:1]
        lead = (first_diff[0] - first_spread[0]) / 1e9 if first_spread and first_diff else None
        return {"row_spread_before_first_ref_minus_raw_ends_ms": None if lead is None else round(lead, 3),
                "end_state": None if last is None else {"d04b": last[1], "palm_holdoff": last[2],
                                                         "raised_frames": last[3], "row_spread": last[4],
                                                         "neg_peak": last[5]},
                "palm_holdoff_max": max((s[2] for s in self.after_proximity), default=None),
                "raised_frames_max": max((s[3] for s in self.after_proximity), default=None),
                "proximity_states": sorted({s[1] for s in self.after_proximity})}


def step2_scenario(image_path, symbols, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    probe = Step2Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets]
    unexpected = [r for r in resets if r[1] != "reset line"]
    wrong_order, frame_count = probe.order_problems()
    stats = probe.statistics()
    starts = sorted(t for t, n in probe.calls if n == "frame_start")
    periods = [(b - a) / 1e9 for a, b in zip(starts[10:], starts[11:])]
    items = {"frame steps in vendor order (frame_start .. noise_stat_cm, INT release, proximity), every frame": not wrong_order
                                                                                   and frame_count > 2,
             "no finding, fault or unexpected reset": not sim.chip.findings and not unexpected}
    info = {"int_edges_ms": [[round(t / 1e9, 3), level] for t, level in sim.int_edges[:6]],
            "int_edge_count": len(sim.int_edges), "first_frame_ms": round(starts[0] / 1e9, 3) if starts else None,
            "mean_period_ms": round(sum(periods) / len(periods), 3) if periods else None,
            "frame_order_problems": wrong_order[:5], **stats}
    if name in STEP1_SCENARIOS:
        step1_items, step1_info = probe.evaluate()
        del step1_items["frame steps in vendor order (frame_start .. ref_minus_raw), every frame"]
        items.update(step1_items)
        rise = probe.int_rise_problems()
        items["INT high only after noise_stat_cm of its frame"] = not rise
        items["proximity off without a D04B write"] = stats["proximity_states"] == [0]
        info["int_problems"] = step1_info["int_problems"] + rise[:5]
    else:
        items["proximity enabled by the D04B write: only 0x80 and 0x81 after it"] = (
            set(stats["proximity_states"]) - {0} <= {0x80, 0x81} and bool(set(stats["proximity_states"]) - {0}))
    return {"name": f"step2 {name} ram={ram_policy}", "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "reset_causes": sorted({c for _, c in resets}), "unexpected_resets": unexpected,
            "host_errors": len(sim.host.errors), "host_content_digest": sim.host_digest(False), **info}


def proximity_host(runner, prog):
    yield ("reset", 10 * MS_PS)
    yield ("until", PROX_ENABLE_MS * MS_PS)
    tr = yield ("xfer", [("w", [0xD0, 0x4B, 0x01])])
    runner.log("K", tr["t0"] // 1000, "d04b01", int(tr["ok"]))
    while True:
        yield ("sleep", 100 * MS_PS)
        tr = yield ("xfer", [("w", [0xD0, 0x4B]), ("r", 1)])
        runner.log("X", tr["t0"] // 1000, bytes(tr["reads"][0]).hex() if tr["ok"] else "error")


def proximity_check(image_path, symbols):
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    fingers = [Finger(t0, t1, row, col, amp, sigma=sigma) for t0, t1, row, col, amp, sigma in PROX_FINGERS]
    sim = system.vendor_system(str(image_path), panel=AffinePanel(seed=1, fingers=fingers))
    probe = Step2Probe(sim, symbols, image_path.read_bytes())
    sim.host.start("prox", proximity_host)
    sim.run_ms(PROX_RUN_MS)
    enable_ps = PROX_ENABLE_MS * MS_PS
    after = [(s[0], s[1]) for s in probe.after_proximity if s[0] > enable_ps]
    changes = [after[k][0] for k in range(1, len(after))
               if {after[k - 1][1], after[k][1]} == {0x80, 0x81}]
    edges = [(t, level) for t, level in sim.int_edges if t > enable_ps]
    pulses = [(lo, hi) for (lo, l0), (hi, l1) in zip(edges[0::2], edges[1::2]) if l0 == 0 and l1 == 1]
    widths = [round((hi - lo) / 1e9, 3) for lo, hi in pulses]
    reads = [line[-1] for line in sim.host.lines if line[0] == "X"]
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    items = {
        "first change from the host value 1 to 0x80 without a pulse": bool(after) and after[0][1] == 0x80,
        "near (0x81) while the finger hovers, far (0x80) after the 20-frame hold": "81" in reads and reads[-1] == "80"
                                                                                   and after[-1][1] == 0x80,
        "one INT low pulse per 0x80/0x81 change": len(pulses) == len(changes) >= 2 and len(edges) == 2 * len(pulses),
        f"pulse width {PROX_PULSE_MS[0]}-{PROX_PULSE_MS[1]} ms (delay(40))": bool(widths) and all(
            PROX_PULSE_MS[0] <= w <= PROX_PULSE_MS[1] for w in widths),
        "each pulse inside the proximity call that changed the state": all(
            any(lo < r and r - lo < 2 * MS_PS for r in probe.returns["proximity"]) for lo, _ in pulses),
        "no finding, fault or unexpected reset": not sim.chip.findings and not resets,
    }
    return {"name": STEP2_PROXIMITY_CHECK, "pass": all(items.values()), "items": items,
            "d04b_reads": reads, "state_changes_ms": [round(t / 1e9, 3) for t in changes],
            "pulses_ms": [[round(lo / 1e9, 3), w] for (lo, _), w in zip(pulses, widths)],
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def step2_stack_check(image_path, budget):
    out = {"name": STEP2_STACK_CHECK, "high_water": {}}
    ok = True
    for name in STEP2_STACK_SCENARIOS:
        sim, probe, resets = stack_run(image_path, name, ())
        used = STACK_TOP - probe.lowest
        out["high_water"][name] = used
        ok = ok and not sim.chip.findings and not resets and used <= budget
    out["static_peak"] = budget
    out["pass"] = ok
    out["items"] = {f"high-water {v} bytes in {k} within the static peak {budget}": v <= budget
                    for k, v in out["high_water"].items()}
    return out


def step2_checks(image_path):
    symbols, budget = step_inputs(image_path)
    checks = []
    for policy in RAM_POLICIES:
        for name in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS:
            checks.append(step2_scenario(image_path, symbols, name, policy))
    checks.append(proximity_check(image_path, symbols))
    checks.append(step2_stack_check(image_path, budget))
    return checks


def s8(value):
    return value - 0x100 if value & 0x80 else value


def edge_reference(offsets, axis, peak, inner, row, col):
    magnitude = abs(inner) << 7
    ratio = 0 if peak == 0 else (abs(magnitude) // abs(peak)) * (1 if peak > 0 else -1)
    ratio = min(ratio, 127)
    far = (row if axis else col) != 0
    position = (256 - ratio if far else ratio) + s8(offsets[2 * axis + far])
    return max(0, min(256, position))


class Step3Probe(Step2Probe):
    def __init__(self, sim, symbols, image):
        super().__init__(sim, symbols, image)
        from unicorn import arm_const
        self.regs = arm_const
        self.offsets = image[CFG_EDGE_OFFSETS:CFG_EDGE_OFFSETS + 4]
        sys.path.insert(0, str(HERE))
        import rom
        self.hook = symbols[rom.DETECT_HOOK] | 1
        self.detect_hooks = set()
        self.cand_counts = []
        self.edge_calls = []
        self.edge_mismatches = []
        veneers = rom_veneers(STEP3_ENTRIES)
        for name in STEP3_ENTRIES:
            self.chip.add_call_watch(veneers[name], Window(lambda c, n=name: self.step3_entry(c, n),
                                                           lambda c, tok, n=name: self.step3_return(c, n)))
        self.chip.add_call_watch(symbols["publish"], Window(lambda c: self.calls.append((c.now(), "publish")),
                                                            lambda c, tok: None))
        self.chip.add_call_watch(symbols["cb_edge"], Window(self.edge_entry, self.edge_return))

    def reg(self, name):
        return self.chip.mu.reg_read(getattr(self.regs, "UC_ARM_REG_" + name))

    def s16(self, address):
        return int.from_bytes(self.chip.read_ram(address, 2), "little", signed=True)

    def step3_entry(self, chip, name):
        self.calls.append((chip.now(), name))
        if name == "detect":
            self.detect_hooks.add(self.reg("R0"))
        return True

    def step3_return(self, chip, name):
        if name == "detect":
            self.cand_counts.append((chip.now(), chip.read_ram(CAND_COUNT, 1)[0]))

    def edge_entry(self, chip):
        sp = self.reg("SP")
        axis, peak, inner = self.reg("R1"), self.s16(self.reg("R2")), self.s16(self.reg("R3"))
        row, col = struct.unpack("<2I", chip.read_ram(sp, 8))
        return axis, row, col, edge_reference(self.offsets, axis, peak, inner, row, col)

    def edge_return(self, chip, token):
        axis, row, col, expected = token
        got = self.reg("R0")
        self.edge_calls.append((chip.now(), axis, row, col, got))
        if got != expected:
            self.edge_mismatches.append((round(chip.now() / 1e9, 3), axis, row, col, got, expected))

    def order_problems(self, expected=STEP3_ORDER, skipped=None):
        frames = self.frames()
        problems = [k for k, f in enumerate(frames[:-1]) if f != expected and f != skipped]
        return problems, len(frames)

    def periods(self):
        starts = sorted(t for t, n in self.calls if n == "frame_start")
        gaps = [(b - a) / 1e9 for a, b in zip(starts[10:], starts[11:])]
        return starts, (round(sum(gaps) / len(gaps), 3) if gaps else None)

    def step3_items(self):
        return {
            "callback slot 0x20000abc = cb_edge (all five slots as app_init stores them)":
                list(struct.unpack("<5I", self.chip.read_ram(CALLBACK_SLOTS, 20))) == self.callbacks
                and self.callbacks[2] != 0,
            "detect called with r0 = rom.DETECT_HOOK (Thumb bit), every frame": self.detect_hooks == {self.hook},
            "cb_edge returns the documented value on every call": not self.edge_mismatches,
        }

    def step3_info(self):
        starts, mean = self.periods()
        return {"mean_period_ms": mean, "detect_calls": sum(1 for _, n in self.calls if n == "detect"),
                "cand_count_max": max((c for _, c in self.cand_counts), default=None),
                "edge_calls": len(self.edge_calls),
                "edge_axes": sorted({a for _, a, _, _, _ in self.edge_calls}),
                "edge_nodes": sorted({(a, r, c) for _, a, r, c, _ in self.edge_calls})[:12],
                "edge_values": sorted({v for *_, v in self.edge_calls})[:12],
                "edge_mismatches": self.edge_mismatches[:5],
                "first_frame_ms": round(starts[0] / 1e9, 3) if starts else None}


def step3_scenario(image_path, symbols, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    probe = Step3Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets]
    unexpected = [r for r in resets if r[1] != "reset line"]
    wrong_order, frame_count = probe.order_problems()
    items = {"frame steps in vendor order (frame_start .. proximity, baseline_drift, key_handler, detect, "
             "frame_period, publish), every frame": not wrong_order and frame_count > 2,
             **probe.step3_items(),
             "no finding, fault or unexpected reset": not sim.chip.findings and not unexpected}
    info = {"int_edges_ms": [[round(t / 1e9, 3), level] for t, level in sim.int_edges[:6]],
            "int_edge_count": len(sim.int_edges), "frame_order_problems": wrong_order[:5], **probe.step3_info()}
    if name in STEP1_SCENARIOS:
        step1_items, step1_info = probe.evaluate()
        del step1_items["frame steps in vendor order (frame_start .. ref_minus_raw), every frame"]
        del step1_items["callback slots 0x20000ab4-0x20000ac4"]
        items.update(step1_items)
        rise = probe.int_rise_problems()
        items["INT high only after noise_stat_cm of its frame"] = not rise
        info["int_problems"] = step1_info["int_problems"] + rise[:5]
    return {"name": f"step3 {name} ram={ram_policy}", "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "reset_causes": sorted({c for _, c in resets}), "unexpected_resets": unexpected,
            "host_errors": len(sim.host.errors), "host_content_digest": sim.host_digest(False), **info}


def static_depth(image_path, name):
    sys.path.insert(0, str(HERE))
    import link
    import rom
    import stack
    work = image_path.parent
    linked = link.link_object((work / "app.o").read_bytes(), rom.symbols())
    graph = stack.Graph(stack.parse_su((work / "app.su").read_text()), linked.functions, linked.calls)
    return graph.depth(name)[0]


def touch_check(image_path, symbols, budget, place):
    label, row, col, axes = place
    detect_bound = static_depth(image_path, "rom_detect")
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    from host import mainline_driver
    panel = AffinePanel(seed=1, fingers=[Finger(TOUCH_MS[0], TOUCH_MS[1], row, col, TOUCH_AMPLITUDE)])
    sim = system.vendor_system(str(image_path), panel=panel, take_point="instr")
    probe = Step3Probe(sim, symbols, image_path.read_bytes())
    stack = StackProbe(sim, ("detect",))
    sim.host.start("driver", mainline_driver)
    sim.run_ms(TOUCH_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    wrong_order, frame_count = probe.order_problems()
    touch = (TOUCH_MS[0] * MS_PS, TOUCH_MS[1] * MS_PS)
    touched = [c for t, c in probe.cand_counts if touch[0] <= t <= touch[1]]
    edge_axes = {a for t, a, *_ in probe.edge_calls if touch[0] <= t <= touch[1] + 50 * MS_PS}
    high_water = STACK_TOP - stack.lowest
    items = {
        "frame steps in vendor order, every frame": not wrong_order and frame_count > 2,
        **probe.step3_items(),
        "detect finds a candidate while the finger is down": any(c >= 1 for c in touched),
        f"cb_edge called for axes {sorted(axes)} only": edge_axes == axes,
        f"high-water within the static peak {budget}": high_water <= budget,
        f"depth below rom_detect within its static bound {detect_bound} (rom.py bound plus our callbacks)":
            stack.depth["detect"] is not None and stack.depth["detect"] <= detect_bound,
        "no finding, fault or unexpected reset": not sim.chip.findings and not resets,
    }
    return {"name": f"step3 touch {label}", "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "unexpected_resets": resets, "high_water": high_water, "detect_depth": stack.depth["detect"],
            "touched_frames_with_candidate": sum(1 for c in touched if c >= 1), **probe.step3_info()}


def skip_check(image_path, symbols):
    image = bytearray(image_path.read_bytes())
    sys.path.insert(0, str(REPO / "tools" / "touchfw"))
    import cstimg
    image[CFG_SECONDARY_SCAN] = SKIP_CFG21
    image[-4:] = cstimg.checksum(bytes(image)).to_bytes(4, "little")
    patched = REPO / "out" / "touchfw-app" / "app-skip.bin"
    patched.parent.mkdir(parents=True, exist_ok=True)
    patched.write_bytes(bytes(image))
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(patched), panel=panel, **options)
    sim, _ = core_scenarios.build(factory, "idle", 1)
    probe = Step3Probe(sim, symbols, bytes(image))
    periods = []
    probe.chip.add_call_watch(symbols["publish"], Window(
        lambda c: periods.append((c.now(), c.read_ram(TICK_PERIOD, 1)[0])) and None, lambda c, tok: None))
    sim.run_ms(SKIP_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    frames = probe.frames()
    wrong_order, frame_count = probe.order_problems(STEP3_ORDER[:3] + ["row_spread_stat", "secondary_scan"]
                                                    + STEP3_ORDER[4:], STEP3_SKIPPED_ORDER)
    skipped = [k for k, f in enumerate(frames[:-1]) if f == STEP3_SKIPPED_ORDER]
    full = [k for k, f in enumerate(frames[:-1]) if f != STEP3_SKIPPED_ORDER]
    starts = sorted(t for t, n in probe.calls if n == "frame_start")
    other = sorted({f["kind"] for f in sim.chip.findings} - SECONDARY_MODEL_GAPS)
    items = {
        "no reset other than the reset line": not resets,
        f"no finding other than the simulator model gap {sorted(SECONDARY_MODEL_GAPS)}": not other,
        "every frame is either a full frame or a skipped frame (row_spread_stat, secondary_scan, publish; "
        "no raised_map_counter, noise_stat_cm, proximity, detect or frame_period)": not wrong_order,
        "the skip is reached (period 0x20000a1e != cfg[0x6b] at the test)": bool(skipped),
        "full frames (scan through detect and frame_period) still run between skipped ones": bool(full),
    }
    first_skip = skipped[0] if skipped else None
    return {"name": STEP3_SKIP_CHECK, "pass": all(items.values()), "items": items, "frames": frame_count,
            "skipped_frames": len(skipped), "first_skipped_frame": first_skip,
            "first_skipped_ms": round(starts[first_skip] / 1e9, 3) if first_skip is not None else None,
            "full_frames": full, "full_frames_ms": [round(starts[k] / 1e9, 3) for k in full],
            "periods_seen": sorted({p for _, p in periods}), "frame_order_problems": wrong_order[:5],
            "findings": sorted({f["kind"] for f in sim.chip.findings}), "unexpected_resets": resets,
            "mean_period_ms": probe.periods()[1]}


def step3_checks(image_path):
    symbols, budget = step_inputs(image_path)
    checks = []
    for policy in RAM_POLICIES:
        for name in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS:
            checks.append(step3_scenario(image_path, symbols, name, policy))
    for place in TOUCH_PLACES:
        checks.append(touch_check(image_path, symbols, budget, place))
    checks.append(skip_check(image_path, symbols))
    return checks


def slot_fields(raw, s):
    rec = raw[s * SLOT_BYTES:(s + 1) * SLOT_BYTES]
    x, y = struct.unpack_from("<hh", rec, 0x0E)
    return {"id": rec[0], "flags": rec[1], "state": rec[2], "age": rec[3], "hold": rec[7], "x": x, "y": y}


class Step4Probe(Step3Probe):
    def __init__(self, sim, symbols, image):
        super().__init__(sim, symbols, image)
        self.max_xy = struct.unpack_from("<HH", image, CFG_MAX_X)
        self.int_bit = 1 << image[CFG_BASE + 0x26]
        self.in_tracker = False
        self.tracker_entry = None
        self.track_frames = []
        self.rom_calls = {name: 0 for name in TRACK_ENTRIES}
        self.rom_times = []
        self.rom_outside = []
        self.assign_live = []
        self.publish_windows = []
        self.mode5_changes = []
        for name in STEP4_FUNCTIONS:
            self.chip.add_call_watch(symbols[name], Window(lambda c, n=name: self.step4_entry(c, n),
                                                           lambda c, tok, n=name: self.step4_return(c, n)))
        self.chip.add_call_watch(symbols["publish"], Window(self.publish_entry, self.publish_return))
        for name, address in rom_veneers(TRACK_ENTRIES).items():
            self.chip.add_call_watch(address, Window(lambda c, n=name: self.rom_entry(c, n), lambda c, tok: None))

    def ram(self, address, size=1):
        return int.from_bytes(self.chip.read_ram(address, size), "little")

    def step4_entry(self, chip, name):
        self.calls.append((chip.now(), name))
        if name == "tracker":
            self.in_tracker = True
            self.tracker_entry = (self.ram(MODE_BYTE), bytes(chip.read_ram(SLOT_RECORDS, SLOTS * SLOT_BYTES)),
                                  self.ram(NO_CAND_FRAMES, 2), self.ram(TOUCH_COUNT))
        return True

    def step4_return(self, chip, name):
        if name != "tracker":
            return
        self.in_tracker = False
        mode, before, no_cand_before, touch_before = self.tracker_entry
        after = bytes(chip.read_ram(SLOT_RECORDS, SLOTS * SLOT_BYTES))
        if mode == 5:
            self.mode5_changes.append(after != before or self.ram(NO_CAND_FRAMES, 2) != no_cand_before
                                      or self.ram(TOUCH_COUNT) != touch_before)
        self.track_frames.append({"t": chip.now(), "mode": mode, "cand_count": self.ram(CAND_COUNT),
                                  "touch_count": self.ram(TOUCH_COUNT), "no_cand": self.ram(NO_CAND_FRAMES, 2),
                                  "slots": [slot_fields(after, s) for s in range(SLOTS)]})

    def rom_entry(self, chip, name):
        self.rom_calls[name] += 1
        self.rom_times.append((chip.now(), name))
        if name == "trk_assign":
            self.assign_live.append(chip.reg("r2") & 0xFF)
        if not self.in_tracker:
            self.rom_outside.append((round(chip.now() / 1e9, 3), name))
        return True

    def publish_entry(self, chip):
        return chip.now(), self.ram(TOUCH_COUNT)

    def publish_return(self, chip, token):
        self.publish_windows.append((token[0], chip.now(), token[1]))

    def slot_problems(self):
        problems = []
        for k, f in enumerate(self.track_frames):
            if f["mode"] == 5:
                continue
            reported = [s for s, rec in enumerate(f["slots"]) if rec["state"] == 1]
            if f["touch_count"] != len(reported):
                problems.append((k, "touch_count", f["touch_count"], len(reported)))
            for s, rec in enumerate(f["slots"]):
                if rec["id"] not in (s, 0x0F) or rec["flags"] not in (0, 3) or rec["state"] not in (0, 1):
                    problems.append((k, "slot", s, rec))
                if rec["state"] == 1 and not (0 <= rec["x"] <= self.max_xy[0] and 0 <= rec["y"] <= self.max_xy[1]):
                    problems.append((k, "position", s, rec["x"], rec["y"]))
        return problems

    def release_checks(self):
        frames = [f for f in self.track_frames if f["mode"] != 5]
        checked, stuck = 0, []
        for k in range(RELEASE_FRAMES, len(frames)):
            window = frames[k - RELEASE_FRAMES + 1:k + 1]
            if any(f["cand_count"] for f in window) or not frames[k - RELEASE_FRAMES]["cand_count"]:
                continue
            checked += 1
            f = frames[k]
            if f["touch_count"] or any(rec["id"] != 0x0F for rec in f["slots"]):
                stuck.append(round(f["t"] / 1e9, 3))
        return checked, stuck

    def release_while_touched(self):
        lows = [t for t, level in self.sim.int_edges if level == 0]
        return [round(t / 1e9, 3) for t in lows
                if any(a <= t <= b and touches for a, b, touches in self.publish_windows)]

    def step4_items(self, touched, release_required=True):
        items = {
            "tracker ROM entries (trk_cost, trk_assign, trk_update, smooth) called only inside tracker":
                not self.rom_outside,
            "slot records plausible after every tracker (ids, flags, states, touch_count, reported positions "
            "inside 0..cfg16(0xa0/0xa2))": not self.slot_problems(),
            "publish sends no release report (INT low) while touch_count != 0": not self.release_while_touched(),
        }
        if touched:
            checked, stuck = self.release_checks()
            items[f"touch_count > 0 while touched; after {RELEASE_FRAMES} frames without a candidate touch_count 0 "
                  "and every slot free (death on missed frame 4, freed on frame 5)"
                  + (", reached at least once" if release_required else "")] = (
                any(f["touch_count"] for f in self.track_frames) and not stuck
                and (checked > 0 or not release_required))
        else:
            items["no candidate, no tracker ROM call, touch_count 0 throughout"] = (
                not any(self.rom_calls.values()) and not any(f["touch_count"] for f in self.track_frames))
        return items

    def step4_info(self):
        return {"tracker_calls": len(self.track_frames), "track_rom_calls": dict(self.rom_calls),
                "touch_count_max": max((f["touch_count"] for f in self.track_frames), default=None),
                "touched_frames": sum(1 for f in self.track_frames if f["touch_count"]),
                "no_cand_frames_end": self.track_frames[-1]["no_cand"] if self.track_frames else None,
                "slot_problems": self.slot_problems()[:5], "rom_outside_tracker": self.rom_outside[:5],
                "release_while_touched_ms": self.release_while_touched()[:5],
                "releases_checked": self.release_checks()[0], "releases_stuck_ms": self.release_checks()[1][:5],
                "trk_assign_live_slots": {k: self.assign_live.count(k) for k in sorted(set(self.assign_live))},
                "max_live_slots": max((sum(rec["id"] != 0x0F for rec in f["slots"]) for f in self.track_frames),
                                      default=0)}


def step4_scenario(image_path, symbols, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    probe = Step4Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets]
    unexpected = [r for r in resets if r[1] != "reset line"]
    wrong_order, frame_count = probe.order_problems(STEP4_ORDER)
    items = {"frame steps in vendor order (frame_start .. detect, frame_period, tracker, gesture_post, publish), "
             "every frame": not wrong_order and frame_count > 2,
             **probe.step3_items(), **probe.step4_items(name != "idle", name != "recal"),
             "no finding, fault or unexpected reset": not sim.chip.findings and not unexpected}
    if name in STEP4_MULTI_SCENARIOS:
        items[f"trk_assign called with at least {MULTI_LIVE_MIN} live slots"] = (
            max(probe.assign_live, default=0) >= MULTI_LIVE_MIN)
    info = {"int_edges_ms": [[round(t / 1e9, 3), level] for t, level in sim.int_edges[:6]],
            "int_edge_count": len(sim.int_edges), "frame_order_problems": wrong_order[:5], **probe.step3_info(),
            **probe.step4_info()}
    if name in STEP1_SCENARIOS:
        step1_items, step1_info = probe.evaluate()
        del step1_items["frame steps in vendor order (frame_start .. ref_minus_raw), every frame"]
        del step1_items["callback slots 0x20000ab4-0x20000ac4"]
        items.update(step1_items)
        rise = probe.int_rise_problems()
        items["INT high only after noise_stat_cm of its frame"] = not rise
        info["int_problems"] = step1_info["int_problems"] + rise[:5]
    return {"name": f"step4 {name} ram={ram_policy}", "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "reset_causes": sorted({c for _, c in resets}), "unexpected_resets": unexpected,
            "host_errors": len(sim.host.errors), "host_content_digest": sim.host_digest(False), **info}


def single_track(probe, touch):
    frames = [f for f in probe.track_frames if touch[0] <= f["t"] <= touch[1] and f["touch_count"]]
    ids = {s for f in frames for s, rec in enumerate(f["slots"]) if rec["state"] == 1}
    settled = frames[TRACK_SETTLE_FRAMES:]
    xs = [rec["x"] for f in settled for rec in f["slots"] if rec["state"] == 1]
    ys = [rec["y"] for f in settled for rec in f["slots"] if rec["state"] == 1]
    last = max((k for k, f in enumerate(probe.track_frames) if f["cand_count"]), default=None)
    lift = [] if last is None else probe.track_frames[last + 1:last + 1 + len(LIFT_SEQUENCE)]
    seen = [(f["touch_count"], sorted({rec["flags"] for rec in f["slots"] if rec["state"] == 1})) for f in lift]
    return {"frames": len(frames), "ids": sorted(ids), "max_touch_count": max((f["touch_count"] for f in frames),
                                                                               default=0),
            "x_range": [min(xs), max(xs)] if xs else None, "y_range": [min(ys), max(ys)] if ys else None,
            "last_candidate_ms": None if last is None else round(probe.track_frames[last]["t"] / 1e9, 3),
            "lift": seen, "lift_as_documented": seen == LIFT_SEQUENCE,
            "end_free": bool(probe.track_frames) and all(rec["id"] == 0x0F for rec in probe.track_frames[-1]["slots"])}


def touch4_check(image_path, symbols, budget, place):
    label, row, col, _ = place
    bounds = {name: static_depth(image_path, "rom_" + name) for name in ("detect",) + TRACK_ENTRIES}
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    from host import mainline_driver
    panel = AffinePanel(seed=1, fingers=[Finger(TOUCH_MS[0], TOUCH_MS[1], row, col, TOUCH_AMPLITUDE)])
    sim = system.vendor_system(str(image_path), panel=panel, take_point="instr")
    probe = Step4Probe(sim, symbols, image_path.read_bytes())
    stack = StackProbe(sim, ("detect",) + TRACK_ENTRIES)
    sim.host.start("driver", mainline_driver)
    sim.run_ms(TOUCH_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    wrong_order, frame_count = probe.order_problems(STEP4_ORDER)
    touch = (TOUCH_MS[0] * MS_PS, TOUCH_MS[1] * MS_PS)
    track = single_track(probe, touch)
    high_water = STACK_TOP - stack.lowest
    spread = lambda r: r is not None and r[1] - r[0] <= TRACK_POSITION_SPREAD
    items = {
        "frame steps in vendor order, every frame": not wrong_order and frame_count > 2,
        **probe.step3_items(), **probe.step4_items(True),
        "one track follows the touch (one slot reported, touch_count 1)": track["ids"] == [track["ids"][0]]
                                                                         if track["ids"] else False,
        f"reported position steady while the finger rests (spread <= {TRACK_POSITION_SPREAD} per axis after "
        f"{TRACK_SETTLE_FRAMES} frames)": spread(track["x_range"]) and spread(track["y_range"]),
        "lift as algorithms 12.5: two silent frames, pressed (flags 3), released (flags 0), then nothing":
            track["lift_as_documented"] and track["end_free"],
        f"high-water within the static peak {budget}": high_water <= budget,
        "depth below rom_detect and each tracker ROM entry within its static bound (rom.py bound plus our "
        "callbacks)": all(stack.depth[n] is None or stack.depth[n] <= bounds[n] for n in bounds)
                      and stack.depth["detect"] is not None and stack.depth["trk_update"] is not None,
        "no finding, fault or unexpected reset": not sim.chip.findings and not resets,
    }
    return {"name": f"step4 touch {label}", "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "unexpected_resets": resets, "high_water": high_water, "depth": stack.depth, "static_bounds": bounds,
            "track": track, **probe.step4_info()}


def mode5_host(runner, prog):
    yield ("reset", 10 * MS_PS)
    yield ("until", MODE5_COMMAND_MS * MS_PS)
    tr = yield ("xfer", [("w", [0xD1, 0x0D])])
    runner.log("K", tr["t0"] // 1000, "d10d", int(tr["ok"]))


def mode5_check(image_path, symbols):
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    label, row, col, _ = TOUCH_PLACES[-1]
    panel = AffinePanel(seed=1, fingers=[Finger(TOUCH_MS[0], TOUCH_MS[1], row, col, TOUCH_AMPLITUDE)])
    sim = system.vendor_system(str(image_path), panel=panel)
    probe = Step4Probe(sim, symbols, image_path.read_bytes())
    sim.host.start("mode5", mode5_host)
    sim.run_ms(MODE5_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    mode5 = [f for f in probe.track_frames if f["mode"] == 5]
    first5 = mode5[0]["t"] if mode5 else None
    calls_after = [n for t, n in probe.calls if first5 is not None and t >= first5]
    before = [f for f in probe.track_frames if first5 is not None and f["t"] < first5]
    items = {
        "D10D accepted, mode byte 5": any(line[0] == "K" and line[-1] == 1 for line in sim.host.lines)
                                     and sim.chip.read_ram(MODE_BYTE, 1)[0] == 5,
        "touch_count > 0 before the mode change": any(f["touch_count"] for f in before),
        "tracker called but changes nothing in mode 5 (slots, touch_count, no_cand_frames)":
            bool(mode5) and not any(probe.mode5_changes),
        "no tracker ROM entry in mode 5": not any(t >= first5 for t, n in probe.rom_times) if mode5 else False,
        "gesture_post still runs after tracker in mode 5": calls_after.count("gesture_post") >= len(mode5) > 2,
        "no finding, fault or unexpected reset": not sim.chip.findings and not resets,
    }
    return {"name": STEP4_MODE5_CHECK, "pass": all(items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "unexpected_resets": resets, "mode5_tracker_calls": len(mode5),
            "first_mode5_frame_ms": round(first5 / 1e9, 3) if first5 is not None else None,
            "touch_count_in_mode5": sorted({f["touch_count"] for f in mode5})}


def step4_stack_check(image_path, budget):
    names = ("detect",) + TRACK_ENTRIES
    bounds = {name: static_depth(image_path, "rom_" + name) for name in names}
    sim, probe, resets = stack_run(image_path, "standard", names)
    used = STACK_TOP - probe.lowest
    items = {f"high-water {used} bytes in standard within the static peak {budget}": used <= budget,
             "every tracker ROM entry reached, trk_assign included": all(probe.depth[n] is not None for n in names),
             "depth below each entry within its static bound (rom.py bound plus our callbacks)":
                 all(probe.depth[n] is None or probe.depth[n] <= bounds[n] for n in names),
             "no finding, fault or unexpected reset": not sim.chip.findings and not resets}
    return {"name": STEP4_STACK_CHECK, "pass": all(items.values()), "items": items, "high_water": used,
            "static_peak": budget, "depth": probe.depth, "static_bounds": bounds, "calls": probe.calls,
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def step4_checks(image_path):
    symbols, budget = step_inputs(image_path)
    checks = []
    for policy in RAM_POLICIES:
        for name in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS + STEP4_MULTI_SCENARIOS:
            checks.append(step4_scenario(image_path, symbols, name, policy))
    for place in TOUCH_PLACES:
        checks.append(touch4_check(image_path, symbols, budget, place))
    checks.append(step4_stack_check(image_path, budget))
    checks.append(mode5_check(image_path, symbols))
    return checks


def step_inputs(image_path):
    map_path = image_path.with_name("app.map")
    if not map_path.is_file():
        raise SystemExit(f"{map_path}: the acceptance needs the map file next to the image")
    summary_path = image_path.with_name("summary.json")
    budget = json.loads(summary_path.read_text())["stack_peak"] if summary_path.is_file() else 768
    return map_symbols(map_path), budget


def step1_checks(image_path):
    sys.path.insert(0, str(HERE))
    import rom
    map_path = image_path.with_name("app.map")
    if not map_path.is_file():
        raise SystemExit(f"{map_path}: the step-1 acceptance needs the map file next to the image")
    symbols = map_symbols(map_path)
    summary_path = image_path.with_name("summary.json")
    budget = json.loads(summary_path.read_text())["stack_peak"] if summary_path.is_file() else 768
    checks = []
    for policy in RAM_POLICIES:
        for name in STEP1_SCENARIOS:
            checks.append(step1_scenario(image_path, symbols, name, policy))
    for run in MODE_RUNS:
        checks.append(mode_check(image_path, symbols, run))
    checks.append(stack_check(image_path, budget))
    checks.append(secondary_scan_check(image_path, rom.BY_SYMBOL["rom_secondary_scan"].stack))
    return checks


INFO_KEYS = ("int_edges_ms", "first_frame_ms", "mean_period_ms", "irq3_entries", "afe_loader_calls", "high_water",
             "entry_depth", "depth", "secondary_scan_calls", "row_spread_before_first_ref_minus_raw_ends_ms",
             "end_state", "palm_holdoff_max", "raised_frames_max", "proximity_states", "frame_order_problems",
             "int_problems", "d04b_reads", "state_changes_ms", "pulses_ms", "detect_calls", "cand_count_max",
             "edge_calls", "edge_axes", "edge_nodes", "edge_values", "edge_mismatches", "detect_depth",
             "touched_frames_with_candidate", "skipped_frames", "first_skipped_frame", "first_skipped_ms",
             "full_frames", "full_frames_ms",
             "periods_seen", "tracker_calls", "track_rom_calls", "touch_count_max", "touched_frames",
             "no_cand_frames_end", "slot_problems", "rom_outside_tracker", "release_while_touched_ms",
             "static_bounds", "track", "releases_checked", "releases_stuck_ms", "trk_assign_live_slots", "max_live_slots", "mode5_tracker_calls", "first_mode5_frame_ms", "touch_count_in_mode5")


def show(checks):
    for c in checks:
        print(f"{'PASS' if c['pass'] else 'FAIL'} {c['name']}" + (
            f" frames {c['frames']} findings {c['findings']} resets {c['reset_causes']}" if "reset_causes" in c else ""))
        for item, ok in c.get("items", {}).items():
            print(f"     {'ok ' if ok else 'BAD'} {item}")
        for key in INFO_KEYS + (() if "reset_causes" in c else ("findings",)):
            if key in c:
                print(f"     {key}: {c[key]}")


def run(step, image_path, variant, write):
    _, _, _, system = sim_imports()
    sys.path.insert(0, str(HERE))
    import build
    image = image_path.read_bytes()
    checks = {"step0": step0_checks, "step1": step1_checks, "step2": step2_checks, "step3": step3_checks,
              "step4": step4_checks}[step](image_path)
    show(checks)
    att = {"format": 1, "step": step, "date": datetime.date.today().isoformat(),
           "source_sha256": source_hash(), "variant": variant, "compiler": build.compiler_version(),
           "image_sha256": hashlib.sha256(image).hexdigest(),
           "rom_sha256": hashlib.sha256(system.load_rom()).hexdigest(),
           "python": sys.version.split()[0], "platform": f"{platform.system()} {platform.machine()}",
           "checks": checks}
    if write:
        ATTESTATIONS.mkdir(exist_ok=True)
        (ATTESTATIONS / f"{step}.json").write_text(json.dumps(att, indent=1, default=str) + "\n")
    return 0 if all(c["pass"] for c in checks) else 1


def main():
    p = argparse.ArgumentParser(description="emulator acceptance of the route A application (our image only)")
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--step", default="step0", choices=STEPS)
    r.add_argument("--cfg", default="vendor", choices=["vendor", "S"])
    r.add_argument("--image", help="default: out/touchfw-app/<cfg>/app.bin")
    r.add_argument("--write", action="store_true", help="write tools/touchfw/app/attestation/<step>.json")
    c = sub.add_parser("check")
    c.add_argument("--step", default="step0")
    args = p.parse_args()
    if args.cmd == "check":
        return check(args.step)
    image = Path(args.image or REPO / "out" / "touchfw-app" / args.cfg / "app.bin")
    return run(args.step, image, args.cfg, args.write)


if __name__ == "__main__":
    sys.exit(main())
