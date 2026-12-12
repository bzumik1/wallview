#!/usr/bin/env python3
import argparse
import bisect
import datetime
import hashlib
import json
import os
import platform
import re
import struct
import sys
import tempfile
from pathlib import Path

import mainscan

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
STEPS = ("step0", "step1", "step2", "step3", "step4", "step5", "step6")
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
STEP1_I2C_PATHS_CHECK = ("step1 irq4_i2c against the vendor image: every RAM and IO read and write, ROM call with its "
                         "argument and return at the vendor's cycle, on every path")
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
STEP0_STARTUP_CHECK = ("step0 start-up against the vendor image (RAM zero, kept, random 1 and 2; power-on, reset line, "
                       "watchdog, SYSRESETREQ)")
STEP0_FRAMES_CHECK = ("step0 frames against the vendor image (take_point instr; idle, touch, driver, three, palm; "
                      "every corner of the flash fetch model): nothing later, exc 20 in flash code within the cap")
STEP0_INJECT_CHECK = "step0 watchdog reset and HardFault at every reset_handler instruction (take_point instr)"
STEP0_WAIT_CHECK = ("step0 interrupt wait in flash code against the vendor image (take_point instr; idle, touch, "
                    "driver, three, palm)")
STARTUP_POINTS = ("timer_load", "i2c_init", "clock_afe_init", "nvic_init", "frame_start")
STARTUP_POLICIES = (("zero", 1), ("kept", 1), ("random", 1), ("random", 2))
STARTUP_RESETS = ("reset line", "watchdog", "SYSRESETREQ")
STARTUP_SEGMENT_MS = 120.37
STARTUP_RESET_HOLD_MS = 5
STARTUP_FLASH_WS = (0.25, 0.5, 1.0)


def uniform_corner(ws):
    return {"flash_ws_model": "uniform", "flash_fetch_ws": ws}


def word_corner(ws, branch, busy):
    return {"flash_ws_model": "word", "flash_fetch_ws": ws, "flash_refill_branch": branch, "flash_refill_busy": busy}


def line_corner(ws, size):
    return {"flash_ws_model": "line", "flash_fetch_ws": ws, "flash_refill_branch": 0, "flash_refill_busy": 0,
            "flash_line_bytes": size}


BASE_CORNER = "word N=0"
WORD_CORNERS = {f"word N={n} b={b} p={p}": word_corner(n, b, p) for n in (1, 2) for b in (0, 1) for p in (0, 1)}
CORNERS = {BASE_CORNER: word_corner(0, 0, 0), **WORD_CORNERS,
           **{f"line {size} N={n}": line_corner(n, size) for size in (8, 16) for n in (1, 2)},
           **{f"uniform ws={ws}": uniform_corner(ws) for ws in STARTUP_FLASH_WS}}
RETURN_VARIANTS = {"tail_chain": {"return_arrival": "tail_chain"}}
RETURN_PLACES = ("stall", "pop", "branch", "end")
RETURN_CORNER = " return="
SLOPE_BASE = ("fetches", "beats", "vectors")
SLOPES = {"flash words, data beats and vectors": SLOPE_BASE,
          "flash words, data beats, vectors and plain branches": SLOPE_BASE + ("branches",),
          "flash words, data beats, vectors and busy branches": SLOPE_BASE + ("busy_branches",),
          "flash words, data beats, vectors and all branches": SLOPE_BASE + ("branches", "busy_branches")}
COUNT_KEYS = ("fetches", "beats", "vectors", "branches", "busy_branches")
STARTUP_RAM = (0x20000000, 0x20001000)
STARTUP_APP_RAM = (0x20000000, 0x20000070)
STARTUP_ROM_RAM = (0x20000370, 0x20000AF0)
STARTUP_MMIO = ((0x40000000, 0x40003000), (0xE000E000, 0xE000F000))
I2C_PIN_REGISTERS = {0x40000028} | set(range(0x40001001, 0x40001006))
VENDOR_PUBLISH = 0x0568
VENDOR_PROXIMITY = 0x09FC
VENDOR_IRQ4 = 0x014A
VENDOR_CFG_POINTER = 0x20000AE8
PATH_RAM = (0x20000000, 0x20001000)
PATH_IO = (0x40000000, 0x40010000)
PATH_ARGUMENT_CALLS = ("rom_timer_load", "rom_d1xx_dispatch", "rom_delay")
PATH_ACKS = (1, 2, 7)
PATH_LONG_ACKS = (37499, 37500, 40000)
PATH_NOT_ACK = 0x22
FIRST_FRAMES_FINGER = ((300, 900, 6.0, 3.0, 150, 1.0),)
FIRST_FRAMES = (("idle", (), 700, False), ("touch", FIRST_FRAMES_FINGER, 1000, False),
                ("driver", FIRST_FRAMES_FINGER, 1200, True))
FIRST_FRAMES_MIN = 20
FRAMES_EXTRA_MS = 2
FRAMES_VENDOR_EXTRA_MS = 8
SCAN_RETURN_LIMIT_MS = 100
FRAMES_RUNS = {}
GATE_WORKERS = max(1, (os.cpu_count() or 2) * 3 // 5)
FLASH_CODE_END = 0x1E00
WAIT_THREE_FINGERS = ((300, 900, 6.0, 3.0, 150, 1.0), (350, 950, 2.0, 1.5, 150, 1.0), (400, 900, 10.0, 5.5, 150, 1.0))
WAIT_REGIONS = ("flash thread", "flash handler", "cb_row")
ROM_CODE = 0x8000
ROM_REGIONS = ("rom thread", "rom handler")
IRQ4_CLASSES = ("flash", "rom", "wfi", "chain")
ASYNC_MARKS = ("exception 17", "exception 19", "exception 20", "irq4 arrival")
GATE_TICK_PAIRING = True
GATE_RETURN_CLASS = True
GATE_CHAIN_BOUND = False
GATE_ASYNC_SLOPES = True
GATE_MAIN_SCAN = True
CREDIT_WORDS_FETCHED_AGAIN = True
ALLOW_OTHER_ORDER = False
WAIT_MARKS = ("frame_start", "publish", "cb_row return")
INJECT_POLICIES = (("kept", 1), ("random", 1))
INJECT_KINDS = ("watchdog", "HardFault")
INJECT_RESET = {"watchdog": "watchdog", "HardFault": "SYSRESETREQ"}
INJECTED_FAULT = "injected HardFault"
INJECT_RUN_MS = 70
STEP2_FUNCTIONS = ("row_spread_stat", "raised_map_counter", "noise_stat_cm", "int_release", "proximity")
STEP2_ORDER = ["frame_start", "prescan_setup", "recal", "row_spread_stat", "noise_listen", "main_scan",
               "raised_map_counter", "ref_minus_raw", "noise_stat_cm", "int_release", "proximity"]
STEP2_TOUCH_SCENARIOS = ("standard", "palm")
STEP4_MULTI_SCENARIOS = ("targeted",)
MULTI_LIVE_MIN = 3
STEP2_STACK_SCENARIOS = ("idle", "recal", "palm")
STEP2_STACK_CHECK = "step2 stack high-water (idle, recal, palm, every instruction)"
STEP2_PROXIMITY_CHECK = "step2 proximity (D04B written, hover near rows 0-3)"
STEP2_PROXIMITY_PATHS_CHECK = ("step2 proximity against the vendor image: every RAM and IO read and write, ROM call "
                               "and return at the vendor's cycle, on every path")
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
REPORT_RAM = 0x20000010
REPORT_READ = 28
REPORT_SENT = 0x20000064
I2C_BASE = 0x20000AEC
KEY_STATE = 0x20000A60
DIAG_BYTES = (0x20000A2E, 0x20000A2C, 0x20000A5D, 0x20000A1A)
CFG_SWAP_XY = CFG_BASE + 0x27
CFG_SLOTS = CFG_BASE + 0x0B
SLOT_AMP = 0x12
ACK = 0xAB
MARKER = 0x55
ACK_COMMAND = [0xD0, 0x00, ACK]
ACK_WAIT_PASSES = 37500
ACK_PASS_CYCLES = 10
PALM_REPORT_HOLDOFF = (59, 1)
PALM_PULSE_UNITS = 100
PROX_PULSE_UNITS = 40
DELAY_ENTRY = 0xD516
PALM_PULSE_MS = (0.8, 1.2)
QUIET_FRAMES = 0x20000A1D
QUIET_RELEASE = 6
READ_MARGIN_MS = 2
STEP5_SCENARIOS = STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS + STEP4_MULTI_SCENARIOS
STEP5_STACK_SCENARIOS = ("standard", "palm")
STEP5_STACK_ENTRIES = ("detect",) + TRACK_ENTRIES + ("report_build", "delay")
STEP5_STACK_CHECK = ("step5 stack (standard and palm, every instruction): high-water and depth below detect, the "
                     "tracker ROM entries, report_build and delay")
STEP5_NOACK_CHECK = "step5 no acknowledge (middle touch, host reads without D0 00 AB): the wait times out"
LATE_ACK_LATENCY_MS = 18
STEP5_LATE_CHECK = (f"step5 late acknowledge (driver IRQ latency {LATE_ACK_LATENCY_MS} ms): the wait ends on the "
                    "acknowledge")
STEP5_PALM_CHECK = "step5 palm hold-off 59 and 1 (resting finger, palm 1700-2000 ms)"
STEP5_PUBLISH_PATHS_CHECK = ("step5 publish against the vendor image: every RAM and IO read and write, ROM call, "
                             "acknowledge read and return at the vendor's cycle, on every path")
NOACK_READ_DELAY_US = 200
PALM_RUN_FINGERS = ((1000, 3400, 2.0, 1.5, 150, 1.0), (1700, 2000, 9.0, 5.0, 230, 2.6))
PALM_RUN_MS = 3600
STEP5_MODE_COMMAND_MS = 900
STEP5_MODE_RUN_MS = 2600
STEP5_MODE_FINGERS = ((700, 2500, 6.0, 3.0, 150, 1.0), (1600, 1900, 10.0, 5.5, 230, 2.6))
STEP5_MODE_RUNS = (
    {"name": "2 (D108 during a touch, palm during mode 2)", "command": 0x08, "mode": 2},
    {"name": "3 (D10B during a touch)", "command": 0x0B, "mode": 3},
    {"name": "7 (D101 during a touch)", "command": 0x01, "mode": 7},
)
FLAGS_RAM = 0x20000AB0
TICK_RAM = 0x20000AA0
TICK_WATCHDOG_STOP = 24
FRAME_COUNTER_RAM = 0x2000000C
COUNTER2_RAM = 0x20000068
COUNTER2_REPORT = 0x20000057
ANALOG_POWER_DOWN = 0x40001038
SYSTEM_CONTROL = 0x40000000
SYSTEM_CONTROL_SLEEP = 0x08
GPIO_WAKE_ARM = 0x40001006
GPIO_WAKE_CLEAR = 0x40001009
CFG_WAKE_MASK = CFG_BASE + 0x09
CFG_INT_PIN = CFG_BASE + 0x26
CFG_ROWS = CFG_BASE + 0x03
CFG_COLUMNS = CFG_BASE + 0x04
CFG_KEYS = CFG_BASE + 0x07
FLAG_RECAL = 0x01
FLAG_SLEEP = 0x08
FLAG_WAKE = 0x10
IRQ2_EXCEPTION = 18
IRQ4_EXCEPTION = 20
IRQ4_LINE = IRQ4_EXCEPTION - 16
TICK_LINE = 1
TIMER_RELOAD = 0x4000020A
WATCHDOG_FEED = 0x40000204
I2C_DATA = 0x40002006
TAKEN_EXCEPTIONS = (17, 19, IRQ4_EXCEPTION)
WAIT_LOOP_BYTES = 32
WFI_CYCLES = 2
EVENT_LINES = {"_expire": 1, "_complete": 3, "_next_event": IRQ4_LINE}
HOST_REGIONS = ((INT_PORT, INT_PORT + 0x10), (0x40002000, 0x40002050))
MASKING = ("cpsid", "msr")
D040_READ = [("w", [0xD0, 0x40]), ("r", 6)]
SLEEP_FREEZE_FRAMES = 3
WATCHDOG_RESET_MS = (1.3, 2.5)
MODE6_RESET_MS = (80, 130)
STREAM_RESET_MS = (218, 240)
RESUMED_FRAMES = 3
STREAM_COMMAND_MS = 400
STREAM_RISE_MS = 1400
STREAM_FALL_MS = 500
STREAM_RUN_MS = 2000
STREAM_SET_B = 0x20000668
STREAM_SET_A = 0x20000398
STREAM_MAP = 208
STREAM_TYPES = (
    {"name": "D120 (0xAB)", "command": 0x20, "request": (0x12, 0x14)},
    {"name": "D119 (0xCD)", "command": 0x19, "request": (0x12, 0x15)},
    {"name": "D11A (0xEF)", "command": 0x1A, "request": (0x12, 0x16)},
)
STREAM_RUNS = tuple((spec, 60) for spec in STREAM_TYPES) + ((STREAM_TYPES[0], 0),)
SWEEP_START_MS = 400
SWEEP_SLEEP_MS = 60
SWEEP_WAKE_MS = 20
SWEEP_SETTLE_MS = 400
SWEEP_READS = 3
SWEEP_READ_MS = 100
LOST_WAKE_MS = 1
STEP6_D105_CHECK = ("step6 D105 at every instruction from the flag-bit-3 test in frame_wait to the next frame_start "
                    "(every instruction)")
STEP6_D106_CHECK = "step6 D106 at every instruction of the deep_sleep wait loop (every instruction)"
STEP6_RMW_CHECK = "step6 main-line read-modify-writes of FLAGS and REPORT[0x4B] (static, dynamic cross-check)"
STEP6_STACK_CHECK = ("step6 stack (sleepreads and mode6stay, every instruction): high-water, depth below "
                     "rom_deep_sleep and rom_mode6_stream, IRQ2 entry depth")
STEP6_WATCHDOG_CHECK = "step6 watchdog (D10E at 1500 ms)"
RMW_TARGETS = {"FLAGS": FLAGS_RAM, "REPORT[0x4B]": PROXIMITY_STATE}
BRANCHES = {"b", "beq", "bne", "bhs", "blo", "bcs", "bcc", "bmi", "bpl", "bvs", "bvc", "bhi", "bls", "bge", "blt",
            "bgt", "ble"}
CALLER_SAVED = ("r0", "r1", "r2", "r3", "r12", "lr")
U32 = 0xFFFFFFFF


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
    if att.get("variant") != "vendor":
        problems.append(f"the attestation is for the {att.get('variant')!r} configuration, not 'vendor'")
    failed = [c["name"] for c in att.get("checks", [])
              if not c.get("pass") or not all(c.get("items", {}).values())]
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
                + ["step0 probe", "record twin reset (info rows)", STEP0_STARTUP_CHECK, STEP0_FRAMES_CHECK,
                   STEP0_WAIT_CHECK, STEP0_INJECT_CHECK])
    if step == "step1":
        return ([f"step1 {s} ram={p}" for p in RAM_POLICIES for s in STEP1_SCENARIOS]
                + [f"step1 mode {m['name']}" for m in MODE_RUNS]
                + [STACK_CHECK, SECONDARY_CHECK, STEP1_I2C_PATHS_CHECK])
    if step == "step2":
        return ([f"step2 {s} ram={p}" for p in RAM_POLICIES for s in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS]
                + [STEP2_PROXIMITY_CHECK, STEP2_PROXIMITY_PATHS_CHECK, STEP2_STACK_CHECK])
    if step == "step3":
        return ([f"step3 {s} ram={p}" for p in RAM_POLICIES for s in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS]
                + [f"step3 touch {place[0]}" for place in TOUCH_PLACES] + [STEP3_SKIP_CHECK])
    if step == "step4":
        return ([f"step4 {s} ram={p}" for p in RAM_POLICIES
                 for s in STEP1_SCENARIOS + STEP2_TOUCH_SCENARIOS + STEP4_MULTI_SCENARIOS]
                + [f"step4 touch {place[0]}" for place in TOUCH_PLACES] + [STEP4_STACK_CHECK, STEP4_MODE5_CHECK])
    if step == "step5":
        return ([f"step5 {s} ram={p}" for p in RAM_POLICIES for s in STEP5_SCENARIOS]
                + [f"step5 touch {place[0]}" for place in TOUCH_PLACES]
                + [f"step5 mode {m['name']}" for m in STEP5_MODE_RUNS]
                + [STEP5_PALM_CHECK, STEP5_PUBLISH_PATHS_CHECK, STEP5_NOACK_CHECK, STEP5_LATE_CHECK,
                   STEP5_STACK_CHECK])
    if step == "step6":
        return ([f"step6 sleepreads ram={p}" for p in RAM_POLICIES] + [STEP6_WATCHDOG_CHECK]
                + [f"step6 mode6stay d81_us={d81}" for d81 in (0, 60)] + [f"step6 i2c ram={p}" for p in RAM_POLICIES]
                + [f"step6 mode-6 stream {spec['name']} d81_us={d81}" for spec, d81 in STREAM_RUNS]
                + [STEP6_D105_CHECK, STEP6_D106_CHECK, STEP6_RMW_CHECK, STEP6_STACK_CHECK])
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


class StartupTrace:
    def __init__(self, sim):
        from unicorn import UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MEM_WRITE
        sys.path.insert(0, str(HERE))
        import rom
        self.chip = chip = sim.chip
        self.write = UC_MEM_WRITE
        self.segments = []
        for name in STARTUP_POINTS:
            chip.add_call_watch(rom.BY_SYMBOL["rom_" + name].address, self.point(name))
        chip.listen(self.on_event)
        chip.mu.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, self.on_ram, begin=STARTUP_RAM[0], end=STARTUP_RAM[1] - 1)
        for lo, hi in STARTUP_MMIO:
            chip.mu.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, self.on_io, begin=lo, end=hi - 1)

    def open(self):
        return self.segments[-1] if self.segments and not self.segments[-1]["done"] else None

    def cycles(self, seg):
        return round((self.chip.now() - seg["app"]) / self.chip.cycle_ps)

    def point(self, name):
        trace = self

        class Watch:
            def on_entry(self, chip):
                seg = trace.open()
                if seg is None or name in seg["points"]:
                    return None
                seg["points"][name] = trace.cycles(seg)
                if name == "nvic_init":
                    seg["image"] = bytes(chip.read_ram(STARTUP_RAM[0], STARTUP_ROM_RAM[1] - STARTUP_RAM[0]))
                if name == "frame_start":
                    seg["done"] = True
                return None
        return Watch()

    def on_event(self, event, t, data):
        if event == "app_start":
            self.segments.append({"app": self.chip.now(), "io": [], "points": {}, "written": set(),
                                  "read_before_write": [], "image": None, "exceptions": 0, "i2c_pins_early": [],
                                  "done": False})
        elif event == "exception" and self.open() is not None:
            self.open()["exceptions"] += 1

    def on_ram(self, uc, access, address, size, value, user):
        seg = self.open()
        if seg is None:
            return
        span = range(address, address + size)
        if access == self.write:
            seg["written"].update(span)
        elif any(a not in seg["written"] for a in span):
            seg["read_before_write"].append((hex(address), self.cycles(seg)))

    def on_io(self, uc, access, address, size, value, user):
        seg = self.open()
        if seg is None:
            return
        write = access == self.write
        stored = value & ((1 << 8 * size) - 1) if write else None
        seg["io"].append((self.cycles(seg), "W" if write else "R", address, size, stored))
        if write and "i2c_init" not in seg["points"] and I2C_PIN_REGISTERS & set(range(address, address + size)):
            seg["i2c_pins_early"].append(hex(address))


def startup_run(image, policy, seed, corner=uniform_corner(0.0), resets=STARTUP_RESETS):
    _, _, _, system = sim_imports()
    take_point = "block" if corner["flash_ws_model"] == "uniform" else "instr"
    sim = system.vendor_system(str(image), ram_policy=policy, ram_seed=seed, take_point=take_point, **corner)
    trace = StartupTrace(sim)
    t = STARTUP_SEGMENT_MS
    sim.run_ms(t)
    for cause in resets:
        if cause == "reset line":
            sim.chip.set_reset_line(True)
            t += STARTUP_RESET_HOLD_MS
            sim.run_ms(t)
            sim.chip.set_reset_line(False)
        else:
            sim.chip.request_reset(cause)
        t += STARTUP_SEGMENT_MS
        sim.run_ms(t)
    return trace.segments, sim.chip.findings


def startup_reference(vendor_image, symbols):
    image = bytearray(vendor_image)
    for address, name in zip(range(CALLBACK_SLOTS, CALLBACK_SLOTS + 4 * len(CALLBACK_NAMES), 4), CALLBACK_NAMES):
        image[address - STARTUP_RAM[0]:address - STARTUP_RAM[0] + 4] = struct.pack("<I", symbols[name] | 1)
    return image


def startup_regions(image):
    return [image[lo - STARTUP_RAM[0]:hi - STARTUP_RAM[0]] for lo, hi in (STARTUP_APP_RAM, STARTUP_ROM_RAM)]


def startup_leads(ours, vendor):
    return {name: ours["points"].get(name, U32) - vendor["points"].get(name, 0) for name in STARTUP_POINTS}


def startup_check(image_path, symbols):
    kinds = ("power-on",) + STARTUP_RESETS
    reference = None
    leads, lags, bad = {}, {}, {}
    findings, short = [], []
    for policy, seed in STARTUP_POLICIES:
        vendor, vendor_findings = startup_run("vendor", policy, seed)
        ours, ours_findings = startup_run(image_path, policy, seed)
        findings += [f["kind"] for f in ours_findings]
        if reference is None:
            reference = startup_reference(vendor[0]["image"], symbols)
        for kind, o, v in zip(kinds, ours, vendor):
            label = f"{policy} {seed} {kind}"
            leads[label] = startup_leads(o, v)
            same = [(d, a, s, x) for _, d, a, s, x in o["io"]] == [(d, a, s, x) for _, d, a, s, x in v["io"]]
            lags[label] = [max((oa[0] - va[0] for oa, va in zip(o["io"], v["io"])), default=0), len(o["io"])]
            problems = {"mmio order": not same, "mmio later": lags[label][0] > 0,
                        "point later": any(d > 0 for d in leads[label].values()),
                        "read before write": bool(o["read_before_write"]),
                        "image": startup_regions(o["image"] or b"") != startup_regions(reference),
                        "exception": o["exceptions"] > 0, "i2c pins": bool(o["i2c_pins_early"])}
            bad[label] = sorted(k for k, flag in problems.items() if flag)
        if len(ours) != len(kinds) or len(vendor) != len(kinds):
            short.append([policy, seed, len(ours), len(vendor)])
    sensitivity = {}

    def none(key):
        return not any(key in problems for problems in bad.values())

    for corner, options in CORNERS.items():
        vendor, _ = startup_run("vendor", "zero", 1, options, ())
        ours, _ = startup_run(image_path, "zero", 1, options, ())
        sensitivity[corner] = startup_leads(ours[0], vendor[0])
    items = {
        f"{len(leads)} start-ups traced (4 RAM policies x power-on and 3 reset kinds)": not short and len(leads) == len(
            STARTUP_POLICIES) * len(kinds),
        "MMIO accesses before the first frame_start equal the vendor's, in the vendor's order": none("mmio order"),
        "no MMIO access later than the vendor's": none("mmio later"),
        "first timer_load, i2c_init, clock_afe_init, nvic_init and frame_start no later than the vendor's": none(
            "point later"),
        "none of them later in any word corner of the flash fetch model": all(
            d <= 0 for corner in WORD_CORNERS for d in sensitivity[corner].values()),
        "no RAM read before a write before the first frame_start": none("read before write"),
        "RAM at the first nvic_init equals the vendor's power-on image on zeroed RAM (callback words: ours)": none(
            "image"),
        "no exception before the first frame_start": none("exception"),
        "no write to the I2C pins or pads before rom_i2c_init": none("i2c pins"),
        "no findings": not findings,
    }
    return {"name": STEP0_STARTUP_CHECK, "pass": all(items.values()), "items": items, "flash_fetch_ws": 0.0,
            "startup_leads": leads, "mmio_lag_and_count": lags, "startup_problems": {k: v for k, v in bad.items() if v},
            "flash_fetch_ws_sensitivity": sensitivity, "findings": findings[:10]}


def fetch_total(chip):
    return tuple(chip.fetch_counts[key] for key in COUNT_KEYS)


def data_access(chip, address):
    from unicorn import arm_const as A
    code = struct.unpack("<H", bytes(chip.mu.mem_read(address, 2)))[0]
    reg = lambda n: chip.mu.reg_read(A.UC_ARM_REG_R0 + n)
    top, base, imm = code >> 12, code >> 3 & 7, code >> 6 & 31
    if top == 5:
        return (reg(base) + reg(code >> 6 & 7)) & U32, (4, 2, 1, 1, 4, 2, 1, 2)[code >> 9 & 7]
    if top in (6, 7, 8):
        size = {6: 4, 7: 1, 8: 2}[top]
        return (reg(base) + imm * size) & U32, size
    if top == 12:
        return reg(code >> 8 & 7), 4
    return None, 0


def take_events_in_stalls(chip):
    taken_branch = chip._taken_branch

    def before(address):
        taken_branch(address)
        if (address >= FLASH_CODE_END or chip.stop_req is not None or chip.boundary_pending
                or chip.t >= chip.horizon or chip._takeable() is not None):
            return
        due = chip.next_event_time()
        ins = chip._decode_insn(address)
        first, last = address & chip.fetch_mask, address + ins.size - 1 & chip.fetch_mask
        words = (first != chip.fetch_word) + (last != first)
        if due is None or ins.bad or not words or due > chip.t + words * chip.flash_read_ps:
            return
        chip.fetch_counts["fetches"] += words
        chip.fetch_word = last
        chip.t += words * chip.flash_read_ps
    chip._taken_branch = before


