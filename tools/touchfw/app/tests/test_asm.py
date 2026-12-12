import importlib.util
import random
import re
import struct
import tempfile
import unittest
from pathlib import Path

from support import needs_clang

import build
import isa
import link
import rom
from test_host import (I2C_WINDOW_SIZE, INT_MAX, INT_MIN, STATS_START, U32, I2c, Track, publish_case, publish_waits,
                       random_track, ref_div, ref_noise, ref_post, ref_prox, ref_publish, ref_raised, ref_row, ref_rule,
                       s16, s32)

needs_unicorn = unittest.skipUnless(importlib.util.find_spec("unicorn"), "unicorn is not installed")

RETURN = b"\x70\x47"
POOL_ALIGNMENT = b"\x00\x00"
STACK_TOP = 0x20000370
RAM_BASE = 0x20000000
RAM_SIZE = 0x1000
CFG_BYTES = 0x200
CALL_LIMIT_PS = 20 * 10 ** 9
WATCHDOG_FEED = 0x40000204
INT_PORT = 0x40001000
SAMPLES = 0x20000080
MARKS = 0x200000A0
REF_MAP, HIST1, HIST2 = 0x20000398, 0x2000044C, 0x200005B4
DIFF = 0x20000668
STATS_BLOCK = 0x20000890
SLOTS_BASE = 0x2000093E
CANDIDATES = 0x2000091A
NO_CAND_FRAMES = 0x20000006
REPORT = 0x20000010
I2C_BASE = 0x20000AEC
START_UP_CALLS = ("rom_timer_load", "rom_i2c_init", "rom_clock_afe_init", "rom_nvic_init")
CLOBBER = 0x5A5A5A5A
ROM_STUBS = ("rom_smooth", "rom_report_build", "rom_publish_hook", "rom_delay", "rom_d1xx_dispatch",
             "rom_timer_load", "rom_i2c_init", "rom_clock_afe_init", "rom_nvic_init", "rom_irq3_line_done")
TARGET_FUNCTIONS = ("__aeabi_idivmod", "cb_div", "cb_mod", "cb_row", "raised_map_counter", "diff_sums",
                    "common_mode_rows", "trk_smooth_post", "publish", "reset_handler", "trk_rule",
                    "int_release", "cb_edge", "irq4_i2c", "proximity", "irq1_tick", "irq3_afe")
APP_REGION = (0x20000000, 0x20000070)
ROM_REGION = (0x20000370, 0x20000AF0)
CFG_POINTER = 0x20000AE8
EARLY_IMAGE = 28
FILL = 0xA5
AFE_REG_1036 = 0x40001036
STARTUP_TABLES = ((0x20000A8C, 0x232), (0x20000A90, 0x244), (0x20000A94, 0x320), (0x20000A98, 0x200),
                  (0x20000A9C, 0x220))
STARTUP_CALLBACKS = ((0x20000AB4, "cb_div"), (0x20000AB8, "cb_mod"), (0x20000ABC, "cb_edge"), (0x20000AC0, "cb_row"),
                     (0x20000AC4, "cb_afe_loader"))
RESET_HANDLER_CYCLES = 30
INIT_WINDOW_CYCLES = 655
DIV_NONNEGATIVE = ((1, 17), (4, 38), (8, 65), (14, 124), (20, 168), (26, 212), (32, 256))
DIV_SIGNED = ((4, 54), (8, 81), (14, 127), (20, 171), (26, 215), (32, 259))
DIV_WRAPPER = {"cb_div": 13, "cb_mod": 14}
DIV_EDGES = ((7, 0), (-7, 0), (0, 0), (INT_MIN, 0), (INT_MAX, 0), (INT_MIN, -1), (INT_MIN, 1), (INT_MIN, INT_MIN),
             (INT_MAX, INT_MIN), (INT_MIN, INT_MAX), (7, 2), (-7, 2), (7, -2), (-7, -2), (1, 3), (-1, 3), (0, -5),
             (INT_MAX, -1), (INT_MAX, 1), (INT_MAX, INT_MAX), (5, 5), (-5, 5), (255 * 3, 3), (0, 8), (1, 8), (8, 8),
             (-2, 8), (-8, 8), (597, 3), (30208, 270), (741376, 285), (913408, 378), (100, -7), (1000, -13),
             (-1000, -13))
ROW_FIRST_COPY = 243
ROW_KEEP = 492
ROW_RESCAN_AVERAGE = 920
ROW_COUNTS = {"average": (0xFF, 9, 953, 481), "keep": (0, 9, 321, 165), "copy": (0, 1, 469, 246)}
ROW_RESCAN_UNFILTERED = 7
ROW_HIT = 51
ROW_HIT_FIRST = 12
ROW_HIT_LAST = 16
ROW_HIT_LOW = 2
RULE_FIXED = {"none": 25, "near": 86, "moving_one": 78, "moving_zero": 79, "hold": 91, "fast_young": 117,
              "slow_young": 119}
RULE_DOWN = 118
RULE_SPEED = {"quick": 0, "fast_older": 8, "slow_older": 10, "fast_minor": 12, "slow_minor": 14}
RULE_TAIL = {"close_one": 0, "fresh_one": 6, "fresh_zero": 7, "stale": -1}
INT_RELEASE = {0: 18, 2: 22}
INT_RELEASE_OTHER = 12
EDGE_BASE = 75
EDGE_AXIS0 = 4
EDGE_FAR = 2
EDGE_RATIO_CLAMPED = -1
PUBLISH_ACKS = (1, 2, 7, 300, 37500, 37501)
PROX_IDLE = 27
PROX_LOOP = {0: 30, 1: 29}
PROX_NODE = 14
PROX_SCAN_END = 6
PROX_NEAR_AT, PROX_FEW_AT, PROX_KEEP_AT, PROX_SIX_AT = 6, 8, 12, 10
PROX_CAND_NEAR, PROX_CAND_HOLD = 7, 9
PROX_RISE, PROX_STAY = 5, 6
PROX_WRITE_END = 9
PROX_HOLD_END, PROX_HOLD_FAR = 10, 6
PROX_FAR_END = {True: 8, False: 9}
PROX_QUIET_RETURN = 14
PROX_PULSE = (13, 20, 34, 46)
EDGE_ARGS = 0x20000370
EDGE_PEAK = 0x20000600
EDGE_INNER = 0x20000604
I2C_CONTROL = 0x40002002
FLAGS = 0x20000AB0
I2C_EVENT = 0x40002004
I2C_DATA = 0x40002006
I2C_COUNT = 0x20000A25
I2C_INDEX = 0x20000A28
FRAME_COUNTER = 0x2000000C
TICK = 0x20000AA0
TIMER_STATUS = 0x40000202
AFE_IRQ_STATUS = 0x40001084
AFE_IRQ_BASE = 0x40001050
TICK_CYCLES = {"feed": 27, "stopped": 25, "full": 19}
AFE_CYCLES = {"asleep": 20, "wfi ahead": 24, "mask not read": 20, "mask read": 24, "elsewhere": 23}
WAIT_LOOP_WFI, WAIT_LOOP_LOAD, WAIT_LOOP_MASK_READ, WAIT_LOOP_BRANCH = 0xC24E, 0xC250, 0xC25A, 0xC272
STACKED_PC = 24
IRQ3_REGISTERS = {"R8": AFE_IRQ_BASE, "R9": rom.BY_SYMBOL["rom_irq3_line_done"].target | 1,
                  "R10": -WAIT_LOOP_LOAD & 0xFFFFFFFF}
I2C_FLASH_WINDOWS = (0x1DC0, 0x2000)
I2C_REGISTERS = (0xD100, 0xD101, 0xD109, 0xD10B, 0xD10E, 0xD120, 0xD121, 0xD040, 0xD041, 0xD1F0, 0xD213, 0xD214,
                 0xD220, 0xD240, 0xD241, 0xD000, 0xD001, 0xD050, 0xD051, 0x0000, 0xFF00, 0xD0FF, 0xD1EF, 0xD21F, 0xCFFF)
I2C_CYCLES = {"polled": 29, "other": 76, "write": 78, "send byte": 86, "send filler": 79, "read byte": 95,
              "read filler": 88, "first": 91, "store byte": 95, "store filler": 84, "command": 106, "halt": 125,
              "counter": 140, "d1f0": 115, "d220": 123, "d000": 126, "unknown": 128}


def div_cycles(a, b):
    q = abs(a) // abs(b)
    table = DIV_NONNEGATIVE if a >= 0 and b > 0 else DIV_SIGNED
    cycles = next(c for top, c in table if q.bit_length() <= top)
    if a >= 0 > b:
        cycles += 1
    if a < 0 and b < 0:
        cycles -= 1
    return cycles + (q & 1)


