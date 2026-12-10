import struct
import unittest

import support
import accept

ZEROING = (0x2100, 0x4804, 0xC00E, 0xC006, 0x2702, 0xC006, 0x3F01, 0xD1FC, 0x4770, 0xBF00)
STRAIGHT_BASE = accept.FLAGS_RAM - 12


def disassemble(halfwords, literal):
    from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
    image = struct.pack(f"<{len(halfwords)}HI", *halfwords, literal)
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    cs.detail = True
    return image, {ins.address: ins for ins in cs.disasm(image[:2 * len(halfwords)], 0)}


class StaticScan(unittest.TestCase):
    def setUp(self):
        self.image, self.insns = disassemble(ZEROING, STRAIGHT_BASE)
        self.states = accept.propagate(self.insns, 0, self.image)

    def access(self, address):
        return accept.memory_access(self.insns[address], self.states[address])

    def test_stmia_is_a_store_of_every_listed_register(self):
        self.assertEqual(self.insns[4].mnemonic, "stm")
        self.assertEqual(self.access(4), ("store", STRAIGHT_BASE, 12))

    def test_stmia_writeback_moves_the_base(self):
        self.assertEqual(self.access(6), ("store", accept.FLAGS_RAM, 8))
        self.assertEqual(self.states[8]["r0"], accept.FLAGS_RAM + 8)

    def test_stmia_in_a_loop_is_an_unresolved_pointer_store(self):
        self.assertEqual(self.access(10), ("store", None, 0))

    def test_plain_load_and_store_unchanged(self):
        _, insns = disassemble((0x6801, 0x6001), 0)
        state = {"r0": accept.FLAGS_RAM}
        self.assertEqual(accept.memory_access(insns[0], state), ("load", accept.FLAGS_RAM, 4))
        self.assertEqual(accept.memory_access(insns[2], state), ("store", accept.FLAGS_RAM, 4))


class FakeChip:
    cycle_ps = 1

    def now(self):
        return 0


class StartupMmio(unittest.TestCase):
    def setUp(self):
        from unicorn import UC_MEM_READ, UC_MEM_WRITE
        self.read, self.write = UC_MEM_READ, UC_MEM_WRITE
        self.trace = object.__new__(accept.StartupTrace)
        self.trace.chip, self.trace.write = FakeChip(), UC_MEM_WRITE
        self.trace.segments = [{"app": 0, "io": [], "points": {}, "i2c_pins_early": [], "done": False}]
        self.address = accept.STARTUP_MMIO[0][0]

    def io(self):
        return self.trace.segments[0]["io"]

    def test_a_store_records_only_the_bytes_of_its_access_width(self):
        self.trace.on_io(None, self.write, self.address, 1, 0x20000BF0, None)
        self.trace.on_io(None, self.write, self.address, 2, 0x2000ABCD, None)
        self.trace.on_io(None, self.write, self.address, 4, -1, None)
        self.assertEqual([entry[4] for entry in self.io()], [0xF0, 0xABCD, 0xFFFFFFFF])

    def test_a_byte_store_from_a_wider_register_equals_one_from_an_immediate(self):
        self.trace.on_io(None, self.write, self.address, 1, 0x20000BF0, None)
        self.trace.on_io(None, self.write, self.address, 1, 0xF0, None)
        self.assertEqual(self.io()[0], self.io()[1])

    def test_a_load_records_no_value(self):
        self.trace.on_io(None, self.read, self.address, 1, 0x1234, None)
        self.assertEqual(self.io(), [(0, "R", self.address, 1, None)])


def frames(events, irq4, thread_max=5, handler_max=4, rom_max=3, cycle_ps=1, end=10 ** 6, blocked=(0, 0),
           wfi_keys=(), counts=None):
    regions = {r: {"max": m} for r, m in (("flash thread", thread_max), ("flash handler", handler_max), ("cb_row", 3),
                                          ("rom thread", rom_max), ("rom handler", rom_max))}
    return {"events": {kind: [t for t in times if t <= end] for kind, times in events.items()}, "events_all": events,
            "irq4": irq4, "regions": regions, "cycle_ps": cycle_ps, "end_ps": end, "entry_cycles": 16,
            "blocked": {"cycles": blocked[0], "longest": blocked[1]}, "rom_frames": [], "rom_frames_all": [],
            "wfi_keys": wfi_keys, "counts": counts or {}}


