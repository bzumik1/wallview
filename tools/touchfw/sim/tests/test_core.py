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
from chip import FLASH_SIZE, MS, RAM_BASE, ROM_BASE, ROM_SIZE, US, Chip, Config
from frontend import PanelModel
from host import mainline_driver, write_bytes
from system import System, boot_residue_spec

DONE = 0xD0E
RES = 0x20000300
MODE = 0x20000400
BOOTS = 0x20000404
PROBE = 0x20000408
RESF = 0x20000340
DELAYS = 0x20000700
RESIDUE = 0x20000680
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

    def test_boot_residue_written_at_power_on_and_at_every_reset(self):
        flash, _ = image()
        for policy in ("kept", "zero"):
            with self.subTest(ram_policy=policy):
                s = system(3, ram_policy=policy, boot_residue=((RESIDUE, 4, 6),))
                self.assertEqual(s.chip.read_ram(RESIDUE, 6), flash[4:10])
                s.chip.write_ram(RESIDUE, b"\xa5" * 10)
                s.run_ms(80)
                self.assertEqual([c for _, c in s.chip.resets], ["SYSRESETREQ"])
                tail = b"\xa5" * 4 if policy == "kept" else bytes(4)
                self.assertEqual(s.chip.read_ram(RESIDUE, 10), flash[4:10] + tail)

    def test_no_boot_residue_by_default(self):
        s = system(3)
        s.chip.write_ram(RESIDUE, b"\xa5" * 6)
        s.run_ms(80)
        self.assertEqual(s.chip.read_ram(RESIDUE, 6), b"\xa5" * 6)

    def test_boot_residue_spec_names(self):
        self.assertEqual(boot_residue_spec("none"), ())
        self.assertEqual(boot_residue_spec([[0x20000680, 4, 6]]), ((0x20000680, 4, 6),))
        for name in ("Checksum", "", "zero"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                boot_residue_spec(name)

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

    def test_thumb2_instruction_is_rejected_at_its_own_address(self):
        addresses = set()
        for take_point in ("block", "instr"):
            s = system(6, take_point=take_point)
            s.run_ms(35)
            self.assertEqual(words(s, RES + 12, 1)[0], 0xFA17, take_point)
            self.assertEqual(words(s, RES + 8, 1)[0], 0x77, take_point)
            details = [f["detail"] for f in s.chip.findings if "outside ARMv6-M" in f["detail"]]
            self.assertEqual(len(details), 1, take_point)
            addresses.add(re.search(r"at (0x[0-9a-f]+)", details[0]).group(1))
        self.assertEqual(len(addresses), 1)

    def test_store_to_code_memory_faults(self):
        s = system(12)
        s.run_ms(35)
        self.assertEqual(words(s, RES + 12, 1)[0], 0xFA17)
        self.assertNotEqual(words(s, RES, 1)[0], DONE)
        self.assertEqual(s.chip.read_ram(0x1000, 4), s.chip.flash[0x1000:0x1004])
        self.assertTrue(any(f["kind"] == "code_write" for f in s.chip.findings))


class ExceptionFrame(unittest.TestCase):
    def test_frame_flags_lr_and_realignment_across_an_interrupt(self):
        for take_point in ("block", "instr"):
            s = system(13, take_point=take_point)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, take_point)
            handler_sp, stacked_xpsr, stacked_lr, exc_return, apsr, lr, sp, odd_sp = words(s, RESF, 8)
            self.assertEqual(odd_sp & 7, 4, take_point)
            self.assertEqual(handler_sp, odd_sp - 32 - 4, take_point)
            self.assertEqual(stacked_xpsr, 0xF1000200, take_point)
            self.assertEqual(stacked_lr, 0x13579BDF, take_point)
            self.assertEqual(exc_return, 0xFFFFFFF9, take_point)
            self.assertEqual(apsr & 0xF0000000, 0xF0000000, take_point)
            self.assertEqual(lr, 0x13579BDF, take_point)
            self.assertEqual(sp, odd_sp, take_point)