def div_modelled(a, b):
    return b != 0 and INT_MIN not in (a, b)


def edge_reference(cfg, axis, peak, inner, row, col):
    ratio = min(ref_div(abs(inner) << 7, peak)[0], 127)
    far = (row if axis else col) != 0
    offset = cfg[(0x5D if axis else 0x5B) + far]
    position = (256 - ratio if far else ratio) + (offset - 256 if offset & 0x80 else offset)
    return max(0, min(256, position))


def edge_cycles(axis, peak, inner, row, col):
    a = abs(inner) << 7
    far = (row if axis else col) != 0
    return (EDGE_BASE + DIV_WRAPPER["cb_div"] + div_cycles(a, peak) + EDGE_AXIS0 * (axis == 0) + EDGE_FAR * far
            + EDGE_RATIO_CLAMPED * (ref_div(a, peak)[0] >= 127))


def row_cycles(mark, neg, filt, rows, fsr, marker, row, samples, ref, h1, h2, marks):
    if fsr == 1:
        ref = h1 = h2 = [s & 0xFF for s in samples]
    diffs = [s16(ref[i] - samples[i]) for i in range(8)]
    hits = sum(1 for d in diffs if d >= 2 * mark or d <= s16(neg))
    low_hits = sum(1 for d in diffs if d < 2 * mark and d <= s16(neg))
    per_hit = ROW_HIT - ROW_HIT_FIRST * (row == 0) - ROW_HIT_LAST * (row >= rows - 1)
    first = ROW_FIRST_COPY if fsr == 1 else 0
    if marker > row:
        if filt == 1:
            return None
        if filt == 2:
            return ROW_RESCAN_AVERAGE + first + per_hit * hits + ROW_HIT_LOW * low_hits + sum(
                div_cycles(s + a + b, 3) for s, a, b in zip(samples, h1, h2))
        return ROW_KEEP + ROW_RESCAN_UNFILTERED + first + per_hit * hits + ROW_HIT_LOW * low_hits
    return ROW_KEEP + (marker == row) + first + per_hit * hits + ROW_HIT_LOW * low_hits


def rule_path(st, s, j):
    if s == 0xFF:
        return "none", 0
    vx, vy, px, py = st.w(s, 0x14), st.w(s, 0x16), st.w(s, 0x0E), st.w(s, 0x10)
    ex, ey = st.cx(j) - px, st.cy(j) - py
    negatives = sum(v < 0 for v in (vx, vy, ex, ey))
    speed, distance, step = abs(vx) + abs(vy), abs(ex) + abs(ey), st.c8(0x1C)
    if distance < step:
        return "near", negatives
    if st.b(s, 6) != 1:
        return ("moving_one" if distance < 8 * step else "moving_zero"), negatives
    if st.b(s, 7) < st.c8(0x2D) - 1:
        return "hold", negatives
    if speed > 0xFFFE or speed <= st.c8(0x1B):
        kind = "fast" if speed > 0xFFFE else "slow"
        age = st.b(s, 3)
        if 9 < age <= st.c8(0x8D):
            return f"{kind}_young", negatives
        speed_path = f"{kind}_{'minor' if age <= st.c8(0x8D) else 'older'}"
    else:
        speed_path = "quick"
    if distance < 2 * step:
        tail = "close_one"
    elif st.c8(0x8D) >= st.v["no_cand"]:
        tail = "stale"
    else:
        tail = "fresh_one" if distance < 4 * step else "fresh_zero"
    return (speed_path, tail), negatives


def rule_cycles(st, s, j):
    path, negatives = rule_path(st, s, j)
    if isinstance(path, str):
        return RULE_FIXED[path] - negatives
    return RULE_DOWN + RULE_SPEED[path[0]] + RULE_TAIL[path[1]] - negatives


def function_instructions(obj, image, names):
    from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    linked = link.link_object(obj, rom.symbols())
    _, symbols = link.parse_elf(obj)
    code = set()
    for p in linked.placements:
        if p.name.startswith(".text"):
            for start, end in isa.mapping_ranges(symbols, p.index, p.size):
                at, stop = p.address + start, p.address + end
                if stop % 4 == 0 and image[stop - 2:stop] == POOL_ALIGNMENT:
                    stop -= 2
                code |= {ins[0] for ins in cs.disasm_lite(bytes(image[at:stop]), at)}
    out = {}
    for name in names:
        address, size = linked.functions[name]
        out[name] = {a for a in code if address <= a < address + size}
    return out


def startup_image(cfg, symbols):
    image = bytearray(ROM_REGION[1] - APP_REGION[0])

    def put(address, data):
        image[address - APP_REGION[0]:address - APP_REGION[0] + len(data)] = data

    put(0x20000008, struct.pack("<H", 1000))
    put(REPORT + 0x45, [3, 2])
    put(REPORT + 0x4C, [0xA8])
    for s in range(cfg[0x0B]):
        put(SLOTS_BASE + 36 * s, [0x0F])
        put(0x2000090E + 2 * s, [0xFF, 0xFF])
    put(0x20000A1A, [cfg[0x00], 1])
    put(0x20000A1E, [cfg[0x6B]])
    put(0x20000AA0, [1])
    put(0x20000AC8, [1])
    for address, offset in STARTUP_TABLES:
        put(address, struct.pack("<I", symbols["cfg"] + offset))
    for address, name in STARTUP_CALLBACKS:
        put(address, struct.pack("<I", symbols[name] | 1))
    put(0x20000AE8, struct.pack("<I", symbols["cfg"]))
    put(I2C_BASE, struct.pack("<I", REPORT))
    return image


def region(image, bounds):
    return bytes(image[bounds[0] - APP_REGION[0]:bounds[1] - APP_REGION[0]])


def symbols_of(map_path):
    symbols = {}
    for line in map_path.read_text().splitlines():
        parts = line.split()
        if len(parts) >= 2 and re.fullmatch(r"0x[0-9a-f]+", parts[0]):
            symbols[parts[1]] = int(parts[0], 16)
    return symbols