class FramesGate(unittest.TestCase):
    def irq4_row(self, ours, vendor, ws=0.0):
        return accept.frames_rows(ours, vendor, ws)[f"exception {accept.IRQ4_EXCEPTION}"]

    def test_exc20_class_follows_our_side_alone(self):
        vendor = frames({"exception 20": [100, 200, 300, 400]}, ["rom", "rom", "rom", "rom"])
        ours = frames({"exception 20": [100, 200, 300, 400]}, ["flash thread", "rom", "wfi", "chain"])
        row = self.irq4_row(ours, vendor)
        self.assertEqual([row[c]["n"] for c in accept.IRQ4_CLASSES], [1, 1, 1, 1])

    def test_exc20_with_ours_in_rom_is_judged_on_entry_latency(self):
        arrivals = {"irq4 arrival": [80, 180, 280]}
        vendor = frames(dict(arrivals, **{"exception 20": [97, 197, 297]}), ["rom"] * 3)
        ours = frames(dict(arrivals, **{"exception 20": [98, 196, 299]}), ["rom"] * 3)
        row = self.irq4_row(ours, vendor)
        self.assertEqual(row["late"], 0)
        self.assertEqual((row["rom"]["n"], row["rom"]["late"], row["rom"]["max_late"], row["rom"]["over_cap"]),
                         (3, 2, 2, 1))
        self.assertEqual(row["rom"]["latency_ours"], {"mean": 53 / 3, "max": 19})
        slower = dict(vendor, regions=dict(vendor["regions"], **{"rom thread": {"max": 4}}))
        self.assertEqual(self.irq4_row(ours, slower, 1.0)["rom"]["over_cap"], 0)

    def test_arrivals_while_pending_belong_to_one_entry(self):
        vendor = frames({"irq4 arrival": [80, 90, 180], "exception 20": [100, 197]}, ["rom", "rom"])
        self.assertEqual(accept.irq4_latencies(vendor), [20, 17])

    def test_exc20_from_wfi_is_held_to_the_vendors_wfi_latency(self):
        arrivals = {"irq4 arrival": [80, 180]}
        vendor = frames(dict(arrivals, **{"exception 20": [96, 196]}), ["wfi", "wfi"])
        ours = frames(dict(arrivals, **{"exception 20": [96, 197]}), ["wfi", "wfi"])
        self.assertEqual(self.irq4_row(ours, vendor)["wfi"]["latency_late"], 1)

    def test_exc20_in_flash_code_is_held_to_the_cap(self):
        vendor = frames({"exception 20": [100, 200]}, ["rom", "flash handler"])
        ours = frames({"exception 20": [104, 205]}, ["flash thread", "flash handler"])
        row = self.irq4_row(ours, vendor)
        self.assertEqual(row["late"], 0)
        self.assertEqual({k: row["flash"][k] for k in ("n", "late", "max_late", "over_cap")},
                         {"n": 2, "late": 2, "max_late": 5, "over_cap": 1})

    def test_exc20_cap_is_the_longest_measured_duration_alone(self):
        vendor = frames({"exception 20": [100]}, ["flash thread"])
        stalled = frames({"exception 20": [100]}, ["flash thread"], thread_max=6)
        ours = frames({"exception 20": [105]}, ["flash thread"])
        self.assertEqual(self.irq4_row(ours, vendor, 1.0)["flash"]["over_cap"], 1)
        self.assertEqual(self.irq4_row(ours, stalled, 1.0)["flash"]["over_cap"], 0)

    def test_wfi_pairs_by_the_interrupts_taken_and_keeps_unpaired_marks(self):
        vendor = frames({"wfi": [100, 200, 300]}, [], wfi_keys=[(1, 0, 1, 0), (1, 0, 2, 0), (1, 1, 2, 0)])
        ours = frames({"wfi": [90, 150, 310]}, [], wfi_keys=[(1, 0, 1, 0), (1, 1, 1, 0), (1, 1, 2, 0)])
        row = accept.frames_rows(ours, vendor, 0.0)["wfi"]
        self.assertEqual((row["late"], row["late_wfi"]), (1, [[[1, 1, 2, 0, 1], 10]]))
        self.assertEqual((row["unpaired_ours"], row["unpaired_vendor"]), ([[1, 1, 1, 0, 1]], [[1, 0, 2, 0, 1]]))

    def test_repeated_wfi_after_the_same_interrupts_pair_in_order(self):
        vendor = frames({"wfi": [100, 110]}, [], wfi_keys=[(1, 0, 1, 0)] * 2)
        ours = frames({"wfi": [100]}, [], wfi_keys=[(1, 0, 1, 0)])
        row = accept.frames_rows(ours, vendor, 0.0)["wfi"]
        self.assertEqual((row["late"], row["unpaired_ours"], row["unpaired_vendor"]), (0, [], [[1, 0, 1, 0, 2]]))

    def test_wfi_in_another_loop_or_row_does_not_pair(self):
        vendor = frames({"wfi": [100, 200]}, [], wfi_keys=[(1, 0, 1, 0, 0xC24E, 1), (1, 0, 2, 0, 0xC24E, 2)])
        ours = frames({"wfi": [90, 190]}, [], wfi_keys=[(1, 0, 1, 0, 0xC24E, 2), (1, 0, 2, 0, 0, 2)])
        row = accept.frames_rows(ours, vendor, 0.0)["wfi"]
        self.assertEqual((len(row["unpaired_ours"]), len(row["unpaired_vendor"])), (2, 2))

    def test_wfi_after_an_interrupt_of_another_source_does_not_pair(self):
        keys = [(1, 1, 0, 0), (1, 2, 0, 0), (1, 3, 0, 0)]
        vendor = dict(frames({"wfi": [100, 200, 300]}, [], wfi_keys=keys), sources={17: [(1, 1), (1, 2), (2, 1)]})
        ours = dict(frames({"wfi": [90, 190, 290]}, [], wfi_keys=keys), sources={17: [(1, 1), (2, 1), (2, 2)]})
        row = accept.frames_rows(ours, vendor, 0.0)["wfi"]
        self.assertEqual((row["unpaired_ours"], row["first_other_source"]["17"]),
                         ([[1, 2, 0, 0, 1], [1, 3, 0, 0, 1]], 1))
        self.assertEqual(len(row["unpaired_vendor"]), 2)

    def test_lost_wake_ups_are_held_to_the_vendor_wait_by_wait(self):
        vendor = dict(frames({"wfi": [100]}, [], wfi_keys=[(1, 0, 1, 0)]), lost=[(1, 0xC24E, 1), (2, 0xC24E, 1)],
                      lost_all=[(1, 0xC24E, 1), (2, 0xC24E, 1)])
        for lost, over in (([(1, 0xC24E, 1)], []), ([(3, 0xC24E, 1)], [[3, 0xC24E, 1]]),
                           ([(1, 0xC24E, 1)] * 2, [[1, 0xC24E, 1]])):
            ours = dict(frames({"wfi": [90]}, [], wfi_keys=[(1, 0, 1, 0)]), lost=lost)
            self.assertEqual(accept.frames_rows(ours, vendor, 0.0)["wfi"]["lost_over"], over)

    def test_segment_slopes_start_again_at_the_last_common_sleep(self):
        zero, keys = (0, 0, 0, 0, 0), [(1, 0, 1, 0)]
        vendor = dict(frames({"wfi": [100]}, [], wfi_keys=keys, counts={
            "wfi": [(120, 0, 0, 0, 0)], "publish": [(130, 0, 0, 0, 0)]}), sleeps={"wfi": [0], "publish": [1]})
        ours = dict(frames({"wfi": [90]}, [], wfi_keys=keys, counts={
            "wfi": [(20, 0, 0, 0, 0)], "publish": [(50, 0, 0, 0, 0)]}), sleeps={"wfi": [0], "publish": [1]})
        name = "flash words, data beats and vectors"
        self.assertEqual(accept.slope_rows(ours, vendor)[name]["excess"], -80)
        row = accept.slope_rows(ours, vendor, segments=True)[name]
        self.assertEqual((row["excess"], row["mark"], row["over"]), (20, "publish", 1))

    def test_stall_hits_are_open_unless_both_proofs_hold(self):
        hit = {"pc": 0x2E0, "kind": "ram", "insn": "strb", "address": 0x200005BA, "event": "_expire", "same": False,
               "takeable": False}
        run = {"stalls": [hit, dict(hit, takeable=True), dict(hit, kind="io", same=True), dict(hit, kind="other")]}
        row = accept.stall_hits(run)
        self.assertEqual((row["hits"], row["other"], sum(row["open"].values())), (3, 1, 2))
        self.assertFalse(any("0x" in key for key in accept.stall_hits(run, names=False)["open"]))

    def test_an_event_inside_a_stall_is_due_before_the_instruction_in_the_second_run(self):
        from types import SimpleNamespace
        for address, word, due, t, fetched in ((0x100, 0xFC, 1020, 1080, 1), (0x100, 0xFC, 1081, 1000, 0),
                                               (0x102, 0x100, 1020, 1000, 0), (0xC000, 0xFC, 1020, 1000, 0)):
            branches = []
            chip = SimpleNamespace(
                _taken_branch=branches.append, stop_req=None, boundary_pending=False, t=1000, horizon=due,
                _takeable=lambda: None, next_event_time=lambda: due, fetch_mask=~3, fetch_word=word,
                flash_read_ps=80, fetch_counts={"fetches": 0}, _decode_insn=lambda a: SimpleNamespace(size=2, bad=False))
            accept.take_events_in_stalls(chip)
            chip._taken_branch(address)
            self.assertEqual((chip.t, chip.fetch_counts["fetches"], branches), (t, fetched, [address]))
            chip._taken_branch(address)
            self.assertEqual((chip.t, chip.fetch_counts["fetches"]), (t, fetched))

    def test_the_second_run_fails_on_a_lost_wake_up_or_a_late_mark(self):
        def run(wfi, lost=()):
            return dict(frames({"wfi": wfi}, [], wfi_keys=[(1, 0, 1, 0)]), lost=list(lost), lost_all=list(lost))
        key = (1, 0xC24E, 1)
        late_irq4 = {"irq4 arrival": [80], "wfi": [90]}
        self.assertFalse(accept.early_holds(accept.frames_rows(
            frames(dict(late_irq4, **{"exception 20": [5000]}), ["rom"], wfi_keys=[(1, 0, 1, 0)]),
            frames(dict(late_irq4, **{"exception 20": [97]}), ["rom"], wfi_keys=[(1, 0, 1, 0)]), 0.0)))
        for ours, vendor, holds in ((run([90]), run([100]), True), (run([110]), run([100]), False),
                                    (run([90], [key]), run([100]), False), (run([90], [key]), run([100], [key]), True)):
            self.assertIs(accept.early_holds(accept.frames_rows(ours, vendor, 0.0)), holds)

    def test_a_wfi_pair_across_the_end_of_the_run_is_judged(self):
        keys = [(1, 0, 1, 0)]
        row = accept.frames_rows(frames({"wfi": [105]}, [], end=100, wfi_keys=keys),
                                 frames({"wfi": [95]}, [], end=100, wfi_keys=keys), 0.0)["wfi"]
        self.assertEqual((row["late"], row["lead_range"]), (1, [10, 10]))

    def test_every_counted_mark_has_its_sleeps(self):
        from types import SimpleNamespace
        pended = []
        chip = SimpleNamespace(insn_listeners=[], add_call_watch=lambda *a: None, listen=lambda fn: None,
                               pend_irq=pended.append, event_now=lambda: 70, now=lambda: 80,
                               fetch_counts=dict.fromkeys(accept.COUNT_KEYS, 0))
        events = accept.FrameEvents(SimpleNamespace(chip=chip), 0x100)
        events.wfi_keys += [(1, 0, 0, 0)] * 3
        chip.pend_irq(accept.IRQ4_LINE)
        chip.pend_irq(1)
        events.add("publish")
        self.assertEqual(pended, [accept.IRQ4_LINE, 1])
        self.assertEqual(events.sleeps, {"irq4 arrival": [3], "publish": [3]})
        self.assertEqual(set(events.sleeps), set(events.counts))

    def test_a_sleep_right_after_a_handler_is_not_blocked_time(self):
        from types import SimpleNamespace
        chip = SimpleNamespace(t=0, now=lambda: chip.t, enabled=1 << accept.IRQ4_LINE, irq_prio={accept.IRQ4_LINE: 1},
                               priority=1, execution_priority=lambda: chip.priority, cycle_ps=1)
        profile = accept.WaitProfile.__new__(accept.WaitProfile)
        profile.__dict__.update(chip=chip, prev=None, sleeps=0, t_last=None, blocked=False, blocked_ps=0, stretch_ps=0,
                                longest_ps=0)
        profile.track_blocking()
        chip.t, chip.priority = 32, 4
        profile.on_event("sleep", chip.t, {})
        chip.t = 5000
        profile.track_blocking()
        self.assertEqual(profile.blocking(), {"cycles": 30, "longest": 30})

    def test_slopes_take_the_worst_mark_of_each_branch_weighting(self):
        vendor = frames({}, [], counts={"publish": [(10, 5, 1, 4, 2), (20, 9, 2, 8, 2)]})
        ours = frames({}, [], counts={"publish": [(11, 5, 1, 2, 3), (19, 9, 2, 8, 2)]})
        rows = accept.slope_rows(ours, vendor)
        self.assertEqual([row["excess"] for row in rows.values()], [1, -1, 2, 0])
        self.assertEqual(rows["flash words, data beats and vectors"]["over"], 1)
        self.assertEqual(rows["flash words, data beats and vectors"]["index"], 0)

    def test_rom_regions_and_blocking_are_held_to_the_vendor(self):
        def frame(rom_insns, blocked):
            regions = {region: {"insns": rom_insns, "wait": 1, "w1": 1, "tail": 0, "w3": 0, "max": 3}
                       for region in accept.ROM_REGIONS}
            return {"regions": regions, "blocked": {"cycles": blocked[0], "longest": blocked[1]}}

        def run(*rows, extra=()):
            out = frames({}, [])
            out["rom_frames"] = [frame(*row) for row in rows]
            out["rom_frames_all"] = out["rom_frames"] + [frame(*row) for row in extra]
            return out
        items = {}
        accept.rom_items("idle", run((10, (50, 20)), (20, (60, 20))), run((10, (50, 20)), (20, (60, 20))), items)
        self.assertTrue(all(items.values()))
        items = {}
        info = accept.rom_items("idle", run((11, (50, 21)), (20, (60, 21))), run((10, (50, 20)), (20, (60, 20))), items)
        self.assertEqual(sum(1 for ok in items.values() if not ok), 3)
        self.assertEqual(info["over"]["rom thread: executed instructions no more than the vendor's"],
                         {"frames": 1, "first": 0, "worst": 1})
        items = {}
        accept.rom_items("idle", run((10, (50, 20)), (20, (60, 20)), (99, (99, 99))),
                         run((10, (50, 20)), extra=[(20, (60, 20))]), items)
        self.assertTrue(all(items.values()))
        items = {}
        accept.rom_items("idle", run(), run((10, (50, 20))), items)
        self.assertFalse(any(items.values()))

    def test_events_before_the_first_vendor_frame_start_are_exempt_only_with_wait_states(self):
        vendor = frames({"frame_start": [50, 150], "exception 17": [10, 120]}, [])
        ours = frames({"frame_start": [50, 150], "exception 17": [12, 120]}, [])
        self.assertEqual(accept.frames_rows(ours, vendor, 0.5)["exception 17"]["late"], 0)
        self.assertEqual(accept.frames_rows(ours, vendor, 0.5)["exception 17"]["exempt"], 1)
        self.assertEqual(accept.frames_rows(ours, vendor, 0.0)["exception 17"]["late"], 1)

    def test_an_earlier_run_may_fit_events_the_vendor_has_only_after_the_end(self):
        vendor = frames({"exception 19": [100, 200, 300]}, [], end=250)
        ours = frames({"exception 19": [90, 190, 240, 290]}, [], end=250)
        row = accept.frames_rows(ours, vendor, 0.0)["exception 19"]
        self.assertEqual((row["count"], row["count_ok"], row["late"]), ([3, 2], True, 0))

    def test_an_event_beyond_the_vendor_extension_fails_the_count(self):
        vendor = frames({"exception 19": [100, 200]}, [], end=250)
        ours = frames({"exception 19": [90, 150, 190]}, [], end=250)
        self.assertFalse(accept.frames_rows(ours, vendor, 0.0)["exception 19"]["count_ok"])

    def test_fewer_events_than_the_vendor_inside_the_run_fails_the_count(self):
        vendor = frames({"exception 19": [100, 200]}, [], end=250)
        ours = frames({"exception 19": [100]}, [], end=250)
        self.assertFalse(accept.frames_rows(ours, vendor, 0.0)["exception 19"]["count_ok"])


if __name__ == "__main__":
    unittest.main()