class FrameEvents:
    def __init__(self, sim, publish):
        sys.path.insert(0, str(HERE))
        import rom
        from unicorn import arm_const
        self.chip = chip = sim.chip
        self.sp = arm_const.UC_ARM_REG_SP
        self.events, self.counts = {}, {}
        self.taken = dict.fromkeys(TAKEN_EXCEPTIONS, 0)
        self.wfi_keys, self.sleeps, self.lost, self.stalls = [], {}, [], []
        self.sources = {exc: [] for exc in TAKEN_EXCEPTIONS}
        self.sim, self.rows, self.loads = sim, lambda: 0, {}
        self.transfer, self.transfers, self.expired = None, 0, (0, 0)
        chip.insn_listeners.append(self.on_insn)
        chip.add_call_watch(rom.BY_SYMBOL["rom_frame_start"].address, self.watch("frame_start"))
        chip.add_call_watch(publish, self.watch("publish"))
        chip.listen(self.on_event)
        self.irq4 = []
        self.asleep_since, self.irq4_pending_since, self.classified = None, None, (None, None)
        pend_irq = chip.pend_irq

        def pend(n):
            if n == IRQ4_LINE:
                if self.irq4_pending_since is None:
                    self.irq4_pending_since = chip.event_now()
                self.events.setdefault("irq4 arrival", []).append(chip.event_now())
                self.counts.setdefault("irq4 arrival", []).append(fetch_total(chip))
                self.sleeps.setdefault("irq4 arrival", []).append(len(self.wfi_keys))
            pend_irq(n)
        chip.pend_irq = pend

    def add(self, kind):
        self.events.setdefault(kind, []).append(self.chip.now())
        self.counts.setdefault(kind, []).append(fetch_total(self.chip))
        self.sleeps.setdefault(kind, []).append(len(self.wfi_keys))

    def source(self, exc):
        frame = len(self.events.get("frame_start", []))
        if exc == 17:
            timer = self.sim.timer
            if timer.reload_count != self.expired[0]:
                self.expired = (timer.reload_count, 0)
            self.expired = (self.expired[0], self.expired[1] + 1)
            return self.expired
        if exc == 19:
            return frame, self.sim.afe.conversions
        transfer = self.sim.i2c.transfer
        if transfer is not self.transfer:
            self.transfer, self.transfers = transfer, self.transfers + 1
        return self.transfers, len(transfer["events"]) if transfer else None

    def on_insn(self, address):
        chip = self.chip
        ins = chip._decode_insn(address)
        if ins.data == "load" and not chip.active:
            target, size = data_access(chip, address)
            if target is not None and PATH_RAM[0] <= target < PATH_RAM[1]:
                self.loads[target] = (address, size, bytes(chip.read_ram(target, size)))
        if address < FLASH_CODE_END and chip.events and chip.insn_t0 < chip.cur_t0 >= chip.events[0][0]:
            self.stalled(address, ins, chip.cur_t0)

    def stalled(self, address, ins, end):
        chip = self.chip
        target = data_access(chip, address)[0] if ins.data else None
        if ins.mnemonic == "wfi" or ins.mnemonic in MASKING:
            kind = ins.mnemonic
        elif target is None:
            kind = "other"
        else:
            kind = "ram" if target < PATH_IO[0] else "io"
        for t, seq, owner, fn, _ in list(chip.events):
            if t > end or seq in chip.cancelled or owner == "accept":
                continue
            line = EVENT_LINES.get(fn.__name__, IRQ4_LINE)
            regions = HOST_REGIONS if owner == "host" else fn.__self__.regions
            self.stalls.append({
                "pc": address, "kind": kind, "insn": ins.mnemonic, "address": target, "event": fn.__name__,
                "same": target is not None and any(lo <= target < hi for lo, hi in regions),
                "takeable": bool(chip.enabled >> line & 1) and chip.irq_prio[line] < chip.execution_priority(),
                "t": t, "frame": len(self.events.get("frame_start", []))})

    def slept(self):
        from unicorn import arm_const
        chip = self.chip
        pc = chip.mu.reg_read(arm_const.UC_ARM_REG_PC) - 2 & ~1
        frame, row, loop = len(self.events.get("frame_start", [])), self.rows(), pc if pc >= ROM_CODE else 0
        ins = chip._decode_insn(pc)
        if any(abs(at - pc) <= WAIT_LOOP_BYTES and bytes(chip.read_ram(target, size)) != value
               for target, (at, size, value) in self.loads.items()):
            self.lost.append((chip.now(), (frame, loop, row)))
        self.loads = {}
        end = chip.now() - round(ins.cycles * chip.cycle_ps)
        if pc < FLASH_CODE_END and chip.events and chip.insn_t0 < end >= chip.events[0][0]:
            self.stalled(pc, ins, end)
        self.wfi_keys.append((frame,) + tuple(self.taken[exc] for exc in TAKEN_EXCEPTIONS) + (loop, row))

    def interrupted(self, data):
        if self.classified[0] is data:
            return self.classified[1]
        if data.get("tail_chain"):
            kind = "chain"
        else:
            sp = self.chip.mu.reg_read(self.sp)
            pc = struct.unpack("<I", bytes(self.chip.read_ram(sp + 24, 4)))[0]
            after_wfi = self.chip._decode_insn(pc - 2).mnemonic == "wfi"
            asleep = data["exc"] != IRQ4_EXCEPTION or asleep_at(self.asleep_since, self.irq4_pending_since)
            kind = irq4_entry_class(pc, after_wfi and asleep, after_wfi, len(self.chip.active))
        self.classified = data, kind
        return kind

    def watch(self, kind):
        events = self

        class Watch:
            def on_entry(self, chip):
                events.add(kind)
                return None
        return Watch()

    def on_event(self, event, t, data):
        if event == "exception":
            self.add(f"exception {data['exc']}")
            self.taken[data["exc"]] = self.taken.get(data["exc"], 0) + 1
            if data["exc"] in self.sources:
                self.sources[data["exc"]].append(self.source(data["exc"]))
            if data["exc"] == IRQ4_EXCEPTION:
                self.irq4.append(self.interrupted(data))
                self.irq4_pending_since = None
            self.interrupted(data)
            self.asleep_since = None
        elif event == "sleep":
            self.add("wfi")
            self.asleep_since = self.chip.now()
            self.slept()
        elif event == "int":
            self.add(f"int {data['level']}")


class SourceLog:
    def __init__(self, sim, events, own=False):
        import rom
        import unicorn
        from unicorn import arm_const
        self.pc = arm_const.UC_ARM_REG_PC
        self.sim, self.chip, self.events = sim, sim.chip, events
        self.reloads, self.starts, self.states, self.ticks = [], [], [], []
        self.entries, self.returns, self.handlers = [], [], []
        self.open, self.last, self.expiry, self.arrivals = [], fetch_total(sim.chip), None, []
        self.pended, self.held, self.tick_uses, self.feeds, self.own = {}, (None, None), [], [], own
        self.returning, self.repeated, self.flash_insns = None, None, lambda: 0
        chip, afe = sim.chip, sim.afe
        chip.boundary_listeners.append(self.on_reload)
        chip.insn_listeners.append(self.on_insn)
        chip.add_call_watch(rom.BY_SYMBOL["rom_frame_start"].address, self)
        chip.listen(self.on_event)
        pend_irq, start, enter = chip.pend_irq, afe._start, chip._enter_exception
        feed, answer, leave = sim.timer.write, sim.i2c.write, chip._exception_return

        def pend(n):
            self.pended.setdefault(n, chip.event_now())
            if n == TICK_LINE:
                self.expiry = chip.event_now()
            if chip.enabled >> n & 1:
                self.arrivals.append((chip.event_now(), n, chip.irq_prio[n]))
            pend_irq(n)

        def conversion(value):
            before, t = afe.conversions, chip.now()
            start(value)
            if afe.conversions != before:
                self.starts.append({"t": t})
                self.mark("conversion start")

        def entering(exc, prio, return_pc):
            again = self.repeated is not None and self.repeated == return_pc
            self.held = return_pc & chip.fetch_mask if again else chip.fetch_word, return_pc & chip.fetch_mask
            self.repeated = None
            enter(exc, prio, return_pc)

        def leaving(pc_value):
            self.repeated = chip.fetch_prev if chip.fetch_model else None
            self.returning = None if chip.fetch_prev is None else chip.fetch_prev & chip.fetch_mask
            leave(pc_value)

        def timer_write(address, size, value):
            if address == WATCHDOG_FEED:
                self.feeds.append(chip.now())
            feed(address, size, value)

        def i2c_write(address, size, value):
            if address == I2C_DATA:
                self.mark("I2C data write")
            answer(address, size, value)
        chip.pend_irq, afe._start, chip._enter_exception = pend, conversion, entering
        chip._exception_return = leaving
        sim.timer.write, sim.i2c.write = timer_write, i2c_write
        chip.mu.hook_add(unicorn.UC_HOOK_MEM_READ | unicorn.UC_HOOK_MEM_WRITE, self.on_tick_use, begin=TICK_RAM,
                         end=TICK_RAM)

    def on_tick_use(self, uc, access, address, size, value, user):
        import unicorn
        write = access == unicorn.UC_MEM_WRITE
        pc = uc.reg_read(self.pc)
        self.tick_uses.append({"t": self.chip.now(), "write": write, "rom": pc >= ROM_CODE, "by": pc if self.own else None,
                               "value": value & 0xFF if write else self.chip.read_ram(TICK_RAM, 1)[0]})

    def on_insn(self, address):
        self.repeated = None
        if not self.open:
            return
        handler = self.open[-1]
        if handler["before"]:
            follows, cycles = handler["before"]
            if follows == address and address & ~self.chip.fetch_mask and handler["exposure"] is not None:
                handler["exposure"] += cycles
        handler["before"] = None

    def settled(self, ins, start, end):
        if not self.open or not self.chip.fetch_model or ins.address >= FLASH_CODE_END:
            return
        handler = self.open[-1]
        again = handler["refetched"] - handler["charged"]
        handler["charged"] = handler["refetched"]
        cycles = (end - start - again * self.chip.flash_read_ps) / self.chip.cycle_ps
        handler["before"] = ins.address + ins.size, cycles

    def spent(self):
        return tuple(c + a - b for c, a, b in zip(self.open[-1]["cost"], fetch_total(self.chip), self.last))

    def mark(self, kind):
        if self.open:
            self.open[-1]["marks"].append((kind, self.spent(), self.open[-1]["refetched"]))

    def on_entry(self, chip):
        self.states.append((chip.now(), (chip.read_ram(TICK_RAM, 1)[0], self.sim.timer.wdt,
                                         self.sim.timer.period_ps())))

    def on_reload(self):
        self.mark("timer reload")
        frame = len(self.events.events.get("frame_start", []))
        index = self.reloads[-1]["key"][1] + 1 if self.reloads and self.reloads[-1]["key"][0] == frame else 0
        self.reloads.append({"t": self.chip.now(), "key": (frame, index), "period": self.sim.timer.period_ps(),
                             "counts": fetch_total(self.chip), "sleeps": len(self.events.wfi_keys), "ticks": 0,
                             "polls": self.chip.poll_counts["iterations"]})

    def credit(self, now):
        if self.open:
            self.open[-1]["cost"] = tuple(c + a - b for c, a, b in zip(self.open[-1]["cost"], now, self.last))
        self.last = now

    def close(self, decided):
        handler = self.open.pop()
        stall = max(self.chip.cur_t0 - self.chip.insn_t0, 0)
        handler.update(end=decided, resumed=decided, last=decided - self.chip.insn_t0,
                       insns=self.flash_insns() - handler["insns"],
                       again=stall if stall and self.returning is not None and self.returning in handler["lost"] else 0)
        handler["marks"].append(("return", handler["cost"], handler["refetched"]))
        return handler

    def on_event(self, event, t, data):
        chip = self.chip
        if event in ("reset", "app_start"):
            self.open, self.last, self.pended = [], fetch_total(chip), {}
        elif event == "int":
            self.mark("INT edge")
        elif event == "exception":
            self.entered(data["exc"], bool(data.get("tail_chain")), self.events.interrupted(data) == "wfi")
        elif event == "exception_return" and self.open:
            self.credit(fetch_total(chip))
            end = chip.t
            handler = self.close(end - chip.config.exc_return_cycles * chip.cycle_ps)
            pc = chip.mu.reg_read(self.pc)
            handler["resumed"] = end
            handler["to"] = "handler" if chip.active else "flash" if pc < FLASH_CODE_END else "rom"
            self.returns.append({"handler": handler, "exc": data["exc"], "from": chip.insn_t0,
                                 "decided": handler["end"], "end": end, "blocks": handler["blocks"],
                                 "to": handler["to"]})

    def entered(self, exc, tail, woke):
        chip = self.chip
        now, vector = fetch_total(chip), int(bool(chip.fetch_model))
        cycles = chip.config.tail_chain_cycles if tail else chip.config.exc_entry_cycles
        begin = chip.t - cycles * chip.cycle_ps - vector * chip.flash_read_ps
        self.credit(tuple(n - vector * (key == "vectors") for n, key in zip(now, COUNT_KEYS)))
        self.last = now
        behind = self.close(begin) if tail and self.open else None
        if behind:
            behind["to"] = "chain"
        elif self.open:
            self.open[-1]["refetched"] += self.held[0] is not None and self.held[0] == self.held[1]
            self.open[-1]["lost"].append(self.held[0])
        seen = self.events.sources.get(exc)
        handler = {"exc": exc, "begin": begin, "cost": tuple(vector * (key == "vectors") for key in COUNT_KEYS),
                   "prio": chip.irq_prio[exc - 16], "blocks": chip.irq_prio[exc - 16] <= chip.irq_prio[IRQ4_LINE],
                   "source": seen[-1] if seen else None, "marks": [], "refetched": 0, "to": None, "lost": [],
                   "entry": cycles + vector * chip.flash_read_ps / chip.cycle_ps, "charged": 0,
                   "exposure": 0 if chip.config.flash_ws_model == "word" else None,
                   "before": None, "insns": self.flash_insns(),
                   "nth_refetch": self.open[-1]["refetched"] if self.open else 0,
                   "arrival": self.pended.pop(exc - 16, None), "outer": self.open[-1] if self.open else None,
                   "behind": behind}
        self.open.append(handler)
        self.handlers.append(handler)
        if exc == 17:
            key = None
            if self.reloads:
                self.reloads[-1]["ticks"] += 1
                key = self.reloads[-1]["key"] + (self.reloads[-1]["ticks"],)
            handler["source"] = key or handler["source"]
            self.ticks.append({"t": chip.t, "expiry": self.expiry, "key": key, "reload": len(self.reloads) - 1,
                               "woke": woke, "polls": chip.poll_counts["iterations"], "handler": handler})
        elif exc == IRQ4_EXCEPTION:
            back = self.returns[-1] if self.returns and not tail else None
            joined = back is not None and abs(back["end"] - begin) < chip.cycle_ps / 2
            self.entries.append({"after": behind and behind["exc"], "behind": behind,
                                 "return": back if joined else None})

    def result(self, row_times):
        return {"reloads": self.reloads, "starts": self.starts, "states": self.states, "ticks": self.ticks,
                "entries": self.entries, "arrivals": self.arrivals, "returns": self.returns,
                "handlers": self.handlers, "rows": row_times, "tick_uses": self.tick_uses, "feeds": self.feeds,
                "chain_cycles": self.chip.config.tail_chain_cycles + (
                    self.chip.config.flash_fetch_ws if self.chip.fetch_model else 0),
                "return_cycles": self.chip.config.exc_return_cycles,
                "read_cycles": self.chip.flash_read_ps / self.chip.cycle_ps if self.chip.fetch_model else 0}


def replay_panel(fingers, table):
    from frontend import COLS, GAIN_REG, LINE_REG, AffinePanel, Finger, gauss

    class ReplayPanel(AffinePanel):
        def __init__(self):
            super().__init__(seed=1, fingers=[Finger(t0, t1, row, col, amp, sigma=sigma)
                                              for t0, t1, row, col, amp, sigma in fingers])
            self.table, self.record = table, not table
            self.frame, self.index, self.misses = None, 0, 0
            self.judged = None

        def convert(self, t0_ns, t1_ns, kind, tx_rows, afe, frame_seq):
            if frame_seq != self.frame:
                self.frame, self.index = frame_seq, 0
            key = (frame_seq, self.index)
            self.index += 1
            if self.record:
                self.table[key] = (t0_ns, t1_ns, kind, tuple(tx_rows))
            elif self.table.get(key, (None, None, None, None))[2:] == (kind, tuple(tx_rows)):
                t0_ns, t1_ns = self.table[key][:2]
            elif self.judged is None or self.judged(t0_ns):
                self.misses += 1
            t_mid = (t0_ns + t1_ns) // 2
            if kind == "row":
                r = tx_rows[0]
                line = afe.get(LINE_REG, 0)
                return [max(0, min(0xFFFF, 2 * round(
                    self.k0[r][c] - self.line_weight * line
                    + self.comp_weight * ((afe.get(afe["channels"][c], 0) >> 2) & 0x3F)
                    - self.signal(t_mid, r, c) + self.noise * gauss(self.seed, 1, frame_seq, r, c))))
                    for c in range(COLS)]
            gain = (afe.get(GAIN_REG, 0) >> 8) & 0xFF
            return [max(0, min(0xFFFF, 2 * round(self.listen_per_gain * gain
                                                 + self.listen_noise * gauss(self.seed, 2, frame_seq, c))))
                    for c in range(COLS)]

    return ReplayPanel()