class Target:
    def __init__(self, image, symbols):
        self.chip_mod = isa.sim_chip()
        from unicorn import UC_HOOK_CODE
        from unicorn import arm_const
        self.arm = arm_const
        self.symbols = symbols
        rom_image = bytearray(self.chip_mod.ROM_SIZE)
        self.stubs = {}
        for name in ROM_STUBS:
            target = rom.BY_SYMBOL[name].target
            rom_image[target - self.chip_mod.ROM_BASE:target - self.chip_mod.ROM_BASE + 2] = RETURN
            self.stubs[target] = name
        self.chip = self.chip_mod.Chip(bytes(image), bytes(rom_image))
        self.chip.app_running = True
        self.chip.halted_until = 0
        self.cfg = symbols["cfg"]
        self.pristine_cfg = bytes(image[self.cfg:self.cfg + CFG_BYTES])
        for target in self.stubs:
            self.chip.mu.hook_add(UC_HOOK_CODE, self.on_stub, begin=target, end=target)
        self.hook_result = 0
        self.hook_mode = None
        self.smooth = (0, 0)

    def reset(self, cfg=None):
        self.chip.mu.mem_write(self.cfg, self.pristine_cfg)
        for offset, value in (cfg or {}).items():
            self.chip.mu.mem_write(self.cfg + offset, bytes([value & 0xFF]))
        self.chip.mu.mem_write(RAM_BASE, bytes(RAM_SIZE))
        self.chip.io_store = {}
        self.calls = []

    def io(self, address, size=1):
        return sum(self.chip.io_store.get(address + i, 0) << (8 * i) for i in range(size))

    def set_io(self, address, value, size=1):
        for i in range(size):
            self.chip.io_store[address + i] = (value >> (8 * i)) & 0xFF

    def u8(self, address):
        return self.chip.read_ram(address, 1)[0]

    def u16(self, address):
        return struct.unpack("<H", bytes(self.chip.read_ram(address, 2)))[0]

    def put(self, address, data):
        self.chip.mu.mem_write(address, bytes(data))

    def on_stub(self, uc, address, size, user):
        name = self.stubs[address]
        r = [uc.reg_read(getattr(self.arm, f"UC_ARM_REG_R{k}")) for k in range(4)]
        state = {"int_port": self.io(INT_PORT), "feed": self.io(WATCHDOG_FEED, 2), "i2c_base": struct.unpack(
            "<I", bytes(self.chip.read_ram(I2C_BASE, 4)))[0], "sent": self.u8(0x20000064), "report0": self.u8(REPORT), "t": self.chip.now(),
                 "sp": uc.reg_read(self.arm.UC_ARM_REG_SP), "cfg_pointer": struct.unpack(
                     "<I", bytes(self.chip.read_ram(CFG_POINTER, 4)))[0],
                 "rom_region": bytes(self.chip.read_ram(ROM_REGION[0], ROM_REGION[1] - ROM_REGION[0]))}
        self.calls.append((name, r, state))
        if name in START_UP_CALLS:
            for reg in ("R0", "R1", "R2", "R3", "R12"):
                uc.reg_write(getattr(self.arm, f"UC_ARM_REG_{reg}"), CLOBBER)
        if name == "rom_publish_hook":
            uc.reg_write(self.arm.UC_ARM_REG_R0, self.hook_result)
            if self.hook_mode is not None:
                uc.mem_write(0x20000AB2, bytes([self.hook_mode]))
        elif name == "rom_smooth":
            for field, delta in zip((0x0E, 0x10), self.smooth):
                value = struct.unpack("<H", bytes(self.chip.read_ram(r[0] + field, 2)))[0]
                uc.mem_write(r[0] + field, struct.pack("<H", (value + delta) & 0xFFFF))

    def run_to(self, pc, stop):
        ch, mu, arm = self.chip, self.chip.mu, self.arm
        ch.stopped = False
        ch.watch_entry.clear()
        ch.watch_return.clear()
        ch.prev_cond = None
        ch.findings = []
        mu.reg_write(arm.UC_ARM_REG_PC, pc)
        out = {}

        class Watch:
            def on_entry(self, c):
                out["t"] = c.now()
                out["sp"] = c.mu.reg_read(arm.UC_ARM_REG_SP)
                out["lr"] = c.mu.reg_read(arm.UC_ARM_REG_LR)
                c.stopped = True
                c.mu.emu_stop()

        start = ch.now()
        ch.add_call_watch(self.symbols[stop], Watch())
        ch.run(ch.t + CALL_LIMIT_PS)
        if "t" not in out:
            raise AssertionError(f"{stop} not reached, findings {ch.findings}")
        if ch.findings:
            raise AssertionError(f"simulator findings {ch.findings}")
        out["cycles"] = round((out["t"] - start) / ch.cycle_ps)
        return out

    def reset_entry(self):
        mu, arm = self.chip.mu, self.arm
        mu.reg_write(arm.UC_ARM_REG_MSP, STACK_TOP)
        mu.reg_write(arm.UC_ARM_REG_SP, STACK_TOP)
        for k in range(13):
            mu.reg_write(getattr(arm, f"UC_ARM_REG_R{k}"), 0x5A5A5A5A)
        mu.reg_write(arm.UC_ARM_REG_LR, 0xFFFFFFFF)
        return self.run_to(self.symbols["reset_handler"], "rom_timer_load")

    def start_up(self):
        entry = self.reset_entry()
        return entry, self.run_to(self.symbols["rom_timer_load"], "mode_loop")

    def call(self, name, *args):
        ch, mu, arm = self.chip, self.chip.mu, self.arm
        entry = self.symbols[name]
        ch.stopped = False
        ch.watch_entry.clear()
        ch.watch_return.clear()
        ch.prev_cond = None
        ch.findings = []
        mu.reg_write(arm.UC_ARM_REG_MSP, STACK_TOP)
        mu.reg_write(arm.UC_ARM_REG_SP, STACK_TOP)
        for k, value in enumerate(args):
            mu.reg_write(getattr(arm, f"UC_ARM_REG_R{k}"), value & U32)
        for reg, value in IRQ3_REGISTERS.items():
            mu.reg_write(getattr(arm, f"UC_ARM_REG_{reg}"), value)
        mu.reg_write(arm.UC_ARM_REG_LR, self.symbols["irq_spin"] | 1)
        mu.reg_write(arm.UC_ARM_REG_PC, entry)
        out = {}

        class Watch:
            def on_entry(self, c):
                return c.now()

            def on_return(self, c, start):
                out["cycles"] = round((c.now() - start) / c.cycle_ps)
                out["r0"], out["r1"] = c.reg("r0"), c.reg("r1")
                out["sp"] = c.mu.reg_read(arm.UC_ARM_REG_SP)
                c.stopped = True
                c.mu.emu_stop()

        ch.add_call_watch(entry, Watch())
        ch.run(ch.t + CALL_LIMIT_PS)
        if "cycles" not in out:
            raise AssertionError(f"{name}{args}: did not return, findings {ch.findings}")
        if ch.findings:
            raise AssertionError(f"{name}{args}: simulator findings {ch.findings}")
        if out["sp"] != STACK_TOP:
            raise AssertionError(f"{name}{args}: sp {out['sp']:#x} after the return, expected {STACK_TOP:#x}")
        return out


def publish_cases():
    case = publish_case
    cases = [case(report0=0xAB), case(mode=2, port=0x00, report0=0xAB), case(mode=7, port=0x00, report0=0xAB),
             case(mode=1, hook=1), case(mode=3, hook=1), case(mode=4, report0=0xAB),
             case(touches=0, key_report=6, keys=6, key_state=0x80, report0=0xAB),
             case(touches=0, key_report=6, keys=5, key_state=0x80, report0=0xAB),
             case(touches=0, key_report=0, keys=0, key_state=0x7F, recal=0x55, report0=0xAB),
             case(gesture=1, sent=0x55, quiet=6, report0=0xAB), case(touches=0, sent=0, recal=0x55),
             case(touches=0, sent=0x55, quiet=5), case(touches=0, sent=0, quiet=6)]
    cases += [case(palm=p, report0=0xAB) for p in (0, 1, 2, 30, 58, 59, 60, 255)]
    cases += [case(mode=m, palm=p, report0=0xAB) for m in (2, 7, 0xC) for p in (1, 59, 30)]
    cases += [case(palm=59, pin=p, port=port) for p in (0, 2, 7) for port in (0x00, 0xFF, 0x5A)]
    cases += [case(mode=2, touches=0, keys=6, key_state=0x80, report0=0xAB)]
    cases += [case(mode=m, mode_after=0, palm=p, report0=0xAB, **kw) for m in (2, 7) for p in (0, 1, 30, 59)
              for kw in ({}, dict(touches=0, keys=6, key_state=0x80))]
    cases += [case(mode=m, mode_after=0, touches=0, sent=s, recal=r, quiet=6) for m in (2, 7)
              for s, r in ((0, 0x55), (0x55, 0))]
    rng = random.Random(16)
    for _ in range(2000):
        c = publish_case(pin=rng.choice((0, 2, 7)), mode=rng.choice((0, 0, 0, 1, 2, 3, 7, 0xC)),
                         port=rng.getrandbits(8), hook=rng.choice((0, 0, 1, 2)),
                         recal=rng.choice((0, 0x55, 0x54)), sent=rng.choice((0, 0x55, 0xFF)),
                         quiet=rng.choice((0, 5, 6, 7)), touches=rng.choice((0, 0, 1, 3)),
                         key_report=rng.choice((0, 6, 255)), keys=rng.choice((0, 5, 6, 255)),
                         key_state=rng.choice((0, 0x80, 0x7F, 0xFF)), gesture=rng.choice((0, 0, 0, 1)),
                         palm=rng.choice((0, 0, 0, 1, 59, 2, 58, 60)), report0=rng.choice((0, 0xAB, 6)))
        cases.append(c)
    for c in cases:
        if publish_waits(c):
            c["report0"], c["ack"] = 0xAB, 0
    waiting = [c for c in cases if publish_waits(c)]
    cases += [dict(waiting[k], report0=0x22, ack=ack) for k, ack in enumerate(PUBLISH_ACKS)]
    return cases


def publish_setup(t, c):
    t.reset({0x26: c["pin"], 0x28: c["key_report"]})
    t.put(0x20000AB2, [c["mode"]])
    t.set_io(INT_PORT, c["port"])
    t.hook_result = c["hook"]
    t.hook_mode = c["mode_after"]
    t.put(0x20000064, [c["sent"], c["recal"]])
    t.put(0x20000A1D, [c["quiet"]])
    t.put(0x20000A23, [c["touches"]])
    t.put(0x20000A66, [c["keys"]])
    t.put(0x20000A60, [c["key_state"]])
    t.put(0x20000A71, [c["gesture"]])
    t.put(0x20000002, [c["palm"]])
    t.put(REPORT, [c["report0"], 0x22, 0x33, 0x44, 0x55, 0x66, 0x77])
    t.put(I2C_BASE, struct.pack("<I", 0x1234))


