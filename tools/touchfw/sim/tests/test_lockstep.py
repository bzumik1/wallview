import os
import struct
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SIM = HERE.parent
sys.path.insert(0, str(SIM))
sys.path.insert(0, str(HERE))

import fwbuild
import lockstep
from chip import MS
from system import System
from test_core import MODE, RowPanel, TEST_WIRING

IMAGES = {}


def image(*defines):
    if defines not in IMAGES:
        IMAGES[defines] = fwbuild.build(defines=defines)
    return IMAGES[defines]


def system(defines=(), mode=17, **options):
    flash, rom = image(*defines)
    options.setdefault("ram_policy", "kept")
    s = System(flash, rom, TEST_WIRING, panel=RowPanel(), **options)
    s.chip.write_ram(MODE, struct.pack("<I", mode))
    return s


def reader(runner, prog):
    while True:
        res = yield ("edge", "fall", None)
        if res == "edge":
            yield ("xfer", [("w", [0x02]), ("r", 2)])


def start_none(system):
    pass


def bus_program(runner, prog):
    yield ("until", 40 * MS)
    yield ("xfer", [("w", [0x00, 0x55])])
    yield ("until", 45 * MS)
    yield ("xfer", [("w", [0x00, 0x11])])


class Lockstep(unittest.TestCase):
    def test_null_resync_at_every_boundary_equals_a_single_run(self):
        alone = system()
        alone.run_ms(70)
        lock = lockstep.Lockstep(system(), system(), start_none, resync=True)
        r = lock.run(70)
        self.assertEqual(r["verdict"], "identical")
        self.assertGreater(r["resync"]["syncs"], 10)
        self.assertEqual(r["resync"]["skipped_count"], 0)
        digest = lockstep.events_digest(lockstep.host_events(alone))
        self.assertEqual(r["digests"], [digest, digest])

    def test_null_resync_with_a_host_program_and_i2c(self):
        def start(s):
            s.host.start("bus", bus_program)
        alone = system(mode=8)
        start(alone)
        alone.run_ms(60)
        lock = lockstep.Lockstep(system(mode=8), system(mode=8), start, resync=True)
        r = lock.run(60)
        self.assertEqual(r["verdict"], "identical")
        self.assertEqual(r["digests"][0], lockstep.events_digest(lockstep.host_events(alone)))

    def test_host_visible_difference_is_located(self):
        lock = lockstep.Lockstep(system(), system(("EXTRA=1",)), start_none)
        r = lock.run(60)
        self.assertEqual(r["verdict"], "host")
        self.assertTrue(r["reason"].startswith("time shift"))
        self.assertEqual(r["candidate"]["kind"], "F")
        rise5 = [e for e in lockstep.host_events(lock.ref) if e[1] == "R"][5]
        self.assertAlmostEqual(r["candidate"]["t_ms"], rise5[0] / MS, delta=0.01)

    def test_difference_without_host_effect_is_reported_only_by_deep(self):
        host = lockstep.Lockstep(system(), system(("HIDDEN=0x200",)), start_none).run(40)
        self.assertEqual(host["verdict"], "identical")
        self.assertNotIn("deep", host)
        deep = lockstep.Lockstep(system(), system(("HIDDEN=0x200",)), start_none, profile="deep").run(40)
        self.assertEqual(deep["verdict"], "identical")
        self.assertEqual(deep["deep"][0]["frame"], 1)
        self.assertEqual(deep["deep"][0]["ram"][0]["address"], "0x20000361")

    def test_small_time_shift_is_timing_only(self):
        r = lockstep.Lockstep(system(), system(("PULSE=60",)), start_none).run(40)
        self.assertEqual(r["verdict"], "timing")

    def test_stop_on_divergence_ends_early(self):
        lock = lockstep.Lockstep(system(), system(("EXTRA=1",)), start_none)
        r = lock.run(200, stop_on_divergence=True)
        self.assertTrue(r["stopped_early"])
        self.assertLessEqual(lock.ref.chip.t, 60 * MS)

    def test_resync_reports_the_frames_that_differ(self):
        r = lockstep.Lockstep(system(), system(("EXTRA=1",)), start_none, resync=True).run(60)
        self.assertEqual(r["resync"]["frames_with_difference"], 1)