class WaitProfile:
    def __init__(self, sim, publish):
        sys.path.insert(0, str(HERE))
        import rom
        from unicorn import arm_const
        self.chip = sim.chip
        self.lr = arm_const.UC_ARM_REG_LR
        self.frame_start = rom.BY_SYMBOL["rom_frame_start"].address
        self.publish = publish
        self.slot = CALLBACK_SLOTS + 4 * CALLBACK_NAMES.index("cb_row")
        self.hist = {region: {} for region in WAIT_REGIONS}
        self.marks = {mark: [] for mark in WAIT_MARKS}
        self.rom_frames, self.row_counts, self.row_sleeps, self.row_times, self.sleeps = [], [], [], [], 0
        self.hist.update({region: {} for region in ROM_REGIONS})
        self.flash_insns = 0
        self.settled = lambda ins, start, end: None
        self.prev = None
        self.prev_entries = 0
        self.cb_entry = self.cb_return = self.cb_depth = None
        self.blocked_ps = self.stretch_ps = self.longest_ps = 0
        self.blocked = False
        self.t_last = None
        self.chip.insn_listeners.append(self.on_insn)
        self.chip.listen(self.on_event)

    def on_event(self, event, t, data):
        chip = self.chip
        if event in ("reset", "app_start"):
            self.prev = None
        self.sleeps += event == "sleep"
        if event == "sleep":
            self.track_blocking(chip.now() - round(WFI_CYCLES * chip.cycle_ps))
        elif event == "exception_return":
            self.track_blocking(chip.now())
        elif event == "exception" and data.get("tail_chain") and self.t_last is not None:
            self.track_blocking(max(self.t_last, chip.now() - chip.config.tail_chain_cycles * chip.cycle_ps
                                    - (chip.flash_read_ps if chip.fetch_model else 0)))
        if self.prev is None:
            return
        if event == "exception":
            tail = data.get("tail_chain")
            if not tail and self.prev_entries == chip.exc_entries - 1:
                self.settle(chip.t - chip.config.exc_entry_cycles * chip.cycle_ps
                            - (chip.flash_read_ps if chip.fetch_model else 0))
            self.prev = None
        elif event == "sleep":
            self.settle(self.prev[3] + round(self.prev[0].cycles * chip.cycle_ps))
            self.prev = None
        elif event == "exception_return":
            self.settle(chip.t - chip.config.exc_return_cycles * chip.cycle_ps)
            self.prev = None

    def settle(self, end):
        ins, depth, in_cb, start = self.prev
        self.settled(ins, start, end)
        cycles = round((end - start) / self.chip.cycle_ps, 2)
        self.account(ins, depth, in_cb, int(cycles) if cycles == int(cycles) else cycles)

    def account(self, ins, depth, in_cb, cycles):
        if ins.address < FLASH_CODE_END:
            regions = ("flash handler" if depth else "flash thread",) + (("cb_row",) if in_cb else ())
        elif ins.address >= ROM_CODE:
            regions = ("rom handler" if depth else "rom thread",)
        else:
            return
        for region in regions:
            self.hist[region][cycles] = self.hist[region].get(cycles, 0) + 1

    def track_blocking(self, now=None):
        chip = self.chip
        now = chip.now() if now is None else now
        if self.t_last is not None and self.blocked:
            self.blocked_ps += now - self.t_last
            self.stretch_ps += now - self.t_last
            self.longest_ps = max(self.longest_ps, self.stretch_ps)
        self.t_last = now
        self.blocked = bool(chip.enabled >> IRQ4_LINE & 1) and chip.execution_priority() <= chip.irq_prio[IRQ4_LINE]
        if not self.blocked:
            self.stretch_ps = 0

    def blocking(self):
        cycle_ps = self.chip.cycle_ps
        return {"cycles": self.blocked_ps / cycle_ps, "longest": self.longest_ps / cycle_ps}

    def on_insn(self, address):
        self.track_blocking()
        depth = len(self.chip.active)
        if self.prev is not None and self.prev[1] == depth:
            self.settle(self.chip.insn_t0)
        if address < FLASH_CODE_END:
            self.flash_insns += 1
        if self.cb_entry is None:
            value = struct.unpack("<I", bytes(self.chip.read_ram(self.slot, 4)))[0]
            if value & 1 and value < FLASH_CODE_END:
                self.cb_entry = value & ~1
        if self.cb_return is None and address == self.cb_entry:
            self.cb_return = self.chip.mu.reg_read(self.lr) & ~1
            self.cb_depth = depth
        elif self.cb_return is not None and depth == self.cb_depth and address == self.cb_return:
            self.cb_return = None
            self.marks["cb_row return"].append(self.flash_insns)
            self.row_counts.append(fetch_total(self.chip))
            self.row_sleeps.append(self.sleeps)
            self.row_times.append(self.chip.now())
        if address == self.frame_start:
            self.marks["frame_start"].append(self.flash_insns)
            self.rom_frames.append(self.rom_snapshot())
        elif address == self.publish:
            self.marks["publish"].append(self.flash_insns)
        ins = self.chip._decode_insn(address)
        self.prev = (ins, depth, self.cb_return is not None and depth == self.cb_depth, self.chip.insn_t0)
        self.prev_entries = self.chip.exc_entries

    def rom_snapshot(self):
        regions = self.regions()
        return {"regions": {region: regions[region] for region in ROM_REGIONS}, "blocked": self.blocking(),
                "flash handler": regions["flash handler"]["insns"]}

    def regions(self):
        out = {}
        for region, hist in self.hist.items():
            cycles = sum(c * n for c, n in hist.items())
            out[region] = {"cycles": cycles, "insns": sum(hist.values()),
                           "wait": sum(c * (c - 1) // 2 * n for c, n in hist.items()),
                           "w1": sum((c - 1) * n for c, n in hist.items() if c > 1),
                           "tail": sum((c - 2) * n for c, n in hist.items() if c > 2),
                           "w3": sum((c - 3) * n for c, n in hist.items() if c > 3),
                           "max": max(hist, default=0)}
        return out


def finish_scan(sim, scan, begun_ps, extra_ms, partners):
    for until in range(sim.chip.t, sim.chip.t + SCAN_RETURN_LIMIT_MS * MS_PS, MS_PS):
        calls = [call for call in scan.calls if call["t0"] <= begun_ps]
        last = partners[len(calls) - 1]["t1"] + extra_ms * MS_PS if calls and len(calls) <= len(partners) else 0
        if all(call["t1"] is not None for call in calls) and sim.chip.t >= last:
            return
        sim.chip.run(until + MS_PS)


def frames_run(image, publish, scenario, table, corner, extra_ms, early=False, partners=None):
    _, _, _, system = sim_imports()
    from host import mainline_driver
    _, fingers, duration_ms, driver = scenario
    panel = replay_panel(fingers, table)
    end_ps = duration_ms * MS_PS
    sim = system.vendor_system(str(image), panel=panel, take_point="instr", **corner_options(corner))
    if early:
        take_events_in_stalls(sim.chip)
    events = FrameEvents(sim, publish)
    profile = WaitProfile(sim, publish)
    log = SourceLog(sim, events, str(image) != "vendor")
    log.flash_insns = lambda: profile.flash_insns
    profile.settled = log.settled
    scan = mainscan.ScanLog(sim, profile, log)
    panel.judged = lambda t0_ns: t0_ns <= end_ps // 1000 or scan.call is not None and scan.call["t0"] <= end_ps
    events.rows = lambda: len(profile.row_counts)
    at_end = {}

    def snapshot():
        at_end["regions"] = profile.regions()
        at_end["blocked"] = profile.blocking()
        at_end["marks"] = {mark: list(values) for mark, values in profile.marks.items()}
        at_end["rom_frames"] = list(profile.rom_frames)
    sim.chip.schedule(end_ps, snapshot, owner="accept")
    if driver:
        sim.host.start("driver", mainline_driver)
    sim.run_ms(duration_ms + extra_ms)
    horizon_ps = end_ps + extra_ms * MS_PS
    finish_scan(sim, scan, horizon_ps if partners is None else end_ps, extra_ms, partners or ())
    lost = [(t, key, mainscan.within(scan.calls, end_ps, t)) for t, key in events.lost]
    return {"events": {kind: [t for t in times if t <= end_ps] for kind, times in events.events.items()},
            "events_all": events.events, "irq4": events.irq4, "regions": at_end["regions"], "marks": at_end["marks"],
            "blocked": at_end["blocked"], "rom_frames": at_end["rom_frames"], "rom_frames_all": profile.rom_frames,
            "marks_all": profile.marks, "cycle_ps": sim.chip.cycle_ps, "end_ps": end_ps,
            "horizon_ps": horizon_ps, "entry_cycles": sim.chip.config.exc_entry_cycles + (
                sim.chip.config.flash_fetch_ws if sim.chip.fetch_model else 0),
            "counts": dict(events.counts, **{"cb_row return": profile.row_counts}), "wfi_keys": events.wfi_keys,
            "sleeps": dict(events.sleeps, **{"cb_row return": profile.row_sleeps}), "sources": events.sources,
            "lost": [key for _, key, judged in lost if judged],
            "lost_all": [key for t, key, judged in lost if judged or t <= horizon_ps],
            "lost_ps": [t for t, _ in events.lost],
            "stalls": [hit for hit in events.stalls if hit["t"] <= end_ps],
            "log": log.result(profile.row_times), "main_scan": scan.result(),
            "poll_counts": dict(sim.chip.poll_counts),
            "return_counts": dict(sim.chip.return_counts),
            "findings": sim.chip.findings, "misses": panel.misses}


def wait_scenarios():
    return FIRST_FRAMES + (("three", WAIT_THREE_FINGERS, 1000, True), ("palm", PALM_RUN_FINGERS, 1500, True))


def quiet_scenarios():
    return tuple((f"{name} host-off", fingers, duration_ms, False)
                 for name, fingers, duration_ms, driver in wait_scenarios() if name in ("three", "palm"))


def corner_options(corner):
    base, _, variant = corner.partition(RETURN_CORNER)
    return {**CORNERS[base], **(RETURN_VARIANTS[variant] if variant else {})}


def return_corners(corner, pair):
    ours, vendor, early = pair
    hit = any(run["return_counts"][place] for run in (ours, vendor) + (early or ()) for place in RETURN_PLACES)
    return [f"{corner}{RETURN_CORNER}{variant}" for variant in RETURN_VARIANTS] if hit else []


def frames_arm(image_path, publish, scenario, corner, early):
    table = {}
    vendor = frames_run("vendor", VENDOR_PUBLISH, scenario, table, corner, FRAMES_VENDOR_EXTRA_MS, early)
    return frames_run(image_path, publish, scenario, table, corner, FRAMES_EXTRA_MS, early,
                      partners=vendor["main_scan"]["calls"]), vendor


def recorded(run, times):
    return [t for t in times if t <= run.get("horizon_ps", t)]


def frames_both(image_path, publish, scenario, corner):
    ours, vendor = frames_arm(image_path, publish, scenario, corner, False)
    early = any(stall_hits(run)["open"] for run in (ours, vendor))
    return ours, vendor, frames_arm(image_path, publish, scenario, corner, True) if early else None


def frames_prefetch(image_path, symbols):
    from concurrent.futures import ProcessPoolExecutor
    with ProcessPoolExecutor(GATE_WORKERS) as pool:
        jobs = {(str(image_path), scenario, corner): pool.submit(frames_both, image_path, symbols["publish"], scenario,
                                                                 corner)
                for corner in CORNERS for scenario in wait_scenarios() + quiet_scenarios()
                if (str(image_path), scenario, corner) not in FRAMES_RUNS}
        FRAMES_RUNS.update({key: job.result() for key, job in jobs.items()})
        jobs = {(image, scenario, again): pool.submit(frames_both, image_path, symbols["publish"], scenario, again)
                for image, scenario, corner in jobs
                for again in return_corners(corner, FRAMES_RUNS[image, scenario, corner])}
        FRAMES_RUNS.update({key: job.result() for key, job in jobs.items()})


def frames_pair(image_path, symbols, scenario, corner):
    key = (str(image_path), scenario, corner)
    if key not in FRAMES_RUNS:
        FRAMES_RUNS[key] = frames_both(image_path, symbols["publish"], scenario, corner)
    return FRAMES_RUNS[key]


def not_more(ours, vendor, key):
    return ours[key] * vendor["cycles"] <= vendor[key] * ours["cycles"]


def wait_probabilities(region):
    return {f"P(W>={k})": region[key] / region["cycles"] if region["cycles"] else 0.0
            for k, key in ((1, "w1"), (2, "tail"), (3, "w3"))}


def insn_items(name, ours, vendor, items):
    common = zip(ours["rom_frames"], vendor["rom_frames_all"])
    items[f"{name}: flash handler: no more executed instructions up to every frame_start than the vendor's"] = bool(
        ours["rom_frames"]) and all(o["flash handler"] <= v["flash handler"] for o, v in common)
    for region in ("flash thread", "cb_row"):
        items[f"{name}: {region}: no more executed instructions than the vendor's"] = (
            ours["regions"][region]["insns"] <= vendor["regions"][region]["insns"])
    marks = {}
    for mark in WAIT_MARKS:
        o, v_in, v = ours["marks"][mark], vendor["marks"][mark], vendor["marks_all"][mark]
        times = vendor["log"]["rows"] if mark == "cb_row return" else vendor["events_all"].get(mark, [])
        over = [k for k, (a, b) in enumerate(zip(o, v)) if a > b]
        marks[mark] = {"count": [len(o), len(v_in)], "over": len(over), "first_over": over[0] if over else None,
                       "margin_range": [min((b - a for a, b in zip(o, v)), default=0),
                                        max((b - a for a, b in zip(o, v)), default=0)]}
        items[f"{name}: flash instructions up to every {mark} no more than the vendor's"] = (
            len(v_in) <= len(o) <= len(recorded(vendor, times)) and not over)
    return marks


def wait_scenario(image_path, symbols, scenario):
    name = scenario[0]
    ours, vendor, _ = frames_pair(image_path, symbols, scenario, BASE_CORNER)
    _, ours, vendor = scanned(ours, vendor, scenario[3])
    items = {f"{name}: every conversion replays the vendor's conversion times and noise": ours["misses"] == 0}
    for region in WAIT_REGIONS:
        o, v = ours["regions"][region], vendor["regions"][region]
        items[f"{name}: {region}: mean wait no longer than the vendor's"] = not_more(o, v, "wait")
        items[f"{name}: {region}: longest wait no longer than the vendor's"] = o["max"] <= v["max"]
        items[f"{name}: {region}: P(W>=2) no higher than the vendor's"] = not_more(o, v, "tail")
        items[f"{name}: {region}: P(W>=3) no higher than the vendor's"] = not_more(o, v, "w3")
    marks = insn_items(name, ours, vendor, items)
    info = {side: {region: dict(r, **wait_probabilities(r)) for region, r in run["regions"].items()}
            for side, run in (("ours", ours), ("vendor", vendor))}
    info["marks"] = marks
    info["blocked"] = rom_items(name, ours, vendor, items)
    return items, info, [f["kind"] for f in ours["findings"]]


def wait_check(image_path, symbols):
    items, info, findings = {}, {}, []
    for scenario in wait_scenarios():
        scenario_items, info[scenario[0]], scenario_findings = wait_scenario(image_path, symbols, scenario)
        items.update(scenario_items)
        findings += scenario_findings
    items["no findings"] = not findings
    return {"name": STEP0_WAIT_CHECK, "pass": all(items.values()), "items": items, "take_point": "instr",
            "wait": info, "findings": findings[:10]}


def asleep_at(asleep_since, arrival):
    return asleep_since is not None and arrival is not None and asleep_since <= arrival


def irq4_entry_class(pc, woke, after_wfi, depth):
    if woke:
        return "wfi"
    at = pc - 2 if after_wfi else pc
    if at < FLASH_CODE_END:
        return "flash handler" if depth > 1 else "flash thread"
    return "rom"


def irq4_cap(vendor, region):
    return vendor["regions"][region]["max"] - 1


def rom_insn_max(run):
    return max(run["regions"][region]["max"] for region in ROM_REGIONS)


def irq4_latencies(run):
    arrivals = run["events_all"].get("irq4 arrival", [])
    out, i = [], 0
    for entry in run["events_all"].get(f"exception {IRQ4_EXCEPTION}", []):
        if i < len(arrivals) and arrivals[i] <= entry:
            out.append(entry - arrivals[i])
            while i < len(arrivals) and arrivals[i] <= entry:
                i += 1
        else:
            out.append(None)
    return out


def latency_summary(values):
    values = [v for v in values if v is not None]
    return {"mean": sum(values) / len(values) if values else 0, "max": max(values, default=0)}


def irq4_places(run):
    arrivals = irq4_latencies(run)
    out = []
    for entry, t, latency in zip(run["log"]["entries"], run["events_all"].get(f"exception {IRQ4_EXCEPTION}", []),
                                 arrivals):
        back, arrival = entry["return"], None if latency is None else t - latency
        if back is None or arrival is None or not back["from"] <= arrival <= back["end"]:
            out.append(None)
        else:
            out.append("return" if arrival > back["decided"] else "returning instruction")
    return out


def irq4_rows(ours, vendor, pairs):
    cycle_ps = vendor["cycle_ps"]
    entry = ours.get("entry_cycles", 16)
    lat_o = [None if v is None else round(v / cycle_ps) for v in irq4_latencies(ours)]
    lat_v = [None if v is None else round(v / cycle_ps) for v in irq4_latencies(vendor)]
    known = len(recorded(vendor, vendor["events_all"].get(f"exception {IRQ4_EXCEPTION}", [])))
    wfi_v = [lat_v[k] for k, c in enumerate(vendor["irq4"][:known]) if c == "wfi" and k < len(lat_v)]
    rom_cap = rom_insn_max(vendor) - 1 if "rom thread" in vendor["regions"] else None
    places = irq4_places(ours) if GATE_RETURN_CLASS else []
    groups = {c: [] for c in IRQ4_CLASSES + ("return",) * GATE_RETURN_CLASS}
    for k, d in pairs:
        oc = "return" if k < len(places) and places[k] == "return" else ours["irq4"][k]
        groups["flash" if oc in WAIT_REGIONS else oc].append((k, d))
    out = {}
    for cls, events in groups.items():
        late = [d for _, d in events if d > 0]
        row = {"n": len(events), "late": len(late), "max_late": max(late, default=0),
               "latency_ours": latency_summary(lat_o[k] for k, _ in events if k < len(lat_o)),
               "latency_vendor": latency_summary(lat_v[k] for k, _ in events if k < len(lat_v))}
        if cls == "flash":
            row["over_cap"] = sum(1 for k, d in events if d > irq4_cap(vendor, ours["irq4"][k]))
        elif cls == "rom":
            row["cap"] = rom_cap
            row["over_cap"] = sum(1 for k, _ in events if rom_cap is None or lat_o[k] is None
                                  or lat_o[k] - entry > rom_cap)
        elif cls == "wfi":
            row["latency_late"] = sum(1 for k, _ in events if lat_o[k] is None or lat_o[k] > max(
                wfi_v if wfi_v else [lat_v[k] if k < len(lat_v) and lat_v[k] is not None else entry]))
        out[cls] = row
    return out


def wfi_marks(run):
    seen, out = {}, {}
    for i, key in enumerate(run["wfi_keys"]):
        seen[key] = seen.get(key, 0) + 1
        out[key + (seen[key],)] = i
    return out


def same_sources(ours, vendor):
    out = {}
    for n, exc in enumerate(TAKEN_EXCEPTIONS):
        mine, theirs = ours.get("sources", {}).get(exc, []), vendor.get("sources", {}).get(exc, [])
        out[n + 1] = next((k for k, (a, b) in enumerate(zip(mine, theirs)) if a != b), None)
    return out


def wfi_index_pairs(ours, vendor):
    mine, theirs = wfi_marks(ours), wfi_marks(vendor)
    limits = {n: k for n, k in same_sources(ours, vendor).items() if k is not None}
    return [(key, i, theirs[key]) for key, i in mine.items()
            if key in theirs and all(key[n] <= k for n, k in limits.items())]


def scanned(ours, judged, host):
    if "main_scan" not in ours:
        return None, ours, judged
    pairs = [(i, j) for _, i, j in wfi_index_pairs(ours, judged)]
    row = mainscan.scan_rows(ours, judged, host, pairs)
    if not GATE_MAIN_SCAN:
        return row, ours, judged
    settled = mainscan.settled_wfi(ours, judged, pairs)
    mine, theirs = mainscan.verdicts(ours, judged, pairs)
    return (row, dict(mainscan.without_passes(ours, mine), settled_wfi=settled[0]),
            dict(mainscan.without_passes(judged, theirs, False), settled_wfi=settled[1]))


def wfi_pairs(ours, vendor, exempt_until):
    from collections import Counter
    mine, theirs = ours["events_all"].get("wfi", []), vendor["events_all"].get("wfi", [])
    inside_o, inside_v = len(ours["events"].get("wfi", [])), len(vendor["events"].get("wfi", []))
    both = wfi_index_pairs(ours, vendor)
    paired = {key for key, _, _ in both}
    pairs = [(k, round((mine[i] - theirs[j]) / vendor["cycle_ps"])) for k, (_, i, j) in enumerate(both)
             if (i < inside_o or j < inside_v) and theirs[j] >= exempt_until]
    lost_o, lost_v = ours.get("lost", []), Counter(vendor.get("lost_all", []))
    return pairs, {"unpaired_ours": [list(key) for key, i in wfi_marks(ours).items()
                                     if i < inside_o and key not in paired and i not in ours.get("settled_wfi", ())],
                   "unpaired_vendor": [list(key) for key, j in wfi_marks(vendor).items()
                                       if j < inside_v and key not in paired
                                       and j not in vendor.get("settled_wfi", ())],
                   "late_wfi": [[list(both[k][0]), d] for k, d in pairs if d > 0],
                   "first_other_source": {str(exc): k for exc, k in zip(TAKEN_EXCEPTIONS,
                                                                        same_sources(ours, vendor).values())},
                   "lost": [len(lost_o), len(vendor.get("lost", []))],
                   "lost_over": [list(key) for key, n in Counter(lost_o).items() if n > lost_v[key]]}


def worst_lead(mine, theirs, cycle_ps):
    return max((round((a - b) / cycle_ps) for a, b in zip(mine, theirs)), default=0)


def tick_window(log, start, reload):
    from bisect import bisect_left
    at = bisect_left(log["feeds"], reload["t"])
    uses = [use for use in log["tick_uses"] if start < use["t"] < reload["t"]]
    zeros = [k for k, use in enumerate(uses) if use["rom"] and use["write"]]
    states = [state for t, state in log["states"] if t < reload["t"]]
    if len(zeros) != 1 or not states:
        return None
    before = [use for use in log["tick_uses"] if use["t"] < uses[zeros[0]]["t"]]
    feeds = log["feeds"][max(bisect_left(log["feeds"], start) - 1, 0):at]
    held = before[-1]["value"] if before else None
    return {"held": held, "state": states[-1], "after": sorted({use["value"] for use in uses[zeros[0]:]}),
            "rom_reads": sum(use["rom"] and not use["write"] for use in uses),
            "values": {use["value"] for use in uses[:zeros[0]]} | {held}, "feeds": at,
            "longest": max((b - a for a, b in zip(feeds, feeds[1:])), default=None)}


def tick_predicates(value):
    return value == 0, value < TICK_WATCHDOG_STOP, value != 0xFF


def tick_proof(ours, vendor, tick, unpaired=1):
    o, v, at = ours["log"], vendor["log"], tick["reload"]
    known = tick["key"] is not None and at + 1 < min(len(o["reloads"]), len(v["reloads"]))
    if not known:
        return {"tick": tick["key"], "reload found in both runs": False}, False
    (first_o, next_o), (first_v, next_v) = o["reloads"][at:at + 2], v["reloads"][at:at + 2]
    paired = [own["handler"] for own in o["ticks"] if own["reload"] == at]
    window_v = tick_window(v, tick["handler"]["begin"], next_v)
    window_o = tick_window(o, paired[-1].get("end", paired[-1]["begin"]) if paired else first_o["t"], next_o)
    both = [window for window in (window_o, window_v) if window is not None]
    judged = len(both) == 2
    conditions = {
        "our next reload precedes the expiry, the vendor's follows the tick":
            next_o["t"] < tick["expiry"] and tick["t"] < next_v["t"],
        "our two reload writes not later": first_o["t"] <= first_v["t"] and next_o["t"] <= next_v["t"],
        "equal period": first_o["period"] == first_v["period"],
        "the tick did not end a sleep": not tick["woke"],
        "no polling pass left out of the fetch counts between the vendor's reload and the tick":
            tick["polls"] == first_v["polls"],
        "our reload write without an open fetch stall hit": not any(
            hit["address"] == TIMER_RELOAD and (hit["same"] or hit["takeable"]) for hit in ours.get("stalls", [])),
        "watchdog count and period at the last frame_start before the next reload as the vendor's":
            judged and window_o["state"][1:] == window_v["state"][1:],
        "TICK == 0, < 24 and != 0xff the same at every read until ROM code clears it":
            judged and len({tick_predicates(value) for window in both for value in window["values"]}) == 1,
        "no read of TICK by ROM code up to the next timer reload": judged and not any(
            window["rom_reads"] for window in both),
        "our TICK not above the vendor's and cleared once by ROM code before the next timer reload in both":
            judged and window_o["held"] <= window_v["held"] and window_o["after"] == window_v["after"] == [0],
        "longest interval between watchdog feeds up to the next timer reload no longer than the vendor's":
            judged and None not in (window_o["longest"], window_v["longest"])
            and window_o["longest"] <= window_v["longest"],
        "our watchdog feeds up to the next timer reload fewer by exactly the unpaired ticks":
            judged and window_v["feeds"] - window_o["feeds"] == unpaired}
    return {"tick": tick["key"], "ms": tick["t"] / MS_PS,
            "reload_before_vendor_expiry": round((tick["expiry"] - next_o["t"]) / vendor["cycle_ps"]),
            "reload_before_our_expiry": round(
                (first_o["t"] + tick["expiry"] - first_v["t"] - next_o["t"]) / vendor["cycle_ps"]),
            "window": {side: dict(window, values=sorted(window["values"])) if window else None
                                             for side, window in (("ours", window_o), ("vendor", window_v))},
            "cost": tick["handler"]["cost"], **conditions}, all(conditions.values())


def tick_rows(ours, vendor):
    o, v, cycle_ps = ours["log"], vendor["log"], vendor["cycle_ps"]

    def inside(run, items):
        return [item for item in items if item["t"] <= run["end_ps"]]
    mine, theirs = ({tick["key"]: tick for tick in log["ticks"]} for log in (o, v))
    decided = min(len(o["reloads"]), len(v["reloads"])) - 1
    alone = [k for k, tick in enumerate(v["ticks"]) if tick["key"] not in mine]
    extra = [k for k in alone if v["ticks"][k]["t"] <= vendor["end_ps"] or v["ticks"][k]["reload"] < decided]
    proofs = [tick_proof(ours, vendor, v["ticks"][k], n + 1) for n, k in enumerate(extra)]
    paired = [(tick["t"], theirs[tick["key"]]["t"]) for tick in inside(ours, o["ticks"]) if tick["key"] in theirs]
    times = {kind: [[item["t"] for item in inside(ours, o[kind])], [item["t"] for item in v[kind]]]
             for kind in ("reloads", "starts")}
    later = {"paired ticks": worst_lead(*zip(*paired), cycle_ps) if paired else 0,
             "reload writes": worst_lead(*times["reloads"], cycle_ps),
             "conversion starts": worst_lead(*times["starts"], cycle_ps)}
    unpaired = [tick["key"] for tick in inside(ours, o["ticks"]) if tick["key"] not in theirs]
    conditions = {
        "same reloads in the same frames with the same period": all(
            (a["key"], a["period"]) == (b["key"], b["period"]) for a, b in zip(o["reloads"], v["reloads"])),
        "reloads and conversion starts as often as the vendor's": all(
            len(inside(vendor, v[kind])) <= len(times[kind][0]) <= len(recorded(vendor, times[kind][1]))
            for kind in times),
        "no tick of ours without a partner": not unpaired,
        "every vendor tick without a partner proven by our earlier reload": all(ok for _, ok in proofs),
        "no paired tick, reload write or conversion start later": all(worst <= 0 for worst in later.values())}
    return {"pass": all(conditions.values()), "conditions": conditions, "worst_lateness": later,
            "unpaired_ours": unpaired, "unpaired_vendor": [proof for proof, _ in proofs], "extra": extra,
            "undecided": [k for k in alone if k not in extra]}


def tick_paired(ours, vendor):
    ticks = tick_rows(ours, vendor)
    return ticks, without_ticks(vendor, ticks["extra"] + ticks["undecided"])


def without_ticks(run, extra):
    if not extra:
        return run
    log, kind17 = run["log"], "exception 17"
    dropped = {id(log["ticks"][k]["handler"]) for k in extra}
    costs = [(handler["begin"], [n + (key == "fetches") for n, key in zip(handler["cost"], COUNT_KEYS)])
             for handler in (log["ticks"][k]["handler"] for k in extra)]
    times = dict(run["events_all"], **{"cb_row return": log["rows"]})

    def kept(values):
        return [value for k, value in enumerate(values) if k not in extra]

    def lowered(count, at):
        return tuple(n - sum(cost[i] for begin, cost in costs if begin < at) for i, n in enumerate(count))
    counts = {kind: [lowered(*mark) for mark in zip(run["counts"][kind], times[kind])] for kind in run["counts"]}
    gone = [log["ticks"][k]["handler"] for k in extra]

    def without(value, t, cost):
        return value - sum(cost(handler) for handler in gone if handler["begin"] < t)

    def blocked(handler):
        inside = handler["outer"] is not None and handler["outer"]["blocks"]
        return (handler["resumed"] - handler["begin"]) / run["cycle_ps"] - (0 if inside else run["entry_cycles"])
    frames = [dict(frame, blocked=dict(frame["blocked"], cycles=without(frame["blocked"]["cycles"], t, blocked)),
                   **{"flash handler": without(frame["flash handler"], t, lambda handler: handler["insns"])})
              for frame, t in zip(run["rom_frames_all"], run["events_all"].get("frame_start", []))]
    marks = {kind: [without(value, t, lambda handler: handler["insns"]) for value, t in zip(values, times[kind])]
             for kind, values in run["marks_all"].items()}
    every = log.get("every_handler", log["handlers"])
    refetches, spared = {}, {}
    for handler in every:
        if handler["outer"] is not None:
            known = refetches.setdefault(id(handler["outer"]), [])
            known.append(handler["nth_refetch"])
            if id(handler) in dropped and handler["nth_refetch"] > max(known[:-1], default=0):
                spared.setdefault(id(handler["outer"]), (handler["outer"], []))[1].append(handler["nth_refetch"])
    spared = {at: [(kind, tuple(n - (key == "fetches") * sum(again >= nth for nth in words)
                                for n, key in zip(cost, COUNT_KEYS)), again - sum(again >= nth for nth in words))
                   for kind, cost, again in outer["marks"]] for at, (outer, words) in spared.items()}
    log = dict(log, ticks=kept(log["ticks"]),
               reloads=[dict(reload, counts=lowered(reload["counts"], reload["t"])) for reload in log["reloads"]],
               returns=[back for back in log["returns"] if id(back["handler"]) not in dropped],
               handlers=[handler for handler in log["handlers"] if id(handler) not in dropped], every_handler=every)
    log["marks_without_ticks"] = spared
    return dict(run, log=log, rom_frames_all=frames, marks_all=marks,
                events=dict(run["events"], **{kind17: kept(run["events"][kind17])}),
                events_all=dict(run["events_all"], **{kind17: kept(run["events_all"][kind17])}),
                counts=dict(counts, **{kind17: kept(counts[kind17])}),
                sleeps=dict(run["sleeps"], **{kind17: kept(run["sleeps"][kind17])}),
                sources={**run["sources"], 17: kept(run["sources"][17])},
                wfi_keys=[(key[0], key[1] - sum(k < key[1] for k in extra)) + key[2:] for key in run["wfi_keys"]])


def return_summary(run, until):
    cycle_ps, log = run["cycle_ps"], run["log"]
    latencies, places = irq4_latencies(run), irq4_places(run)
    waits = [((latency / cycle_ps) - run["entry_cycles"], entry["return"])
             for latency, place, entry, t in zip(latencies, places, log["entries"],
                                                 run["events_all"].get(f"exception {IRQ4_EXCEPTION}", []))
             if place == "return" and t <= run["end_ps"]]
    done = [back for back in log["returns"] if back["end"] <= until]
    spans = {exc: [(back["end"] - back["from"]) / cycle_ps for back in done if back["exc"] == exc]
             for exc in TAKEN_EXCEPTIONS}
    by = {}
    for _, back in waits:
        place = f"exc {back['exc']} to {back['to']}"
        by[place] = by.get(place, 0) + 1
    values = [wait for wait, _ in waits]
    return {"n": len(values), "mean": sum(values) / len(values) if values else 0, "max": max(values, default=0),
            "sum": sum(values), "by": by, "in_returning_instruction": places.count("returning instruction"),
            "returns": {exc: {"n": len(v), "max": round(max(v, default=0), 2), "total": round(sum(v), 2)}
                        for exc, v in spans.items()}}


def return_exposure(run):
    out, k = [], 0
    count, cycles, longest = 0, 0.0, 0.0
    returns, cycle_ps = run["log"]["returns"], run["cycle_ps"]
    for t, frame in zip(run["events_all"].get("frame_start", []), run["rom_frames_all"]):
        while k < len(returns) and returns[k]["end"] <= t:
            count += 1
            if not returns[k]["blocks"]:
                cycles += (returns[k]["end"] - returns[k]["decided"]) / cycle_ps
                longest = max(longest, (returns[k]["end"] - returns[k]["decided"]) / cycle_ps)
            k += 1
        out.append({"returns": count, "blocked": frame["blocked"]["cycles"] + cycles,
                    "longest": max(frame["blocked"]["longest"], longest)})
    return out


def return_rows(ours, vendor):
    cycle_ps = vendor["cycle_ps"]
    entries_o, entries_v = (run["events_all"].get(f"exception {IRQ4_EXCEPTION}", []) for run in (ours, vendor))
    starts = [run["events"].get("frame_start", []) for run in (ours, vendor)]
    common = min(map(len, starts))
    o, v = (return_summary(run, start[common - 1] if common else 0) for run, start in zip((ours, vendor), starts))
    unstacking = ours["log"]["return_cycles"]
    over, late = [], []
    for k, (entry, place, latency) in enumerate(zip(ours["log"]["entries"], irq4_places(ours), irq4_latencies(ours))):
        if place != "return" or entries_o[k] > ours["end_ps"]:
            continue
        exc, wait = entry["return"]["exc"], latency / cycle_ps - ours["entry_cycles"]
        if int(wait + 1e-6) > min(unstacking, v["returns"].get(exc, {"max": 0})["max"]) - 1:
            over.append([k, round(wait, 2)])
        if k < len(entries_v) and entries_o[k] > entries_v[k]:
            late.append(round((entries_o[k] - entries_v[k]) / cycle_ps))
    exposure = list(zip(return_exposure(ours)[:common], return_exposure(vendor)[:common]))
    frames_over = {key: sum(a[key] > b[key] + 1e-6 for a, b in exposure) for key in ("returns", "blocked", "longest")}
    split = return_split(ours, vendor)
    conditions = {
        "every wait below the unstacking and the vendor's longest return of that handler": not over,
        "no entry later than the vendor's": not late,
        "longest return of every handler no longer": all(
            o["returns"][exc]["max"] <= v["returns"][exc]["max"] for exc in TAKEN_EXCEPTIONS),
        "every return no longer than the vendor's of the same event and kind": not (
            split["longer"] or split["unpaired"]),
        "total return cycles differ exactly by the returns of another kind and our shorter ones":
            split["residual"] == 0,
        "the return cycles of the classes add up to the expected difference": split["outside_the_classes"] == 0,
        "every return of another kind matched to one arrival": not split["unmatched"],
        "blocked cycles with the returns, and their longest stretch, up to every frame_start no more": not (
            frames_over["blocked"] or frames_over["longest"])}
    return {"pass": all(conditions.values()), "conditions": conditions, "ours": o, "vendor": v, "over_cap": over,
            "late": len(late), "max_late": max(late, default=0), "split": split,
            "total_return_cycles": [sum(side["returns"][exc]["total"] for exc in TAKEN_EXCEPTIONS) for side in (o, v)],
            "frames": common, "frames_over": frames_over}


def handlers_by_source(run):
    out, seen = {}, {}
    for handler in run["log"]["handlers"]:
        event = handler["exc"], handler["source"]
        seen[event] = seen.get(event, 0) + 1
        out[event + (seen[event],)] = handler
    return out


def handler_pairs(ours, vendor):
    mine, theirs = handlers_by_source(ours), handlers_by_source(vendor)
    inside = [{key for key, handler in side.items() if handler["begin"] <= run["end_ps"]}
              for side, run in ((mine, ours), (theirs, vendor))]
    both = [(key, mine[key], theirs[key]) for key in mine if key in theirs and (key in inside[0] or key in inside[1])]
    return both, [sorted(map(str, keys - other.keys())) for keys, other in zip(inside, (theirs, mine))]


def handler_marks(run, handler):
    seen, out = {}, {}
    for kind, *spent in run["log"].get("marks_without_ticks", {}).get(id(handler), handler["marks"]):
        seen[kind] = seen.get(kind, 0) + 1
        out[kind, seen[kind]] = spent
    return out


def handler_slope_rows(ours, vendor):
    both, alone = handler_pairs(ours, vendor)
    other, over, worst, larger = [], [], {}, {}
    unexplained = 0
    for key, *pair in both:
        if not exposed_no_more(*pair):
            values = larger.setdefault(f"exception {key[0]}", [0, 0, 0])
            mine, theirs = (side.get("exposure") for side in pair)
            values[:] = values[0] + 1, max(values[1], mine or 0), max(values[2], theirs or 0)
        marks = [handler_marks(*side) for side in zip((ours, vendor), pair)]
        if list(marks[0]) != list(marks[1]) or ("return", 1) not in marks[0]:
            other.append([str(key), [" ".join(kind for kind, _ in side) for side in marks]])
        for mark in (mark for mark in marks[0] if mark in marks[1]):
            (mine, again_o), (theirs, again_v) = marks[0][mark], marks[1][mark]
            excess = slope_excess(mine, theirs)
            row = worst.setdefault(f"exception {key[0]} to {mark[0]}", {"n": 0, "over": 0, "worst": excess})
            row["n"] += 1
            row["over"] += max(excess.values()) > 0
            row["worst"] = {name: max(row["worst"][name], value) for name, value in excess.items()}
            if max(excess.values()) > 0:
                over.append({"handler": str(key), "mark": mark[0], "excess": list(excess.values()),
                             "fetched_again": [again_o, again_v]})
                unexplained += max(excess.values()) > max(again_o - again_v, 0) or not exposed_no_more(*pair)
    conditions = {
        "every handler invocation has one partner of the same source event": not any(alone),
        "the same conversion starts, reload writes, INT edges and data writes in every pair of handlers": not other,
        "no slope over from the entry of a handler to any of them or to its return":
            not (unexplained if CREDIT_WORDS_FETCHED_AGAIN else over)}
    return {"pass": all(conditions.values()), "conditions": conditions, "pairs": len(both), "alone": alone,
            "over_without_words_fetched_again": unexplained, "exposure_larger": larger,
            "other_marks": other, "marks": worst, "over": over}


def every_handler(run):
    return run["log"].get("every_handler", run["log"]["handlers"])


def nested_handlers(run):
    out = {}
    for handler in every_handler(run):
        if handler["outer"]:
            out.setdefault(id(handler["outer"]), []).append(handler)
    return out


def own_time(handler, inner, until):
    nested = sum(max(min(other.get("resumed", until), until) - other["begin"], 0)
                 for other in inner.get(id(handler), ()) if other["begin"] < until)
    return until - handler["begin"] - nested


def exposed_no_more(ours, vendor):
    return None not in (ours.get("exposure"), vendor.get("exposure")) and ours["exposure"] <= vendor["exposure"]


def return_split(ours, vendor):
    from collections import Counter
    both, alone = handler_pairs(ours, vendor)
    both = [pair for pair in both if pair[1]["to"] and pair[2]["to"]]
    runs, inner = (ours, vendor), [nested_handlers(run) for run in (ours, vendor)]
    partner = {id(a): b for _, a, b in both}, {id(b): a for _, a, b in both}
    behind = [{id(handler["behind"]): handler for handler in every_handler(run) if handler["behind"]}
              for run in runs]

    def kind_of(handler):
        return handler["to"] + " fetched again" * bool(handler["again"])

    def span_of(side, handler, kind=None):
        unstacking = 0 if (kind or handler)["to"] == "chain" else runs[side]["log"]["return_cycles"]
        return round(handler["last"] / runs[side]["cycle_ps"] + unstacking, 2)

    undisturbed = {}
    for handler in every_handler(vendor):
        if handler["to"] and not handler["again"]:
            undisturbed[handler["exc"]] = min(handler["last"], undisturbed.get(handler["exc"], handler["last"]))

    def repeated(b):
        return min(b["again"], max(b["last"] - undisturbed.get(b["exc"], 0), 0))

    def allowed(a, b):
        again = 0 if a["again"] and b["again"] else (a["again"] if exposed_no_more(a, b) else 0) - repeated(b)
        return round(span_of(1, b, a) + again / vendor["cycle_ps"], 2)

    def body(side, handler):
        return round(own_time(handler, inner[side], handler["end"]) / runs[side]["cycle_ps"] - handler["entry"], 2)

    def offset(side, other, handler):
        return round(own_time(handler, inner[side], other["arrival"]) / runs[side]["cycle_ps"] - handler["entry"], 2)

    def not_later(a, b):
        return a is not None and b is not None and a["begin"] <= b["begin"]

    def nested_matched(a):
        outer = a["outer"] and partner[0].get(id(a["outer"]))
        return bool(outer) and a["arrival"] is not None and offset(0, a, a["outer"]) < body(1, outer)

    def refetch_matched(a, b):
        return exposed_no_more(a, b) and nested_matched(inner[0][id(a)][-1])

    def chained_in_ours(a, b):
        mine = behind[0][id(a)]
        return mine["arrival"] is not None and offset(0, mine, a) < body(1, b) and not_later(
            mine, partner[0].get(id(mine)))

    def nested_in_vendor(a, b):
        mine = partner[1].get(id(b["outer"]))
        return not_later(mine, b["outer"]) and mine.get("resumed") is not None and mine["resumed"] <= a["begin"] and (
            a["to"] == "chain" or span_of(0, a) <= allowed(a, b))

    def chained_in_vendor(a, b):
        theirs = behind[1][id(b)]
        mine = partner[1].get(id(theirs))
        if mine is None or None in (a["arrival"], mine["arrival"], theirs["arrival"]):
            return "chain only of the vendor", False
        if mine["arrival"] < a["arrival"]:
            return "chain only of the vendor, other order", (
                ALLOW_OTHER_ORDER and offset(1, theirs, b) < body(0, a) and (a["outer"] is None or nested_matched(a))
                and not longer_body and spent[0] <= spent[1])
        return "chain only of the vendor", body(0, a) <= offset(0, mine, a) < body(1, b)

    def entry_cycles(a, b):
        chains = [behind[side].get(id(handler)) for side, handler in enumerate((a, b))]
        if chains[0] is None and chains[1] is None:
            return 0
        mine, theirs = (chains[0], partner[0].get(id(chains[0]))) if chains[0] else (
            partner[1].get(id(chains[1])), chains[1])
        return 0 if None in (mine, theirs) else mine["entry"] - theirs["entry"]
    longer_body, spent = [], [round(sum(own_time(pair[side + 1], inner[side], pair[side + 1]["resumed"])
                                        for pair in both) / runs[side]["cycle_ps"], 2) for side in (0, 1)]
    for key, a, b in both:
        again = max(a["refetched"] - b["refetched"], 0) if exposed_no_more(a, b) else 0
        over = body(0, a) - body(1, b) - again * ours["log"].get("read_cycles", 0)
        if over > 0.005:
            longer_body.append([str(key), round(over, 2)])
    counts, spans = (Counter(), Counter()), {}
    for _, *pair in both:
        for side, handler in enumerate(pair):
            kind = handler["exc"], kind_of(handler)
            counts[side][kind] += 1
            spans.setdefault(kind, (set(), set()))[side].add(span_of(side, handler))
    longer, changed, unmatched, classes, shorter, total, expected = [], Counter(), [], {}, 0, 0, 0
    for key, a, b in both:
        kinds, mine, theirs = (kind_of(a), kind_of(b)), span_of(0, a), span_of(1, b)
        total += mine - theirs
        expected += allowed(a, b) - theirs
        shorter += min(mine - allowed(a, b), 0)
        if mine > allowed(a, b):
            longer.append([str(key), f"{kinds[0]} against {kinds[1]}", mine, allowed(a, b)])
        causes = []
        if b["to"] == "chain" != a["to"]:
            causes.append(chained_in_vendor(a, b))
        if a["to"] == "handler" != b["to"]:
            causes.append(("nested only in ours", nested_matched(a)))
        if a["again"] and not b["again"]:
            causes.append(("fetched again only in ours", refetch_matched(a, b)))
        if b["again"] and not a["again"]:
            causes.append(("fetched again only of the vendor", True))
        if {a["to"], b["to"]} == {"rom", "flash"}:
            causes.append(("back to flash against ROM code", mine <= theirs))
        if a["to"] == "chain" != b["to"]:
            causes.append(("chain only in ours", chained_in_ours(a, b)))
        if b["to"] == "handler" != a["to"]:
            causes.append(("nested only of the vendor", nested_in_vendor(a, b)))
        if a["to"] != b["to"] and not causes:
            causes.append((f"{kinds[0]} against {kinds[1]}", False))
        if not causes:
            continue
        row = classes.setdefault(f"exception {key[0]}: " + " and ".join(cause for cause, _ in causes),
                                 {"n": 0, "return_cycles": 0, "entry_cycles": 0})
        row["n"] += 1
        row["return_cycles"] = round(row["return_cycles"] + allowed(a, b) - theirs, 2)
        row["entry_cycles"] = round(row["entry_cycles"] + entry_cycles(a, b), 2)
        for cause, ok in causes:
            changed[f"exception {key[0]}: {cause}"] += 1
            if not ok:
                unmatched.append([str(key), cause, mine, theirs])
    return {"pairs": len(both), "unpaired": sum(map(len, alone)), "difference": round(total, 2),
            "shorter": round(shorter, 2), "expected": round(expected, 2),
            "residual": round(total - shorter - expected, 2), "longer": longer, "changed": dict(changed),
            "classes": classes, "outside_the_classes": round(
                expected - sum(row["return_cycles"] for row in classes.values()), 2),
            "unmatched": unmatched, "longer_bodies": longer_body, "exception_cycles": spent,
            "kinds": {f"exception {exc} {kind}": {"n": [side[exc, kind] for side in counts],
                                                  "spans": [sorted(values) for values in spans[exc, kind]]}
                      for exc, kind in sorted(spans)}}


def chain_rows(ours, vendor):
    cycle_ps = vendor["cycle_ps"]
    entries_v = vendor["events_all"].get(f"exception {IRQ4_EXCEPTION}", [])
    spans = {}
    for handler in vendor["log"]["handlers"]:
        if "end" in handler:
            span = handler["end"] - handler["begin"] if handler["blocks"] else handler["last"]
            spans.setdefault(handler["exc"], []).append(span / cycle_ps)
    order = {}
    for handler in ours["log"]["handlers"]:
        order.setdefault(handler["exc"], []).append(id(handler))

    def chained(run):
        times = run["events_all"].get(f"exception {IRQ4_EXCEPTION}", [])
        return [(k, entry["behind"], None if latency is None else latency / cycle_ps)
                for k, (entry, latency) in enumerate(zip(run["log"]["entries"], irq4_latencies(run)))
                if entry["behind"] is not None and times[k] <= run["end_ps"]]

    def bound(behind):
        known, at = spans.get(behind["exc"], []), order[behind["exc"]].index(id(behind))
        if not known or (behind["blocks"] and at >= len(known)):
            return -1
        return (known[at] if behind["blocks"] else max(known)) + ours["log"]["chain_cycles"]
    mine, theirs = chained(ours), chained(vendor)
    rows = [{"index": k, "after": behind["exc"], "latency": None if latency is None else round(latency, 2),
             "bound": round(bound(behind), 2),
             "late": round((ours["events_all"][f"exception {IRQ4_EXCEPTION}"][k] - entries_v[k]) / cycle_ps)
             if k < len(entries_v) else None} for k, behind, latency in mine]
    conditions = {
        "latency within the vendor's handler of the same index (behind a blocking one) or its longest returning "
        "instruction, and the chain": all(row["latency"] is not None and row["latency"] <= row["bound"] for row in rows),
        "no entry later than the vendor's": all(row["late"] is not None and row["late"] <= 0 for row in rows)}
    by = {}
    for row in rows:
        by[row["after"]] = by.get(row["after"], 0) + 1
    return {"pass": all(conditions.values()), "conditions": conditions, "after": by,
            "ours": dict(latency_summary(latency for _, _, latency in mine), n=len(mine)),
            "vendor": dict(latency_summary(latency for _, _, latency in theirs), n=len(theirs)), "entries": rows}


def async_slope_rows(ours, vendor):
    both = wfi_index_pairs(ours, vendor)
    starts = [i for _, i, _ in both], [j for _, _, j in both]
    slept_after_the_end = bool(both) and ours["events_all"]["wfi"][starts[0][-1]] > ours["end_ps"]
    marks, unsettled, last, beyond, worst = {}, [], 0, 0, {}
    for kind, k, _, a, b, base, after in slope_marks(ours, vendor, True):
        excess = slope_excess(a, b)
        if kind not in ASYNC_MARKS or max(excess.values()) <= 0:
            continue
        marks[kind] = marks.get(kind, 0) + 1
        if after == len(both):
            ended = slept_after_the_end and ours["events_all"][kind][k] > ours["end_ps"]
            last, beyond = last + (not ended), beyond + ended
            continue
        ends = [(run["counts"]["wfi"][side[after]], run["counts"]["wfi"][side[base - 1]] if base
                 else (0,) * len(COUNT_KEYS)) for run, side in zip((ours, vendor), starts)]
        settled = slope_excess(*(tuple(x - y for x, y in zip(end, start)) for end, start in ends))
        worst = {name: max(worst.get(name, value), value) for name, value in settled.items()}
        if max(settled.values()) > 0:
            unsettled.append([kind, k, list(settled.values())])
    thread = slope_rows(ours, vendor, segments=True, skip=ASYNC_MARKS, reloads=True)
    paired = {j for _, _, j in both}
    alone = [list(key[:4] + key[5:]) for key, j in wfi_marks(vendor).items()
             if j not in paired and j < len(vendor["events"].get("wfi", []))
             and j not in vendor.get("settled_wfi", ())]
    handlers = handler_slope_rows(ours, vendor)
    conditions = {
        "no slope over at any mark of the thread, at a timer reload or a sleep since the last common sleep": all(
            row["excess"] <= 0 for row in thread.values()),
        "every slope over at an asynchronous mark is gone at our next common sleep": not unsettled,
        "no slope over at an asynchronous mark after the last common sleep": not last,
        "no sleep of the vendor without a partner inside a segment": not alone, **handlers["conditions"]}
    return {"pass": all(conditions.values()), "conditions": conditions, "marks_over": marks,
            "worst_at_next_common_sleep": worst, "unsettled": unsettled, "without_next_common_sleep": last,
            "without_next_common_sleep_after_the_end": beyond,
            "thread_marks": {name: row["excess"] for name, row in thread.items()}, "vendor_sleeps_alone": alone,
            "handlers": handlers}


def slope_excess(a, b):
    return {name: sum(a[COUNT_KEYS.index(key)] - b[COUNT_KEYS.index(key)] for key in keys)
            for name, keys in SLOPES.items()}


def slope_marks(ours, vendor, segments, reloads=False):
    from bisect import bisect_left
    both = wfi_index_pairs(ours, vendor)
    starts = ([i for _, i, _ in both], [j for _, _, j in both])
    zero = (0,) * len(COUNT_KEYS)
    runs = []
    for run in (ours, vendor):
        writes = run["log"]["reloads"] if reloads else []
        runs.append(({**run["counts"], "timer reload": [write["counts"] for write in writes]},
                     {**run.get("sleeps", {}), "timer reload": [write["sleeps"] for write in writes]}))
    (counts_o, sleeps_o), (counts_v, sleeps_v) = runs
    for kind in sorted(set(counts_o) & set(counts_v)):
        mine, theirs = counts_o[kind], counts_v[kind]
        index = [(i, j) for _, i, j in both] if kind == "wfi" else [(k, k) for k in range(min(len(mine), len(theirs)))]
        for k, j in index:
            from_o, from_v, n, after = zero, zero, 0, 0
            if segments:
                after = bisect_left(starts[0], sleeps_o[kind][k])
                n = min(after, bisect_left(starts[1], sleeps_v[kind][j]))
                if n:
                    from_o, from_v = counts_o["wfi"][starts[0][n - 1]], counts_v["wfi"][starts[1][n - 1]]
            yield (kind, k, j, tuple(x - y for x, y in zip(mine[k], from_o)),
                   tuple(x - y for x, y in zip(theirs[j], from_v)), n, after)


def slope_rows(ours, vendor, segments=False, skip=(), reloads=False):
    out = {name: {"excess": 1, "over": 0} for name in SLOPES}
    seen = False
    for kind, k, _, a, b, _, _ in slope_marks(ours, vendor, segments, reloads):
        if kind in skip:
            continue
        for name, excess in slope_excess(a, b).items():
            row = out[name]
            if not seen or excess > row["excess"]:
                row.update(excess=excess, mark=kind, index=k, ours=dict(zip(COUNT_KEYS, a)),
                           vendor=dict(zip(COUNT_KEYS, b)))
            row["over"] += excess > 0
        seen = True
    return out


def stall_hits(run, names=True):
    hits = [hit for hit in run.get("stalls", []) if hit["kind"] != "other"]
    open_hits = [hit for hit in hits if hit["same"] or hit["takeable"]]
    groups = {}
    for hit in open_hits:
        place = f"{hit['pc']:#06x} {hit['insn']} {hit['address'] or 0:#x} {hit['event']}" if names else hit["kind"]
        key = place + " same" * hit["same"] + " takeable" * hit["takeable"]
        groups[key] = groups.get(key, 0) + 1
    return {"hits": len(hits), "other": len(run.get("stalls", [])) - len(hits), "open": groups}


def frames_rows(ours, vendor, wait_states):
    cycle_ps = vendor["cycle_ps"]
    exempt_until = vendor["events"].get("frame_start", [0])[0] if wait_states else 0
    rows = {}
    for kind in sorted(set(vendor["events_all"]) | set(ours["events"])):
        o, v_in = ours["events"].get(kind, []), vendor["events"].get(kind, [])
        v = vendor["events_all"].get(kind, [])
        pairs = [(k, round((a - b) / cycle_ps)) for k, (a, b) in enumerate(zip(o, v)) if b >= exempt_until]
        pointwise = pairs
        row = {"count": [len(o), len(v_in)], "count_ok": len(v_in) <= len(o) <= len(recorded(vendor, v)),
               "exempt": min(len(o), len(v)) - len(pairs)}
        if kind == f"exception {IRQ4_EXCEPTION}":
            row.update(irq4_rows(ours, vendor, pairs))
            pointwise = []
        elif kind == "wfi":
            pointwise, unpaired = wfi_pairs(ours, vendor, exempt_until)
            row.update(unpaired, count_ok=True)
        deltas = [d for _, d in pointwise]
        late = [k for k, d in pointwise if d > 0]
        row.update({"lead_range": [min(deltas, default=0), max(deltas, default=0)], "late": len(late),
                    "first_late": late[0] if late else None})
        rows[kind] = row
    return rows


ROM_KEYS = (("insns", "executed instructions"), ("wait", "summed wait"), ("w1", "summed P(W>=1)"),
            ("tail", "summed P(W>=2)"), ("w3", "summed P(W>=3)"), ("max", "longest instruction"))


def rom_items(name, ours, vendor, items):
    common = list(zip(ours["rom_frames"], vendor["rom_frames_all"]))
    checks = [(f"{region}: {what} no more than the vendor's", lambda f, r=region, k=key: f["regions"][r][k])
              for region in ROM_REGIONS for key, what in ROM_KEYS]
    checks += [(f"cycles in which exc {IRQ4_EXCEPTION} cannot be taken no more than the vendor's",
                lambda f: f["blocked"]["cycles"]),
               (f"longest stretch in which exc {IRQ4_EXCEPTION} cannot be taken no longer than the vendor's",
                lambda f: f["blocked"]["longest"])]
    over = {}
    for what, value in checks:
        bad = [k for k, (o, v) in enumerate(common) if value(o) > value(v)]
        items[f"{name}: up to every frame_start: {what}"] = bool(common) and not bad
        if bad:
            over[what] = {"frames": len(bad), "first": bad[0], "worst": max(value(common[k][0]) - value(common[k][1])
                                                                          for k in bad)}
    last = common[-1] if common else ({}, {})
    return {"frames": len(common), "ours": last[0], "vendor": last[1], "over": over}


def irq4_conditions(rows):
    irq4 = rows.get(f"exception {IRQ4_EXCEPTION}", {})
    return {
        f"exc {IRQ4_EXCEPTION} in flash code no later than the vendor's longest instruction there - 1":
            irq4.get("flash", {"over_cap": 0})["over_cap"] == 0,
        f"exc {IRQ4_EXCEPTION} with ours in ROM code: wait no longer than the vendor's longest ROM instruction - 1":
            irq4.get("rom", {"over_cap": 0})["over_cap"] == 0,
        f"exc {IRQ4_EXCEPTION} from WFI: latency no longer than the vendor's":
            irq4.get("wfi", {"latency_late": 0})["latency_late"] == 0}


def early_holds(rows):
    wfi = rows["wfi"]
    return all(row["count_ok"] and not row["late"] for row in rows.values()) and all(
        irq4_conditions(rows).values()) and not (
        wfi["unpaired_ours"] or wfi["unpaired_vendor"] or wfi["lost_over"] or wfi["lost"][0] > wfi["lost"][1])


def gate_pairs(image_path, symbols, scenarios=wait_scenarios):
    frames_prefetch(image_path, symbols)
    for corner, options in CORNERS.items():
        for scenario in scenarios():
            pair = frames_pair(image_path, symbols, scenario, corner)
            yield scenario, corner, options, pair
            for again in return_corners(corner, pair):
                yield scenario, again, options, frames_pair(image_path, symbols, scenario, again)


def quiet_items(image_path, symbols, items, info, findings):
    for scenario, corner, _, (ours, vendor, early) in gate_pairs(image_path, symbols, quiet_scenarios):
        name = f"{scenario[0]} {corner}"
        for arm, pair in (("", (ours, vendor)), ("early events: ", early)):
            if pair is None:
                continue
            findings += [f["kind"] for f in pair[0]["findings"]]
            ticks, paired = tick_paired(*pair)
            row = scanned(pair[0], paired if GATE_TICK_PAIRING and ticks["pass"] else pair[1], scenario[3])[0]
            items.update({f"{name}: {arm}ticks: {what}": ok for what, ok in ticks["conditions"].items()})
            items[f"{name}: {arm}every conversion replays the vendor's conversion times and noise"] = (
                pair[0]["misses"] == 0)
            items.update({f"{name}: {arm}main_scan: {what}": ok for what, ok in row["conditions"].items()})
            info[f"{name} {arm}".strip()] = {"main_scan": row}


def first_frames_check(image_path, symbols):
    items, info, findings = {}, {}, []
    readers = {address for _, address in loads_of(image_path, TICK_RAM)[0]}
    for scenario, corner, options, (ours, vendor, early) in gate_pairs(image_path, symbols):
        name = f"{scenario[0]} {corner}"
        findings += [f["kind"] for f in ours["findings"]]
        items[f"{name}: every conversion replays the vendor's conversion times and noise"] = ours["misses"] == 0
        ticks, paired = tick_paired(ours, vendor)
        judged = paired if GATE_TICK_PAIRING and ticks["pass"] else vendor
        scan, ours, judged = scanned(ours, judged, scenario[3])
        paired = dict(paired, settled_wfi=judged.get("settled_wfi", ()))
        rows = frames_rows(ours, judged, options["flash_fetch_ws"])
        info[name] = {"events": rows, "marks": insn_items(name, ours, judged, items)}
        items[f"{name}: TICK read in our flash code only by the loads the static scan knows"] = all(
            use["by"] in readers for use in ours["log"]["tick_uses"] if not (use["write"] or use["rom"]))
        reports = {"ticks": (GATE_TICK_PAIRING, ticks), "returns": (GATE_RETURN_CLASS, return_rows(ours, paired)),
                   "tail_chains": (GATE_CHAIN_BOUND, chain_rows(ours, paired))}
        if scan is not None:
            reports["main_scan"] = (GATE_MAIN_SCAN, scan)
        info[name]["return_counts"] = {"ours": ours["return_counts"], "vendor": vendor["return_counts"]}
        if corner != BASE_CORNER:
            info[name]["blocked"] = rom_items(name, ours, judged, items)
        if options["flash_ws_model"] != "uniform":
            info[name]["slope"] = slope_rows(ours, paired, reloads=GATE_ASYNC_SLOPES)
            info[name]["slope_segments"] = slope_rows(ours, paired, segments=True,
                                                      skip=ASYNC_MARKS if GATE_ASYNC_SLOPES else (),
                                                      reloads=GATE_ASYNC_SLOPES)
            reports["asynchronous_slopes"] = (GATE_ASYNC_SLOPES and options["flash_ws_model"] == "word",
                                              async_slope_rows(ours, paired))
            info[name]["stalls"] = {"ours": stall_hits(ours), "vendor": stall_hits(vendor, names=False)}
            if early:
                findings += [f["kind"] for f in early[0]["findings"]]
                again, against = tick_paired(*early)
                unticked = against if GATE_TICK_PAIRING and again["pass"] else early[1]
                if GATE_TICK_PAIRING:
                    items.update({f"{name}: with every event inside a flash fetch stall taken before the instruction: "
                                  f"ticks: {what}": ok for what, ok in again["conditions"].items()})
                scan, mine, theirs = scanned(early[0], unticked, scenario[3])
                info[name]["stalls"]["early"] = frames_rows(mine, theirs, options["flash_fetch_ws"])
                if scan is not None and GATE_MAIN_SCAN:
                    info[name]["stalls"]["early_main_scan"] = scan
                    items.update({f"{name}: with every event inside a flash fetch stall taken before the instruction: "
                                  f"{what}": ok for what, ok in scan["conditions"].items()})
                items[f"{name}: with every event inside a flash fetch stall taken before the instruction: no mark "
                      f"late, no exc {IRQ4_EXCEPTION} over its cap, no WFI unpaired, no lost wake-up over the "
                      f"vendor's"] = early[0]["misses"] == 0 and (
                    early_holds(info[name]["stalls"]["early"]))
                if GATE_RETURN_CLASS:
                    info[name]["stalls"]["early_returns"] = return_rows(early[0], against)
                    items.update({f"{name}: with every event inside a flash fetch stall taken before the instruction: "
                                  f"{what}": ok
                                  for what, ok in info[name]["stalls"]["early_returns"]["conditions"].items()})
            info[name]["polling"] = {"ours": ours["poll_counts"], "vendor": vendor["poll_counts"]}
        if options["flash_ws_model"] == "word":
            known = ticks["pass"] or not ticks["extra"]
            items.update({f"{name}: {what} up to every mark no more than the vendor's": known and row["excess"] <= 0
                          for what, row in info[name]["slope"].items()})
            items.update({f"{name}: {what} since the last common sleep up to every mark no more than the vendor's":
                          known and row["excess"] <= 0 for what, row in info[name]["slope_segments"].items()})
        info[name]["reports"] = {what: row for what, (_, row) in reports.items()}
        items.update({f"{name}: {what}: {condition}": ok for what, (gates, row) in reports.items() if gates
                      for condition, ok in row["conditions"].items()})
        items[f"{name}: at least {FIRST_FRAMES_MIN} frames"] = (
            len(ours["events"].get("frame_start", [])) >= FIRST_FRAMES_MIN)
        items[f"{name}: frame_start, publish, every IRQ entry and arrival and INT edge as often as the "
              f"vendor's"] = all(r["count_ok"] for r in rows.values())
        items[f"{name}: every WFI pairs with one of the vendor's after the same interrupts"] = not (
            rows["wfi"]["unpaired_ours"] or rows["wfi"]["unpaired_vendor"])
        items[f"{name}: no lost wake-up in a wait where the vendor has none"] = not rows["wfi"]["lost_over"]
        items[f"{name}: no more lost wake-ups than the vendor's"] = (
            rows["wfi"]["lost"][0] <= rows["wfi"]["lost"][1])
        items[f"{name}: none of them nor a paired WFI later than the vendor's (exc {IRQ4_EXCEPTION} in flash code: the cap)"] = all(
            r["late"] == 0 for r in rows.values())
        items.update({f"{name}: {what}": ok for what, ok in irq4_conditions(rows).items()})
    if GATE_MAIN_SCAN:
        quiet_items(image_path, symbols, items, info, findings)
    items["no findings"] = not findings
    return {"name": STEP0_FRAMES_CHECK, "pass": all(items.values()), "items": items, "take_point": "instr",
            "first_frames": info, "findings": findings[:10]}


def reset_handler_instructions(image_path, symbols):
    import capstone
    image = image_path.read_bytes()
    cs = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_THUMB | capstone.CS_MODE_MCLASS)
    out = []
    for ins in cs.disasm(image[symbols["reset_handler"]:], symbols["reset_handler"]):
        out.append(ins.address)
        if ins.mnemonic == "bl":
            return out
    return out