class Priorities(unittest.TestCase):
    EXPECTED = [0x41, 0x51, 0x43, 0x53, 0x44, 0x54, 0xA1, 0x60, 0x43, 0x53, 0xA2, 0x61, 0x41, 0x51, 0xA3]

    def test_equal_priority_order_primask_and_wfi_under_primask(self):
        for take_point in ("block", "instr"):
            s = system(14, take_point=take_point)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, take_point)
            n = words(s, LOGN, 1)[0]
            self.assertEqual(list(s.chip.read_ram(LOG, n)), self.EXPECTED, take_point)

    def test_timer_status_is_write_one_to_clear(self):
        s = system(14)
        s.run_ms(40)
        self.assertEqual(words(s, RESF + 8, 3), [1, 1, 0])


class CycleClasses(unittest.TestCase):
    EXPECTED = [12, 10, 12, 9, 5, 14, 13, 5, 4, 6, 39, 48, 5, 5, 4]

    def test_cycles_per_instruction_class_and_exception_entry(self):
        for take_point in ("block", "instr"):
            s = system(15, take_point=take_point)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, take_point)
            e = edges(s)
            low = [(a, b) for a, b in zip(e, e[1:]) if a[1] == 0 and b[1] == 1]
            self.assertEqual([round((b[0] - a[0]) / s.chip.cycle_ps) for a, b in low], self.EXPECTED, take_point)


class NestingAndControl(unittest.TestCase):
    def test_ipsr_after_nested_return_icpr_and_no_tail_chain_under_primask(self):
        for take_point in ("block", "instr"):
            s = system(20, take_point=take_point)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, take_point)
            n = words(s, LOGN, 1)[0]
            self.assertEqual(list(s.chip.read_ram(LOG, n)), [0x6C, 0x43, 0x44, 0x70, 0x41, 0x71], take_point)
            self.assertEqual(words(s, RESF + 48, 1)[0], 16 + 3, take_point)

    def test_nested_return_to_thread_value_faults(self):
        s = system(21)
        s.run_ms(40)
        self.assertEqual(words(s, RES + 12, 1)[0], 0xFA17)
        self.assertEqual(words(s, RESF + 56, 1)[0], 0)
        self.assertTrue(any("does not match the active exception stack" in f["detail"] for f in s.chip.findings))

    def test_sysresetreq_needs_the_key(self):
        s = system(3)
        s.run_ms(80)
        self.assertEqual(words(s, RESF + 52, 1)[0], 2)
        self.assertEqual([c for _, c in s.chip.resets], ["SYSRESETREQ"])


class TimerFeedAndReload(unittest.TestCase):
    def test_fed_watchdog_does_not_reset(self):
        s = system(24)
        s.run_ms(60)
        self.assertEqual(s.chip.resets, [])
        self.assertEqual(words(s, RES, 1)[0], DONE)

    def test_reload_restart_option(self):
        counts = {}
        for restarts in (True, False):
            s = system(25, reload_restarts=restarts)
            s.run_ms(80)
            self.assertEqual(words(s, RES, 1)[0], DONE)
            counts[restarts] = words(s, RES + 4, 1)[0]
        self.assertLess(counts[True], counts[False])

    def test_int_is_pulled_up_until_the_first_write(self):
        s = system(2)
        s.run_ms(60)
        self.assertGreater(s.int_edges[0][0], 29 * MS)


class InterruptLines(unittest.TestCase):
    def test_active_handler_does_not_repend_its_own_line(self):
        s = system(23)
        s.run_ms(60)
        self.assertEqual(words(s, RES + 4, 1)[0], 1)

    def entries(self, irq_lines):
        s = system(11, irq_lines=irq_lines)
        s.run_ms(60)
        self.assertEqual(words(s, RES, 1)[0], DONE)
        return words(s, RES + 4, 1)[0]

    def test_unacknowledged_level_line_reenters_until_acknowledged(self):
        self.assertEqual(self.entries("level"), 3)

    def test_pulse_line_enters_once(self):
        self.assertEqual(self.entries("pulse"), 1)

    def test_line_enabled_by_a_peripheral_write_pends_at_once(self):
        for take_point in ("block", "instr"):
            s = system(19, take_point=take_point)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, take_point)
            self.assertEqual(words(s, RESF + 40, 2), [0, 1], take_point)