def proximity_cases():
    rng = random.Random(7)
    near = [10] * 10 + [0] * 94
    keep = [10] * 6 + [0] * 98
    cases = [(2, 0, 0x0F, 0, 5, 3, near), (2, 0, 0x0F, 1, 0, 0, near), (2, 0, 0x0B, 0x80, 0, 0, near),
             (2, 0, 0x0F, 0x81, 3, 0, near), (2, 0, 0x0F, 0x80, 0, 0, keep), (2, 0, 0x0F, 0x81, 0, 0, keep),
             (2, 0, 0x0F, 0x01, 0, 0, keep), (2, 0, 0x0F, 0x81, 5, 0, keep[:5] + [0] * 99),
             (2, 0, 0x0F, 0x81, 0, 0, [0] * 104), (2, 0, 0x0F, 0x80, 0, 0, [0] * 104),
             (2, 0, 0x0F, 0x80, 0, 2, [0] * 104), (2, 1, 0x0F, 0x80, 0, 0, [0] * 24 + [10] * 10 + [0] * 70),
             (2, 0, 0x0F, 0x80, 0, 0, [-32768] * 104), (2, 0, 0x0F, 0x80, 0, 0, [32767] * 104),
             (7, 0, 0xFF, 0x80, 0, 0, near), (0, 3, 0x00, 0x81, 0, 0, [0] * 104)]
    for _ in range(400):
        diff = [rng.choice((0, 0, rng.randrange(5, 15), s16(rng.getrandbits(16)))) for _ in range(104)]
        cases.append((rng.choice((2, 0, 7)), rng.choice((0, 0, 3)), rng.getrandbits(8),
                      rng.choice((0, 1, 0x80, 0x81, 0x7F, 0xFF, 0x40)), rng.choice((0, 1, 20, 255)),
                      rng.choice((0, 1, 2, 6)), diff))
    return cases


def proximity_setup(t, c):
    pin, keys, port, state, hold, cands, diff = c
    t.reset({0x26: pin, 0x07: keys})
    t.set_io(INT_PORT, port)
    t.put(0x2000005B, [state])
    t.put(0x20000066, [hold])
    t.put(0x20000A1F, [cands])
    t.put(DIFF, struct.pack("<104h", *diff))


def i2c_case(flags=0, status=1, data=0, count=0, index=0, base=REPORT, control=0x80, tick=7,
             frame_counter=0x01020304):
    if status & 0xCF == 1 and count >= 2:
        base = REPORT
    return dict(flags=flags, status=status, data=data, count=count, index=index, base=base, control=control,
                tick=tick, frame_counter=frame_counter)


def i2c_cases():
    cases = [i2c_case(flags=f, status=s, control=c) for f in (0x40, 0x41, 0xC0, 0xFF) for s in (0x01, 0x09)
             for c in (0x0000, 0x0080, 0xFFFF)]
    cases += [i2c_case(flags=f, status=s, count=n, index=i, data=d, base=b) for f in (0x00, 0x3F)
              for s in (0x00, 0x01, 0x05, 0x09, 0x31, 0x35, 0x39, 0x02, 0x0D, 0xFF) for n in (0, 1, 2, 255)
              for i in (0, 1, 0x50, 0xD1, 0x101, 0xFFFF) for d in (0x00, 0x01, 0xD0, 0x1F1) for b in (REPORT, 0x1DE0)]
    cases += [i2c_case(status=s, count=1, index=reg >> 8, data=reg & 0xFF, frame_counter=0x89ABCDEF, tick=t)
              for s in (0x01, 0x31) for reg in I2C_REGISTERS for t in (7, 0xFF)]
    rng = random.Random(5)
    for _ in range(300):
        cases.append(i2c_case(flags=rng.choice((0, 0x40, 0x3F)), status=rng.randrange(256),
                              data=rng.randrange(0x200), count=rng.randrange(5),
                              index=rng.choice((rng.randrange(0x51), 0xFFFF, rng.randrange(0x100))),
                              base=rng.choice((REPORT, 0x1DE0, 0x1DC0)), control=rng.choice((0x80, 0x81, 0)),
                              tick=rng.randrange(256), frame_counter=rng.getrandbits(32)))
    return cases


def i2c_window():
    return bytes((k * 37 + 11) & 0xFF for k in range(I2C_WINDOW_SIZE))


def i2c_setup(t, c):
    t.reset()
    t.put(REPORT, i2c_window())
    t.put(FLAGS, [c["flags"]])
    t.put(I2C_COUNT, [c["count"]])
    t.put(I2C_INDEX, struct.pack("<I", c["index"]))
    t.put(I2C_BASE, struct.pack("<I", c["base"]))
    t.put(FRAME_COUNTER, struct.pack("<I", c["frame_counter"]))
    t.put(TICK, [c["tick"]])
    t.set_io(I2C_EVENT, c["status"], 2)
    t.set_io(I2C_DATA, c["data"], 2)
    t.set_io(I2C_CONTROL, c["control"], 2)


def i2c_path(c):
    kind = c["status"] & 0xCF
    end = "filler" if c["index"] == 0xFFFF else "byte"
    if c["flags"] & 0x40:
        return "polled"
    if kind == 5:
        return "send " + end
    if kind == 9:
        return "read " + end if c["data"] & 1 else "write"
    if kind != 1:
        return "other"
    if c["count"] >= 2:
        return "store " + end
    if c["count"] == 0:
        return "first"
    reg = ((c["index"] << 8) + c["data"]) & 0xFFFF
    if 0xD100 <= reg <= 0xD120:
        return "halt" if reg == 0xD10E else "command"
    if reg == 0xD040:
        return "counter"
    for name, low, high in (("d1f0", 0xD1F0, 0xD213), ("d220", 0xD220, 0xD240), ("d000", 0xD000, 0xD050)):
        if low <= reg <= high:
            return name
    return "unknown"