def inject_run(image_path, policy, seed, target, kind):
    _, _, _, system = sim_imports()
    sim = system.vendor_system(str(image_path), ram_policy=policy, ram_seed=seed, take_point="instr")
    trace = StartupTrace(sim)
    chip = sim.chip
    state = {"injected": False}

    def inject(address):
        if state["injected"] or address != target or len(trace.segments) != 1:
            return
        state["injected"] = True
        if kind == "HardFault":
            chip.stop_req = ("fault", address, INJECTED_FAULT)
            chip.mu.emu_stop()
        else:
            chip.request_reset(kind)

    chip.insn_listeners.append(inject)
    sim.run_ms(INJECT_RUN_MS)
    return state["injected"], trace.segments, [c for _, c in chip.resets], chip.findings


def inject_check(image_path, symbols):
    clean, _ = startup_run(image_path, "zero", 1, resets=())
    expected_points, expected_image = clean[0]["points"], startup_regions(clean[0]["image"])
    targets = reset_handler_instructions(image_path, symbols)
    failed = []
    runs = 0
    for policy, seed in INJECT_POLICIES:
        for kind in INJECT_KINDS:
            for target in targets:
                runs += 1
                injected, segments, resets, findings = inject_run(image_path, policy, seed, target, kind)
                allowed = [f for f in findings if not (kind == "HardFault" and INJECTED_FAULT in f.get("detail", ""))]
                after = segments[1] if len(segments) == 2 else None
                ok = (injected and resets == [INJECT_RESET[kind]] and after is not None and not allowed
                      and len(findings) - len(allowed) == (kind == "HardFault")
                      and after["points"] == expected_points and startup_regions(after["image"] or b"") == expected_image
                      and not after["read_before_write"] and after["exceptions"] == 0)
                if not ok:
                    failed.append([policy, seed, kind, hex(target), resets, [f["kind"] for f in findings][:4]])
    items = {f"reset_handler instructions before the first call: {len(targets)}": len(targets) > 0,
             f"{runs} injections: the next start-up reaches frame_start at the same cycles with the same RAM image":
                 not failed}
    return {"name": STEP0_INJECT_CHECK, "pass": all(items.values()), "items": items,
            "injected_instructions": len(targets), "injection_failures": failed[:20]}