class Afe(unittest.TestCase):
    def test_start_without_enable_converts_only_under_h_c(self):
        results = {}
        for trigger in ("H-a", "H-c"):
            s = system(26, trigger=trigger)
            s.run_ms(40)
            self.assertEqual(words(s, RES, 1)[0], DONE, trigger)
            results[trigger] = s.afe.conversions
        self.assertEqual(results, {"H-a": 0, "H-c": 1})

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
        self.assertEqual(results[1]["t0"] - results[0]["t1"], s.host.latency_ps // 5)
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

    def probe(self, answer, run_ms=200):
        s = system(8)
        s.chip.write_ram(PROBE, struct.pack("<I", answer))
        s.host.start("driver", mainline_driver)
        s.run_ms(run_ms)
        failed = [f["detail"] for f in s.chip.findings if f["kind"] == "probe_failed"]
        requested = any(line[:2] == ("I", "irq_requested") for line in s.host.lines)
        return s, failed, requested

    def test_probe_passes_with_the_check_code(self):
        s, failed, requested = self.probe(0xCACA)
        self.assertEqual(failed, [])
        self.assertTrue(requested)

    def test_probe_fails_on_the_invalid_version(self):
        s, failed, requested = self.probe(0xA5A5)
        self.assertEqual(failed, ["version 0xa5a5a5a5"])
        self.assertFalse(requested)

    def test_probe_fails_on_a_wrong_check_code(self):
        s, failed, requested = self.probe(0)
        self.assertEqual(failed, ["check code 0xa5a4a3a2"])
        self.assertFalse(requested)

    def test_unanswered_transfer_times_out_and_fails_the_probe(self):
        s, failed, requested = self.probe(0xDEAD, run_ms=2300)
        self.assertEqual(failed, ["D1 01: timeout"])
        self.assertEqual(len([f for f in s.chip.findings if f["kind"] == "bus_timeout"]), 2)
        self.assertFalse(requested)

    def polled(self, i2c_timing):
        s = system(16, i2c_timing=i2c_timing)
        s.chip.write_ram(DELAYS, struct.pack("<16I", 0, 400, 800, *([0] * 13)))
        prog = s.host.start("bus", program([("until", 40 * MS), write_bytes(0x02, 0xAA),
                                            ("xfer", [("w", [0x02]), ("r", 2)])]))
        s.run_ms(50)
        return s, prog.results

    def test_polled_slave_without_interrupts(self):
        s, results = self.polled("stretch")
        self.assertTrue(all(r["ok"] for r in results))
        self.assertEqual(results[1]["reads"][0], [0xAA, 0xB3])
        self.assertEqual(words(s, RESF + 20, 1)[0], 0)

    def test_deadline_reports_only_the_answer_later_than_one_byte_time(self):
        s, results = self.polled("deadline")
        self.assertEqual(s.i2c.overruns, 1)

    def test_stop_event_follows_the_last_byte_by_a_ninth_of_a_byte_time(self):
        durations = {}
        for stop in (False, True):
            s = system(8, stop_event=stop)
            prog = s.host.start("bus", program([("until", 40 * MS), write_bytes(0x02, 0xAA)]))
            s.run_ms(45)
            durations[stop] = prog.results[0]["t1"] - prog.results[0]["t0"]
        self.assertLess(abs(durations[True] - durations[False] - 10 * US), 5 * US)

    def test_reset_line_releases_int_at_assertion(self):
        s = system(8)
        s.host.start("bus", program([("until", 40 * MS), write_bytes(0x00, 0x55), ("until", 45 * MS),
                                     ("reset", 10 * MS)]))
        s.run_ms(50)
        falls = [t for t, lv in s.int_edges if lv == 0]
        rises = [t for t, lv in s.int_edges if lv == 1 and t > falls[-1]]
        self.assertTrue(rises and abs(rises[0] - 45 * MS) < 50 * US)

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


BRANCH_AT = 0xC4
BRANCH_TARGET = 0xC8
STACK_TOP = 0x20000800


def branch_image(taken):
    flash = bytearray(FLASH_SIZE)
    struct.pack_into("<II", flash, 0, STACK_TOP, 0xC0 | 1)
    struct.pack_into("<I", flash, 0x40, 0x100 | 1)
    compare = 0x2801 if taken else 0x2802
    struct.pack_into("<6H", flash, 0xC0, 0x2001, compare, 0xD000, 0x2100, 0x2100, 0xE7FE)
    struct.pack_into("<H", flash, 0x100, 0xE7FE)
    return bytes(flash), bytes(ROM_SIZE)


def entry_at_branch(take_point, pend_cycle, taken=True):
    flash, rom = branch_image(taken)
    chip = Chip(flash, rom, Config(take_point=take_point))
    chip.enabled = 1
    entries = []
    chip.listen(lambda event, t, data: entries.append(t) if event == "exception" else None)
    t0 = chip.halted_until
    chip.schedule(t0 + pend_cycle * chip.cycle_ps, chip.pend_irq, 0)
    chip.run(t0 + 100 * chip.cycle_ps)
    frame = struct.unpack("<8I", bytes(chip.mu.mem_read(STACK_TOP - 32, 32)))
    return round((entries[0] - t0) / chip.cycle_ps), frame[6]


class TakenBranch(unittest.TestCase):
    def test_exception_at_the_target_follows_the_refill(self):
        for take_point, pend in (("instr", 3), ("instr", 5), ("block", 1), ("block", 3)):
            self.assertEqual(entry_at_branch(take_point, pend), (5 + 16, BRANCH_TARGET), (take_point, pend))

    def test_horizon_in_the_refill_does_not_run_the_target(self):
        for take_point in ("instr", "block"):
            self.assertEqual(entry_at_branch(take_point, 4), (5 + 16, BRANCH_TARGET), take_point)

    def test_exception_after_the_target_is_unchanged(self):
        self.assertEqual(entry_at_branch("instr", 6), (6 + 16, BRANCH_TARGET + 2))

    def test_branch_not_taken_has_no_refill(self):
        for take_point, pend in (("instr", 3), ("block", 3)):
            self.assertEqual(entry_at_branch(take_point, pend, taken=False), (3 + 16, BRANCH_AT + 2), (take_point, pend))


FLASH_READ_MMIO = 0x40002F00


def flash_read_image():
    flash = bytearray(FLASH_SIZE)
    struct.pack_into("<II", flash, 0, STACK_TOP, 0xC0 | 1)
    struct.pack_into("<9H", flash, 0xC0, 0x490B, 0x480C, 0x6008, 0xA20C, 0xCA78, 0x9F00, 0x681F, 0x6048, 0xE7FE)
    struct.pack_into("<6I", flash, 0xF0, FLASH_READ_MMIO, 0x1234, 0x8000, 1, 2, 3)
    return bytes(flash), bytes(ROM_SIZE)


def flash_read_stamps(take_point, ws):
    flash, rom = flash_read_image()
    chip = Chip(flash, rom, Config(take_point=take_point, flash_fetch_ws=ws))
    stamps = []
    chip.mmio_listeners.append(lambda address, size, value: stamps.append(chip.now()))
    t0 = chip.halted_until
    chip.run(t0 + 100 * chip.cycle_ps)
    return [round((t - t0) / chip.cycle_ps) for t in stamps], chip


LDR_R0_R1 = 0x6808
LDRB_R0_R1 = 0x7808
LDRH_R0_R1 = 0x8808
STR_R0_R2 = 0x6010
STR_R4_R2 = 0x6014
POP_R4_R7_FROM_R1 = (0x466B, 0x468D, 0xBCF0, 0x469D)


def literal_load(rd, at, literal):
    return 0x4800 | rd << 8 | (literal - ((at + 4) & ~3)) // 4


def access_ps(take_point, ws, address, body=(LDR_R0_R1,), store=STR_R0_R2, base=0xC0, alignment_check=False):
    flash, rom = bytearray(FLASH_SIZE), bytearray(ROM_SIZE)
    struct.pack_into("<II", flash, 0, STACK_TOP, base | 1)
    code = [literal_load(1, base, base + 0x20), literal_load(2, base + 2, base + 0x24), *body, store, 0xE7FE]
    mem, offset = (rom, base - ROM_BASE) if base >= ROM_BASE else (flash, base)
    struct.pack_into(f"<{len(code)}H", mem, offset, *code)
    struct.pack_into("<2I", mem, offset + 0x20, address, FLASH_READ_MMIO)
    chip = Chip(bytes(flash), bytes(rom), Config(take_point=take_point, flash_fetch_ws=ws,
                                                 alignment_check=alignment_check))
    stamps = []
    chip.mmio_listeners.append(lambda address, size, value: stamps.append(chip.now()))
    t0 = chip.halted_until
    chip.run(t0 + 100 * chip.cycle_ps)
    faults = [f["t_ps"] - t0 for f in chip.findings if f["kind"] == "fault"]
    return (stamps[0] - t0 if stamps else faults[0]), chip


def loop_count(take_point, ws, horizon_cycles):
    flash = bytearray(FLASH_SIZE)
    struct.pack_into("<II", flash, 0, STACK_TOP, 0xC0 | 1)
    struct.pack_into("<4HI", flash, 0xC0, 0x2000, 0x4901, 0x3001, 0xE7FC, 0x1234)
    chip = Chip(bytes(flash), bytes(ROM_SIZE), Config(take_point=take_point, flash_fetch_ws=ws))
    t0 = chip.halted_until
    chip.run(t0 + horizon_cycles * chip.cycle_ps)
    return chip.reg("r0"), chip.reg("pc")


class FlashDataWaitStates(unittest.TestCase):
    def test_zero_wait_states_charge_no_data_reads(self):
        for take_point in ("block", "instr"):
            self.assertEqual(flash_read_stamps(take_point, 0)[0], [4, 16], take_point)

    def test_each_flash_data_access_pays_the_wait_states(self):
        for take_point in ("block", "instr"):
            self.assertEqual(flash_read_stamps(take_point, 1)[0], [4 + 2 + 2, 16 + 7 + 6], take_point)
            self.assertEqual(flash_read_stamps(take_point, 2)[0], [4 + 4 + 4, 16 + 14 + 12], take_point)

    def test_mmio_after_a_flash_read_in_the_same_block_is_shifted(self):
        stamps, chip = flash_read_stamps("block", 1)
        self.assertIn(0xC0, chip.coverage)
        self.assertNotIn(0xC4, chip.coverage)
        self.assertNotIn(0xCE, chip.coverage)
        self.assertEqual(stamps, [8, 29])
        self.assertEqual(chip.flash_read_ps, chip.cycle_ps)

    def test_a_read_of_the_last_flash_word_pays_and_a_ram_read_does_not(self):
        for take_point in ("block", "instr"):
            for ws in (1, 0.74):
                flash, chip = access_ps(take_point, ws, FLASH_SIZE - 4)
                ram, _ = access_ps(take_point, ws, RAM_BASE)
                self.assertEqual(chip.flash_read_ps, round(ws * chip.cycle_ps), (take_point, ws))
                self.assertEqual(flash - ram, chip.flash_read_ps, (take_point, ws))

    def test_both_ends_of_flash_pay_and_the_bytes_after_it_do_not(self):
        for take_point in ("block", "instr"):
            for ws in (1, 0.74):
                ram, chip = access_ps(take_point, ws, RAM_BASE, (LDRB_R0_R1,))
                cases = ((0, LDR_R0_R1, 1), (FLASH_SIZE - 1, LDRB_R0_R1, 1), (FLASH_SIZE - 2, LDRH_R0_R1, 1),
                         (FLASH_SIZE, LDRB_R0_R1, 0), (FLASH_SIZE, LDR_R0_R1, 0), (ROM_BASE - 4, LDR_R0_R1, 0))
                for address, load, reads in cases:
                    t, _ = access_ps(take_point, ws, address, (load,))
                    self.assertEqual(t - ram, reads * chip.flash_read_ps, (take_point, ws, hex(address), hex(load)))

    def test_byte_halfword_and_pop_reads_from_flash_pay_per_access(self):
        for take_point in ("block", "instr"):
            for ws in (1, 2):
                for body, store, reads in (((LDRB_R0_R1,), STR_R0_R2, 1), ((LDRH_R0_R1,), STR_R0_R2, 1),
                                           (POP_R4_R7_FROM_R1, STR_R4_R2, 4)):
                    flash, chip = access_ps(take_point, ws, 0x100, body, store)
                    ram, _ = access_ps(take_point, ws, RAM_BASE, body, store)
                    self.assertEqual(flash - ram, reads * ws * chip.cycle_ps, (take_point, ws, hex(body[0])))

    def test_rom_code_pays_only_for_its_flash_data_read(self):
        for take_point in ("block", "instr"):
            for ws in (1, 0.74):
                flash, chip = access_ps(take_point, ws, 0x100, base=ROM_BASE)
                ram, _ = access_ps(take_point, ws, RAM_BASE, base=ROM_BASE)
                self.assertEqual(ram, 6 * chip.cycle_ps, (take_point, ws))
                self.assertEqual(flash, ram + chip.flash_read_ps, (take_point, ws))

    def test_horizon_stop_comes_earlier_by_the_data_reads(self):
        for take_point, stop_at_ws0 in (("block", 0xC2), ("instr", 0xC6)):
            self.assertEqual(loop_count(take_point, 0, 100), (17, stop_at_ws0), take_point)
            self.assertEqual(loop_count(take_point, 1, 100), (10, 0xC2), take_point)
            self.assertEqual(loop_count(take_point, 2, 100), (7, 0xC2), take_point)

    def test_fractional_wait_states_are_not_rounded_to_whole_cycles(self):
        self.assertEqual(loop_count("block", 0.74, 200), (23, 0xC2))
        self.assertEqual(loop_count("instr", 0.74, 200), (22, 0xC4))

    def test_an_unaligned_flash_read_that_traps_pays_nothing(self):
        for take_point in ("block", "instr"):
            for ws in (1, 0.74):
                flash, _ = access_ps(take_point, ws, 0x101, alignment_check=True)
                ram, _ = access_ps(take_point, ws, RAM_BASE + 1, alignment_check=True)
                self.assertEqual(flash, ram, (take_point, ws))
                flash, chip = access_ps(take_point, ws, 0x102, (LDRH_R0_R1,), alignment_check=True)
                ram, _ = access_ps(take_point, ws, RAM_BASE + 2, (LDRH_R0_R1,), alignment_check=True)
                self.assertEqual(chip.findings, [], (take_point, ws))
                self.assertEqual(flash - ram, chip.flash_read_ps, (take_point, ws))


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


GOLDEN = "53db801be9643179"


def golden_observables(take_points=("block", "instr"), **options):
    out = []
    for mode, ms, host in ((1, 40, None), (2, 60, None), (3, 80, None), (4, 90, None), (7, 40, None), (9, 35, None),
                           (11, 60, None), (13, 40, None), (14, 40, None), (15, 40, None),
                           (8, 60, [("until", 40 * MS), write_bytes(0x02, 0xAA, 0xBB), ("xfer", [("w", [0x02]), ("r", 2)]),
                                    write_bytes(0x00, 0x55)])):
        for take_point in take_points:
            s = system(mode, take_point=take_point, **options)
            prog = s.host.start("bus", program(host)) if host else None
            s.run_ms(ms)
            res = words(s, RES, 16)
            if mode == 1:
                res = res[:9] + [res[10] - res[9]] + res[11:]
            if mode == 13:
                f = words(s, RESF, 8)
                res = res + [f[0] - f[7], f[1], f[2], f[3], f[4], f[5], f[6] - f[7]]
            if mode == 14:
                res = res + words(s, RESF + 8, 3)
            n = min(words(s, LOGN, 1)[0], 64)
            e = edges(s)
            entry = {"mode": mode, "take_point": take_point, "res": res, "log": list(s.chip.read_ram(LOG, n)),
                     "resets": [c for _, c in s.chip.resets], "findings": sorted({f["kind"] for f in s.chip.findings}),
                     "edges": len(e)}
            if mode in (9, 15):
                entry["cycles"] = [round((b[0] - a[0]) / s.chip.cycle_ps) for a, b in zip(e, e[1:])]
            if prog is not None:
                entry["host"] = [(r["ok"], r["reads"]) for r in prog.results]
            out.append(entry)
    return out


class Golden(unittest.TestCase):
    def test_open_firmware_observables_match_the_committed_digest(self):
        import hashlib
        import json
        digest = hashlib.sha256(json.dumps(golden_observables()).encode()).hexdigest()[:16]
        self.assertEqual(digest, GOLDEN)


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


ENGINE = ["chip.py", "periph.py", "host.py", "frontend.py", "core_scenarios.py", "matrix.py", "recording.py",
          "lockstep.py", "mutate.py", "sweep.py"]
OWN_TESTS = ["tests/fwbuild.py", "tests/fw/testfw.c", "tests/engine_mutants.py", "tests/qemu_cross.py",
             "tests/test_lockstep.py", "tests/test_fetch.py"]
SIGNAL = ["stimulus.py", "scenarios.py", "replay.py", "simmetrics.py", "params-default.json",
          "tests/test_stimulus.py", "tests/test_scenarios.py", "tests/test_replay.py", "tests/test_simmetrics.py"]
FORBIDDEN = "|".join(["re" + "[/.]sim", "touchfw" + "[/.]re", "touch-firmware" + r"\.md", "in" + "situ",
                      "check" + "_signal", "signal" + "_models"])


class SourceRules(unittest.TestCase):
    def test_engine_does_not_import_vendor_derived_material(self):
        for name in ENGINE + OWN_TESTS + ["tests/test_core.py"]:
            self.assertNotRegex((SIM / name).read_text(), FORBIDDEN, name)

    def test_signal_files_do_not_import_vendor_derived_material(self):
        for name in SIGNAL:
            self.assertNotRegex((SIM / name).read_text(), FORBIDDEN, name)

    def test_engine_has_no_wall_clock_or_unseeded_randomness(self):
        for name in ENGINE + ["system.py", "attest.py"]:
            text = (SIM / name).read_text()
            self.assertNotRegex(text, r"\btime\.time\(|os\.urandom|random\.random\(|import time\b", name)

    def test_no_comments_in_code(self):
        for name in ENGINE + OWN_TESTS + ["system.py", "cstsim.py", "attest.py", "tests/test_core.py"]:
            for line in (SIM / name).read_text().splitlines():
                stripped = line.strip()
                self.assertFalse(stripped.startswith("#") and not stripped.startswith(
                    ("#include", "#define", "#ifdef", "#ifndef", "#else", "#endif")), f"{name}: {line}")
                self.assertFalse(stripped.startswith(("//", "/*")), f"{name}: {line}")


if __name__ == "__main__":
    unittest.main()
