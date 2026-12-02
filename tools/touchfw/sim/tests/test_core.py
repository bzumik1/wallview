import os
import re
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
from chip import MS, US
from frontend import PanelModel
from host import write_bytes
from system import System

DONE = 0xD0E
RES = 0x20000300
MODE = 0x20000400
BOOTS = 0x20000404
LOG = 0x20000380
LOGN = 0x2000037C
TEST_WIRING = {
    "tx": [[0x40001011 + 4 * (r // 4), 1 << (r % 4)] for r in range(4)],
    "rx": [[0x40001021, 1 << c] for c in range(8)],
    "channels": [0x40001040 + 4 * k for k in range(8)],
    "int_bit": 2,
    "i2c_address": 0x5A,
}
IMAGE = None


def image():
    global IMAGE
    if IMAGE is None:
        IMAGE = fwbuild.build()
    return IMAGE


class RowPanel(PanelModel):
    def convert(self, t0_ns, t1_ns, kind, tx_rows, afe, frame_seq):
        if kind == "row":
            return [100 * tx_rows[0] + c for c in range(8)]
        return [7] * 8


def system(mode, **options):
    flash, rom = image()
    options.setdefault("ram_policy", "kept")
    s = System(flash, rom, TEST_WIRING, panel=RowPanel(), **options)
    s.chip.write_ram(MODE, struct.pack("<I", mode))
    return s


def words(s, address, n):
    return list(struct.unpack(f"<{n}I", s.chip.read_ram(address, 4 * n)))


def edges(s):
    return [(t, level) for t, level in s.int_edges]


def program(steps):
    def gen(runner, prog):
        results = []
        for step in steps:
            if step[0] == "until":
                yield ("until", step[1])
            else:
                results.append((yield step))
        prog.results = results
    return gen


class Exceptions(unittest.TestCase):
    EXPECTED = [0x14, 0x24, 0x13, 0x14, 0x24, 0x23, 0xAA, 0x13, 0x14, 0x11, 0x24, 0x23, 0xBB, 0x30]

    def run_mode(self, take_point):
        s = system(1, take_point=take_point)
        s.run_ms(40)
        self.assertEqual(words(s, RES, 1)[0], DONE)
        n = words(s, LOGN, 1)[0]
        self.assertEqual(list(s.chip.read_ram(LOG, n)), self.EXPECTED)
        self.assertEqual([f for f in s.chip.findings if f["kind"] != "deadlock"], [])
        return s

    def test_priorities_nesting_tail_chain_block(self):
        self.run_mode("block")

    def test_priorities_nesting_tail_chain_and_stacking_instr(self):
        s = self.run_mode("instr")
        r = words(s, 0x20000310, 7)
        self.assertEqual(r[:5], [0x11111111, 0x22222222, 0x33333333, 0x44444444, 0x55555555])
        self.assertEqual(r[5], r[6])


class TimerAndSleep(unittest.TestCase):
    def test_timer_period_and_wfi(self):
        s = system(2)
        s.run_ms(60)
        self.assertEqual(words(s, RES, 1)[0], DONE)
        e = edges(s)
        fall = next(t for t, lv in e if lv == 0)
        rise = next(t for t, lv in e if lv == 1 and t > fall)
        period = round((2 << 5) * 993 * US / 32) + 150 * US
        self.assertLess(abs((rise - fall) - 9 * period), 50 * US)

    def test_deep_sleep_pauses_watchdog_and_bus_activity_wakes(self):
        s = system(10)
        s.host.start("wake", program([("until", 80 * MS), ("xfer", [("w", [0x00])])]))
        s.run_ms(120)
        self.assertEqual(s.chip.resets, [])
        self.assertEqual(words(s, RES, 1)[0], DONE)
        self.assertEqual(words(s, RES + 20, 1)[0], 1)


class Resets(unittest.TestCase):
    def test_sysresetreq(self):
        s = system(3)
        s.run_ms(80)
        self.assertEqual([c for _, c in s.chip.resets], ["SYSRESETREQ"])
        self.assertEqual(words(s, BOOTS, 1)[0], 2)
        self.assertEqual(words(s, RES, 1)[0], DONE)

    def watchdog_reset_time(self, k):
        s = system(4, watchdog_k=k)
        s.run_ms(90)
        self.assertEqual([c for _, c in s.chip.resets], ["watchdog"])
        self.assertEqual(words(s, BOOTS, 1)[0], 2)
        period = 993 * US + 150 * US
        return s.chip.resets[0][0] - 28 * MS, period

    def test_watchdog_k1_resets_at_second_expiry(self):
        t, period = self.watchdog_reset_time(1)
        self.assertLess(abs(t - 2 * period), 20 * US)

    def test_watchdog_k2_resets_at_third_expiry(self):
        t, period = self.watchdog_reset_time(2)
        self.assertLess(abs(t - 3 * period), 20 * US)


class Faults(unittest.TestCase):
    def test_unaligned_access_faults_with_alignment_check(self):
        s = system(5, alignment_check=True)
        s.run_ms(35)
        self.assertEqual(words(s, RES + 12, 1)[0], 0xFA17)
        self.assertTrue(any("unaligned" in f["detail"] for f in s.chip.findings))
        self.assertNotEqual(words(s, RES, 1)[0], DONE)

    def test_unaligned_access_passes_without_alignment_check(self):
        s = system(5, alignment_check=False)
        s.run_ms(35)
        self.assertEqual(words(s, RES, 1)[0], DONE)

    def test_thumb2_instruction_is_rejected(self):
        for take_point in ("block", "instr"):
            s = system(6, take_point=take_point)
            s.run_ms(35)
            self.assertEqual(words(s, RES + 12, 1)[0], 0xFA17, take_point)
            self.assertTrue(any("outside ARMv6-M" in f["detail"] for f in s.chip.findings), take_point)


class Afe(unittest.TestCase):
    def test_trigger_hypotheses_agree_for_enable_then_start(self):
        results = {}
        for trigger in ("H-a", "H-b", "H-c"):
            s = system(7, trigger=trigger)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, trigger)
            results[trigger] = words(s, RES + 28, 5)
        self.assertEqual(results["H-a"], [4] + [800 * r + 28 for r in range(4)])
        self.assertEqual(results["H-a"], results["H-b"])
        self.assertEqual(results["H-a"], results["H-c"])

    def test_conversion_takes_the_quantum(self):
        s = system(7)
        s.run_ms(40)
        self.assertEqual(s.afe.conversions, 4)
        self.assertEqual(s.afe.kinds, {"row": 4})


class I2c(unittest.TestCase):
    def test_handler_window_write_read_and_int(self):
        s = system(8)
        prog = s.host.start("bus", program([("until", 40 * MS), write_bytes(0x02, 0xAA, 0xBB),
                                            ("xfer", [("w", [0x02]), ("r", 2)]), write_bytes(0x00, 0x55)]))
        s.run_ms(60)
        results = prog.results
        self.assertTrue(all(r["ok"] for r in results))
        self.assertEqual(results[1]["reads"][0], [0xAA, 0xBB])
        self.assertIn(0, [lv for t, lv in s.int_edges])

    def test_transaction_in_boot_window_is_refused_and_reported(self):
        s = system(8)
        prog = s.host.start("early", program([("until", 10 * MS), write_bytes(0x00, 0x01)]))
        s.run_ms(20)
        self.assertFalse(prog.results[0]["ok"])
        self.assertTrue(any(f["kind"] == "boot_window_traffic" for f in s.chip.findings))

    def test_boot_loader_traffic_is_refused(self):
        s = system(8)
        s.host.start("boot", program([("until", 40 * MS), write_bytes(0xA0, 0x01, 0xAA)]))
        with self.assertRaises(ValueError):
            s.run_ms(50)

    def test_deadline_variant_reports_no_overrun_for_a_short_handler(self):
        s = system(8, i2c_timing="deadline")
        s.host.start("bus", program([("until", 40 * MS), write_bytes(0x02, 0xAA, 0xBB)]))
        s.run_ms(50)
        self.assertEqual(s.i2c.overruns, 0)


class Cycles(unittest.TestCase):
    def test_loop_cycle_count(self):
        for take_point in ("block", "instr"):
            s = system(9, take_point=take_point)
            s.run_ms(35)
            e = edges(s)
            fall = next(t for t, lv in e if lv == 0)
            rise = next(t for t, lv in e if lv == 1 and t > fall)
            self.assertEqual(round((rise - fall) / s.chip.cycle_ps), 402, take_point)


DIGEST_CODE = """
import sys
sys.path.insert(0, {sim!r}); sys.path.insert(0, {tests!r})
import test_core as t
print(t.digest_run())
"""


def digest_run():
    s = system(8)
    s.host.start("bus", program([("until", 40 * MS), write_bytes(0x02, 0xAA, 0xBB),
                                 ("xfer", [("w", [0x02]), ("r", 2)])]))
    s.run_ms(60)
    return s.host_digest(True)


class Determinism(unittest.TestCase):
    def test_same_digest_in_two_processes_with_different_hash_seeds(self):
        code = DIGEST_CODE.format(sim=str(SIM), tests=str(HERE))
        out = []
        for seed in ("1", "77"):
            env = dict(os.environ, PYTHONHASHSEED=seed, PYTHONDONTWRITEBYTECODE="1")
            out.append(subprocess.run([sys.executable, "-B", "-c", code], env=env, capture_output=True, text=True,
                                      check=True).stdout.strip())
        self.assertEqual(out[0], out[1])
        self.assertEqual(out[0], digest_run())


ENGINE = ["chip.py", "periph.py", "host.py", "frontend.py", "core_scenarios.py", "matrix.py"]
OWN_TESTS = ["tests/fwbuild.py", "tests/fw/testfw.c"]
FORBIDDEN = "|".join(["re" + "[/.]sim", "touchfw" + "[/.]re", "touch-firmware" + r"\.md", "in" + "situ",
                      "check" + "_signal", "signal" + "_models"])


class SourceRules(unittest.TestCase):
    def test_engine_does_not_import_vendor_derived_material(self):
        for name in ENGINE + OWN_TESTS + ["tests/test_core.py"]:
            self.assertNotRegex((SIM / name).read_text(), FORBIDDEN, name)

    def test_engine_has_no_wall_clock_or_unseeded_randomness(self):
        for name in ENGINE + ["system.py"]:
            text = (SIM / name).read_text()
            self.assertNotRegex(text, r"\btime\.time\(|os\.urandom|random\.random\(|import time\b", name)

    def test_no_comments_in_code(self):
        for name in ENGINE + OWN_TESTS + ["system.py", "cstsim.py", "tests/test_core.py"]:
            for line in (SIM / name).read_text().splitlines():
                stripped = line.strip()
                self.assertFalse(stripped.startswith("#") and not stripped.startswith(("#include", "#define")),
                                 f"{name}: {line}")
                self.assertFalse(stripped.startswith(("//", "/*")), f"{name}: {line}")


if __name__ == "__main__":
    unittest.main()