def step0_checks(image_path):
    checks = []
    for policy in RAM_POLICIES:
        checks.append(scenario_check(image_path, "idle", policy, {"reset line"}))
        checks.append(scenario_check(image_path, "i2c", policy, {"reset line", "watchdog"}))
    checks.append(probe_check(image_path))
    checks.append(record_check(image_path))
    symbols, _ = step_inputs(image_path)
    checks.append(startup_check(image_path, symbols))
    checks.append(first_frames_check(image_path, symbols))
    checks.append(wait_check(image_path, symbols))
    checks.append(inject_check(image_path, symbols))
    return checks


def map_symbols(map_path):
    out = {}
    for line in map_path.read_text().splitlines():
        m = re.fullmatch(r"\s+0x([0-9a-f]+) (\w+)(?: \(thumb\))?", line)
        if m:
            out[m.group(2)] = int(m.group(1), 16)
    return out


def rom_address(name):
    sys.path.insert(0, str(HERE))
    import rom
    return rom.BY_SYMBOL["rom_" + name].address


def rom_veneers(names=FRAME_ENTRIES):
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
        chip.add_call_watch(rom_address("irq3_line_done"), Window(self.on_irq3_rom, lambda c, tok: None))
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
    publish = []
    sim.chip.add_call_watch(symbols["publish"], Window(lambda c: c.now(), lambda c, t0: publish.append((t0, c.now()))))
    sim.host.start("prox", proximity_host)
    sim.run_ms(PROX_RUN_MS)
    enable_ps = PROX_ENABLE_MS * MS_PS
    after = [(s[0], s[1]) for s in probe.after_proximity if s[0] > enable_ps]
    changes = [after[k][0] for k in range(1, len(after))
               if {after[k - 1][1], after[k][1]} == {0x80, 0x81}]
    edges = [(t, level) for t, level in sim.int_edges if t > enable_ps]
    all_pulses = [(lo, hi) for (lo, l0), (hi, l1) in zip(edges[0::2], edges[1::2]) if l0 == 0 and l1 == 1]
    reports = [(lo, hi) for lo, hi in all_pulses if inside(publish, lo)]
    pulses = [pulse for pulse in all_pulses if pulse not in reports]
    widths = [round((hi - lo) / 1e9, 3) for lo, hi in pulses]
    reads = [line[-1] for line in sim.host.lines if line[0] == "X"]
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    items = {
        "first change from the host value 1 to 0x80 without a pulse": bool(after) and after[0][1] == 0x80,
        "near (0x81) while the finger hovers, far (0x80) after the 20-frame hold": "81" in reads and reads[-1] == "80"
                                                                                   and after[-1][1] == 0x80,
        "one INT low pulse per 0x80/0x81 change (touch reports of publish, step 5, set apart)":
            len(pulses) == len(changes) >= 2 and len(edges) == 2 * len(all_pulses),
        f"pulse width {PROX_PULSE_MS[0]}-{PROX_PULSE_MS[1]} ms (delay(40))": bool(widths) and all(
            PROX_PULSE_MS[0] <= w <= PROX_PULSE_MS[1] for w in widths),
        "each pulse inside the proximity call that changed the state": all(
            any(lo < r and r - lo < 2 * MS_PS for r in probe.returns["proximity"]) for lo, _ in pulses),
        "no finding, fault or unexpected reset": not sim.chip.findings and not resets,
    }
    return {"name": STEP2_PROXIMITY_CHECK, "pass": all(items.values()), "items": items,
            "d04b_reads": reads, "state_changes_ms": [round(t / 1e9, 3) for t in changes],
            "pulses_ms": [[round(lo / 1e9, 3), w] for (lo, _), w in zip(pulses, widths)],
            "report_pulses": len(reports),
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def asm_harness():
    for path in (HERE / "tests", SIM):
        if str(path) not in sys.path:
            sys.path.insert(0, str(path))
    import system
    import test_asm
    return test_asm, system.IMAGES["vendor"]


class PathTrace:
    def __init__(self, image, symbols, entries):
        from unicorn import UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE
        harness, _ = asm_harness()
        self.target = harness.Target(image, dict(symbols, **entries))
        self.events = []
        self.ack = None
        self.reads0 = 0
        mu = self.target.chip.mu
        mu.hook_add(UC_HOOK_MEM_READ, lambda uc, a, address, size, value, u: self.access(uc, "r", address, size, None))
        mu.hook_add(UC_HOOK_MEM_WRITE, lambda uc, a, address, size, value, u: self.access(uc, "w", address, size, value))
        for stub, name in self.target.stubs.items():
            mu.hook_add(UC_HOOK_CODE, lambda uc, address, size, u, name=name: self.events.append(
                (self.target.chip.now(), "call", name, 0,
                 uc.reg_read(self.target.arm.UC_ARM_REG_R0) if name in PATH_ARGUMENT_CALLS else None)),
                begin=stub, end=stub)

    def access(self, uc, kind, address, size, value):
        if STACK_BOTTOM <= address < STACK_TOP or VENDOR_CFG_POINTER <= address < VENDOR_CFG_POINTER + 4:
            return
        if not (PATH_RAM[0] <= address < PATH_RAM[1] or PATH_IO[0] <= address < PATH_IO[1]):
            return
        if kind == "r" and address == REPORT_RAM and self.ack is not None:
            self.reads0 += 1
            if self.reads0 == self.ack:
                uc.mem_write(REPORT_RAM, bytes([ACK]))
        masked = None if value is None else value & (1 << 8 * size) - 1
        self.events.append((self.target.chip.now(), kind, address, size, masked))

    def run(self, name, setup, ack=None):
        t = self.target
        setup(t)
        t.put(VENDOR_CFG_POINTER, struct.pack("<I", t.cfg))
        self.events, self.reads0, self.ack = [], 0, ack
        start = t.chip.now()
        out = t.call(name)
        cps = t.chip.cycle_ps
        return tuple((round((w - start) / cps), k, a, n, v) for w, k, a, n, v in self.events), out["cycles"]


def paths_compare(image, symbols, name, vendor_entry, runs):
    harness, vendor_path = asm_harness()
    ours = PathTrace(image, symbols, {})
    vendor = PathTrace(vendor_path.read_bytes(), symbols, {name: vendor_entry})
    differing, shapes, first = 0, set(), None
    for setup, ack in runs:
        o = ours.run(name, setup, ack)
        v = vendor.run(name, setup, ack)
        shapes.add(tuple(e[1:3] for e in v[0] if e[1] != "r" or e[2] != REPORT_RAM))
        if o != v:
            differing += 1
            if first is None:
                first = {"ours": [o[1], [list(e[:3]) for e in o[0]][:40]],
                         "vendor": [v[1], [list(e[:3]) for e in v[0]][:40]]}
    return differing, len(shapes), first


def proximity_paths_check(image_path, symbols):
    harness, _ = asm_harness()
    image = Path(image_path).read_bytes()
    cases = harness.proximity_cases()
    runs = [(lambda t, c=c: harness.proximity_setup(t, c), None) for c in cases]
    differing, shapes, first = paths_compare(image, symbols, "proximity", VENDOR_PROXIMITY, runs)
    items = {f"{len(runs)} proximity runs (host-test cases and random node maps)": len(runs) > 400,
             f"every run equal to the vendor's ({shapes} distinct vendor access sequences)": differing == 0}
    return {"name": STEP2_PROXIMITY_PATHS_CHECK, "pass": all(items.values()), "items": items,
            "differing_runs": differing, "first_difference": first}


def i2c_paths_check(image_path, symbols):
    harness, _ = asm_harness()
    image = Path(image_path).read_bytes()
    runs = [(lambda t, c=c: harness.i2c_setup(t, c), None) for c in harness.i2c_cases()]
    differing, shapes, first = paths_compare(image, symbols, "irq4_i2c", VENDOR_IRQ4, runs)
    items = {f"{len(runs)} irq4_i2c runs (polled flag, every event kind, byte counts, indexes, windows and decoded "
             f"registers)": len(runs) > 4200,
             f"every run equal to the vendor's ({shapes} distinct vendor access sequences)": differing == 0}
    return {"name": STEP1_I2C_PATHS_CHECK, "pass": all(items.values()), "items": items,
            "differing_runs": differing, "first_difference": first}


def publish_paths_check(image_path, symbols):
    harness, _ = asm_harness()
    image = Path(image_path).read_bytes()
    runs, long_done = [], set()
    for c in harness.publish_cases():
        setup = (lambda t, c=c: harness.publish_setup(t, c))
        runs.append((setup, None))
        if harness.publish_waits(c) and c["report0"] == ACK:
            waiting = (lambda t, c=c: harness.publish_setup(t, dict(c, report0=PATH_NOT_ACK)))
            path = (c["mode"] != 0, c["touches"] != 0, c["palm"] != 0)
            acks = PATH_ACKS + (PATH_LONG_ACKS if path not in long_done else ())
            long_done.add(path)
            runs += [(waiting, ack) for ack in acks]
    differing, shapes, first = paths_compare(image, symbols, "publish", VENDOR_PUBLISH, runs)
    items = {f"{len(runs)} publish runs (host-test cases, acknowledge after 1, 2, 7 reads, after 37499 and 37500 "
             f"reads and never)": len(runs) > 2060,
             f"every run equal to the vendor's ({shapes} distinct vendor access sequences)": differing == 0}
    return {"name": STEP5_PUBLISH_PATHS_CHECK, "pass": all(items.values()), "items": items,
            "differing_runs": differing, "first_difference": first}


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
    checks.append(proximity_paths_check(image_path, symbols))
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
            "callback slot 0x20000abc = cb_edge (all five slots as reset_handler stores them)":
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
    import build
    import link
    import rom
    import stack
    work = image_path.parent
    linked = link.link_object((work / "app.o").read_bytes(), rom.symbols())
    frames = stack.naked_frames(stack.parse_su((work / "app.su").read_text()),
                                [source.read_text() for source in build.modules()])
    graph = stack.Graph(frames, linked.functions, linked.calls)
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
        return chip.now(), self.ram(TOUCH_COUNT), self.ram(REPORT_SENT), self.ram(RECAL_MARK)

    def publish_return(self, chip, token):
        t0, touches, sent, recal = token
        released = MARKER in (sent, recal) and self.ram(REPORT_SENT) == 0 and self.ram(RECAL_MARK) == 0
        self.publish_windows.append((t0, chip.now(), touches, released, MARKER in (sent, recal)))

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
        return [round(w[1] / 1e9, 3) for w in self.publish_windows if w[2] and w[3]]

    def touched_with_marker(self):
        return sum(1 for w in self.publish_windows if w[2] and w[4])

    def step4_items(self, touched, release_required=True):
        items = {
            "tracker ROM entries (trk_cost, trk_assign, trk_update, smooth) called only inside tracker":
                not self.rom_outside,
            "slot records plausible after every tracker (ids, flags, states, touch_count, reported positions "
            "inside 0..cfg16(0xa0/0xa2))": not self.slot_problems(),
        }
        name = ("no publish with touch_count != 0 clears a 0x55 marker (0x20000064 or 0x20000065) it found at entry, "
                "so none sends a release report")
        if touched:
            items[name + "; checked on at least one such publish"] = (not self.release_while_touched()
                                                                     and self.touched_with_marker() > 0)
        else:
            items[name] = not self.release_while_touched()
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
                "touched_publishes_with_marker": self.touched_with_marker(),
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


def expected_report(slots_raw, slot_count, swap, key_state, diag):
    points = []
    for s in range(slot_count):
        rec = slots_raw[s * SLOT_BYTES:(s + 1) * SLOT_BYTES]
        if rec[2] != 1:
            continue
        x, y = struct.unpack_from("<HH", rec, 0x0E)
        if swap:
            x, y = y, x
        points.append([((rec[0] << 4) | (rec[1] << 1)) & 0xFF, (x >> 4) & 0xFF, (y >> 4) & 0xFF,
                       ((x & 0xF) << 4) | (y & 0xF), rec[SLOT_AMP]])
    if not points:
        return None
    out = points[0] + [len(points) | (key_state & 0x80), ACK]
    for point in points[1:]:
        out += point
    if len(points) > 1:
        out.append(ACK)
    return bytes(out + list(diag))


def inside(windows, t):
    return next((w for w in windows if w[0] <= t <= w[1]), None)


def ack_wait_end(image, start):
    sys.path.insert(0, str(HERE))
    import capstone
    import isa
    chip = isa.sim_chip()
    cs = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_THUMB | capstone.CS_MODE_MCLASS)
    for ins in cs.disasm(image[start:FLASH_CODE_END], start):
        if ins.mnemonic in chip.CONDITIONAL and isa.branch_target(ins) <= ins.address:
            return ins.address + ins.size
    raise ValueError(f"ack_wait at {start:#06x}: no loop")