if __name__ == "__main__":
    unittest.main()


class Sweep(unittest.TestCase):
    def test_forced_interrupt_at_every_instruction_finds_the_log_race(self):
        import sweep
        symbols = {}
        flash, rom = fwbuild.build(defines=("SWEEP",), symbol_map=symbols)

        def make():
            s = System(flash, rom, TEST_WIRING, panel=RowPanel(), ram_policy="kept", take_point="instr")
            s.chip.write_ram(MODE, struct.pack("<I", 18))
            return s

        def observe(s):
            n = struct.unpack("<I", s.chip.read_ram(0x2000037C, 4))[0]
            return list(s.chip.read_ram(0x20000380, n))

        lo = symbols["log_event"]
        ranges = [(symbols["mode_log_race"], symbols["mode_log_race"] + 64), (lo, lo + 32)]
        r = sweep.sweep(make, ranges, 3, 35, observe)
        self.assertEqual(r["baseline"], [0x70, 0x71, 0x72, 0x73])
        lost = [p for p in r["points"] if len(p["outcome"]) == 4]
        whole = [p for p in r["points"] if len(p["outcome"]) == 5]
        self.assertGreater(len(r["points"]), 20)
        self.assertTrue(lost)
        self.assertTrue(whole)
        self.assertTrue(all(lo <= p["pc"] < lo + 32 for p in lost))


SCRAMBLE = {
    "chip": lambda s: setattr(s.chip, "t", s.chip.t + 3 * 10 ** 6),
    "events": lambda s: setattr(s.chip, "events", []),
    "nvic": lambda s: setattr(s.chip, "enabled", 0),
    "exceptions": lambda s: setattr(s.chip, "active", [(16 + 5, 0)]),
    "registers": lambda s: [s.chip.mu.reg_write(getattr(__import__("unicorn").arm_const, f"UC_ARM_REG_R{k}"),
                                                0x5A5A0000 + k) for k in range(8)],
    "ram": lambda s: s.chip.write_ram(0x20000300, bytes([0x5A]) * 0x80),
    "mmio": lambda s: s.chip.io_store.update({0x40000F00: 0x12}),
    "peripherals": lambda s: (setattr(s.timer, "status", 1), setattr(s.timer, "reload_count", 99)),
    "host": lambda s: [setattr(p, "token", p.token + 5) for p in s.host.programs],
}


class Resync(unittest.TestCase):
    def case(self, component, skip):
        arms = []
        for _ in range(2):
            s = system()
            s.host.start("reader", reader)
            arms.append(s)
        a, b = arms
        a.chip.stop_at_boundaries = True
        hits = 0
        while hits < 4:
            a.chip.run(80 * MS)
            self.assertTrue(a.chip.boundary_hit)
            a.chip.boundary_hit = False
            hits += 1
        b.chip.run(a.chip.t)
        SCRAMBLE[component](b)
        lockstep.transfer_state(a, b, skip)
        same_state = lockstep.state_digest(a) == lockstep.state_digest(b)
        t_sync = a.chip.t
        a.chip.stop_at_boundaries = False
        a.run_ms(70)
        b.run_ms(70)
        same_run = (lockstep.host_events(a, t_sync) == lockstep.host_events(b, t_sync)
                    and a.chip.read_ram(0x20000000, 0x1000) == b.chip.read_ram(0x20000000, 0x1000))
        return same_state, same_run

    def test_every_component_is_transferred_and_each_omission_is_seen(self):
        for component in lockstep.COMPONENTS:
            self.assertEqual(self.case(component, frozenset()), (True, True), component)
            same_state, same_run = self.case(component, frozenset([component]))
            self.assertFalse(same_state and same_run, f"omitting {component} is not detected")