@needs_clang
@needs_unicorn
class TargetAsm(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        summary, report = build.build("vendor", cls.tmp.name)
        if not summary["pass"]:
            raise AssertionError("\n".join(report))
        work = Path(cls.tmp.name)
        cls.symbols = symbols_of(work / "app.map")
        image = (work / "app.bin").read_bytes()
        cls.image = image
        cls.target = Target(image, cls.symbols)
        cls.instructions = function_instructions((work / "app.o").read_bytes(), image, TARGET_FUNCTIONS)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_function(self, name, *args):
        return self.target.call(name, *args)

    def executed(self):
        return {address for block in self.target.chip.blocks.values() for address in block.offsets}

    def test_frame_wait_pads_and_tick_load(self):
        from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
        start = self.symbols["mode_loop"]
        end = min(a for a in self.symbols.values() if a > start)
        insns = list(Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS).disasm(self.image[start:end], start))
        text = [(i.mnemonic, i.op_str) for i in insns]
        loop = [k for k in range(len(text) - 3) if text[k][0] == "ldrb" and text[k + 1] == ("cmp", "r0, #0")
                and text[k + 2][0] == "beq" and text[k + 3] == ("ldm", "r1, {r1, r3}")]
        self.assertEqual(len(loop), 1)
        k = loop[0]
        self.assertEqual(text[k], ("ldrb", "r0, [r1]"))
        base = [i for i in insns[:k] if i.mnemonic == "ldr" and i.op_str.startswith("r1, [pc")][-1]
        literal = ((base.address + 4) & ~3) + int(base.op_str.split("#")[1].rstrip("]"), 0)
        tick = struct.unpack_from("<I", self.image, literal)[0]
        self.assertEqual((tick, tick % 4), (TICK, 0))
        pads = [k for k in range(len(text) - 1) if text[k] == ("push", "{r0, r1, r2, r3, r4, r5, r6, r7, lr}")
                and text[k + 1] == ("add", "sp, #0x24")]
        self.assertEqual(len(pads), 2)

    def test_every_target_function_is_present(self):
        self.assertEqual([n for n in TARGET_FUNCTIONS if n not in self.symbols], [])
        self.assertTrue(all(self.instructions[n] for n in TARGET_FUNCTIONS))

    def is_alignment(self, address):
        before, here = struct.unpack_from("<HH", self.image, address - 2)
        jump = before >> 11 == 0b11100 or before & 0xFF87 == 0x4700 or before & 0xFF00 == 0xBD00
        return jump and here in (0x0000, 0x46C0, 0xBF00) and address % 4 == 2

    def test_zz_every_instruction_of_the_target_functions_ran(self):
        executed = self.executed()
        missed = {n: sorted(f"{a:#06x}" for a in self.instructions[n] - executed if not self.is_alignment(a))
                  for n in TARGET_FUNCTIONS}
        self.assertEqual({n: m for n, m in missed.items() if m}, {})

    def filled(self):
        t = self.target
        t.reset()
        t.put(RAM_BASE, bytes([FILL]) * RAM_SIZE)
        return t

    def ram_outside(self, *regions):
        ram = bytes(self.target.chip.read_ram(RAM_BASE, RAM_SIZE))
        inside = {a for lo, hi in regions for a in range(lo - RAM_BASE, hi - RAM_BASE)}
        return {f"{RAM_BASE + a:#010x}" for a in range(RAM_SIZE) if a not in inside and ram[a] != FILL}

    def test_reset_handler_writes_the_start_up_image_of_the_rom_region(self):
        t = self.filled()
        entry = t.reset_entry()
        model = startup_image(t.pristine_cfg, self.symbols)
        top = ROM_REGION[1] - EARLY_IMAGE
        ram = bytes(t.chip.read_ram(top, EARLY_IMAGE))
        self.assertEqual(ram, region(model, (top, ROM_REGION[1])))
        self.assertEqual(self.ram_outside((top, ROM_REGION[1])), set())
        self.assertEqual((entry["sp"], entry["lr"] & ~1 in self.instructions["reset_handler"]), (top, True))
        self.assertEqual(t.chip.io_store, {AFE_REG_1036: 0xF0})
        self.assertEqual(entry["cycles"], RESET_HANDLER_CYCLES)
        self.assertEqual({reg: t.chip.mu.reg_read(getattr(t.arm, f"UC_ARM_REG_{reg}")) for reg in IRQ3_REGISTERS},
                         dict.fromkeys(IRQ3_REGISTERS, 0x5A5A5A5A))

    def test_start_up_calls_the_rom_in_vendor_order_and_writes_the_app_region_and_the_int_pin(self):
        t = self.filled()
        entry, after = t.start_up()
        self.assertEqual(after["sp"], STACK_TOP)
        self.assertEqual({reg: t.chip.mu.reg_read(getattr(t.arm, f"UC_ARM_REG_{reg}")) for reg in IRQ3_REGISTERS},
                         IRQ3_REGISTERS)
        model = startup_image(t.pristine_cfg, self.symbols)
        mask = 1 << t.pristine_cfg[0x26]
        names = [name for name, _, _ in t.calls]
        self.assertEqual(names, ["rom_timer_load", "rom_i2c_init", "rom_clock_afe_init", "rom_nvic_init"])
        self.assertEqual(t.calls[0][1][0], 60)
        self.assertEqual(t.calls[1][2]["cfg_pointer"], self.symbols["cfg"])
        self.assertEqual((t.calls[3][2]["sp"], t.calls[3][2]["rom_region"]), (STACK_TOP, region(model, ROM_REGION)))
        self.assertEqual(bytes(t.chip.read_ram(APP_REGION[0], APP_REGION[1] - APP_REGION[0])), region(model, APP_REGION))
        self.assertEqual(self.ram_outside(APP_REGION, ROM_REGION), set())
        self.assertEqual(t.chip.io_store, {AFE_REG_1036: 0xF0, INT_PORT: mask, INT_PORT + 1: 0, INT_PORT + 2: 0, INT_PORT + 3: mask,
                                           INT_PORT + 4: mask, INT_PORT + 5: 0})
        window = round((t.calls[3][2]["t"] - t.calls[2][2]["t"]) / t.chip.cycle_ps)
        self.assertEqual(window, INIT_WINDOW_CYCLES)

    def test_start_up_image_follows_the_configuration(self):
        model = startup_image(self.target.pristine_cfg, self.symbols)
        nonzero = sum(1 for b in model if b)
        cfg = bytearray(self.target.pristine_cfg)
        cfg[0x0B] -= 1
        self.assertLess(sum(1 for b in startup_image(cfg, self.symbols) if b), nonzero)
        consts = build.startup_constants()
        self.assertEqual((consts["STARTUP_DETECT_THR"], consts["STARTUP_SLOTS"], consts["STARTUP_TICK_PERIOD"],
                          consts["STARTUP_INT_PIN"]), (cfg[0x00], cfg[0x0B] + 1, cfg[0x6B], cfg[0x26]))

    def div_cases(self):
        rng = random.Random(11)
        cases = list(DIV_EDGES)
        for a in (0, 1, 7, 100, 1000, 65535, 1 << 20, 1 << 30, INT_MAX):
            for b in (1, 2, 3, 7, 13, 100, 255, 1000, 65535):
                cases += [(a, b), (-a, b), (a, -b), (-a, -b)]
        cases += [(s32(rng.getrandbits(32)), s32(rng.getrandbits(rng.choice((3, 8, 16, 31, 32))))) for _ in range(2000)]
        cases += [(rng.randrange(1 << rng.randrange(1, 31)), rng.randrange(1, 1281)) for _ in range(1000)]
        return cases

    def test_divide_results_and_cycles(self):
        for a, b in self.div_cases():
            q, r = ref_div(a, b)
            got = self.run_function("__aeabi_idivmod", a, b)
            self.assertEqual((s32(got["r0"]), s32(got["r1"])), (q, r), (a, b))
            if div_modelled(a, b):
                self.assertEqual(got["cycles"], div_cycles(a, b), (a, b))
            for name, want in (("cb_div", 0 if b == 0 else q), ("cb_mod", a if b == 0 else r)):
                wrapped = self.run_function(name, a, b)
                self.assertEqual(s32(wrapped["r0"]), want, (name, a, b))
                if div_modelled(a, b):
                    self.assertEqual(wrapped["cycles"] - got["cycles"], DIV_WRAPPER[name], (name, a, b))

    def row_cases(self):
        flat = [100] * 8
        touch = [100] * 7 + [76]
        wide = [0, 255, 255, 0, 3, 200, 7, 1]
        h1, h2 = [255, 0, 255, 0, 1, 2, 3, 4], [255, 255, 0, 0, 9, 8, 7, 6]
        base = dict(mark=12, neg=-12, filt=2, rows=13, fsr=10, marker=0, row=0, samples=flat, ref=flat, h1=flat,
                    h2=flat, marks=0)
        edges = [dict(), dict(samples=touch), dict(row=12, samples=touch), dict(row=5, samples=touch),
                 dict(row=5, samples=[100] * 7 + [112]), dict(row=5, samples=[100] * 7 + [140], neg=-40),
                 dict(row=12, samples=touch, marks=1 << 3), dict(rows=1, samples=touch), dict(row=3, rows=0, samples=touch),
                 dict(fsr=1, row=4, samples=[0, 1, 2, 3, 250, 251, 254, 255], ref=[9] * 8),
                 dict(fsr=1, row=4, samples=[0, 1, 2, 3, 250, 251, 254, 255], marker=0xFF),
                 dict(marker=0xFF, row=2, samples=wide, h1=h1, h2=h2),
                 dict(marker=0xFF, filt=1, row=2, samples=wide, h1=h1, h2=h2),
                 dict(marker=0xFF, filt=1, row=2, samples=[5, 5, 5, 9, 1, 1, 7, 7], h1=[5, 9, 1, 5, 1, 7, 7, 1],
                      h2=[9, 5, 9, 1, 7, 1, 1, 7]),
                 dict(marker=0xFF, filt=0, row=2, samples=wide), dict(marker=0xFF, filt=3, row=2, samples=wide),
                 dict(marker=7, row=3, samples=touch), dict(marker=3, row=3, samples=[1, 2, 3, 4, 5, 6, 7, 8]),
                 dict(marker=0xFF, row=12, samples=[300, 1000, 65535, 0, 256, 255, 32768, 32767]),
                 dict(marker=0xFF, filt=1, row=12, samples=[300, 1000, 65535, 0, 256, 255, 32768, 32767]),
                 *[dict(marker=0xFF, row=3, samples=[first + i - 2 * h for i in range(8)], h1=[h] * 8, h2=[h] * 8)
                   for first, h in ((44, 14), (764, 250), (780, 250))],
                 dict(row=6, samples=[100] * 7 + [65535]), dict(row=6, samples=[100] * 7 + [32868]), dict(mark=0, row=6),
                 dict(mark=255, neg=0x7FFF, row=6), dict(row=12, rows=13, samples=[0] * 8)]
        keys = ("mark", "neg", "filt", "rows", "fsr", "marker", "row", "samples", "ref", "h1", "h2", "marks")
        cases = [tuple(dict(base, **e)[k] for k in keys) for e in edges]
        rng = random.Random(12)
        for _ in range(1500):
            rows = rng.choice((13, 13, 13, 1, 2, 20))
            row = rng.randrange(rows)
            byte = lambda: rng.choice((rng.randrange(256), rng.randrange(90, 120)))
            samples = [rng.choice((byte(), byte(), rng.getrandbits(16))) for _ in range(8)]
            cases.append((rng.choice((12, 0, 30)), rng.choice((-12, -40, 0, 5)), rng.choice((0, 1, 2, 2, 3)), rows,
                          rng.choice((1, 2, 5, 200)), rng.choice((0, row, max(row - 1, 0), row + 1, 0xFF)), row,
                          samples, [byte() for _ in range(8)], [byte() for _ in range(8)], [byte() for _ in range(8)],
                          rng.getrandbits(13)))
        return cases

    def test_cb_row_results_and_cycles(self):
        t = self.target
        for case in self.row_cases():
            mark, neg, filt, rows, fsr, marker, row, samples, ref, h1, h2, marks = case
            t.reset({0x01: mark, 0x06: rows, 0x98: filt, 0xB2: neg & 0xFF, 0xB3: (neg >> 8) & 0xFF})
            t.put(RAM_BASE, [marker])
            t.put(0x20000A1B, [fsr])
            t.put(SAMPLES, struct.pack("<8H", *samples))
            t.put(MARKS, struct.pack("<Q", marks))
            t.put(REF_MAP + 8 * row, ref)
            t.put(HIST1 + 8 * row, h1)
            t.put(HIST2 + 8 * row, h2)
            got = self.run_function("cb_row", SAMPLES, row, MARKS)
            ram = t.chip.read_ram
            result = (list(struct.unpack("<8H", bytes(ram(SAMPLES, 16)))) + list(ram(REF_MAP + 8 * row, 8))
                      + list(ram(HIST1 + 8 * row, 8)) + list(ram(HIST2 + 8 * row, 8))
                      + [t.u8(RAM_BASE), struct.unpack("<Q", bytes(ram(MARKS, 8)))[0]])
            self.assertEqual(result, ref_row(*case), case)
            want = row_cycles(*case)
            if want is not None:
                self.assertEqual(got["cycles"], want, case)

    def test_cb_row_instruction_and_fetch_counts(self):
        from unicorn import UC_HOOK_CODE
        t = Target(self.image, self.symbols)
        seen = {"insns": 0, "words": 0, "word": None}

        def fetch(_mu, address, size, _data):
            seen["insns"] += 1
            for half in range(address, address + size, 2):
                word = half & ~3
                if word != seen["word"] or (half == address and address != seen["next"]):
                    seen["words"] += 1
                seen["word"] = word
            seen["next"] = address + size

        t.chip.mu.hook_add(UC_HOOK_CODE, fetch)
        for path, (marker, fsr, insns, words) in ROW_COUNTS.items():
            most = [0, 0]
            for row in (0, 5, 12):
                for level in range(16, 256):
                    t.reset({0x01: 12, 0x06: 13, 0x98: 2, 0xB2: 0xF4, 0xB3: 0xFF})
                    t.put(RAM_BASE, [marker])
                    t.put(0x20000A1B, [fsr])
                    t.put(SAMPLES, struct.pack("<8H", *[level] * 8))
                    for at in (REF_MAP, HIST1, HIST2):
                        t.put(at + 8 * row, [level] * 8)
                    seen.update(insns=0, words=0, word=None, next=None)
                    t.call("cb_row", SAMPLES, row, MARKS)
                    most = [max(most[0], seen["insns"]), max(most[1], seen["words"])]
            self.assertGreater(most[0], 8 * 8, path)
            self.assertLessEqual(most[0], insns, path)
            self.assertLessEqual(most[1], words, path)

    def test_raised_map_counter(self):
        t = self.target
        flat = [180] * 104
        cases = [(10, 0, 5, [255] * 104), (11, 0, 5, [255] * 104), (11, 0, 5, flat), (11, 0, 100, [255] + flat[1:]),
                 (11, 0, 99, [255] + flat[1:]), (11, 3, 7, [255] + flat[1:]), (11, 3, 7, flat),
                 (U32, 0, 0, [180] * 40 + [11, 59, 3, 0, 20, 30, 40, 50] + [180] * 56),
                 (11, 0, 0, [180] * 40 + [60] * 8 + [180] * 56), (11, 0, 0, [180] * 40 + [10] * 8 + [180] * 56),
                 (11, 0, 0, [180] * 96 + [59] * 8), (11, 0, 0, [254] * 104), (0, 0, 9, flat),
                 (11, 0, 255, [255] * 104), (11, 0, 255, flat), (11, 0, 101, [11] * 104)]
        rng = random.Random(13)
        for _ in range(500):
            hist = [rng.choice((180, 180, 180, rng.randrange(256), rng.randrange(8, 62))) for _ in range(104)]
            cases.append((rng.choice((0, 10, 11, 500)), rng.choice((0, 0, 1, 60)), rng.choice((0, 20, 99, 100, 255)),
                          hist))
        for frame, palm, raised, hist in cases:
            t.reset()
            t.put(0x2000000C, struct.pack("<I", frame))
            t.put(0x20000002, [palm])
            t.put(0x20000005, [raised])
            t.put(HIST1, hist)
            self.run_function("raised_map_counter")
            self.assertEqual((t.u8(0x20000005), t.u8(0x20000002)), ref_raised(frame, palm, raised, hist),
                             (frame, palm, raised))

    def noise_cases(self):
        def case(**kw):
            d = dict(spread=0, palm=0, flag3=0, raised=0, peak=1000, flags=0, frame=500, quiet=9, thr=37,
                     diff=[0] * 104)
            d.update(kw)
            return tuple(d[k] for k in ("spread", "palm", "flag3", "raised", "peak", "flags", "frame", "quiet", "thr",
                                        "diff"))

        palm = [50] * 32 + [0] * 72
        cases = [case(), case(spread=26, diff=[-100] * 8 + [0] * 96), case(spread=25, diff=[-100] * 8 + [0] * 96),
                 case(spread=26, diff=[-100] * 5 + [100] * 6 + [0] * 93),
                 case(spread=26, diff=[-41] * 5 + [0] * 99, peak=100), case(diff=[-41] * 10 + [41] * 10 + [0] * 84),
                 case(diff=[-50] * 5 + [0] * 99, peak=250), case(raised=21), case(raised=21, palm=1),
                 case(raised=21, flag3=1), case(raised=21, diff=[100] * 6 + [0] * 98), case(diff=palm),
                 case(diff=palm, frame=100), case(diff=palm, flags=8), case(diff=palm, palm=9),
                 case(diff=[50] * 11 + [0] * 93, palm=5), case(diff=[50] * 11 + [0] * 93, palm=0),
                 case(diff=[61] + [0] * 103, quiet=7), case(diff=[20, 30, 40, 59, 60, 100, 5, -3] + [0] * 96),
                 case(diff=[20, 30, 40, 59, 60, 100, 5, -3] + [0] * 96, flag3=1),
                 case(diff=[20, 30, 40, 59, 60, 100, 5, -3] * 13, flag3=1),
                 case(diff=[-20, -30, -5, -9, 4, 0, -1, 3] + [0] * 96),
                 case(diff=[-7, -1, 0, 0, 0, 0, 0, 0] + [-9, 1, 0, 0, 0, 0, 0, 0] + [0] * 88),
                 case(diff=[255] * 104), case(diff=[-255] * 104), case(diff=[-510] * 104, spread=26),
                 case(diff=[32767, -32768] * 52), case(diff=[-32768] * 104, spread=200), case(diff=[700] * 104),
                 case(diff=[20000, 20000, -5000] + [0] * 101),
                 case(spread=255, diff=[-300] * 2 + [0] * 102, peak=65535),
                 case(frame=0x12345678, thr=45, spread=7, flag3=1, palm=30)]
        rng = random.Random(14)
        for _ in range(1500):
            kind = rng.random()
            if kind < 0.4:
                diff = [rng.randrange(-12, 13) for _ in range(104)]
            elif kind < 0.7:
                diff = [rng.choice((rng.randrange(-12, 13), rng.randrange(-300, 300))) for _ in range(104)]
            elif kind < 0.9:
                diff = [rng.randrange(-80, 120) for _ in range(104)]
            else:
                diff = [s16(rng.getrandbits(16)) for _ in range(104)]
            cases.append((rng.choice((0, 25, 26, 255)), rng.choice((0, 0, 1, 9, 10, 59, 60, 255)),
                          rng.choice((0, 0, 1)), rng.choice((0, 20, 21, 100, 255)),
                          rng.choice((0, 1000, 6000, 65535)), rng.getrandbits(8),
                          rng.choice((0, 100, 101, 65536, U32)), rng.randrange(256), rng.randrange(256), diff))
        return cases

    def test_noise_stat_cm_with_both_asm_loops(self):
        t = self.target
        for c in self.noise_cases():
            spread, palm, flag3, raised, peak, flags, frame, quiet, thr, diff = c
            t.reset()
            t.put(0x20000001, [spread, palm, flag3])
            t.put(0x20000005, [raised])
            t.put(0x20000008, struct.pack("<H", peak))
            t.put(0x20000AB0, [flags])
            t.put(0x2000000C, struct.pack("<I", frame))
            t.put(0x20000A1D, [quiet])
            t.put(0x20000A1A, [thr])
            t.put(DIFF, struct.pack("<104h", *diff))
            t.put(STATS_BLOCK, struct.pack("<12H", *STATS_START))
            t.set_io(WATCHDOG_FEED, 0xFFFF, 2)
            self.run_function("noise_stat_cm")
            delays = [call for call in t.calls if call[0] == "rom_delay"]
            last = delays[-1] if delays else None
            got = [t.u8(0x20000002), t.u8(0x20000005), t.u16(0x20000008), t.u8(0x20000AB0), t.u8(0x20000A1D),
                   t.io(WATCHDOG_FEED, 2), len(delays), last[1][0] if last else 0, last[2]["feed"] if last else 0,
                   *struct.unpack("<12H", bytes(t.chip.read_ram(STATS_BLOCK, 24))),
                   *struct.unpack("<104h", bytes(t.chip.read_ram(DIFF, 208)))]
            self.assertEqual(got, ref_noise(*c), c[:9])

    def post_states(self):
        rng = random.Random(15)
        states = []
        for s, hold, age, x, y, dx, dy, ae in ((0, 2, 5, 100, 100, 30, 0, 64), (0, 2, 5, 100, 100, 3, 0, 64),
                                                (0, 1, 5, 100, 100, 0, 0, 64), (0, 0x82, 0, -5, 900, 0, 0, 64),
                                                (2, 2, 1, 470, 10, 16, 16, 0), (5, 0x85, 30, 32767, -32768, 0, 0, 64)):
            st = Track(young_limit=1, touch_count=rng.choice((0, 1, 3)))
            st.slot(s, id=s, flags=3, state=0x20, age=age, hold=hold, x=x, y=y)
            st.cfg[0xAE] = ae
            st.script.update(dx=dx, dy=dy)
            states.append(st)
        for slots in (0, 1, 6):
            st = random_track(rng, slots)
            states.append(st)
        states += [random_track(rng) for _ in range(1500)]
        return states

    def test_trk_smooth_post(self):
        t = self.target
        for st in self.post_states():
            t.reset(st.cfg)
            t.put(SLOTS_BASE, st.slots)
            t.put(0x20000A49, [st.v["young_limit"]])
            t.put(0x20000A23, [st.v["touch_count"]])
            t.smooth = (st.script["dx"], st.script["dy"])
            self.run_function("trk_smooth_post", 0)
            want = ref_post(st.copy())
            self.assertEqual(bytes(t.chip.read_ram(SLOTS_BASE, len(want.slots))), bytes(want.slots), st.line(0))
            self.assertEqual(t.u8(0x20000A23), want.v["touch_count"], st.line(0))
            smooth = [(call[1][0] - SLOTS_BASE) // 36 for call in t.calls if call[0] == "rom_smooth"]
            self.assertEqual(smooth, [call[1] for call in want.calls if call[0] == 4], st.line(0))
            self.assertTrue(all(call[1][1] == 9 for call in t.calls if call[0] == "rom_smooth"))

    def rule_states(self):
        rng = random.Random(22)
        base = Track().cand(0, 300, 300).slot(0, id=0, x=300, y=300, at_down=1, hold=4, age=5, vx=100, vy=0)
        states = [(base.copy().slot(0, x=x, vx=vx, vy=vy, age=age), 0, 0)
                  for x in (300, 150, 151, -300, 0, 1000) for vx, vy in ((100, 0), (-40, 0), (-32768, -32767))
                  for age in (5, 9, 10, 21)]
        states.append((base, 0xFF, 0))
        for _ in range(4000):
            st = random_track(rng)
            st.cfg[0x1C] = rng.choice((150, 0, 1, 255))
            st.cfg[0x2D] = rng.choice((5, 0, 1, 255))
            st.cfg[0x8D] = rng.choice((20, 0, 255))
            st.cfg[0x1B] = rng.choice((40, 0, 1, 39, 41, 255))
            states.append((st, rng.choice((0, 1, 5, 0xFF)), rng.randrange(6)))
        return states

    def test_trk_rule_results_and_cycles(self):
        t = self.target
        paths = set()
        for st, s, j in self.rule_states():
            t.reset(st.cfg)
            t.put(SLOTS_BASE, st.slots)
            t.put(CANDIDATES, st.cands)
            t.put(NO_CAND_FRAMES, struct.pack("<H", st.v["no_cand"]))
            out = self.run_function("trk_rule", s, j)
            paths.add(rule_path(st, s, j)[0])
            self.assertEqual((out["r0"], out["cycles"]), (ref_rule(st, s, j), rule_cycles(st, s, j)), st.line(1, s, j))
        self.assertEqual(len(paths), len(RULE_FIXED) + len(RULE_SPEED) * len(RULE_TAIL))

    def prox_events(self, keys, state, hold, cands, diff):
        if state == 0:
            return (), PROX_IDLE
        nodes = 26 if keys else 34
        count = sum(1 for d in diff[:nodes] if d >= 10)
        at = PROX_LOOP[keys != 0] + PROX_NODE * nodes + PROX_SCAN_END
        candidates = None
        if count >= 10:
            near = at + PROX_NEAR_AT
        elif count < 6:
            candidates = at + PROX_FEW_AT
        elif state & 0x7F:
            near = at + PROX_KEEP_AT
        else:
            candidates = at + PROX_SIX_AT
        pulse = False
        if candidates is not None and cands <= 1:
            hold_at = candidates + PROX_CAND_HOLD
            if hold:
                end = hold_at + PROX_HOLD_END
            else:
                pulse = state == 0x81
                end = hold_at + PROX_HOLD_FAR + PROX_FAR_END[pulse]
        else:
            if candidates is not None:
                near = candidates + PROX_CAND_NEAR
            pulse = state == 0x80
            end = near + (PROX_RISE if pulse else PROX_STAY) + PROX_WRITE_END
        if not pulse:
            return (), end + PROX_QUIET_RETURN
        return tuple(end + k for k in PROX_PULSE[:3]), end + PROX_PULSE[3]

    def test_proximity(self):
        from unicorn import UC_HOOK_MEM_WRITE
        t = self.target
        edges = []
        handle = t.chip.mu.hook_add(UC_HOOK_MEM_WRITE, lambda uc, a, address, size, value, u: edges.append(
            t.chip.now()), begin=INT_PORT, end=INT_PORT)
        try:
            for c in proximity_cases():
                proximity_setup(t, c)
                pin, keys, port, state, hold, cands, diff = c
                edges.clear()
                start = t.chip.now()
                out = self.run_function("proximity")
                delays = [k for k in t.calls if k[0] == "rom_delay"]
                got = [t.u8(0x2000005B), t.u8(0x20000066), t.io(INT_PORT), len(delays)]
                got += [delays[0][1][0], delays[0][2]["int_port"]] if delays else [0, 0]
                self.assertEqual(got, ref_prox(pin, keys, port, state, hold, cands, diff), (pin, keys, state, hold, cands))
                times = tuple(round((e - start) / t.chip.cycle_ps) for e in edges)
                calls = tuple(round((k[2]["t"] - start) / t.chip.cycle_ps) for k in delays)
                events = times[:1] + calls + times[1:]
                self.assertEqual((events, out["cycles"]), self.prox_events(keys, state, hold, cands, diff),
                                 (pin, keys, state, hold, cands))
        finally:
            t.chip.mu.hook_del(handle)

    def test_int_release(self):
        t = self.target
        for pin in (2, 0, 7):
            for mode in (0, 1, 2, 3, 6, 7, 0xA, 0xFF):
                for port in (0x00, 0xFF, 0x5A):
                    t.reset({0x26: pin})
                    t.set_io(INT_PORT, port)
                    out = self.run_function("int_release", mode)
                    expected = port | (1 << pin) if mode == 0 else port & ~(1 << pin) & 0xFF if mode == 2 else port
                    self.assertEqual((t.io(INT_PORT), out["cycles"]),
                                     (expected, INT_RELEASE.get(mode, INT_RELEASE_OTHER)), (pin, mode, port))

    def test_cb_edge_results_and_cycles(self):
        t = self.target
        cfg = t.pristine_cfg
        rng = random.Random(23)
        cases = [(axis, peak, inner, row, col) for axis in (0, 1) for row in (0, 12) for col in (0, 7)
                 for peak, inner in ((1000, 200), (1000, -200), (-1000, 200), (300, 1000), (50, -3000), (1, 0))]
        cases += [(rng.choice((0, 1)), rng.choice((rng.randrange(1, 3000), rng.randrange(-3000, 0))),
                   rng.randrange(-4000, 4000), rng.choice((0, 12)), rng.choice((0, 7))) for _ in range(400)]
        for axis, peak, inner, row, col in cases:
            t.reset()
            t.put(EDGE_PEAK, struct.pack("<h", peak))
            t.put(EDGE_INNER, struct.pack("<h", inner))
            t.put(EDGE_ARGS, struct.pack("<II", row, col))
            got = self.run_function("cb_edge", 0, axis, EDGE_PEAK, EDGE_INNER)
            case = (axis, peak, inner, row, col)
            self.assertEqual((got["r0"], got["cycles"]),
                             (edge_reference(cfg, *case), edge_cycles(*case)), case)

    def accesses_of(self, name):
        from unicorn import UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MEM_WRITE
        t, seen = self.target, []

        def on_access(uc, access, address, size, value, user):
            if not STACK_TOP - 64 <= address <= STACK_TOP:
                seen.append(("write" if access == UC_MEM_WRITE else "read", address, size))
        handles = [t.chip.mu.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, on_access, begin=begin, end=end)
                   for begin, end in ((RAM_BASE, RAM_BASE + RAM_SIZE - 1), (0x40000000, 0x40002FFF))]
        try:
            return self.run_function(name), seen
        finally:
            for handle in handles:
                t.chip.mu.hook_del(handle)

    def test_irq1_tick(self):
        t = self.target
        acknowledge = [("read", TIMER_STATUS, 2), ("write", TIMER_STATUS, 2), ("read", TICK, 1)]
        for tick in range(256):
            t.reset()
            t.set_io(TIMER_STATUS, 0x8001, 2)
            t.set_io(WATCHDOG_FEED, 0xFFFF, 2)
            t.put(TICK, [tick])
            got, seen = self.accesses_of("irq1_tick")
            path = "full" if tick == 0xFF else "feed" if tick < 23 else "stopped"
            stored = [("write", TICK, 1)] * (path != "full") + [("write", WATCHDOG_FEED, 2)] * (path == "feed")
            self.assertEqual((t.u8(TICK), t.io(TIMER_STATUS, 2), t.io(WATCHDOG_FEED, 2), seen, got["cycles"]),
                             (min(tick + 1, 0xFF), 0x8001, 0 if path == "feed" else 0xFFFF, acknowledge + stored,
                              TICK_CYCLES[path]), tick)

    def test_irq3_afe(self):
        t = self.target
        stacked = STACK_TOP + STACKED_PC
        for status in (0, 0x80, 0x7F, 0x1234, 0xFFFF):
            for pc, path, after in ((WAIT_LOOP_LOAD, "asleep", WAIT_LOOP_LOAD), (WAIT_LOOP_WFI, "wfi ahead", WAIT_LOOP_LOAD),
                                    (WAIT_LOOP_MASK_READ, "mask not read", WAIT_LOOP_MASK_READ),
                                    (WAIT_LOOP_MASK_READ + 2, "mask read", WAIT_LOOP_LOAD),
                                    (WAIT_LOOP_BRANCH, "mask read", WAIT_LOOP_LOAD), (0xCB9A, "elsewhere", 0xCB9A)):
                t.reset()
                t.set_io(AFE_IRQ_STATUS, status, 2)
                t.put(stacked, struct.pack("<I", pc))
                got, seen = self.accesses_of("irq3_afe")
                frame = [("read", stacked, 4)] + [("write", stacked, 1)] * (after != pc)
                self.assertEqual((t.io(AFE_IRQ_STATUS, 2), seen, [name for name, _, _ in t.calls], got["cycles"]),
                                 (status | 0x80, [("read", AFE_IRQ_STATUS, 2), ("write", AFE_IRQ_STATUS, 2)] + frame,
                                  ["rom_irq3_line_done"], AFE_CYCLES[path]), (hex(status), hex(pc)))
                self.assertEqual(struct.unpack("<I", bytes(t.chip.read_ram(stacked, 4)))[0], after, hex(pc))

    def test_irq3_afe_moves_no_stacked_pc_outside_the_rom_wait_loop(self):
        t = self.target
        stacked = STACK_TOP + STACKED_PC
        frame = [0xA5A50000 + k for k in range(8)]
        values = list(range(0, 0x10000, 2)) + [0x1FFFFFFE, 0x20000370, 0x1C24E, 0x8000C250, 0xFFFFC24E, 0xFFFFFFFE]
        t.reset()
        moved = []
        for pc in values:
            frame[6] = pc
            t.put(STACK_TOP, struct.pack("<8I", *frame))
            self.run_function("irq3_afe")
            after = struct.unpack("<8I", bytes(t.chip.read_ram(STACK_TOP, 32)))
            self.assertEqual(after[:6] + after[7:], tuple(frame[:6] + frame[7:]), hex(pc))
            if after[6] != pc:
                self.assertEqual(after[6], WAIT_LOOP_LOAD, hex(pc))
                moved.append(pc)
        self.assertEqual(moved, [WAIT_LOOP_WFI, *range(WAIT_LOOP_MASK_READ + 2, WAIT_LOOP_BRANCH + 2, 2)])

    def test_irq4_i2c(self):
        t = self.target
        low, high = I2C_FLASH_WINDOWS
        flash = dict(zip(range(low, high), bytes(t.chip.mu.mem_read(low, high - low))))
        for c in i2c_cases():
            i2c_setup(t, c)
            got = self.run_function("irq4_i2c")
            calls = [(name, r[0]) for name, r, _ in t.calls]
            state = [t.io(I2C_EVENT, 2), t.io(I2C_DATA, 2), struct.unpack("<I", bytes(t.chip.read_ram(I2C_BASE, 4)))[0],
                     struct.unpack("<I", bytes(t.chip.read_ram(I2C_INDEX, 4)))[0], t.u8(I2C_COUNT), t.u8(FLAGS),
                     t.io(I2C_CONTROL, 2), t.u8(TICK), bytes(t.chip.read_ram(REPORT, I2C_WINDOW_SIZE)), calls,
                     got["cycles"]]
            ref = I2c(flags=c["flags"], base=c["base"], index=c["index"], count=c["count"],
                      frame_counter=c["frame_counter"], tick=c["tick"], control=c["control"], window=i2c_window())
            ref.flash = dict(flash)
            ref.step(c["status"], c["data"])
            names = {1: "rom_d1xx_dispatch", 2: "rom_timer_load"}
            want = ref.rows[-1][:5] + ref.rows[-1][5:7] + [ref.tick, bytes(ref.window),
                                                          [(names[k], v) for k, v, _ in ref.calls],
                                                          I2C_CYCLES[i2c_path(c)]]
            self.assertEqual(state, want, (c, i2c_path(c)))

    def test_publish(self):
        t = self.target
        from unicorn import UC_HOOK_MEM_READ
        reads = []

        def on_read(uc, access, address, size, value, user):
            reads.append(address)
            if len(reads) == reads_ack[0]:
                uc.mem_write(REPORT, bytes([0xAB]))

        reads_ack = [0]
        handle = t.chip.mu.hook_add(UC_HOOK_MEM_READ, on_read, begin=REPORT, end=REPORT)
        try:
            self.check_publish(t, reads, reads_ack)
        finally:
            t.chip.mu.hook_del(handle)

    def check_publish(self, t, reads, reads_ack):
        for c in publish_cases():
            publish_setup(t, c)
            reads.clear()
            reads_ack[0] = c["ack"]
            self.run_function("publish")
            want = ref_publish(c)
            hooks = [k for k in t.calls if k[0] == "rom_publish_hook"]
            delays = [k for k in t.calls if k[0] == "rom_delay"]
            builds = [k for k in t.calls if k[0] == "rom_report_build"]
            got = [t.io(INT_PORT), t.u8(0x20000065), t.u8(0x20000064), *t.chip.read_ram(REPORT, 7), len(hooks)]
            got += [len(delays), delays[0][1][0], delays[0][2]["int_port"]] if delays else [0, 0, 0]
            got += [len(builds), builds[0][2]["i2c_base"], builds[0][2]["int_port"], builds[0][2]["sent"]] \
                if builds else [0, 0, 0, 0]
            got.append(struct.unpack("<I", bytes(t.chip.read_ram(I2C_BASE, 4)))[0])
            got.append(len(reads) if builds else 0)
            self.assertEqual(got, want[:18] + [want[19], want[18]], c)


if __name__ == "__main__":
    unittest.main()