class Step5Probe(Step4Probe):
    def __init__(self, sim, symbols, image):
        super().__init__(sim, symbols, image)
        self.swap = image[CFG_SWAP_XY] == 1
        self.slot_count = image[CFG_SLOTS]
        self.publishes = []
        self.builds = []
        self.waits = []
        self.delays = []
        self.open_publish = None
        self.wait_start = None
        self.chip.add_call_watch(symbols["ack_wait"], Window(self.wait_entry, None))
        self.chip.add_call_watch(ack_wait_end(image, symbols["ack_wait"]), Window(self.wait_exit, None))
        self.chip.add_call_watch(rom_veneers(("report_build",))["report_build"],
                                 Window(self.build_entry, self.build_return))
        self.chip.add_call_watch(DELAY_ENTRY, Window(lambda c: self.delays.append((c.now(), c.reg("r0"))) and None,
                                                     lambda c, tok: None))

    def publish_entry(self, chip):
        token = super().publish_entry(chip)
        self.open_publish = {"t0": token[0], "touches": token[1], "sent_in": token[2], "recal_in": token[3],
                             "mode": self.ram(MODE_BYTE), "palm": self.ram(PALM_HOLDOFF),
                             "quiet": self.ram(QUIET_FRAMES),
                             "gesture": self.ram(0x20000A71), "builds_before": len(self.builds),
                             "waits_before": len(self.waits)}
        return token, self.open_publish

    def publish_return(self, chip, token):
        base, record = token
        super().publish_return(chip, base)
        record.update({"t1": chip.now(), "sent": self.ram(REPORT_SENT), "recal": self.ram(RECAL_MARK),
                       "report": bytes(chip.read_ram(REPORT_RAM, REPORT_READ)), "int": self.sim.gpio.int_level,
                       "built": len(self.builds) > record["builds_before"],
                       "waited": len(self.waits) > record["waits_before"],
                       "released": self.publish_windows[-1][3]})
        self.publishes.append(record)
        self.open_publish = None

    def wait_entry(self, chip):
        self.wait_start = chip.now()

    def wait_exit(self, chip):
        if self.wait_start is not None:
            self.waits.append((self.wait_start, chip.now(), chip.read_ram(REPORT_RAM, 1)[0]))
            self.wait_start = None

    def build_entry(self, chip):
        diag = [chip.read_ram(a, 1)[0] for a in DIAG_BYTES]
        current = self.open_publish
        own = self.waits[current["waits_before"]:] if current else []
        wait_end = own[-1][1] if own and own[-1][0] >= current["t0"] else None
        return (chip.now(), self.ram(I2C_BASE, 4), bytes(chip.read_ram(SLOT_RECORDS, SLOTS * SLOT_BYTES)),
                self.ram(KEY_STATE), diag, wait_end)

    def build_return(self, chip, token):
        t0, base, slots_raw, key_state, diag, wait_end = token
        report = bytes(chip.read_ram(REPORT_RAM, REPORT_READ))
        expected = expected_report(slots_raw, self.slot_count, self.swap, key_state, diag)
        self.builds.append({"t0": t0, "t1": chip.now(), "base": base, "wait_end": wait_end,
                            "decoded": expected is not None and report[:len(expected)] == expected,
                            "points": None if expected is None else (len(expected) - 4 - (len(expected) > 11)) // 5})

    def host_reads(self):
        return [(line[1] * 1000, bytes.fromhex(line[-1])) for line in self.sim.host.lines if line[0] == "D"]

    def acks(self):
        return [(tr["t0"], tr["t1"]) for tr in self.sim.host.transactions
                if tr["ok"] and tr["messages"] and tr["messages"][0] == ("w", ACK_COMMAND)]

    def mode0(self):
        return [p for p in self.publishes if p["mode"] == 0]

    def wanted(self, p):
        return p["touches"] != 0 and p["gesture"] == 0

    def driver_listening(self):
        lines = self.sim.host.lines
        start = next((k for k, line in enumerate(lines) if line[:2] == ("I", "irq_requested")), None)
        if start is None:
            return None
        return next((line[1] * 1000 for line in lines[start:] if line[0] == "F"), None)

    def read_problems(self):
        falls = [t for t, level in self.sim.int_edges if level == 0]
        reads = self.host_reads()
        acks = self.acks()
        windows = [(p["t0"], p["t1"], p) for p in self.publishes]
        listening = self.driver_listening()
        end = self.chip.now() - READ_MARGIN_MS * MS_PS
        problems, checked, after_ack = [], 0, []
        for k, fall in enumerate(falls):
            window = inside(windows, fall)
            if window is None:
                continue
            following = falls[k + 1] if k + 1 < len(falls) else None
            read = next((r for r in reads if r[0] > fall and (following is None or r[0] < following)), None)
            if read is None:
                next_window = None if following is None else inside(windows, following)
                overwritten = next_window is not None and not next_window[2]["waited"]
                if listening is not None and listening <= fall <= end and not overwritten:
                    problems.append((round(fall / 1e9, 3), "not read", window[2]["report"][:8].hex()))
                continue
            checked += 1
            expected = window[2]["report"]
            if any(fall < t0 < read[0] for t0, _ in acks):
                after_ack.append(round(fall / 1e9, 3))
                expected = bytes([ACK]) + expected[1:]
            if read[1] != expected:
                problems.append((round(fall / 1e9, 3), read[1][:8].hex(), expected[:8].hex()))
        return checked, problems, after_ack

    def int_problems(self):
        edges = list(self.sim.int_edges)
        starts = sorted(t for t, n in self.calls if n == "frame_start")
        noise = self.returns["noise_stat_cm"]
        prox_entries = [t for t, n in self.calls if n == "proximity"]
        prox = list(zip(prox_entries, self.returns["proximity"]))
        publish = [(p["t0"], p["t1"], p) for p in self.publishes]
        problems, kinds, widths = [], {"report": 0, "release": 0, "palm": 0, "proximity": 0}, []
        for k, (t, level) in enumerate(edges):
            if level != (0 if k % 2 == 0 else 1):
                problems.append(f"edge {k} at {t / 1e9:.3f} ms does not alternate")
        for k in range(0, len(edges), 2):
            fall = edges[k][0]
            rise = edges[k + 1][0] if k + 1 < len(edges) else None
            pub = inside(publish, fall)
            if pub and rise is not None and rise <= pub[1]:
                units = [u for t, u in self.delays if fall < t < rise]
                widths.append(round((rise - fall) / 1e9, 3))
                if units != [PALM_PULSE_UNITS] or pub[2]["palm"] not in PALM_REPORT_HOLDOFF:
                    problems.append(f"pulse at {fall / 1e9:.3f} ms in publish: delay {units}, palm {pub[2]['palm']}")
                kinds["palm"] += 1
                continue
            win = inside(prox, fall)
            if win and rise is not None and rise <= win[1]:
                units = [u for t, u in self.delays if fall < t < rise]
                if units != [PROX_PULSE_UNITS]:
                    problems.append(f"proximity pulse at {fall / 1e9:.3f} ms: delay {units}")
                kinds["proximity"] += 1
                continue
            if pub is None:
                problems.append(f"INT low at {fall / 1e9:.3f} ms outside publish and proximity")
                continue
            kinds["release" if pub[2]["released"] else "report"] += 1
            if not pub[2]["released"] and not pub[2]["built"]:
                problems.append(f"INT low at {fall / 1e9:.3f} ms from a publish that built nothing")
            if pub[2]["built"] and fall < self.builds[pub[2]["builds_before"]]["t1"]:
                problems.append(f"INT low at {fall / 1e9:.3f} ms before report_build returned")
            if rise is None:
                continue
            between = [s for s in starts if fall < s < rise]
            if len(between) != 1:
                problems.append(f"INT low {fall / 1e9:.3f}-{rise / 1e9:.3f} ms spans {len(between)} frame starts")
            elif not any(between[0] < r <= rise for r in noise):
                problems.append(f"INT high at {rise / 1e9:.3f} ms before noise_stat_cm of its frame")
        return problems, kinds, widths

    def palm_problems(self):
        problems, seen = [], set()
        for p in self.mode0():
            if not self.wanted(p) or p["palm"] == 0:
                continue
            seen.add(p["palm"])
            pulses = [u for t, u in self.delays if p["t0"] < t < p["t1"] and u == PALM_PULSE_UNITS]
            edges = [e for e in self.sim.int_edges if p["t0"] <= e[0] <= p["t1"]]
            if p["palm"] in PALM_REPORT_HOLDOFF:
                ok = (p["report"][:7] == bytes([ACK, 0, 0, 0, 0, 0, ACK]) and len(pulses) == 1 and not p["built"]
                      and not p["waited"] and [level for _, level in edges] == [0, 1])
            else:
                ok = not pulses and not edges and not p["built"] and not p["waited"]
            if not ok:
                problems.append((round(p["t0"] / 1e9, 3), p["palm"]))
        return problems, sorted(seen)

    def release_problems(self):
        pubs = self.mode0()
        rule = [(round(p["t0"] / 1e9, 3), p["quiet"]) for p in pubs if not self.wanted(p) and p["released"] != (
            p["recal_in"] == MARKER or (p["sent_in"] == MARKER and p["quiet"] == QUIET_RELEASE))]
        lifts, problems = [], []
        for k in range(1, len(pubs)):
            if not (pubs[k - 1]["touches"] and not pubs[k]["touches"]):
                continue
            later = pubs[k:]
            nxt = next((j for j, p in enumerate(later) if p["touches"]), len(later))
            released = next((j for j, p in enumerate(later[:nxt]) if p["released"]), None)
            lifts.append(released)
            if released is None and nxt < len(later) and any(p["quiet"] == QUIET_RELEASE for p in later[:nxt]):
                problems.append(("no release before the next touch", round(pubs[k]["t0"] / 1e9, 3)))
        touched = [k for k, p in enumerate(pubs) if p["touches"]]
        tail = pubs[touched[-1] + 1:] if touched else []
        stuck = bool(tail) and tail[-1]["sent"] == MARKER and any(p["quiet"] == QUIET_RELEASE for p in tail)
        return lifts, rule + problems, stuck

    def first_marker_problems(self):
        wanted = [p for p in self.mode0() if self.wanted(p)]
        return [round(p["t0"] / 1e9, 3) for p in wanted if p["sent"] != MARKER]

    def step5_items(self, touched, driver=True):
        int_problems, kinds, widths = self.int_problems()
        checked, read_bad, after_ack = self.read_problems()
        lifts, release_bad, stuck = self.release_problems()
        palm_bad, palm_seen = self.palm_problems()
        built0 = [p for p in self.mode0() if p["built"]]
        items = {
            "0x20000064 = 0x55 after every mode-0 publish with touch_count != 0, from the first one on":
                not self.first_marker_problems(),
            "report_build only inside a publish, after an acknowledge wait of that same publish, with 0x20000aec = "
            "0x20000010":
                all(b["base"] == REPORT_RAM and b["wait_end"] is not None and b["wait_end"] <= b["t0"]
                    for b in self.builds),
            "every built report decodes (touch-firmware.md 8.4) to the slots reported at that publish":
                all(b["decoded"] for b in self.builds),
            "INT low at the end of every mode-0 publish that built a report": all(p["int"] == 0 for p in built0),
            "INT edges: report or release low from publish until after noise_stat_cm of the next frame; palm "
            "pulse delay(100) and proximity pulse delay(40) inside their calls": not int_problems,
            "palm hold-off (mode 0): empty report and one INT pulse at 59 and 1 only, nothing at other non-zero "
            "values": not palm_bad,
        }
        if driver:
            items["the host reads every report as published (first read after each INT low from publish; byte 0 "
                  "0xAB when the driver acknowledged an earlier read in between)"] = (
                not read_bad and checked > 0)
            items["every acknowledge wait ends on 0xAB at report byte 0, none times out"] = all(
                w[2] == ACK for w in self.waits)
        if touched:
            items["reports built while touched"] = bool(self.builds)
            items["release report exactly at the mode-0 publishes without a report wanted where 0x20000065 = 0x55, or "
                  "0x20000064 = 0x55 and quiet_frames = 6; after each lift before the next touch once quiet_frames "
                  "reaches 6; none stuck at the end"] = not release_bad and not stuck and any(
                      r is not None for r in lifts)
        info = {"reports_built": len(self.builds), "int_kinds": kinds, "palm_pulse_ms": widths[:6],
                "int_problems": int_problems[:5], "reads_checked": checked, "read_problems": read_bad[:5],
                "reads_after_an_ack_ms": after_ack[:5],
                "lifts": len(lifts), "release_after_publishes": lifts[:10], "release_problems": release_bad[:5],
                "palm_values_seen": palm_seen,
                "palm_problems": palm_bad[:5], "waits": len(self.waits),
                "waits_spun": sum(1 for w in self.waits if w[1] - w[0] > 50 * self.chip.cycle_ps),
                "wait_max_ms": round(max((w[1] - w[0] for w in self.waits), default=0) / 1e9, 4),
                "marker_problems_ms": self.first_marker_problems()[:5]}
        return items, info

    def first_report_ms(self, after_ms):
        falls = [t for t, level in self.sim.int_edges if level == 0 and t > after_ms * MS_PS]
        built = [(p["t0"], p["t1"]) for p in self.publishes if p["built"]]
        first = next((t for t in falls if inside(built, t)), None)
        return None if first is None else round(first / 1e9, 3)

    def release_after_ms(self, after_ms):
        falls = [t for t, level in self.sim.int_edges if level == 0 and t > after_ms * MS_PS]
        released = [(p["t0"], p["t1"]) for p in self.publishes if p["released"]]
        first = next((t for t in falls if inside(released, t)), None)
        return None if first is None else round(first / 1e9, 3)


def step5_result(name, sim, probe, items, info, resets):
    items["no finding, fault or unexpected reset"] = not sim.chip.findings and not resets
    return {"name": name, "pass": all(items.values()), "items": items, "frames": sim.timer.reload_count,
            "findings": [f["kind"] for f in sim.chip.findings[:10]], "unexpected_resets": resets[:5],
            "mean_period_ms": probe.periods()[1], **info}


def step5_scenario(image_path, symbols, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    probe = Step5Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets if cause != "reset line"]
    wrong_order, frame_count = probe.order_problems(STEP4_ORDER)
    touched = name != "idle"
    items = {"frame steps in vendor order (frame_start .. tracker, gesture_post, publish), every frame":
                 not wrong_order and frame_count > 2,
             **probe.step3_items(), **probe.step4_items(touched, name != "recal")}
    step5_items, info = probe.step5_items(touched)
    items.update(step5_items)
    if name in STEP1_SCENARIOS:
        step1_items, _ = probe.evaluate()
        for key in ("frame steps in vendor order (frame_start .. ref_minus_raw), every frame",
                    "callback slots 0x20000ab4-0x20000ac4",
                    "INT: low with the release report, high after ref_minus_raw of the next frame"):
            del step1_items[key]
        items.update(step1_items)
    info.update({"int_edges_ms": [[round(t / 1e9, 3), level] for t, level in sim.int_edges[:6]],
                 "int_edge_count": len(sim.int_edges), "frame_order_problems": wrong_order[:5],
                 "touch_count_max": probe.step4_info()["touch_count_max"],
                 "host_content_digest": sim.host_digest(False)})
    return step5_result(f"step5 {name} ram={ram_policy}", sim, probe, items, info, resets)


def touch5_check(image_path, symbols, budget, place):
    label, row, col, _ = place
    bounds = {name: static_depth(image_path, "rom_" + name) for name in STEP5_STACK_ENTRIES}
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    from host import mainline_driver
    panel = AffinePanel(seed=1, fingers=[Finger(TOUCH_MS[0], TOUCH_MS[1], row, col, TOUCH_AMPLITUDE)])
    sim = system.vendor_system(str(image_path), panel=panel, take_point="instr")
    probe = Step5Probe(sim, symbols, image_path.read_bytes())
    stack = StackProbe(sim, STEP5_STACK_ENTRIES)
    sim.host.start("driver", mainline_driver)
    sim.run_ms(TOUCH_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    wrong_order, frame_count = probe.order_problems(STEP4_ORDER)
    track = single_track(probe, (TOUCH_MS[0] * MS_PS, TOUCH_MS[1] * MS_PS))
    high_water = STACK_TOP - stack.lowest
    items = {
        "frame steps in vendor order, every frame": not wrong_order and frame_count > 2,
        **probe.step3_items(), **probe.step4_items(True),
        "lift as algorithms 12.5: two silent frames, pressed (flags 3), released (flags 0), then nothing":
            track["lift_as_documented"] and track["end_free"],
    }
    step5_items, info = probe.step5_items(True)
    items.update(step5_items)
    items[f"high-water within the static peak {budget}"] = high_water <= budget
    items["depth below rom_detect, the tracker ROM entries, report_build and delay within their static bounds "
          "(rom.py bound plus our callbacks); report_build reached"] = (
        all(stack.depth[n] is None or stack.depth[n] <= bounds[n] for n in bounds)
        and stack.depth["report_build"] is not None)
    info.update({"high_water": high_water, "depth": stack.depth, "static_bounds": bounds,
                 "first_report_int_ms": probe.first_report_ms(TOUCH_MS[0]),
                 "release_int_ms": probe.release_after_ms(TOUCH_MS[1])})
    return step5_result(f"step5 touch {label}", sim, probe, items, info, resets)


def fingers_panel(spec):
    from frontend import AffinePanel, Finger
    return AffinePanel(seed=1, fingers=[Finger(t0, t1, row, col, amp, sigma=sigma)
                                        for t0, t1, row, col, amp, sigma in spec])


def palm5_check(image_path, symbols):
    chip, _, _, system = sim_imports()
    from host import mainline_driver
    sim = system.vendor_system(str(image_path), panel=fingers_panel(PALM_RUN_FINGERS))
    probe = Step5Probe(sim, symbols, image_path.read_bytes())
    sim.host.start("driver", mainline_driver)
    sim.run_ms(PALM_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    items, info = probe.step5_items(True)
    seen = info["palm_values_seen"]
    items["publish with a report wanted reached at hold-off 59 and 1 (and other non-zero values)"] = (
        59 in seen and 1 in seen and len(seen) > 2)
    items[f"palm pulse width {PALM_PULSE_MS[0]}-{PALM_PULSE_MS[1]} ms (delay(100))"] = bool(
        info["palm_pulse_ms"]) and all(PALM_PULSE_MS[0] <= w <= PALM_PULSE_MS[1] for w in info["palm_pulse_ms"])
    empty = [r for t, r in probe.host_reads() if r[:7] == bytes([ACK, 0, 0, 0, 0, 0, ACK])]
    items["the driver reads the empty report after each palm pulse"] = len(empty) >= info["int_kinds"]["palm"] >= 2
    info["empty_reports_read"] = len(empty)
    return step5_result(STEP5_PALM_CHECK, sim, probe, items, info, resets)


def noack_host(runner, prog):
    yield ("reset", 10 * MS_PS)
    prog.consumed["fall"] = len(prog.edges["fall"])
    while True:
        res = yield ("edge", "fall", None, True)
        if res != "edge":
            continue
        yield ("sleep", NOACK_READ_DELAY_US * 10 ** 6)
        tr = yield ("xfer", [("w", [0xD0, 0x00]), ("r", REPORT_READ)])
        if tr["ok"]:
            buf = tr["reads"][0]
            runner.log("D", tr["t0"] // 1000, tr["t1"] // 1000, buf[5] & 0x7F, (buf[0] & 0x0F) >> 1, 0, 0, buf[6],
                       bytes(buf).hex())


def ack_loop(image_path):
    sys.path.insert(0, str(HERE))
    import isa
    import link
    import rom
    linked = link.link_object(image_path.with_name("app.o").read_bytes(), rom.symbols())
    address, size = linked.functions[isa.ACK_WAIT]
    loop, problems = isa.ack_loop(image_path.read_bytes(), address, size)
    if loop is None:
        return None, [], 0, problems
    return loop["head"], loop["listing"], loop["cycles"], problems


def noack_check(image_path, symbols):
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    image = image_path.read_bytes()
    head, listing, static_cycles, loop_problems = ack_loop(image_path)
    label, row, col, _ = TOUCH_PLACES[-1]
    panel = AffinePanel(seed=1, fingers=[Finger(TOUCH_MS[0], TOUCH_MS[1], row, col, TOUCH_AMPLITUDE)])
    sim = system.vendor_system(str(image_path), panel=panel, take_point="instr")
    probe = Step5Probe(sim, symbols, image)
    heads, exceptions = [], []
    sim.chip.insn_listeners.append(lambda a: heads.append(sim.chip.now()) if a == head else None)
    sim.chip.listen(lambda event, t, data: exceptions.append(t) if event == "exception" else None)
    sim.host.start("noack", noack_host)
    sim.run_ms(TOUCH_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    cycle = sim.chip.cycle_ps
    passes, deltas, interrupted, odd = [], {}, {}, []
    for t0, t1, byte0 in probe.waits:
        inner = [t for t in heads if t0 <= t <= t1]
        passes.append(len(inner))
        for a, b in zip(inner, inner[1:]):
            d = round((b - a) / cycle)
            if bisect.bisect_right(exceptions, b) > bisect.bisect_right(exceptions, a):
                interrupted[d] = interrupted.get(d, 0) + 1
            else:
                deltas[d] = deltas.get(d, 0) + 1
                if d != ACK_PASS_CYCLES:
                    odd.append((round(a / 1e9, 4), d))
    timed_out = [w for w, n in zip(probe.waits, passes) if n == ACK_WAIT_PASSES]
    durations = [round((t1 - t0) / 1e9, 4) for t0, t1, _ in timed_out]
    nominal = ACK_WAIT_PASSES * ACK_PASS_CYCLES * cycle / 1e9
    step5_items, info = probe.step5_items(True, driver=False)
    starts = sorted(t for t, n in probe.calls if n == "frame_start")
    touched = [(a, b) for a, b in zip(starts, starts[1:]) if TOUCH_MS[0] * MS_PS <= a <= TOUCH_MS[1] * MS_PS]
    items = {
        f"ack_wait loop costs {ACK_PASS_CYCLES} cycles per pass under the simulator's time model (static, "
        "isa.ack_loop as in build.py)": static_cycles == ACK_PASS_CYCLES and not loop_problems,
        f"every wait without an acknowledge reads report byte 0 exactly {ACK_WAIT_PASSES} times and ends with "
        "byte 0 != 0xAB": bool(probe.waits) and all(n == ACK_WAIT_PASSES and w[2] != ACK
                                                    for w, n in zip(probe.waits, passes)),
        f"measured: every two consecutive passes {ACK_PASS_CYCLES} cycles apart unless an exception entry falls "
        "between them": bool(deltas) and not odd,
        "after the timeout the report is still built and INT goes low": step5_items[
            "INT low at the end of every mode-0 publish that built a report"] and len(probe.builds) == len(probe.waits),
        **{k: v for k, v in step5_items.items() if k.startswith(("every built report", "INT edges", "report_build"))},
    }
    info.update({"loop": listing, "loop_static_cycles": static_cycles, "pass_cycle_counts": deltas,
                 "interrupted_pass_cycle_counts": interrupted, "odd_passes": odd[:5],
                 "passes": passes[:20], "timed_out_wait_ms": durations[:20],
                 "nominal_wait_ms": round(nominal, 4),
                 "touched_frame_ms": [round((b - a) / 1e9, 3) for a, b in touched][:20]})
    return step5_result(STEP5_NOACK_CHECK, sim, probe, items, info, resets)


def late_ack_check(image_path, symbols):
    chip, _, _, system = sim_imports()
    from frontend import AffinePanel, Finger
    from host import mainline_driver
    label, row, col, _ = TOUCH_PLACES[-1]
    panel = AffinePanel(seed=1, fingers=[Finger(TOUCH_MS[0], TOUCH_MS[1], row, col, TOUCH_AMPLITUDE)])
    sim = system.vendor_system(str(image_path), panel=panel)
    probe = Step5Probe(sim, symbols, image_path.read_bytes())
    sim.host.start("driver", mainline_driver, irq_latency_ps=LATE_ACK_LATENCY_MS * MS_PS)
    sim.run_ms(TOUCH_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    acks = probe.acks()
    spun = [w for w in probe.waits if w[1] - w[0] > 50 * sim.chip.cycle_ps]
    late = [round((w[1] - max((t1 for t0, t1 in acks if t0 <= w[1]), default=0)) / 1e6, 1) for w in spun]
    step5_items, info = probe.step5_items(True)
    items = {
        "waits that spin until the acknowledge arrives": len(spun) >= 3,
        "each spinning wait ends while the D0 00 AB write is on the bus or right after it (<= 100 us)": all(
            any(t0 <= w[1] <= t1 + 100 * 10 ** 6 for t0, t1 in acks) for w in spun),
        **step5_items,
    }
    spun_ms = [round((w[1] - w[0]) / 1e9, 3) for w in spun]
    info.update({"spinning_waits": len(spun), "spun_ms": spun_ms,
                 "spun_ms_range": [min(spun_ms), max(spun_ms)] if spun_ms else None,
                 "spun_start_ms": [round(w[0] / 1e9, 3) for w in spun],
                 "end_after_ack_stop_us": late[:10]})
    return step5_result(STEP5_LATE_CHECK, sim, probe, items, info, resets)


def mode5_host_program(runner, prog, command):
    yield ("until", STEP5_MODE_COMMAND_MS * MS_PS)
    tr = yield ("xfer", [("w", [0xD1, command])])
    runner.log("K", tr["t0"] // 1000, f"d1{command:02x}", int(tr["ok"]))


def mode5_run_check(image_path, symbols, run):
    chip, _, _, system = sim_imports()
    from host import mainline_driver
    sim = system.vendor_system(str(image_path), panel=fingers_panel(STEP5_MODE_FINGERS), take_point="instr")
    probe = Step5Probe(sim, symbols, image_path.read_bytes())
    stack = StackProbe(sim, ("publish_hook", "report_build"))
    sim.host.start("driver", mainline_driver)
    sim.host.start("mode", mode5_host_program, command=run["command"])
    sim.run_ms(STEP5_MODE_RUN_MS)
    resets = [c for _, c in sim.chip.resets if c != "reset line"]
    mode = run["mode"]
    command = next((line[1] * 1000 for line in sim.host.lines if line[0] == "K" and line[-1] == 1), None)
    after = [p for p in probe.publishes if p["mode"] == mode]
    first = after[0]["t0"] if after else None
    edges_after = [(t, level) for t, level in sim.int_edges if first is not None and t >= first]
    built_after = [p for p in after if p["built"]]
    bounds = {n: static_depth(image_path, "rom_" + n) for n in ("publish_hook", "report_build")}
    waits_after = [w for w in probe.waits if first is not None and w[0] >= first]
    items = {
        f"D1{run['command']:02X} accepted during the touch, mode byte {mode}": command is not None
        and sim.chip.read_ram(MODE_BYTE, 1)[0] == mode and bool(after),
        "depth below publish_hook and report_build within their static bounds": all(
            stack.depth[n] is None or stack.depth[n] <= bounds[n] for n in bounds)
        and stack.depth["publish_hook"] is not None,
    }
    if mode != 3:
        items["0x20000064 = 0x55 while touching"] = all(p["sent"] == MARKER for p in after if p["touches"]
                                                         and not p["released"])
    noise = probe.returns["noise_stat_cm"]
    if mode == 2:
        lows = [t for t, level in edges_after if level == 0]
        items["mode 2: reports built, every report publish ends with INT high"] = bool(built_after) and all(
            p["int"] == 1 for p in built_after)
        items["mode 2: palm hold-off ignored (reports built while it is non-zero), no delay(100) pulse"] = any(
            p["palm"] for p in built_after) and not any(u == PALM_PULSE_UNITS for t, u in probe.delays
                                                         if t >= first)
        items["mode 2: INT low only at frame step 14 (after noise_stat_cm, outside publish)"] = bool(lows) and all(
            any(r <= t and t - r < 2 * MS_PS for r in noise) and inside([(p["t0"], p["t1"]) for p in after], t)
            is None for t in lows)
        items["mode 2: one acknowledge wait per report built in the mode, and every one ends on 0xAB"] = bool(
            built_after) and len(waits_after) == len(built_after) and all(p["waited"] for p in built_after) and all(
            w[2] == ACK for w in waits_after)
    elif mode == 3:
        items["mode 3: publish_hook non-zero, no report built, no INT edge after the change"] = (
            not built_after and not edges_after and not any(p["waited"] for p in after))
    else:
        items["mode 7: reports built, INT high at the end of each, never pulled low after the change"] = bool(
            built_after) and all(p["int"] == 1 for p in built_after) and not any(
            level == 0 for _, level in edges_after)
    timeouts = [w for w in waits_after if w[2] != ACK]
    info = {"command_ms": None if command is None else round(command / 1e9, 3),
            "first_publish_in_mode_ms": None if first is None else round(first / 1e9, 3),
            "reports_built_in_mode": len(built_after), "int_edges_after": len(edges_after),
            "palm_values_in_mode": sorted({p["palm"] for p in built_after}), "waits_timed_out_in_mode": len(timeouts),
            "depth": stack.depth, "static_bounds": bounds, "high_water": STACK_TOP - stack.lowest}
    return step5_result(f"step5 mode {run['name']}", sim, probe, items, info, resets)


def step5_stack_check(image_path, budget):
    bounds = {name: static_depth(image_path, "rom_" + name) for name in STEP5_STACK_ENTRIES}
    out = {"name": STEP5_STACK_CHECK, "high_water": {}, "depth": {}, "static_bounds": bounds, "static_peak": budget,
           "findings": []}
    ok = True
    for name in STEP5_STACK_SCENARIOS:
        sim, probe, resets = stack_run(image_path, name, STEP5_STACK_ENTRIES)
        out["high_water"][name] = STACK_TOP - probe.lowest
        for entry, depth in probe.depth.items():
            if depth is not None:
                out["depth"][entry] = max(depth, out["depth"].get(entry, 0))
        out["findings"] += [f["kind"] for f in sim.chip.findings[:10]]
        ok = ok and not sim.chip.findings and not resets
    items = {f"high-water {v} bytes in {k} within the static peak {budget}": v <= budget
             for k, v in out["high_water"].items()}
    items["report_build and delay reached"] = "report_build" in out["depth"] and "delay" in out["depth"]
    items["depth below each entry within its static bound (rom.py bound plus our callbacks)"] = all(
        depth <= bounds[entry] for entry, depth in out["depth"].items())
    items["no finding, fault or unexpected reset"] = ok
    out["items"] = items
    out["pass"] = all(items.values())
    return out


def step5_checks(image_path):
    symbols, budget = step_inputs(image_path)
    checks = []
    for policy in RAM_POLICIES:
        for name in STEP5_SCENARIOS:
            checks.append(step5_scenario(image_path, symbols, name, policy))
    for place in TOUCH_PLACES:
        checks.append(touch5_check(image_path, symbols, budget, place))
    for run in STEP5_MODE_RUNS:
        checks.append(mode5_run_check(image_path, symbols, run))
    checks.append(palm5_check(image_path, symbols))
    checks.append(publish_paths_check(image_path, symbols))
    checks.append(noack_check(image_path, symbols))
    checks.append(late_ack_check(image_path, symbols))
    checks.append(step5_stack_check(image_path, budget))
    return checks


def first(seq, default=None):
    return next(iter(seq), default)


def branch_target(ins):
    return int(ins.op_str.lstrip("#"), 16)


def step6_code(image, symbols):
    import capstone
    cs = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_THUMB | capstone.CS_MODE_MCLASS)

    def listing(name):
        start = symbols[name]
        end = min(v for v in symbols.values() if v > start)
        return start, end, list(cs.disasm(image[start:end], start))

    start, end, sleep = listing("deep_sleep")
    k = next(i for i, ins in enumerate(sleep) if ins.mnemonic == "wfi")
    head = branch_target(sleep[k + 1])
    loop = [ins.address for ins in sleep if head <= ins.address <= sleep[k + 1].address]
    _, _, main = listing("mode_loop")
    wfis = [i for i, ins in enumerate(main) if ins.mnemonic == "wfi"]
    frame_start = rom_veneers(("frame_start",))["frame_start"]
    return {
        "deep_sleep": (start, end),
        "wait_loop": loop,
        "wait_wfi": sleep[k].address,
        "tick_beq": main[wfis[0] + 3].address,
        "flag_test": main[wfis[0] + 4].address,
        "flag_read": next(ins.address for ins in main[wfis[0] + 4:] if ins.mnemonic == "ldrb"),
        "halt_wfi": main[wfis[1]].address,
        "sleep_bl": next(ins.address for ins in main if ins.mnemonic == "bl"
                         and branch_target(ins) == symbols["deep_sleep"]),
        "frame_bl": next(ins.address for ins in main if ins.mnemonic == "bl" and branch_target(ins) == frame_start),
    }


class Step6Probe:
    def __init__(self, sim, symbols, image, accesses=False):
        from unicorn import UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MEM_WRITE, arm_const
        self.sim, self.chip, self.image = sim, sim.chip, image
        self.pc_reg = arm_const.UC_ARM_REG_PC
        self.mem_write = UC_MEM_WRITE
        self.code = step6_code(image, symbols)
        veneers = rom_veneers(("frame_start", "recal", "mode6_stream", "deep_sleep"))
        self.frames, self.recals, self.c_sleeps, self.rom_sleeps = [], [], [], []
        self.irq2, self.mode6, self.publishes, self.mmio, self.sleeps = [], [], [], [], []
        self.flag_writes, self.counter2_writes, self.mode_writes = [], [], []
        self.accesses = set()
        self.executed = 0
        self.last_load = {}
        self.measured = {}
        watch = self.chip.add_call_watch
        watch(veneers["frame_start"], Window(self.frame_entry, None))
        watch(veneers["recal"], Window(self.recal_entry, self.recal_return))
        watch(symbols["deep_sleep"], Window(self.c_sleep_entry, self.c_sleep_return))
        watch(veneers["deep_sleep"], Window(self.rom_sleep_entry, self.leave))
        watch(veneers["mode6_stream"], Window(self.mode6_entry, self.leave))
        watch(symbols["irq2_gpio"], Window(self.irq2_entry, self.irq2_return))
        watch(symbols["publish"], Window(lambda c: True, lambda c, token: self.publishes.append(c.now())))
        self.chip.mmio_listeners.append(self.on_mmio)
        self.chip.listen(self.on_event)
        mu = self.chip.mu
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_flags, begin=FLAGS_RAM - 3, end=FLAGS_RAM)
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_counter2, begin=COUNTER2_RAM - 3, end=COUNTER2_RAM + 3)
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_mode, begin=MODE_BYTE - 3, end=MODE_BYTE)
        if accesses:
            self.chip.insn_listeners.append(self.count)
            for target in RMW_TARGETS.values():
                mu.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, self.on_access, begin=target - 3, end=target)

    def exc(self):
        return self.chip.active[-1][0] if self.chip.active else 0

    def u8(self, address):
        return self.chip.read_ram(address, 1)[0]

    def u32(self, address):
        return int.from_bytes(self.chip.read_ram(address, 4), "little")

    def io_value(self, address, size):
        p = self.chip._find_region(address)
        if p is not None:
            return p.get(address, size)
        return sum(self.chip.io_store.get(address + i, 0) << (8 * i) for i in range(size))

    def frame_entry(self, chip):
        if not chip.active:
            self.frames.append((chip.now(), self.u32(FRAME_COUNTER_RAM), self.u32(COUNTER2_RAM),
                                self.u32(COUNTER2_REPORT)))

    def recal_entry(self, chip):
        self.recals.append([chip.now(), self.u8(FLAGS_RAM), self.u8(RECAL_MARK), None])
        return self.recals[-1]

    def recal_return(self, chip, entry):
        entry[3] = self.u8(FLAGS_RAM)

    def c_sleep_entry(self, chip):
        entry = {"t_in": chip.now(), "counter": self.u32(FRAME_COUNTER_RAM), "frames": len(self.frames),
                 "t_out": None, "flags_out": None}
        self.c_sleeps.append(entry)
        return entry

    def c_sleep_return(self, chip, entry):
        entry["t_out"] = chip.now()
        entry["flags_out"] = self.u8(FLAGS_RAM)

    def rom_sleep_entry(self, chip):
        self.rom_sleeps.append({"t_in": chip.now(), "r0": chip.reg("r0"), "t_out": None})
        return self.rom_sleeps[-1]

    def mode6_entry(self, chip):
        self.mode6.append({"t_in": chip.now(), "t_out": None})
        return self.mode6[-1]

    def leave(self, chip, entry):
        entry["t_out"] = chip.now()

    def irq2_entry(self, chip):
        self.irq2.append({"t": chip.now(), "arm": self.io_value(GPIO_WAKE_ARM, 1), "writes": [], "tick": None,
                          "depth": STACK_TOP - chip.reg("sp")})
        return self.irq2[-1]

    def irq2_return(self, chip, entry):
        entry["tick"] = self.u8(TICK_RAM)

    def on_mmio(self, address, size, value):
        exc = self.exc()
        if exc == 0 and address in (ANALOG_POWER_DOWN, SYSTEM_CONTROL, INT_PORT):
            self.mmio.append((self.chip.now(), address, size, value, self.io_value(address, size)))
        elif exc == IRQ2_EXCEPTION and self.irq2 and self.irq2[-1]["tick"] is None:
            self.irq2[-1]["writes"].append((address, size, value))

    def on_event(self, event, t, data):
        if event == "sleep":
            self.sleeps.append((t, data["deep"], self.chip.reg("pc") - 2))

    def on_flags(self, uc, access, address, size, value, user):
        if address <= FLAGS_RAM < address + size:
            self.flag_writes.append((self.chip.now(), (value >> 8 * (FLAGS_RAM - address)) & 0xFF,
                                     uc.reg_read(self.pc_reg), self.exc()))

    def on_counter2(self, uc, access, address, size, value, user):
        if address < COUNTER2_RAM + 4 and COUNTER2_RAM < address + size:
            self.counter2_writes.append((self.chip.now(), uc.reg_read(self.pc_reg), self.exc()))

    def on_mode(self, uc, access, address, size, value, user):
        if address <= MODE_BYTE < address + size:
            self.mode_writes.append((self.chip.now(), (value >> 8 * (MODE_BYTE - address)) & 0xFF,
                                     uc.reg_read(self.pc_reg), self.exc()))

    def count(self, address):
        if not self.chip.active:
            self.executed += 1

    def on_access(self, uc, access, address, size, value, user):
        if self.chip.active:
            return
        pc = uc.reg_read(self.pc_reg)
        for name, target in RMW_TARGETS.items():
            if address <= target < address + size:
                kind = "store" if access == self.mem_write else "load"
                self.accesses.add((name, pc, kind))
                if kind == "load":
                    self.last_load[name] = (pc, self.executed)
                elif name in self.last_load:
                    load, at = self.last_load.pop(name)
                    key = (name, load, pc)
                    self.measured[key] = max(self.measured.get(key, 0), self.executed - at + 1)

    def resumed(self, after, count=RESUMED_FRAMES):
        frames = [f for f in self.frames if f[0] > after]
        recal = first(e for e in self.recals if e[0] > after)
        return (len(frames) >= count and recal is not None and bool(recal[1] & FLAG_RECAL)
                and recal[2] == MARKER and frames[0][0] < recal[0])


def host_writes(sim, *data):
    return [tr for tr in sim.host.transactions if tr["messages"] == [("w", list(data))]]


def ms(t):
    return None if t is None else round(t / MS_PS, 3)


def sleep_cycle(probe, sim, d105, d106, reads):
    t105, t106 = d105["t1"], d106["t0"]
    entries = [s for s in probe.c_sleeps if t105 <= s["t_in"] < t106]
    s = entries[0] if len(entries) == 1 else None
    if s is None or s["t_out"] is None or not d105["ok"] or not d106["ok"]:
        return {"D105 and D106 accepted, deep_sleep entered once between them and left after D106": False}, {
            "sleep_entries_ms": [ms(e["t_in"]) for e in entries]}
    image, code = probe.image, probe.code
    frames_before = [f for f in probe.frames if t105 <= f[0] <= s["t_in"]]
    rom = [r for r in probe.rom_sleeps if s["t_in"] <= r["t_in"] <= s["t_out"]]
    r = rom[0] if len(rom) == 1 and rom[0]["t_out"] is not None else None
    pre = [(a, size, v, old) for t, a, size, v, old in probe.mmio if r and s["t_in"] <= t <= r["t_in"]]
    reads_in_sleep = [tr for tr in sim.host.transactions
                      if tr["messages"] == D040_READ and r and r["t_in"] <= tr["t0"] < t106]
    values = [counter(bytes(tr["reads"][0])) if tr["ok"] and tr["reads"] else (None, False) for tr in reads_in_sleep]
    irq2 = [e for e in probe.irq2 if s["t_in"] <= e["t"] <= s["t_out"]]
    mask = image[CFG_WAKE_MASK]
    after = [(t, a, v, size) for t, a, size, v, old in probe.mmio if r and r["t_out"] <= t <= s["t_out"]]
    int_high = [t for t, a, v, size in after if a == INT_PORT and v >> image[CFG_INT_PIN] & 1]
    lo, hi = code["deep_sleep"]
    clear = [t for t, v, pc, exc in probe.flag_writes if exc == 0 and lo <= pc < hi and not v & FLAG_WAKE
             and int_high and int_high[0] <= t <= s["t_out"]]
    waits = [t for t, deep, pc in probe.sleeps if pc == code["wait_wfi"] and clear and clear[0] <= t <= s["t_out"]]
    woke = [t for t, v, pc, exc in probe.flag_writes if exc == IRQ4_EXCEPTION and v & FLAG_WAKE
            and t106 <= t <= s["t_out"]]
    power_up = [t for t, a, v, size in after if a == ANALOG_POWER_DOWN and size == 1 and v == 0 and woke
                and t >= woke[0]]
    slept_again = [e for e in probe.c_sleeps if e["t_in"] > s["t_out"]]
    resets = [(ms(t), c) for t, c in sim.chip.resets if t105 <= t <= s["t_out"]]
    recal = first(e for e in probe.recals if e[0] > s["t_out"])
    frame = first(f for f in probe.frames if f[0] > s["t_out"])
    counter2_in_sleep = [t for t, pc, exc in probe.counter2_writes if exc == 0 and s["t_in"] <= t <= s["t_out"]]
    counter2_next = first(t for t, pc, exc in probe.counter2_writes if exc == 0 and t > s["t_out"])
    boot = max([t for t, c in sim.chip.resets if t <= t105], default=0)
    end = min([t for t, c in sim.chip.resets if t > s["t_out"]], default=sim.chip.t)
    window = [f for f in probe.frames if boot < f[0] < end][1:]
    distance = sorted({(f[1] - f[2]) & U32 for f in window})
    items = {
        f"deep_sleep entered once, at most {SLEEP_FREEZE_FRAMES} frames after D105":
            len(frames_before) <= SLEEP_FREEZE_FRAMES,
        "0x40001038 = 1 (8-bit), then 0x40000000 |= 8, then rom_deep_sleep(0) entered once; no other main-line "
        "write to 0x40001038, 0x40000000 or the INT port in between":
            r is not None and r["r0"] == 0 and len(pre) == 2
            and [(a, size, v) for a, size, v, old in pre] == [(ANALOG_POWER_DOWN, 1, 1),
                                                              (SYSTEM_CONTROL, 4, pre[1][3] | SYSTEM_CONTROL_SLEEP)],
        f"{reads} D040 reads in sleep return the frozen counter with valid check bytes":
            len(values) == reads and all(ok and v == s["counter"] for v, ok in values),
        "IRQ2 runs once before rom_deep_sleep returns: wake arm &= ~cfg[9], then wake clear = cfg[9], tick = 1":
            r is not None and len(irq2) == 1 and irq2[0]["t"] <= r["t_out"] and irq2[0]["tick"] == 1
            and irq2[0]["writes"] == [(GPIO_WAKE_ARM, 1, irq2[0]["arm"] & ~mask & 0xFF), (GPIO_WAKE_CLEAR, 1, mask)],
        "after the wake INT goes high, flag bit 4 is cleared, then the wait loop sleeps in its wfi":
            bool(int_high and clear and waits),
        "no reset from D105 to the end of the wait": not resets,
        "D106 sets flag bit 4 in IRQ4, then 0x40001038 = 0 (8-bit), flag bit 0 set and flag bit 3 still set at the "
        "deep_sleep return": bool(woke and power_up) and bool(s["flags_out"] & FLAG_RECAL)
                             and bool(s["flags_out"] & FLAG_SLEEP),
        "no further deep sleep after D106": not slept_again,
        "the next frame calibrates: rom_recal sees flag bit 0 and marker 0x55, and bits 0 and 3 are clear after it":
            recal is not None and bool(recal[1] & FLAG_RECAL) and recal[2] == MARKER and recal[3] is not None
            and not recal[3] & (FLAG_RECAL | FLAG_SLEEP),
        "the frame counter resumes from the frozen value": frame is not None and frame[1] == s["counter"],
        "second counter: no update in sleep, the next one before the next frame, D047-D04A mirror it, constant "
        "distance to D040": not counter2_in_sleep and counter2_next is not None and frame is not None
                            and counter2_next < frame[0] and len(distance) == 1
                            and all(f[3] == f[2] for f in window),
    }
    info = {"d105_ms": ms(t105), "sleep_entry_ms": ms(s["t_in"]), "frames_after_d105": len(frames_before),
            "frozen_counter": s["counter"], "sleep_reads": [v for v, _ in values],
            "irq2_ms": [ms(e["t"]) for e in irq2], "rom_deep_sleep_ms": [ms(r["t_in"]), ms(r["t_out"])] if r else None,
            "d106_ms": ms(t106), "wake_ms": ms(s["t_out"]), "d106_start_to_return_us": round((s["t_out"] - d106["t0"]) / 1e6, 1),
            "first_frame_after_ms": ms(frame[0]) if frame else None,
            "counter2_distance": distance[:4], "resets_in_cycle": resets}
    return items, info


def halt_items(probe, sim, d10e):
    watchdog = [t for t, c in sim.chip.resets if c == "watchdog"]
    after = (watchdog[0] - d10e["t1"]) / MS_PS if watchdog else None
    halted = [t for t, deep, pc in probe.sleeps if pc == probe.code["halt_wfi"] and t >= d10e["t0"]
              and (not watchdog or t <= watchdog[0])]
    frames = [f for f in probe.frames if watchdog and f[0] > watchdog[0]]
    items = {
        "D10E accepted": d10e["ok"],
        f"exactly one watchdog reset, {WATCHDOG_RESET_MS[0]}-{WATCHDOG_RESET_MS[1]} ms after the D10E write ends":
            len(watchdog) == 1 and WATCHDOG_RESET_MS[0] <= after <= WATCHDOG_RESET_MS[1],
        f"the image boots again and runs frames (at least {RESUMED_FRAMES} frame_start)": len(frames) >= RESUMED_FRAMES,
    }
    info = {"d10e_ms": ms(d10e["t1"]), "watchdog_after_ms": None if after is None else round(after, 3),
            "halt_wfi_reached_ms": ms(first(halted)),
            "frames_after_reset": len(frames), "counter_after_reset": frames[0][1] if frames else None}
    return items, info


def step6_sim(image_path, name, ram_policy="zero", take_point="block", **options):
    _, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **o: system.vendor_system(str(image_path), panel=panel, **o)
    return core_scenarios.build(factory, name, 1, ram_policy=ram_policy, take_point=take_point, **options)


def step6_result(name, sim, items, info, allowed=(), generic=True):
    resets = [(ms(t), c) for t, c in sim.chip.resets if c != "reset line" and c not in allowed]
    if generic:
        items.setdefault("no finding, fault or unexpected reset", not sim.chip.findings and not resets)
    return {"name": name, "pass": all(bool(v) for v in items.values()), "items": items,
            "frames": sim.timer.reload_count, "findings": [f["kind"] for f in sim.chip.findings[:10]],
            "unexpected_resets": resets[:5], "host_errors": len(sim.host.errors), **info}


def sleepreads_check(image_path, symbols, policy):
    sim, duration = step6_sim(image_path, "sleepreads", policy)
    probe = Step6Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    items, info = sleep_cycle(probe, sim, first(host_writes(sim, 0xD1, 0x05)), first(host_writes(sim, 0xD1, 0x06)), 20)
    t106 = first(host_writes(sim, 0xD1, 0x06))["t1"]
    later = [counter(bytes(tr["reads"][0]))[0] for tr in sim.host.transactions
             if tr["messages"] == D040_READ and tr["t0"] > t106 and tr["ok"]]
    items["D040 reads after D106 rise again from the frozen value"] = (
        bool(later) and later[0] >= info.get("frozen_counter", -1) and later[-1] > later[0])
    info["reads_after_d106"] = later[:8]
    return step6_result(f"step6 sleepreads ram={policy}", sim, items, info)


def watchdog6_check(image_path, symbols):
    sim, duration = step6_sim(image_path, "watchdog")
    probe = Step6Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    items, info = halt_items(probe, sim, first(host_writes(sim, 0xD1, 0x0E)))
    items["the main line reaches the halt wfi after D10E, before the reset"] = info["halt_wfi_reached_ms"] is not None
    return step6_result(STEP6_WATCHDOG_CHECK, sim, items, info, allowed=("watchdog",))


def mode6_items(probe, sim, command, d109, d81):
    t_mode = first(t for t, v, pc, exc in probe.mode_writes if v == 6 and exc == IRQ4_EXCEPTION
                   and t >= command["t0"])
    entry = probe.mode6[0] if len(probe.mode6) == 1 else None
    last = first(reversed([f for f in probe.frames if t_mode is not None and f[0] < t_mode]))
    finished = False
    if entry is not None and last is not None:
        publishes = [t for t in probe.publishes if last[0] < t <= entry["t_in"]]
        counter2 = [t for t, pc, exc in probe.counter2_writes if exc == 0 and last[0] < t <= entry["t_in"]]
        started = [f for f in probe.frames if t_mode < f[0] < entry["t_in"]]
        finished = len(publishes) == 1 and len(counter2) == 1 and not started and counter2[0] > publishes[0]
    returned = entry is not None and entry["t_out"] is not None and d109 is not None and entry["t_out"] > d109["t0"]
    watchdog = first(t for t, c in sim.chip.resets if c == "watchdog" and d109 is not None and t > d109["t0"])
    items = {
        f"D1{command['messages'][0][1][1]:02X} sets mode 6 in IRQ4; the frame in progress finishes (its publish and "
        "frame_wait) and no new frame starts": command["ok"] and t_mode is not None and finished,
        "rom_mode6_stream entered once": len(probe.mode6) == 1,
    }
    if d81:
        items[f"D109 ends mode 6: rom_mode6_stream returns after it, then at least {RESUMED_FRAMES} frames, the first "
              "rom_recal with flag bit 0 and marker 0x55"] = (d109 is not None and d109["ok"] and returned
                                                              and probe.resumed(entry["t_out"]))
    else:
        cleared = d109 is not None and any(v == 0 and exc == IRQ4_EXCEPTION and t >= d109["t0"]
                                           for t, v, pc, exc in probe.mode_writes)
        items["D109 sets mode 0 in IRQ4; the watchdog resets the chip before rom_mode6_stream returns (no frame in "
              f"between), then the image boots and runs at least {RESUMED_FRAMES} frames"] = (
            d109 is not None and d109["ok"] and cleared and watchdog is not None and entry is not None
            and entry["t_out"] is None and not [f for f in probe.frames if d109["t0"] < f[0] < watchdog]
            and len([f for f in probe.frames if f[0] > watchdog]) >= RESUMED_FRAMES)
    info = {"mode6_set_ms": ms(t_mode), "mode6_stream_ms": [ms(entry["t_in"]), ms(entry["t_out"])] if entry else None,
            "d109_ms": ms(d109["t1"]) if d109 else None,
            "first_frame_after_mode6_ms": ms(first(f[0] for f in probe.frames if entry and entry["t_out"]
                                                   and f[0] > entry["t_out"]))}
    return items, info


def afe_gap(finding):
    return finding["kind"] == "afe_duration" and "= 0x81" in finding["detail"]


def d81_items(sim, d81, d109, info, window=None):
    others = [f["kind"] for f in sim.chip.findings if not (d81 == 0 and afe_gap(f))]
    resets = [(t, c) for t, c in sim.chip.resets if c != "reset line"]
    items = {}
    if d81 == 0:
        watchdog = [(t - d109["t1"]) / MS_PS for t, c in resets if d109 and c == "watchdog"]
        items["the only findings are afe_duration 0x40001086 = 0x81 (simulator model gap)"] = (
            not others and any(afe_gap(f) for f in sim.chip.findings))
        info["watchdog_after_d109_ms"] = [round(w, 2) for w in watchdog]
        span = f" {window[0]}-{window[1]} ms" if window else ""
        items[f"the only reset is one watchdog reset{span} after D109"] = (
            len(resets) == 1 and len(watchdog) == 1 and (window is None or window[0] <= watchdog[0] <= window[1]))
    else:
        items["no finding, fault or unexpected reset"] = not sim.chip.findings and not resets
    info["finding_details"] = sorted({f["detail"] for f in sim.chip.findings})[:5]
    return items


def mode6stay_check(image_path, symbols, d81):
    sim, duration = step6_sim(image_path, "mode6stay", d81_us=d81)
    probe = Step6Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    sleep_items, info = sleep_cycle(probe, sim, first(host_writes(sim, 0xD1, 0x05)),
                                    first(host_writes(sim, 0xD1, 0x06)), 0)
    items = {"sleep: " + k: v for k, v in sleep_items.items()}
    d120 = first(host_writes(sim, 0xD1, 0x20))
    d109 = first(tr for tr in host_writes(sim, 0xD1, 0x09) if tr["t0"] > d120["t0"])
    mode_items, mode_info = mode6_items(probe, sim, d120, d109, d81)
    items.update(mode_items)
    info.update(mode_info)
    items.update(d81_items(sim, d81, d109, info, MODE6_RESET_MS))
    return step6_result(f"step6 mode6stay d81_us={d81}", sim, items, info,
                        allowed=("watchdog",) if d81 == 0 else (), generic=False)


def i2c6_check(image_path, symbols, policy):
    sim, duration = step6_sim(image_path, "i2c", policy)
    probe = Step6Probe(sim, symbols, image_path.read_bytes())
    sim.run_ms(duration)
    resets = [(ms(t), c) for t, c in sim.chip.resets if c not in ("reset line", "watchdog")]
    items = {"step0: no finding, only reset-line and watchdog resets, frames run":
                 not sim.chip.findings and not resets and sim.timer.reload_count > 0}
    sleep_items, info = sleep_cycle(probe, sim, first(host_writes(sim, 0xD1, 0x05)),
                                    first(host_writes(sim, 0xD1, 0x06)), 3)
    items.update({"sleep: " + k: v for k, v in sleep_items.items()})
    halt, halt_info = halt_items(probe, sim, first(host_writes(sim, 0xD1, 0x0E)))
    items.update({"D10E: " + k: v for k, v in halt.items()})
    info.update(halt_info)
    info["host_content_digest"] = sim.host_digest(False)
    return step6_result(f"step6 i2c ram={policy}", sim, items, info, allowed=("watchdog",))


def stream_length(image, command):
    channels = (image[CFG_ROWS] + image[CFG_COLUMNS] + (8 if image[CFG_KEYS] >= 5 else 4)) * 2
    return {0x20: STREAM_MAP, 0x19: 2 * STREAM_MAP + channels, 0x1A: channels}[command]


def stream_host(runner, prog, command, request, length, out):
    chip = runner.chip
    yield ("reset", 10 * MS_PS)
    yield ("until", STREAM_COMMAND_MS * MS_PS)
    out["command"] = yield ("xfer", [("w", [0xD1, command])])
    out["rise"] = yield ("edge", "rise", (STREAM_COMMAND_MS + STREAM_RISE_MS) * MS_PS)
    out["ram"] = chip.read_ram(STREAM_SET_B, STREAM_MAP) + chip.read_ram(STREAM_SET_A, STREAM_MAP)
    out["request"] = yield ("xfer", [("w", list(request))])
    out["stream"] = yield ("xfer", [("r", length)])
    out["fall"] = yield ("edge", "fall", chip.event_now() + STREAM_FALL_MS * MS_PS)
    out["d109"] = yield ("xfer", [("w", [0xD1, 0x09])])


def stream_check(image_path, symbols, spec, d81):
    _, _, _, system = sim_imports()
    from frontend import AffinePanel
    image = image_path.read_bytes()
    length = stream_length(image, spec["command"])
    sim = system.vendor_system(str(image_path), panel=AffinePanel(seed=1), d81_us=d81)
    probe = Step6Probe(sim, symbols, image)
    out = {}
    sim.host.start("stream", stream_host, command=spec["command"], request=spec["request"], length=length, out=out)
    sim.run_ms(STREAM_RUN_MS)
    stream = out.get("stream")
    data = bytes(stream["reads"][0]) if stream and stream["ok"] and stream["reads"] else b""
    request = out.get("request")
    written = 2 * (image[CFG_ROWS] + image[CFG_COLUMNS])
    channel_start = 0 if spec["command"] == 0x1A else 2 * STREAM_MAP
    channel = data[channel_start:channel_start + written] if spec["command"] != 0x20 else b""
    items = {
        "INT rises for the transfer, the request " + " ".join(f"{b:02x}" for b in spec["request"]) + " is accepted":
            out.get("rise") == "edge" and request is not None and request["ok"],
        f"the read delivers {length} bytes, not the 0xA5 filler": len(data) == length and set(data) != {0xA5},
        "INT falls after the stream": out.get("fall") == "edge",
    }
    if spec["command"] != 0x20:
        items[f"the {written} channel bytes the test writes are neither the 0xA5 filler nor all zero"] = (
            len(channel) == written and set(channel) != {0xA5} and any(channel))
    if spec["command"] != 0x1A:
        span = STREAM_MAP if spec["command"] == 0x20 else 2 * STREAM_MAP
        items[f"the first {span} bytes equal RAM " + ("0x20000668" if span == STREAM_MAP else
                                                      "0x20000668 then 0x20000398") + " at the INT rise"] = (
            data[:span] == out.get("ram", b"")[:span])
    mode_items, info = mode6_items(probe, sim, out.get("command") or {"t0": 0, "ok": False,
                                                                     "messages": [("w", [0xD1, spec["command"]])]},
                                   out.get("d109"), d81)
    items.update(mode_items)
    items.update(d81_items(sim, d81, out.get("d109"), info, STREAM_RESET_MS))
    info.update({"stream_length": len(data), "stream_ms": [ms(stream["t0"]), ms(stream["t1"])] if stream else None,
                 "stream_head": data[:8].hex(), "channel_bytes": channel.hex(),
                 "channel_tail": data[channel_start + written:].hex() if spec["command"] != 0x20 else ""})
    return step6_result(f"step6 mode-6 stream {spec['name']} d81_us={d81}", sim, items, info,
                        allowed=("watchdog",) if d81 == 0 else (), generic=False)


class HeldByte:
    def __init__(self, sim, byte):
        self.chip, self.slave, self.byte = sim.chip, sim.i2c, byte
        self.original = self.slave._next_event
        self.slave._next_event = self.next_event
        self.chip.insn_listeners.append(self.on_insn)
        self.chip.listen(self.on_event)
        self.target = None
        self.held = None
        self.stale_fired = False
        self.releases = []
        self.expect = None

    def arm(self, x, y, condition=None):
        self.target = (x, y, condition)

    def next_event(self):
        tr = self.slave.transfer
        if self.held is not None:
            if tr is self.held:
                self.stale_fired = True
                return
            self.held = None
        events = tr["events"] if tr is not None else []
        hold = (self.target is not None and len(events) >= 2 and events[0] == (1, 0xD1, None)
                and events[1] == (1, self.byte, None))
        self.original()
        if hold:
            self.held, self.stale_fired = tr, False

    def on_insn(self, address):
        if (self.held is None or address != self.target[0] or self.chip.active or self.slave.event is not None
                or self.slave.transfer is not self.held):
            return
        if self.target[2] is not None and not self.target[2](self.chip):
            return
        if not self.stale_fired and self.held.get("next") is not None:
            self.chip.cancel(self.held["next"])
        self.expect = {"t": self.chip.now(), "x": address, "y": self.target[1], "landing": None}
        self.releases.append(self.expect)
        self.held, self.target = None, None
        self.original()

    def on_event(self, event, t, data):
        if event == "exception" and data.get("exc") == IRQ4_EXCEPTION and self.expect is not None:
            sp = self.chip.reg("sp")
            self.expect["landing"] = int.from_bytes(self.chip.read_ram(sp + 24, 4), "little")
            self.expect = None


class PathRecorder:
    def __init__(self, chip, start, end, after_ps):
        self.chip, self.start, self.end, self.after = chip, start, end, after_ps
        self.path = []
        self.done = False
        chip.insn_listeners.append(self.step)

    def step(self, address):
        if self.done or self.chip.active or (not self.path and (address != self.start or self.chip.now() < self.after)):
            return
        self.path.append(address)
        self.done = address == self.end


def wake_cycle(held, target, d105_first):
    if d105_first and target:
        held.arm(*target)
    yield ("xfer", [("w", [0xD1, 0x05])])
    yield ("sleep", SWEEP_SLEEP_MS * MS_PS)
    yield ("xfer", D040_READ)
    yield ("sleep", SWEEP_WAKE_MS * MS_PS)
    if not d105_first and target:
        held.arm(*target)
    yield ("xfer", [("w", [0xD1, 0x06])])
    for _ in range(SWEEP_READS):
        yield ("sleep", SWEEP_READ_MS * MS_PS)
        yield ("xfer", D040_READ)
    yield ("sleep", SWEEP_SETTLE_MS * MS_PS)


def d105_host(runner, prog, held, targets):
    yield ("reset", 10 * MS_PS)
    yield ("until", SWEEP_START_MS * MS_PS)
    for target in targets():
        yield from wake_cycle(held, target, True)


def d106_host(runner, prog, held, targets):
    yield ("reset", 10 * MS_PS)
    yield ("until", SWEEP_START_MS * MS_PS)
    for target in targets:
        yield from wake_cycle(held, target, False)


def sweep_sim(image_path, symbols, byte):
    _, _, _, system = sim_imports()
    from frontend import AffinePanel
    image = image_path.read_bytes()
    sim = system.vendor_system(str(image_path), panel=AffinePanel(seed=1), take_point="instr", d81_us=60)
    probe = Step6Probe(sim, symbols, image)
    return sim, probe, HeldByte(sim, byte)


def sweep_duration(cycles):
    per_cycle = SWEEP_SLEEP_MS + SWEEP_WAKE_MS + SWEEP_READS * SWEEP_READ_MS + SWEEP_SETTLE_MS + 50
    return SWEEP_START_MS + cycles * per_cycle


def disassembly(image, addresses):
    import capstone
    cs = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_THUMB | capstone.CS_MODE_MCLASS)
    out = {}
    for a in addresses:
        ins = next(cs.disasm(image[a:a + 4], a, 1))
        out[a] = f"{ins.mnemonic} {ins.op_str}".strip()
    return out


def d105_sweep_check(image_path, symbols):
    image = image_path.read_bytes()
    sim, probe, held = sweep_sim(image_path, symbols, 0x05)
    code = probe.code
    recorder = PathRecorder(sim.chip, code["flag_test"], code["frame_bl"], (SWEEP_START_MS - 100) * MS_PS)

    def targets():
        path = recorder.path
        pairs = [(code["tick_beq"], path[0], lambda chip: chip.reg("r0") != 0)]
        return pairs + [(x, y, None) for x, y in zip(path, path[1:])]

    sim.host.start("sweep", d105_host, held=held, targets=targets)
    sim.run_ms(SWEEP_START_MS)
    path = recorder.path
    sim.run_ms(sweep_duration(len(path)))
    names = disassembly(image, path)
    rows = []
    for r in held.releases:
        sleep = first(s for s in probe.c_sleeps if s["t_in"] > r["t"])
        frames = len([f for f in probe.frames if f[0] <= r["t"]])
        rows.append({"y": f"{r['y']:#06x} {names.get(r['y'], '')}",
                     "landing": None if r["landing"] is None else f"{r['landing']:#06x}",
                     "frames_to_sleep": sleep["frames"] - frames if sleep else None,
                     "expected": 0 if code["flag_test"] <= r["y"] <= code["flag_read"] else 1,
                     "woke": sleep is not None and sleep["t_out"] is not None})
    d106 = host_writes(sim, 0xD1, 0x06)
    items = {
        "the path from the flag-bit-3 test to the frame_start call was recorded": bool(recorder.done and path),
        "D105 landed at every instruction of the path (stacked return PC of its IRQ4)":
            len(rows) == len(path) and [r["y"] for r in held.releases] == path
            and all(r["landing"] == r["y"] for r in held.releases),
        "sleep entered at this frame end when D105 lands before the flag load, else at the next":
            bool(rows) and all(r["frames_to_sleep"] == r["expected"] for r in rows),
        "every cycle wakes on D106 and frames resume": len(d106) == len(rows) and all(r["woke"] for r in rows)
                                                       and all(probe.resumed(s["t_out"], 1) for s in probe.c_sleeps),
    }
    info = {"path": [f"{a:#06x} {names[a]}" for a in path], "landings": rows}
    return step6_result(STEP6_D105_CHECK, sim, items, info)


def d106_sweep_check(image_path, symbols):
    image = image_path.read_bytes()
    sim, probe, held = sweep_sim(image_path, symbols, 0x06)
    loop = probe.code["wait_loop"]
    names = disassembly(image, loop)
    order = loop[:-1]
    targets = [(loop[-1], order[0], None)] + [(x, y, None) for x, y in zip(order, order[1:])] + [None]
    sim.host.start("sweep", d106_host, held=held, targets=targets)
    sim.run_ms(sweep_duration(len(targets)))
    rows = []
    d106 = host_writes(sim, 0xD1, 0x06)
    releases = iter(held.releases)
    for target, tr in zip(targets, d106):
        r = next(releases) if target else None
        start = r["t"] if r else tr["t0"]
        woke = first(t for t, v, pc, exc in probe.flag_writes if exc == IRQ4_EXCEPTION and v & FLAG_WAKE and t >= start)
        sleep = first(s for s in probe.c_sleeps if s["t_in"] < start and s["t_out"] and s["t_out"] > start)
        latency = (sleep["t_out"] - woke) / 1e6 if sleep and woke else None
        rows.append({"y": f"{target[1]:#06x} {names[target[1]]}" if target else "asleep in the wfi (not held)",
                     "landing": r["landing"] if r else None, "expected": target[1] if target else None,
                     "landing_pc": f"{r['landing']:#06x}" if r and r["landing"] is not None else None,
                     "latency_us": None if latency is None else round(latency, 1),
                     "lost": latency is not None and latency > LOST_WAKE_MS * 1000})
    lost = [r["y"] for r in rows if r["lost"]]
    items = {
        "D106 landed at every instruction of the wait loop (stacked return PC of its IRQ4)":
            len(rows) == len(targets) and all(r["landing"] == r["expected"] for r in rows if r["expected"]),
        f"the wait loop ends in every case (with the host's next transaction at most {SWEEP_READ_MS} ms later)":
            all(r["latency_us"] is not None and r["latency_us"] <= (SWEEP_READ_MS + 1) * 1000 for r in rows),
        "the wake is seen at once when D106 lands at the flag load or while the core sleeps in the wfi":
            all(not r["lost"] for r, t in zip(rows, targets) if t is None or t[1] == order[0]),
        "frames resume after every cycle": all(probe.resumed(s["t_out"], 1) for s in probe.c_sleeps),
    }
    info = {"loop": [f"{a:#06x} {names[a]}" for a in loop], "landings": rows, "lost_wakes": lost,
            "byte_gap_us": sim.i2c.byte_ps / 1e6,
            "worst_wake_latency_us": max((r["latency_us"] for r in rows if r["latency_us"] is not None), default=None)}
    return step6_result(STEP6_D106_CHECK, sim, items, info)


def thumb_code(image_path):
    sys.path.insert(0, str(HERE))
    import build
    import capstone
    import isa
    import link
    import rom
    data = (image_path.parent / "app.o").read_bytes()
    linked = link.link_object(data, rom.symbols())
    _, elf_symbols = link.parse_elf(data)
    image = image_path.read_bytes()
    cs = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_THUMB | capstone.CS_MODE_MCLASS)
    cs.detail = True
    insns = {}
    for p in linked.placements:
        if p.name.startswith(".text"):
            for start, end in isa.mapping_ranges(elf_symbols, p.index, p.size):
                at = p.address + start
                for ins in cs.disasm(image[at:p.address + end], at):
                    insns[ins.address] = ins
    edges = {}
    for caller, callee in linked.calls:
        edges.setdefault(caller, set()).add(callee)
    for name, entry in rom.BY_SYMBOL.items():
        edges.setdefault(name, set()).update(entry.callbacks)
    names = {address: name for name, address in rom.symbols().items()}
    names.update({address: name for name, (address, _) in linked.functions.items()})
    return linked, image, insns, edges, names, build.vector_handlers(image, linked.functions)


def reachable(roots, edges):
    seen, todo = set(), list(roots)
    while todo:
        name = todo.pop()
        if name not in seen:
            seen.add(name)
            todo += edges.get(name, ())
    return seen


def successors(ins, inside):
    after = ins.address + ins.size
    if ins.mnemonic in BRANCHES:
        targets = [ins.operands[0].imm] + ([after] if ins.mnemonic != "b" else [])
    elif ins.mnemonic == "bx" or (ins.mnemonic == "pop" and "pc" in ins.op_str):
        targets = []
    else:
        targets = [after]
    return [t for t in targets if t in inside]


def transfer(ins, state, image):
    from capstone import arm as A
    st = dict(state)
    ops = ins.operands
    dst = ins.reg_name(ops[0].reg) if ops and ops[0].type == A.ARM_OP_REG else None

    def value(op):
        if op.type == A.ARM_OP_IMM:
            return op.imm & U32
        if op.type == A.ARM_OP_REG:
            return st.get(ins.reg_name(op.reg))
        return None

    result = None
    m = ins.mnemonic
    if m == "ldr" and ops[1].type == A.ARM_OP_MEM and ins.reg_name(ops[1].mem.base) == "pc":
        result = struct.unpack_from("<I", image, ((ins.address + 4) & ~3) + ops[1].mem.disp)[0]
    elif m in ("movs", "mov") and len(ops) == 2:
        result = value(ops[1])
    elif m == "stm" and ins.writeback:
        base = value(ops[0])
        if base is not None:
            result = (base + 4 * (len(ops) - 1)) & U32
    elif m in ("lsls", "lsrs", "adds", "subs"):
        a, b = (value(ops[1]), value(ops[2])) if len(ops) == 3 else (st.get(dst), value(ops[1]))
        if a is not None and b is not None:
            result = {"lsls": a << b, "lsrs": a >> b, "adds": a + b, "subs": a - b}[m] & U32
    for reg in ins.regs_access()[1]:
        st.pop(ins.reg_name(reg), None)
    if m == "bl":
        for reg in CALLER_SAVED:
            st.pop(reg, None)
    if result is not None and dst:
        st[dst] = result
    return st


def memory_access(ins, state):
    from capstone import arm as A
    m = ins.mnemonic
    if m in ("stm", "ldm"):
        address = state.get(ins.reg_name(ins.operands[0].reg))
        kind = "store" if m == "stm" else "load"
        return (kind, None, 0) if address is None else (kind, address, 4 * (len(ins.operands) - 1))
    if not m.startswith(("ldr", "str")):
        return None
    mem = first(op.mem for op in ins.operands if op.type == A.ARM_OP_MEM)
    base = ins.reg_name(mem.base)
    if base in ("pc", "sp"):
        return None
    address = state.get(base)
    index = state.get(ins.reg_name(mem.index)) if mem.index else 0
    if address is None or index is None:
        return ("load" if m.startswith("ldr") else "store", None, 0)
    size = 1 if m in ("ldrb", "strb", "ldrsb") else 2 if m in ("ldrh", "strh", "ldrsh") else 4
    return ("load" if m.startswith("ldr") else "store", (address + index + mem.disp) & U32, size)


def loads_of(image_path, address):
    linked, image, insns, _, _, _ = thumb_code(image_path)
    known, unknown = [], []
    for name, (entry, size) in linked.functions.items():
        inside = {a: ins for a, ins in insns.items() if entry <= a < entry + size}
        for a, state in propagate(inside, entry, image).items():
            access = memory_access(inside[a], state)
            if access and access[0] == "load":
                if access[1] is None:
                    unknown.append((name, a))
                elif access[1] <= address < access[1] + access[2]:
                    known.append((name, a))
    return sorted(known), sorted(unknown)


def propagate(insns, entry, image):
    states = {entry: {}}
    work = [entry]
    while work:
        a = work.pop()
        out = transfer(insns[a], states[a], image)
        for s in successors(insns[a], insns):
            if s not in states:
                states[s] = out
                work.append(s)
            else:
                merged = {k: v for k, v in states[s].items() if out.get(k) == v}
                if merged != states[s]:
                    states[s] = merged
                    work.append(s)
    return states


def taint_path(insns, path):
    from capstone import arm as A
    tainted = {insns[path[0]].reg_name(insns[path[0]].operands[0].reg)}
    for a in path[1:-1]:
        ins = insns[a]
        read, written = ins.regs_access()
        hit = any(ins.reg_name(r) in tainted for r in read)
        for r in written:
            name = ins.reg_name(r)
            if hit:
                tainted.add(name)
            else:
                tainted.discard(name)
        if ins.mnemonic == "bl":
            tainted -= set(CALLER_SAVED)
    store = insns[path[-1]]
    return store.operands[0].type == A.ARM_OP_REG and store.reg_name(store.operands[0].reg) in tainted


def startup_image_phase(linked, image):
    import capstone
    import stack
    start, size = linked.functions[stack.RELOCATING]
    cs = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_THUMB | capstone.CS_MODE_MCLASS)
    return start, stack.relocated_start(image, stack.RELOCATING, start, start + size, cs)


def rmw_windows(image_path):
    from collections import deque
    linked, image, insns, edges, names, handlers = thumb_code(image_path)
    main = reachable([handlers["reset"]], edges) & set(linked.functions)
    isr = reachable([h for k, h in handlers.items() if k != "reset"], edges) & set(linked.functions)
    windows, accesses, unresolved, isr_stores = [], set(), [], []
    for name in sorted(main | isr):
        start, size = linked.functions[name]
        inside = {a: ins for a, ins in insns.items() if start <= a < start + size}
        states = propagate(inside, start, image)
        hits = {}
        for a in sorted(states):
            acc = memory_access(inside[a], states[a])
            if acc is None:
                continue
            if acc[1] is None:
                if name in main:
                    unresolved.append((a, f"{name} {a:#06x} {inside[a].mnemonic} {inside[a].op_str}"))
                continue
            for target_name, target in RMW_TARGETS.items():
                if acc[1] <= target < acc[1] + acc[2]:
                    hits[a] = (target_name, acc[0])
                    if name in main:
                        accesses.add((target_name, a, acc[0]))
                    if name in isr and acc[0] == "store":
                        isr_stores.append(f"{target_name} {name} {a:#06x}")
        if name not in main:
            continue
        for load, (target_name, kind) in hits.items():
            if kind != "load":
                continue
            parent = {load: None}
            queue = deque([load])
            stores = []
            while queue:
                a = queue.popleft()
                for s in successors(inside[a], inside):
                    if s in parent:
                        continue
                    parent[s] = a
                    if s in hits and hits[s][0] == target_name:
                        if hits[s][1] == "store":
                            stores.append(s)
                        continue
                    queue.append(s)
            window = {a for a in parent if a not in hits or a == load}
            for store in stores:
                path = [store]
                while parent[path[-1]] is not None:
                    path.append(parent[path[-1]])
                path.reverse()
                loop = any(s <= a for a in window for s in successors(inside[a], inside) if s in window)
                calls = sorted({names.get(inside[a].operands[0].imm, hex(inside[a].operands[0].imm))
                                for a in window if inside[a].mnemonic == "bl"})
                windows.append({"target": target_name, "function": name, "load": f"{load:#06x}",
                                "store": f"{store:#06x}", "instructions": len(path),
                                "value_from_load": taint_path(inside, path), "loop_in_window": loop,
                                "calls_in_window": calls,
                                "path": [f"{a:#06x} {inside[a].mnemonic} {inside[a].op_str}" for a in path]})
    return windows, accesses, unresolved, sorted(isr_stores), startup_image_phase(linked, image)


def rmw_check(image_path, dynamic, measured):
    windows, accesses, unresolved, isr_stores, image_phase = rmw_windows(image_path)
    for w in windows:
        w["measured_max_instructions"] = measured.get((w["target"], int(w["load"], 16), int(w["store"], 16)))
    static_pairs = {(w["target"], int(w["load"], 16), int(w["store"], 16)) for w in windows}
    ours = {d for d in dynamic if d[1] < 0x2000}
    pointer = {a: text for a, text in unresolved}
    image_writes = {d for d in ours - accesses if image_phase[0] <= d[1] < image_phase[1]}
    missing = sorted(d for d in ours - accesses - image_writes if d[1] not in pointer)
    through_pointer = sorted(f"{t} {pointer[a]} {k}" for t, a, k in ours - accesses if a in pointer)
    rom_side = sorted(f"{t} {pc:#06x} {kind}" for t, pc, kind in dynamic - ours)
    outside = sorted(f"{t} {a:#06x}-{b:#06x}: {n}" for (t, a, b), n in measured.items() if (t, a, b) not in static_pairs)
    items = {
        "every main-line FLAGS and REPORT[0x4B] load and store our code executed (sleepreads, mode6stay, every "
        "instruction) is in the static list or an access through a loop pointer the scan cannot resolve":
            bool(ours) and not missing,
        "no executed load-then-store pair of our code outside the static list":
            not [k for k in measured if k[1] < 0x2000 and k not in static_pairs],
        "the static scan finds read-modify-writes of both": {w["target"] for w in windows} == set(RMW_TARGETS),
        "the start-up stack image before rom_nvic_init only stores to FLAGS and REPORT[0x4B]":
            all(kind == "store" for _, _, kind in image_writes),
    }
    return {"name": STEP6_RMW_CHECK, "pass": all(items.values()), "items": items,
            "windows": [{k: v for k, v in w.items() if k != "path"} for w in windows],
            "window_paths": {f"{w['load']}-{w['store']}": w["path"] for w in windows},
            "static_accesses": sorted(f"{t} {a:#06x} {k}" for t, a, k in accesses),
            "dynamic_missing": [f"{t} {a:#06x} {k}" for t, a, k in missing],
            "start_up_image_accesses": sorted(f"{t} {a:#06x} {k}" for t, a, k in image_writes),
            "unresolved_main_line_accesses": len(unresolved), "executed_through_pointer": through_pointer,
            "isr_stores": isr_stores, "rom_main_line_accesses": rom_side, "measured_pairs_outside_the_list": outside}


def step6_stack_check(image_path, symbols, budget):
    image = image_path.read_bytes()
    entries = ("deep_sleep", "mode6_stream")
    bounds = {name: static_depth(image_path, "rom_" + name) for name in entries}
    out = {"name": STEP6_STACK_CHECK, "high_water": {}, "depth": {}, "static_bounds": bounds, "static_peak": budget,
           "irq2_entry_depth": {}, "findings": []}
    dynamic, measured = set(), {}
    ok = True
    for name, options in (("sleepreads", {}), ("mode6stay", {"d81_us": 60})):
        sim, duration = step6_sim(image_path, name, take_point="instr", **options)
        stack = StackProbe(sim, entries)
        probe = Step6Probe(sim, symbols, image, accesses=True)
        sim.run_ms(duration)
        out["high_water"][name] = STACK_TOP - stack.lowest
        for entry, depth in stack.depth.items():
            if depth is not None:
                out["depth"][entry] = max(depth, out["depth"].get(entry, 0))
        out["irq2_entry_depth"][name] = max((e["depth"] for e in probe.irq2), default=None)
        out["findings"] += [f["kind"] for f in sim.chip.findings[:10]]
        ok = ok and not sim.chip.findings and not [c for _, c in sim.chip.resets if c != "reset line"]
        dynamic |= probe.accesses
        for key, n in probe.measured.items():
            measured[key] = max(n, measured.get(key, 0))
    items = {f"high-water {v} bytes in {k} within the static peak {budget}": v <= budget
             for k, v in out["high_water"].items()}
    items["rom_deep_sleep and rom_mode6_stream reached, depth below each within its static bound"] = (
        set(out["depth"]) == set(entries) and all(out["depth"][e] <= bounds[e] for e in entries))
    items[f"IRQ2 entered in sleepreads, entry depth within the static peak {budget}"] = (
        out["irq2_entry_depth"]["sleepreads"] is not None and out["irq2_entry_depth"]["sleepreads"] <= budget)
    items["no finding, fault or unexpected reset"] = ok
    out["items"] = items
    out["pass"] = all(items.values())
    return out, dynamic, measured


def step6_checks(image_path):
    symbols, budget = step_inputs(image_path)
    checks = []
    for policy in RAM_POLICIES:
        checks.append(sleepreads_check(image_path, symbols, policy))
    checks.append(watchdog6_check(image_path, symbols))
    for d81 in (0, 60):
        checks.append(mode6stay_check(image_path, symbols, d81))
    for policy in RAM_POLICIES:
        checks.append(i2c6_check(image_path, symbols, policy))
    for spec, d81 in STREAM_RUNS:
        checks.append(stream_check(image_path, symbols, spec, d81))
    checks.append(d105_sweep_check(image_path, symbols))
    checks.append(d106_sweep_check(image_path, symbols))
    stack, dynamic, measured = step6_stack_check(image_path, symbols, budget)
    checks.append(rmw_check(image_path, dynamic, measured))
    checks.append(stack)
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
    checks.append(i2c_paths_check(image_path, symbols))
    return checks


INFO_KEYS = ("int_edges_ms", "first_frame_ms", "mean_period_ms", "irq3_entries", "afe_loader_calls", "high_water",
             "entry_depth", "depth", "secondary_scan_calls", "row_spread_before_first_ref_minus_raw_ends_ms",
             "end_state", "palm_holdoff_max", "raised_frames_max", "proximity_states", "frame_order_problems",
             "int_problems", "d04b_reads", "state_changes_ms", "pulses_ms", "detect_calls", "cand_count_max",
             "report_pulses", "edge_calls", "edge_axes", "edge_nodes", "edge_values", "edge_mismatches", "detect_depth",
             "touched_frames_with_candidate", "skipped_frames", "first_skipped_frame", "first_skipped_ms",
             "full_frames", "full_frames_ms",
             "periods_seen", "tracker_calls", "track_rom_calls", "touch_count_max", "touched_frames",
             "no_cand_frames_end", "slot_problems", "rom_outside_tracker", "release_while_touched_ms", "touched_publishes_with_marker",
             "static_bounds", "track", "releases_checked", "releases_stuck_ms", "trk_assign_live_slots", "max_live_slots", "mode5_tracker_calls", "first_mode5_frame_ms", "touch_count_in_mode5",
             "reports_built", "int_kinds", "palm_pulse_ms", "reads_checked", "read_problems", "reads_after_an_ack_ms",
             "lifts", "release_after_publishes",
             "release_problems", "palm_values_seen", "palm_problems", "waits", "waits_spun", "wait_max_ms",
             "marker_problems_ms", "first_report_int_ms", "release_int_ms", "empty_reports_read", "loop",
             "loop_static_cycles", "pass_cycle_counts", "interrupted_pass_cycle_counts",
             "odd_passes", "passes", "timed_out_wait_ms", "nominal_wait_ms",
             "touched_frame_ms", "spinning_waits", "spun_ms", "spun_ms_range", "spun_start_ms", "end_after_ack_stop_us", "command_ms",
             "first_publish_in_mode_ms", "reports_built_in_mode", "int_edges_after", "palm_values_in_mode",
             "waits_timed_out_in_mode", "d105_ms", "sleep_entry_ms", "frames_after_d105", "frozen_counter",
             "sleep_reads", "irq2_ms", "rom_deep_sleep_ms", "d106_ms", "wake_ms", "d106_start_to_return_us",
             "first_frame_after_ms", "counter2_distance", "resets_in_cycle", "sleep_entries_ms", "reads_after_d106",
             "d10e_ms", "watchdog_after_ms", "halt_wfi_reached_ms", "frames_after_reset", "counter_after_reset", "mode6_set_ms",
             "mode6_stream_ms", "d109_ms", "first_frame_after_mode6_ms", "watchdog_after_d109_ms", "finding_details",
             "stream_length", "stream_ms", "stream_head", "channel_tail", "path", "landings", "lost_wakes",
             "worst_wake_latency_us", "byte_gap_us", "windows", "static_accesses", "dynamic_missing",
             "unresolved_main_line_accesses", "executed_through_pointer", "isr_stores", "rom_main_line_accesses",
             "measured_pairs_outside_the_list", "irq2_entry_depth", "flash_fetch_ws", "startup_leads",
             "mmio_lag_and_count", "startup_problems", "flash_fetch_ws_sensitivity", "first_frames",
             "injected_instructions", "injection_failures")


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
              "step4": step4_checks, "step5": step5_checks, "step6": step6_checks}[step](image_path)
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
    p = argparse.ArgumentParser(description="emulator acceptance of the route A application (start-up also against the vendor image)")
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
