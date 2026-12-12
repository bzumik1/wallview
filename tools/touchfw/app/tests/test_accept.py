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


def has_rom():
    import importlib.util
    if not importlib.util.find_spec("unicorn"):
        return False
    return accept.sim_imports()[3].ROM_PATH.exists()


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
            "marks_all": {},
            "wfi_keys": wfi_keys, "counts": counts or {}, "log": {"entries": []}}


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


class ExtraTick(unittest.TestCase):
    RELOADS = (100, 250, 400, 580)
    EARLIER = (100, 250, 390, 480)
    TAKEN = ((210, 0), (360, 1), (450, 2), (510, 2))
    ONE, TWO = (1, 0, 100), (2, 0, 100)

    def run_of(self, reloads, taken, last_state, slept=(50,) * 5):
        handlers = [{"exc": 17, "source": k, "blocks": True, "prio": 0, "begin": t - 2, "end": t + 2,
                     "last": 1, "cost": (9, 4, 1, 2, 1), "to": "rom", "outer": None, "behind": None,
                     "arrival": t - 16, "refetched": 0, "marks": [("return", (9, 4, 1, 2, 1), 0)], "again": 0,
                     "entry": 0, "exposure": 0,
                     "resumed": t + 18, "insns": 12, "nth_refetch": 1} for k, (t, _) in enumerate(taken)]
        ticks = [{"t": t, "expiry": t - 16, "key": (reload, 0, 2 if t == 510 else 1), "reload": reload, "woke": False,
                  "polls": 7, "handler": handler} for (t, reload), handler in zip(taken, handlers)]
        counts = [(90,) * 5] * len(reloads)
        log = {"reloads": [{"t": t, "key": (k, 0), "period": 100, "counts": count, "sleeps": 0, "polls": 7,
                            "ticks": sum(reload == k for _, reload in taken)}
                           for k, (t, count) in enumerate(zip(reloads, counts))],
               "ticks": ticks, "handlers": handlers, "rows": [], "starts": [{"t": t} for t in (120, 320)],
               "returns": [{"handler": handler, "exc": 17, "from": 1, "decided": 2, "end": 18, "to": "rom",
                            "blocks": True}
                           for handler in handlers],
               "tick_uses": sorted([{"t": t + write, "write": bool(write), "rom": False, "by": 4, "value": n + write}
                                    for k, (t, reload) in enumerate(taken) for write in (0, 1)
                                    for n in [sum(other == reload for _, other in taken[:k])]]
                                   + [{"t": t - 4, "write": True, "rom": True, "by": None, "value": 0}
                                      for t in reloads[1:]],
                                   key=lambda use: use["t"]),
               "feeds": sorted([t + 1 for t, _ in taken] + [t - 3 for t in reloads[1:]]),
               "states": [(t - 5, state) for t, state in zip(reloads[1:], (self.ONE, self.ONE, last_state))]}
        events = {"exception 17": [t for t, _ in taken], "publish": [505, 700], "wfi": [600]}
        return dict(frames(events, [], counts={"exception 17": [(5,) * 5] * len(taken), "publish": [(90,) * 5] * 2,
                                               "wfi": [slept]},
                           wfi_keys=[(3, len(taken), 0, 0, 0, 0)]), log=log, stalls=[],
                    sources={17: list(range(len(taken)))}, sleeps={"exception 17": [0] * len(taken), "publish": [0, 1],
                                                              "wfi": [0]})

    def setUp(self):
        self.vendor = self.run_of(self.RELOADS, self.TAKEN, self.TWO)
        self.ours = self.run_of(self.EARLIER, self.TAKEN[:3], self.ONE, (40, 46, 49, 48, 49))

    def failed(self):
        row = accept.tick_rows(self.ours, self.vendor)
        proofs = [name for proof in row["unpaired_vendor"] for name, ok in proof.items() if ok is False]
        return [name.split(",")[0] for name, ok in row["conditions"].items() if not ok] + proofs

    def test_a_tick_prevented_by_our_earlier_reload_is_proven(self):
        row = accept.tick_rows(self.ours, self.vendor)
        self.assertEqual(self.failed(), [])
        proof = row["unpaired_vendor"][0]
        self.assertEqual((row["extra"], proof["tick"]), ([3], (2, 0, 2)))
        self.assertEqual((proof["reload_before_vendor_expiry"], proof["reload_before_our_expiry"]), (14, 4))
        self.assertEqual(proof["window"], {
            "ours": {"held": 1, "state": self.ONE, "after": [0], "rom_reads": 0, "values": [1], "longest": 26,
                     "feeds": 6},
            "vendor": {"held": 2, "state": self.TWO, "after": [0], "rom_reads": 0, "values": [1, 2], "longest": 66,
                       "feeds": 7}})

    def test_every_condition_of_the_proof_can_fail(self):
        def reload(side, k, **values):
            getattr(self, side)["log"]["reloads"][k].update(values)
        hit = {"address": accept.TIMER_RELOAD, "same": False, "takeable": False}
        unproven = "every vendor tick without a partner proven by our earlier reload"
        late, overrun = "no paired tick", "our next reload precedes the expiry, the vendor's follows the tick"
        cleared = [name for name in accept.tick_rows(self.ours, self.vendor)["unpaired_vendor"][0]
                   if "TICK" in name or "watchdog" in name]
        self.assertEqual(len(cleared), 6)
        for change, expected in (
                (lambda: reload("ours", 3, t=495), [overrun]),
                (lambda: reload("vendor", 3, t=509), [overrun] + cleared),
                (lambda: self.vendor["log"]["ticks"][3].update(woke=True), ["the tick did not end a sleep"]),
                (lambda: self.vendor["log"]["ticks"][3].update(polls=8),
                 ["no polling pass left out of the fetch counts between the vendor's reload and the tick"]),
                (lambda: self.ours["stalls"].append(dict(hit, same=True)),
                 ["our reload write without an open fetch stall hit"]),
                (lambda: self.ours["stalls"].append(dict(hit, takeable=True)),
                 ["our reload write without an open fetch stall hit"])):
            self.setUp()
            change()
            self.assertEqual(self.failed(), [unproven] + expected)
        self.setUp()
        reload("ours", 2, t=401)
        self.assertEqual(self.failed(), [unproven, late, "our two reload writes not later"])
        self.setUp()
        reload("ours", 2, period=101)
        self.assertEqual(self.failed()[:3], ["same reloads in the same frames with the same period", unproven,
                                             "equal period"])

    def test_the_tick_byte_has_to_look_the_same_to_every_reader(self):
        def state(side, value):
            getattr(self, side)["log"]["states"][2] = (getattr(self, side)["log"]["states"][2][0], value)
        unproven = "every vendor tick without a partner proven by our earlier reload"
        same = "TICK == 0, < 24 and != 0xff the same at every read until ROM code clears it"
        held = ("our TICK not above the vendor's and cleared once by ROM code before the next timer reload in both")
        others = "watchdog count and period at the last frame_start before the next reload as the vendor's"
        feeds = "our watchdog feeds up to the next timer reload fewer by exactly the unpaired ticks"
        interval = "longest interval between watchdog feeds up to the next timer reload no longer than the vendor's"
        unread = "no read of TICK by ROM code up to the next timer reload"

        def left(side, value):
            getattr(self, side)["log"]["tick_uses"][-2]["value"] = value
        read = {"t": 474, "write": False, "rom": False, "value": 1}
        for change, expected in (
                (lambda: left("ours", 3), [held]),
                (lambda: left("ours", 0), [same]),
                (lambda: left("vendor", 24), [same]),
                (lambda: left("vendor", 255), [same]),
                (lambda: state("ours", (1, 1, 100)), [others]),
                (lambda: state("ours", (1, 0, 99)), [others]),
                (lambda: self.ours["log"]["tick_uses"].insert(-1, dict(read, value=0)), [same]),
                (lambda: self.ours["log"]["tick_uses"].insert(-1, dict(read, rom=True)),
                 [unread]),
                (lambda: self.vendor["log"]["tick_uses"].append(dict(read, t=579, rom=True, value=0)), [unread]),
                (lambda: self.ours["log"]["tick_uses"].append(dict(read, t=478, write=True)), [held]),
                (lambda: self.ours["log"]["tick_uses"][-1].update(t=482),
                 [others, same, unread, held, interval, feeds]),
                (lambda: self.ours["log"]["tick_uses"][-1].update(value=1), [held]),
                (lambda: self.ours["log"]["feeds"].insert(0, 5), [feeds]),
                (lambda: self.ours["log"]["feeds"].__setitem__(-2, 400), [interval])):
            self.setUp()
            change()
            self.assertEqual(self.failed(), [unproven] + expected)
        self.assertEqual(accept.tick_predicates(0), (True, True, True))
        self.assertEqual(accept.tick_predicates(23), accept.tick_predicates(1))

    def test_a_tick_between_the_entry_of_frame_start_and_its_clear_is_proven(self):
        self.vendor["log"]["states"][2] = (505, self.ONE)
        self.assertEqual(self.failed(), [])

    def test_the_whole_run_is_held_to_the_vendors(self):
        def late(kind, k):
            self.ours["log"][kind][k]["t"] += 11
        for kind, k in (("ticks", 1), ("starts", 1), ("reloads", 1)):
            self.setUp()
            late(kind, k)
            self.assertEqual(self.failed()[0], "no paired tick")
        self.setUp()
        self.ours["log"]["starts"].pop()
        self.assertEqual(self.failed(), ["reloads and conversion starts as often as the vendor's"])
        self.setUp()
        self.ours, self.vendor = self.vendor, self.ours
        self.assertIn("no tick of ours without a partner", self.failed())

    def test_a_tick_after_the_end_is_proven_too_when_both_reloads_are_known(self):
        self.ours["end_ps"] = self.vendor["end_ps"] = 500
        self.assertEqual(accept.tick_rows(self.ours, self.vendor)["extra"], [3])
        self.ours["log"]["reloads"].pop()
        row = accept.tick_rows(self.ours, self.vendor)
        self.assertEqual((row["extra"], row["undecided"]), ([], [3]))
        self.assertEqual(accept.tick_paired(self.ours, self.vendor)[1]["counts"]["publish"][1], (80, 86, 89, 88, 89))

    def test_the_run_without_the_tick_loses_its_blocked_cycles_and_instructions(self):
        def frame(cycles, insns):
            return {"blocked": {"cycles": cycles, "longest": 60}, "flash handler": insns}
        self.vendor.update(rom_frames_all=[frame(500, 90), frame(500, 90)], marks_all={"publish": [70, 70]})
        self.vendor["events_all"]["frame_start"] = [500, 575]
        run = accept.without_ticks(self.vendor, [3])
        self.assertEqual(run["rom_frames_all"], [frame(500, 90), frame(496, 78)])
        self.assertEqual(run["marks_all"], {"publish": [70, 58]})
        outer = handler(19, 1, 490, 560, blocks=True, marks=[
            ("conversion start", (5, 0, 1, 0, 0), 0), ("INT edge", (8, 0, 1, 0, 0), 2), ("return", (9, 0, 1, 0, 0), 3)])
        self.vendor["log"]["ticks"][3]["handler"]["outer"] = outer
        run = accept.without_ticks(self.vendor, [3])
        self.assertEqual(run["rom_frames_all"][1], frame(480, 78))
        self.assertEqual(list(accept.handler_marks(run, outer).values()),
                         [[(5, 0, 1, 0, 0), 0], [(7, 0, 1, 0, 0), 1], [(8, 0, 1, 0, 0), 2]])
        self.assertEqual(accept.handler_marks(self.vendor, outer)["return", 1], [(9, 0, 1, 0, 0), 3])

    def test_only_the_word_the_tick_itself_made_the_handler_fetch_again_goes(self):
        for first, tick, left in ((0, 1, (8, 0)), (1, 2, (8, 1)), (1, 1, (9, 1)), (0, 0, (9, 0))):
            outer = handler(19, 1, 440, 560, marks=[("return", (9, 0, 1, 0, 0), max(first, tick))])
            dropped = self.vendor["log"]["ticks"][3]["handler"]
            dropped.update(outer=outer, nth_refetch=tick)
            byte = handler(20, 1, 450, 460, outer=outer, nth_refetch=first)
            run = accept.without_ticks(dict(self.vendor, marks_all={}, rom_frames_all=[], log=dict(
                self.vendor["log"], handlers=[outer, byte, dropped])), [3])
            fetches, again = left
            self.assertEqual(accept.handler_marks(run, outer)["return", 1], [(fetches, 0, 1, 0, 0), again])

    def test_the_handler_around_a_dropped_tick_gets_no_longer(self):
        outer = handler(19, 1, 440, 560)
        self.vendor["log"]["ticks"][3]["handler"]["outer"] = outer
        self.vendor["log"]["handlers"].append(outer)
        self.vendor.update(marks_all={}, rom_frames_all=[])
        run = accept.without_ticks(accept.without_ticks(self.vendor, [3]), [0])
        self.assertEqual([accept.own_time(outer, accept.nested_handlers(side), 560) for side in (self.vendor, run)],
                         [100, 100])

    def test_a_chain_into_a_dropped_tick_fails_without_an_error(self):
        first = handler(19, 1, 100, 160, "chain")
        tick = handler(17, 9, 160, 170, behind=first)
        vendor = handled(first)
        vendor["log"]["every_handler"] = [first, tick]
        self.assertEqual(accept.return_split(handled(handler(19, 1, 100, 160)), vendor)["unmatched"],
                         [["(19, 1, 1)", "chain only of the vendor", 24, 8]])

    def test_the_run_without_the_tick_loses_its_mark_its_count_and_its_fetches(self):
        run = accept.without_ticks(self.vendor, [3])
        self.assertEqual(run["events"]["exception 17"], [210, 360, 450])
        self.assertEqual(run["counts"]["publish"], [(90,) * 5, (80, 86, 89, 88, 89)])
        self.assertEqual(run["wfi_keys"], [(3, 3, 0, 0, 0, 0)])
        self.assertEqual((run["sources"][17], run["sleeps"]["exception 17"]), ([0, 1, 2], [0, 0, 0]))
        self.assertEqual([reload["counts"] for reload in run["log"]["reloads"]],
                         [(90,) * 5] * 3 + [(80, 86, 89, 88, 89)])
        self.assertEqual((len(run["log"]["returns"]), len(run["log"]["handlers"])), (3, 3))
        self.assertEqual(len(self.vendor["events"]["exception 17"]), 4)

    def test_every_ruled_gate_is_on_and_fails_for_its_own_violation(self):
        from copy import deepcopy
        switches = ("GATE_TICK_PAIRING", "GATE_RETURN_CLASS", "GATE_ASYNC_SLOPES")
        self.assertEqual([getattr(accept, switch) for switch in switches + ("GATE_CHAIN_BOUND",)], [True] * 3 + [False])
        self.assertTrue(accept.CREDIT_WORDS_FETCHED_AGAIN)
        self.assertFalse(accept.ALLOW_OTHER_ORDER)
        judged = ("ticks:", "returns:", "asynchronous_slopes:", "with every event", "flash words", "TICK read",
                  "no WFI", "none of them")

        def failed(change=lambda run: None, early=lambda run: None):
            self.setUp()
            self.ours = deepcopy(self.vendor)
            arm = deepcopy(self.vendor), deepcopy(self.vendor)
            change(self.ours)
            early(arm[0])
            items = self.gate(*switches, arm=arm)[0]
            self.assertTrue(all(any(name.startswith(rule) for name in items) for rule in judged[:6]))
            return {name.split(": ")[0] for name, ok in items.items() if not ok and name.startswith(judged)}

        def longer(run):
            run["log"]["handlers"][1]["last"] += 1

        def dearer(run):
            run["log"]["handlers"][1]["marks"] = [("return", (10, 4, 1, 2, 1), 0)]

        def unknown(run):
            run["log"]["tick_uses"][0]["by"] = 6

        def moved(run):
            run["log"]["reloads"][1]["period"] += 1
        stalled = "with every event inside a flash fetch stall taken before the instruction"
        self.assertEqual(failed(), set())
        self.assertEqual(failed(longer), {"returns"})
        self.assertEqual(failed(early=longer), {stalled})
        self.assertEqual(failed(dearer), {"asynchronous_slopes"})
        self.assertEqual(failed(moved), {"ticks"})
        self.assertEqual(failed(unknown), {"TICK read in our flash code only by the loads the static scan knows"})

    def gate(self, *on, arm=None):
        from unittest import mock
        corner, scenario = "word N=1 b=0 p=0", ("idle", (), 1, False)
        for run in (self.ours, self.vendor) + (arm or ()):
            run.update(findings=[], misses=0, poll_counts={}, return_counts={},
                       lost=[], lost_all=[], lost_ps=[])
            run["log"].update(entries=[], arrivals=[], chain_cycles=6, return_cycles=16)
            run["rom_frames_all"] = []
        pair, judged, against = (self.ours, self.vendor, arm), accept.frames_rows, []

        def rows(ours, vendor, ws):
            against.append(len(vendor["events"]["exception 17"]))
            return judged(ours, vendor, ws)
        patches = [mock.patch.object(accept, switch, switch in on)
                   for switch in ("GATE_TICK_PAIRING", "GATE_RETURN_CLASS", "GATE_CHAIN_BOUND", "GATE_ASYNC_SLOPES",
                                  "GATE_MAIN_SCAN")] + [
            mock.patch.object(accept, "gate_pairs", lambda *a: [(scenario, corner, accept.CORNERS[corner], pair)]),
            mock.patch.object(accept, "insn_items", lambda *a: {}),
            mock.patch.object(accept, "loads_of", lambda *a: ([("irq1_tick", 4)], [])),
            mock.patch.object(accept, "rom_items", lambda *a: {}), mock.patch.object(accept, "frames_rows", rows)]
        for patch in patches:
            patch.start()
            self.addCleanup(patch.stop)
        items = accept.first_frames_check(None, {})["items"]
        for patch in patches:
            patch.stop()
        return {name.split(": ", 1)[1]: ok for name, ok in items.items() if ": " in name}, against

    def slopes(self, *on):
        return {ok for name, ok in self.gate(*on)[0].items() if name.startswith("flash words")}

    def test_the_slopes_are_judged_without_the_tick_and_fail_without_its_proof(self):
        self.ours["counts"]["publish"] = [(90,) * 5, (80, 86, 89, 88, 89)]
        self.assertEqual(self.slopes(), {True})
        self.ours["counts"]["publish"] = [(90,) * 5, (90,) * 5]
        self.assertEqual(self.slopes(), {False})
        self.ours["counts"]["publish"] = [(0,) * 5] * 2
        self.assertEqual(self.slopes(), {True})
        self.vendor["log"]["ticks"][3]["woke"] = True
        self.assertEqual(self.slopes(), {False})

    def test_the_reload_and_the_reports_gate_nothing_until_their_switch(self):
        self.ours["counts"]["publish"] = [(0,) * 5] * 2
        for write in self.ours["log"]["reloads"]:
            write["counts"] = (99,) * 5
        self.assertEqual(self.slopes(), {True})
        switched = self.gate("GATE_ASYNC_SLOPES")[0]
        self.assertEqual({ok for name, ok in switched.items() if "since the last common sleep up to" in name}, {False})
        plain, switched = self.gate()[0], self.gate("GATE_TICK_PAIRING")[0]
        self.assertEqual({name.split(":")[0] for name in set(switched) - set(plain)}, {"ticks"})

    def test_the_marks_are_paired_without_the_tick_only_with_the_switch_and_the_proof(self):
        arm = self.ours, self.vendor
        self.assertEqual(self.gate(arm=arm)[1], [4, 4])
        self.assertEqual(self.gate("GATE_TICK_PAIRING", arm=arm)[1], [3, 3])
        self.vendor["log"]["ticks"][3]["woke"] = True
        self.assertEqual(self.gate("GATE_TICK_PAIRING", arm=arm)[1], [4, 4])


class Irq4Reports(unittest.TestCase):
    def run_of(self, arrival, entry, entries, returns=(), handlers=()):
        log = {"entries": entries, "returns": list(returns), "handlers": list(handlers), "chain_cycles": 6,
               "return_cycles": 16}
        return dict(frames({"irq4 arrival": [arrival], "exception 20": [entry], "frame_start": [900]}, ["rom"]),
                    log=log, rom_frames_all=[{"blocked": {"cycles": 0, "longest": 0}}])

    def behind_return(self, arrival, span=24):
        back = {"exc": 19, "from": 140 - span, "decided": 124, "end": 140, "to": "rom", "blocks": False}
        return self.run_of(arrival, 156, [{"after": None, "return": back}], [back])

    def test_only_an_arrival_in_the_unstacking_is_in_the_return_class(self):
        self.assertEqual([accept.irq4_places(self.behind_return(t))[0] for t in (115, 116, 124, 125, 140, 141)],
                         [None, "returning instruction", "returning instruction", "return", "return", None])

    def test_the_wait_behind_a_return_has_a_cap_and_no_longer_return(self):
        vendor = self.behind_return(130)
        row = accept.return_rows(self.behind_return(126), vendor)
        self.assertTrue(row["pass"], row)
        self.assertEqual((row["ours"]["n"], row["ours"]["max"], row["ours"]["by"]), (1, 14, {"exc 19 to rom": 1}))
        shorter = self.behind_return(130, 14)
        self.assertEqual(accept.return_rows(self.behind_return(126), shorter)["over_cap"], [[0, 14.0]])

    def test_every_condition_of_the_return_class_can_fail(self):
        def failed(ours, vendor):
            return [name.split(" ")[0] for name, ok in accept.return_rows(ours, vendor)["conditions"].items() if not ok]
        vendor = self.behind_return(130)
        self.assertEqual(failed(vendor, vendor), [])
        self.assertEqual(failed(self.behind_return(130, 25), vendor), ["longest"])
        late = self.behind_return(130)
        late["events_all"]["exception 20"] = [157]
        self.assertEqual(failed(late, vendor), ["no"])
        twice = self.behind_return(130)
        twice["log"]["returns"] *= 2
        self.assertEqual(failed(twice, vendor), ["blocked"])
        blocked = self.behind_return(130)
        blocked["rom_frames_all"] = [{"blocked": {"cycles": 1, "longest": 0}}]
        self.assertEqual(failed(blocked, vendor), ["blocked"])

    def test_the_return_class_takes_the_entry_out_of_rom_only_when_it_gates(self):
        from unittest import mock
        run = self.behind_return(130)
        with mock.patch.object(accept, "GATE_RETURN_CLASS", False):
            self.assertEqual(accept.frames_rows(run, run, 0.0)["exception 20"]["rom"]["n"], 1)
        row = accept.frames_rows(run, run, 0.0)["exception 20"]
        self.assertEqual((row["rom"]["n"], row["return"]["n"]), (0, 1))

    def test_an_entry_while_the_wfi_still_executes_is_in_the_class_of_its_region(self):
        self.assertEqual([accept.asleep_at(since, 100) for since in (99, 100, 101, None)], [True, True, False, False])
        self.assertFalse(accept.asleep_at(100, None))
        last = accept.FLASH_CODE_END
        cases = [(0xC250, 100, 1, "wfi"), (0xC250, 101, 1, "rom"), (0xC250, None, 1, "rom"),
                 (0x0400, 101, 1, "flash thread"), (0x0400, 101, 2, "flash handler"), (0x0400, 90, 2, "wfi"),
                 (last, 101, 1, "flash thread")]
        for pc, since, depth, kind in cases:
            self.assertEqual(accept.irq4_entry_class(pc, accept.asleep_at(since, 100), True, depth), kind, hex(pc))
        self.assertEqual(accept.irq4_entry_class(last, False, False, 1), "rom")
        self.assertEqual(accept.irq4_entry_class(0x0400, False, False, 1), "flash thread")

    def test_an_entry_after_the_end_is_not_counted(self):
        run = dict(self.behind_return(130), end_ps=150)
        self.assertEqual(accept.return_summary(run, 900)["n"], 0)

    def chained(self, entry, *handlers, behind=0):
        return self.run_of(100, entry, [{"after": handlers[behind]["exc"], "behind": handlers[behind], "return": None}],
                           handlers=handlers)

    def test_a_tail_chained_entry_is_held_to_the_vendors_handler_and_time(self):
        def handler(exc, span, last=8):
            return {"exc": exc, "begin": 10, "end": 10 + span, "last": last, "blocks": exc != 19}
        vendor = self.chained(116, handler(17, 50), handler(17, 90), handler(19, 50))
        short = handler(19, 50)
        self.assertTrue(accept.chain_rows(self.chained(114, short), vendor)["pass"])
        row = accept.chain_rows(self.chained(115, short), vendor)
        self.assertEqual((list(row["conditions"].values()), row["entries"][0]["bound"]), ([False, True], 14))
        late = self.chained(156, handler(17, 50), handler(19, 50))
        self.assertEqual(list(accept.chain_rows(late, vendor)["conditions"].values()), [True, False])
        self.assertEqual(list(accept.chain_rows(self.chained(157, handler(17, 50)), vendor)["conditions"].values()),
                         [False, False])
        second = self.chained(157, handler(17, 50), handler(17, 90), behind=1)
        self.assertEqual(accept.chain_rows(second, vendor)["entries"][0]["bound"], 96)
        self.assertFalse(accept.chain_rows(self.chained(110, handler(20, 50)), vendor)["pass"])


class BlockedStretch(unittest.TestCase):
    class Chip:
        cycle_ps, flash_read_ps, fetch_model = 1, 2, True
        config = type("Config", (), {"tail_chain_cycles": 6, "exc_return_cycles": 16, "exc_entry_cycles": 16})
        enabled = 1 << accept.IRQ4_LINE
        irq_prio = {accept.IRQ4_LINE: 0x40}

        def __init__(self):
            self.t, self.active = 0, []

        def now(self):
            return self.t

        def execution_priority(self):
            return min((p for _, p in self.active), default=0x100)

    def profile(self):
        profile = accept.WaitProfile.__new__(accept.WaitProfile)
        profile.chip, profile.prev, profile.sleeps = self.Chip(), None, 0
        profile.blocked_ps = profile.stretch_ps = profile.longest_ps = 0
        profile.blocked, profile.t_last = False, None
        return profile

    def walk(self, profile, steps):
        chip = profile.chip
        for t, step, value in steps:
            chip.t = t
            if step == "insn":
                profile.track_blocking()
            elif step == "enter":
                chip.active.append(value)
                profile.on_event("exception", t, {"exc": value[0]})
            elif step == "chain":
                chip.active[-1] = value
                profile.on_event("exception", t, {"exc": value[0], "tail_chain": True})
            elif step == "return":
                chip.active.pop()
                profile.on_event("exception_return", t, {"exc": value})
        return profile.blocking()

    def test_a_stretch_ends_where_the_priority_drops_not_at_the_next_instruction(self):
        irq4, irq3, tick = (20, 0x40), (19, 0xC0), (17, 0x00)
        body = [(100, "enter", irq4), (116, "insn", 0x1000), (200, "insn", 0x1002)]
        chain = body + [(232, "chain", irq3), (240, "insn", 0x1100)]
        self.assertEqual(self.walk(self.profile(), chain), {"cycles": 108, "longest": 108})
        unstack = body + [(220, "return", 20), (236, "enter", irq3), (240, "insn", 0x1100)]
        self.assertEqual(self.walk(self.profile(), unstack), {"cycles": 104, "longest": 104})
        into_tick = body + [(232, "chain", tick), (240, "insn", 0x1100), (260, "return", 17), (270, "insn", 0x8000)]
        self.assertEqual(self.walk(self.profile(), into_tick), {"cycles": 144, "longest": 144})
        before = body + [(240, "insn", 0x1100)]
        self.assertEqual(self.walk(self.profile(), before), {"cycles": 124, "longest": 124})


class ReturnVariants(unittest.TestCase):
    def run_of(self, **counts):
        return {"return_counts": dict(dict.fromkeys(("stall", "pop", "branch", "end", "tail", "unstacking", "stacking"),
                                                    0), **counts)}

    def test_a_variant_runs_where_either_image_has_an_arrival_the_model_has_two_answers_for(self):
        clean = self.run_of(tail=1, unstacking=1, stacking=1)
        self.assertEqual(accept.return_corners("word N=0", (clean, clean, None)), [])
        for hit in (self.run_of(**{place: 1}) for place in ("stall", "pop", "branch", "end")):
            for pair in ((hit, clean, None), (clean, hit, None), (clean, clean, (clean, hit))):
                self.assertEqual(accept.return_corners("word N=0", pair), ["word N=0 return=tail_chain"])
        self.assertEqual(accept.corner_options("word N=0 return=tail_chain"),
                         dict(accept.CORNERS["word N=0"], return_arrival="tail_chain"))
        self.assertEqual(accept.corner_options("word N=0"), accept.CORNERS["word N=0"])


class Horizon(unittest.TestCase):
    def test_a_longer_vendor_run_is_no_permission_for_more_events_of_ours(self):
        vendor = dict(frames({"publish": [10, 20, 1005, 1500]}, [], end=1000), horizon_ps=1010)
        for times, ok in (([10, 20, 900], True), ([10, 20, 900, 950], False)):
            row = accept.frames_rows(frames({"publish": times}, [], end=1000), vendor, 0.0)["publish"]
            self.assertEqual((row["count_ok"], row["late"]), (ok, 0))

    def test_a_callback_of_the_vendor_after_the_horizon_is_no_permission(self):
        region = {"insns": 1}
        base = {"rom_frames": [{"flash handler": 1}], "rom_frames_all": [{"flash handler": 1}],
                "regions": dict.fromkeys(accept.WAIT_REGIONS, region)}

        def run(rows, inside):
            marks = {"frame_start": [], "publish": []}
            return dict(base, marks=dict(marks, **{"cb_row return": inside}), log={"rows": rows}, events_all={},
                        marks_all=dict(marks, **{"cb_row return": [7] * len(rows)}), horizon_ps=30)
        for rows, ok in (([10, 20, 30], True), ([10, 20, 31], False)):
            items = {}
            accept.insn_items("x", run([1, 2, 3], [7, 7, 7]), run(rows, [7, 7]), items)
            self.assertEqual(items["x: flash instructions up to every cb_row return no more than the vendor's"], ok)

    def test_a_wake_up_after_the_horizon_does_not_raise_the_vendors_longest_latency(self):
        def run(entry, horizon):
            times = {"irq4 arrival": [100, 2000], "exception 20": [entry, 2090]}
            return dict(frames(times, ["wfi", "wfi"], end=1000), horizon_ps=horizon)
        for horizon, late in ((3000, 0), (1010, 1)):
            row = accept.irq4_rows(run(130, 1010), run(120, horizon), [(0, 10)])
            self.assertEqual(row["wfi"]["latency_late"], late)


class AsynchronousSlopes(unittest.TestCase):
    def run_of(self, mark, kind="exception 19", sleep=20):
        return dict(frames({kind: [100], "wfi": [50, 90]}, [], wfi_keys=[(0, 0, 0, 0), (0, 0, 1, 0)],
                           counts={kind: [(mark,) + (0,) * 4], "wfi": [(5, 0, 0, 0, 0), (sleep, 0, 0, 0, 0)]}),
                    sleeps={kind: [1], "wfi": [0, 1]}, log={"reloads": [], "handlers": []})

    def test_an_excess_gone_at_the_next_common_sleep_is_reported_as_settled(self):
        row = accept.async_slope_rows(self.run_of(18, sleep=19), self.run_of(10))
        self.assertTrue(row["pass"], row)
        self.assertEqual(row["marks_over"], {"exception 19": 1})
        self.assertEqual(set(row["worst_at_next_common_sleep"].values()), {-1})

    def test_an_excess_still_there_at_the_next_common_sleep_fails(self):
        row = accept.async_slope_rows(self.run_of(18, sleep=21), self.run_of(10))
        self.assertEqual((row["pass"], len(row["unsettled"])), (False, 1))

    def test_an_excess_after_our_last_common_sleep_fails(self):
        ours = self.run_of(80, sleep=19)
        ours["sleeps"]["exception 19"] = [2]
        row = accept.async_slope_rows(ours, self.run_of(10))
        self.assertEqual((row["pass"], row["without_next_common_sleep"], row["unsettled"]), (False, 1, []))

    def test_an_excess_after_the_last_common_sleep_is_only_counted_if_both_are_behind_the_end(self):
        for end, expected in ((100, (False, 1, 0)), (90, (False, 1, 0)), (89, (True, 0, 1))):
            ours = dict(self.run_of(80, sleep=19), end_ps=end)
            ours["sleeps"]["exception 19"] = [2]
            row = accept.async_slope_rows(ours, self.run_of(10))
            self.assertEqual((row["pass"], row["without_next_common_sleep"],
                              row["without_next_common_sleep_after_the_end"]), expected)

    def test_the_timer_reload_counts_in_the_report_and_not_in_the_gate(self):
        def run(fetches):
            return dict(self.run_of(10), log={"handlers": [], "reloads": [
                {"counts": (fetches,) + (0,) * 4, "sleeps": 1}]})
        self.assertFalse(accept.async_slope_rows(run(13), run(12))["pass"])
        self.assertEqual({row["excess"] for row in accept.slope_rows(run(13), run(12), True).values()}, {0})

    def test_an_excess_at_a_mark_of_the_thread_fails(self):
        row = accept.async_slope_rows(self.run_of(11, "publish"), self.run_of(10, "publish"))
        self.assertEqual((row["pass"], row["marks_over"]), (False, {}))

    def test_a_sleep_of_the_vendor_without_a_partner_fails_the_segment(self):
        ours, vendor = self.run_of(10), self.run_of(10)
        vendor["events"], vendor["wfi_keys"] = {"wfi": [1, 2]}, [(0, 0, 0, 0, 0xD000, 1), (0, 1, 1, 0, 0xD000, 1)]
        ours["wfi_keys"] = vendor["wfi_keys"][:1] + [(0, 0, 1, 0, 0xD000, 1)]
        row = accept.async_slope_rows(ours, vendor)
        self.assertEqual((row["pass"], row["vendor_sleeps_alone"]), (False, [[0, 1, 1, 0, 1, 1]]))


def handler(exc, source, begin, end, to="rom", last=8, arrival=None, outer=None, behind=None, **more):
    return dict({"exc": exc, "source": source, "begin": begin, "end": end, "last": last, "to": to, "outer": outer,
                 "arrival": begin if arrival is None else arrival, "behind": behind, "refetched": 0, "again": 0,
                 "entry": 0, "exposure": 0, "resumed": end + 16 * (to != "chain"),
                 "marks": [("return", (0,) * 5, 0)]}, **more)


def handled(*handlers, end=10 ** 6):
    return {"log": {"handlers": list(handlers), "return_cycles": 16}, "cycle_ps": 1, "end_ps": end}


class HandlerSlopes(unittest.TestCase):
    WORDS = (6, 3, 1, 1, 1)

    def run_of(self, start, back=WORDS, cycles=60, again=0, marks=("conversion start",), source=(1, 7)):
        return handled(handler(19, source, 100, 100 + cycles, marks=[(kind, start, again) for kind in marks]
                               + [("return", back, again)]))

    def failed(self, ours, vendor):
        row = accept.handler_slope_rows(ours, vendor)
        return [name.split(" ")[0] for name, ok in row["conditions"].items() if not ok], row

    def test_one_fetch_word_more_fails_though_the_handler_is_two_cycles_shorter(self):
        more, vendor = (7, 3, 1, 1, 1), self.run_of(self.WORDS)
        self.assertEqual(self.failed(self.run_of(self.WORDS, cycles=58), vendor)[0], [])
        failed, row = self.failed(self.run_of(more, more, cycles=58), vendor)
        self.assertEqual((failed, len(row["over"])), (["no"], 2))
        self.assertEqual(self.failed(self.run_of(more, cycles=58), vendor)[1]["over"],
                         [{"handler": "(19, (1, 7), 1)", "mark": "conversion start", "excess": [1] * 4,
                           "fetched_again": [0, 0]}])

    def test_a_word_paid_for_by_a_branch_fails_on_the_slope_without_branches(self):
        row = self.failed(self.run_of((7, 3, 1, 0, 1)), self.run_of(self.WORDS))[1]
        self.assertEqual(row["over"][0]["excess"], [1, 0, 1, 0])

    def test_the_marks_and_the_partner_have_to_be_the_same(self):
        vendor = self.run_of(self.WORDS)
        self.assertEqual(self.failed(self.run_of(self.WORDS, marks=()), vendor)[0], ["the"])
        self.assertEqual(self.failed(self.run_of(self.WORDS, marks=("INT edge",)), vendor)[0], ["the"])
        self.assertEqual(self.failed(self.run_of(self.WORDS, source=(1, 8)), vendor)[0], ["every"])
        unfinished = self.run_of(self.WORDS)
        unfinished["log"]["handlers"][0]["marks"].pop()
        self.assertEqual(self.failed(unfinished, unfinished)[0], ["the"])

    def test_one_word_fetched_again_after_a_nested_entry_is_credited_with_its_switch(self):
        from unittest import mock
        more, vendor = (7, 3, 1, 1, 1), self.run_of(self.WORDS)
        nested = self.run_of(more, more, again=1)
        failed, row = self.failed(nested, vendor)
        self.assertEqual((failed, row["over_without_words_fetched_again"], row["exposure_larger"]), ([], 0, {}))
        self.assertEqual(self.failed(nested, self.run_of(self.WORDS, again=1))[0], ["no"])
        for words in ((8, 3, 1, 1, 1), (7, 4, 1, 1, 1)):
            self.assertEqual(self.failed(self.run_of(words, again=1), vendor)[0], ["no"])
        with mock.patch.object(accept, "CREDIT_WORDS_FETCHED_AGAIN", False):
            self.assertEqual(self.failed(nested, vendor)[0], ["no"])


    def test_a_word_fetched_again_counts_unless_our_exposure_is_proven_no_larger(self):
        more, vendor = (7, 3, 1, 1, 1), self.run_of(self.WORDS)
        for mine, theirs, failed in ((7, 7, []), (7, 8, []), (8, 7, ["no"]), (7, None, ["no"]), (None, 7, ["no"])):
            nested = self.run_of(more, more, again=1)
            nested["log"]["handlers"][0]["exposure"], vendor["log"]["handlers"][0]["exposure"] = mine, theirs
            self.assertEqual(self.failed(nested, vendor)[0], failed)
        self.assertEqual(self.failed(nested, vendor)[1]["exposure_larger"], {"exception 19": [1, 0, 7]})


class ReturnSplit(unittest.TestCase):
    def nested(self, at=120, length=60, span=10):
        outer = handler(19, 1, 100, 100 + length, last=span)
        return handled(outer, handler(20, 1, at, at + 20, "handler", outer=outer))

    def apart(self, length=70):
        return handled(handler(19, 1, 100, 100 + length), handler(20, 1, 300, 320))

    def test_the_same_returns_have_no_difference(self):
        row = accept.return_split(self.apart(), self.apart())
        self.assertEqual((row["difference"], row["residual"], row["changed"], row["longer"]), (0, 0, {}, []))

    def test_a_longer_return_of_the_same_kind_is_listed_and_leaves_a_residual(self):
        ours = handled(handler(19, 1, 100, 160, last=10), handler(20, 1, 300, 320))
        row = accept.return_split(ours, self.apart())
        self.assertEqual((row["longer"], row["residual"]), ([["(19, 1, 1)", "rom against rom", 26, 24]], 2))
        row = accept.return_split(self.apart(), ours)
        self.assertEqual((row["longer"], row["shorter"], row["residual"]), ([], -2, 0))

    def test_a_nested_entry_is_matched_below_the_length_of_the_vendors_handler(self):
        row = accept.return_split(self.nested(span=8), self.apart())
        self.assertEqual((row["unmatched"], row["residual"], sum(row["changed"].values())), ([], 0, 1))
        self.assertEqual(len(accept.return_split(self.nested(span=8), self.apart(20))["unmatched"]), 1)
        self.assertEqual(accept.return_split(self.nested(), self.apart())["residual"], 2)

    def test_the_stall_of_a_returning_instruction_fetched_again_is_allowed_to_its_length(self):
        def again(stall, span=10):
            run = self.nested(span=span)
            run["log"]["handlers"][0]["again"] = stall
            return run
        row = accept.return_split(again(2), self.apart())
        self.assertEqual((row["longer"], row["unmatched"], row["expected"], row["residual"]), ([], [], 2, 0))
        self.assertEqual(sorted(row["changed"]), ["exception 19: fetched again only in ours",
                                                  "exception 20: nested only in ours"])
        self.assertEqual(accept.return_split(again(2, 11), self.apart())["residual"], 1)
        larger = again(2)
        larger["log"]["handlers"][0]["exposure"] = 1
        row = accept.return_split(larger, self.apart())
        self.assertEqual((len(row["longer"]), len(row["unmatched"])), (1, 1))
        self.assertEqual(len(accept.return_split(again(2), self.apart(20))["unmatched"]), 2)
        self.assertEqual(accept.return_split(again(2), again(2))["changed"], {})
        self.assertEqual(accept.return_split(self.nested(span=10), again(2))["residual"], 2)

    def test_every_condition_of_the_split_can_fail_in_the_class(self):
        def failed(ours):
            for run in (ours, vendor):
                run.update({key: value for key, value in frames({}, []).items() if key not in ("log", "end_ps")})
                run["log"].update(entries=[], returns=[], chain_cycles=6)
            return [name.split(" the")[0] for name, ok in accept.return_rows(ours, vendor)["conditions"].items()
                    if not ok]
        vendor = self.apart()
        self.assertEqual(failed(self.apart()), [])
        self.assertEqual(failed(self.nested(at=170, length=80, span=8)),
                         ["every return of another kind matched to one arrival"])
        self.assertEqual(failed(self.nested(span=9)),
                         ["every return no longer than", "total return cycles differ exactly by"])
        self.assertEqual(failed(handled(handler(19, 1, 100, 160))), ["every return no longer than"])

    def chained(self, arrival=165, length=70):
        first = handler(19, 1, 100, 100 + length, "chain")
        return handled(first, handler(20, 1, 100 + length, 200, arrival=arrival, behind=first))

    def causes(self, ours, vendor):
        row = accept.return_split(ours, vendor)
        self.assertEqual((row["residual"], row["outside_the_classes"]), (0, 0))
        return [cause for _, cause, _, _ in row["unmatched"]]

    def test_a_chain_of_the_vendor_is_matched_by_the_offset_in_our_handler_whatever_the_lead(self):
        def ours(offset, lead):
            return handled(handler(19, 1, 20100 - lead, 20160 - lead),
                           handler(20, 1, 20176 - lead, 20200 - lead, arrival=20100 - lead + offset))
        first = handler(19, 1, 20100, 20170, "chain")
        vendor = handled(first, handler(20, 1, 20170, 20200, arrival=20165, behind=first))
        for lead in (0, 20000):
            for offset, unmatched in ((59, 1), (60, 0), (69, 0), (70, 1), (19900, 1)):
                self.assertEqual(len(self.causes(ours(offset, lead), vendor)), unmatched, (offset, lead))
        row = accept.return_split(ours(60, 0), vendor)
        self.assertEqual((row["difference"], row["expected"], row["classes"]), (
            16, 16, {"exception 19: chain only of the vendor": {"n": 1, "return_cycles": 16, "entry_cycles": 0}}))

    def test_a_nested_entry_is_held_to_the_vendors_handler_without_those_nested_in_it(self):
        def vendor(nested):
            outer = handler(19, 1, 100, 160 + 26 * nested)
            return handled(outer, handler(20, 1, 400, 420), *[
                handler(17, 1, 120, 130, "handler", outer=outer, resumed=146)] * nested)

        def ours(at):
            outer = handler(19, 1, 100, 200)
            return handled(outer, handler(17, 1, 600, 610), handler(20, 1, at, at + 10, "handler", outer=outer))
        for nested in (False, True):
            self.assertEqual(self.causes(ours(159), vendor(nested)).count("nested only in ours"), 0)
            self.assertEqual(self.causes(ours(160), vendor(nested)).count("nested only in ours"), 1)

    def test_flash_against_rom_is_one_kind_and_passes_when_ours_is_not_longer(self):
        def flash(last=8):
            return handled(handler(19, 1, 100, 170, "flash", last), handler(20, 1, 300, 320))
        for last, shorter in ((8, 0), (7, -1), (6, -2)):
            row = accept.return_split(flash(last), self.apart())
            self.assertEqual((row["unmatched"], row["longer"], row["shorter"], row["expected"], row["residual"]),
                             ([], [], shorter, 0, 0))
        row = accept.return_split(flash(9), self.apart())
        self.assertEqual([what for _, what, _, _ in row["unmatched"]], ["back to flash against ROM code"])
        self.assertEqual((len(row["longer"]), row["residual"]), (1, 1))

    def test_a_shorter_return_of_another_kind_is_no_margin_for_a_longer_one(self):
        ours = handled(handler(19, 1, 100, 170, "flash", 6), handler(20, 1, 300, 320, last=9))
        row = accept.return_split(ours, self.apart())
        self.assertEqual((row["unmatched"], row["difference"], row["shorter"], row["residual"]), ([], -1, -2, 1))
        self.assertEqual(row["longer"], [["(20, 1, 1)", "rom against rom", 25, 24]])

    def test_a_stall_the_vendors_return_has_without_an_interruption_is_not_subtracted_as_repeated(self):
        def vendor(normal, span=10):
            run = self.nested(span=span)
            run["log"]["handlers"][0]["again"] = 2
            run["log"]["handlers"] += [handler(19, 2, 500, 570, last=normal)] * (normal is not None)
            return run

        def ours(last):
            return handled(handler(19, 1, 100, 170, last=last), handler(20, 1, 300, 320),
                           handler(19, 2, 500, 570, last=1))
        for normal, last, longer in ((10, 10, 0), (10, 11, 1), (9, 9, 0), (9, 10, 1), (8, 8, 0), (8, 9, 1),
                                     (8, 10, 1), (None, 9, 1), (None, 8, 0)):
            row = accept.return_split(ours(last), vendor(normal))
            self.assertEqual((len(row["longer"]), row["residual"] > 0), (longer, bool(longer)), (normal, last))
        for order in ((8, 10), (10, 8)):
            both = vendor(None)
            both["log"]["handlers"] += [handler(19, k, 500, 570, last=last) for k, last in enumerate(order, 2)]
            self.assertEqual([len(accept.return_split(ours(last), both)["longer"]) for last in (8, 9)], [0, 1], order)

    def test_a_chain_only_in_ours_needs_the_arrival_inside_the_vendors_handler_and_no_late_entry(self):
        for arrival, at, unmatched in ((159, 300, 0), (160, 300, 1), (159, 169, 1), (159, 170, 0)):
            vendor = handled(handler(19, 1, 100, 160), handler(20, 1, at, at + 20))
            self.assertEqual(len(self.causes(self.chained(arrival), vendor)), unmatched, (arrival, at))

    def test_a_handler_nested_only_in_the_vendors_needs_ours_closed_and_not_late(self):
        def ours(begin, end):
            return handled(handler(19, 1, begin, end), handler(20, 1, 120, 140))
        for begin, end, unmatched in ((50, 104, 0), (50, 105, 1), (101, 103, 1)):
            self.assertEqual(len(self.causes(ours(begin, end), self.nested())), unmatched, (begin, end))
        for last, unmatched in ((7, 0), (6, 0), (9, 1)):
            mine = handled(handler(19, 1, 50, 100), handler(20, 1, 120, 140, last=last))
            row = accept.return_split(mine, self.nested())
            self.assertEqual((len(row["unmatched"]), len(row["longer"]), row["shorter"]),
                             (unmatched, unmatched, min(last - 8, 0) - 2), last)

    def other_order(self, body=60, offset=59, nested=False):
        outer = handler(20, 1, 80, 200) if nested else None
        mine = handler(19, 1, 100, 100 + body, "handler" if nested else "rom", outer=outer)
        first = handler(19, 1, 100, 160, "chain")
        return (handled(outer or handler(20, 1, 70, 84), mine),
                handled(first, handler(20, 1, 160, 300, arrival=100 + offset, behind=first)))

    def test_a_chain_in_the_other_order_fails_until_its_switch_and_by_every_condition(self):
        from unittest import mock
        what = ["chain only of the vendor, other order"]
        self.assertEqual(self.causes(*self.other_order()), what)
        with mock.patch.object(accept, "ALLOW_OTHER_ORDER", True):
            self.assertEqual(self.causes(*self.other_order()), [])
            self.assertEqual(self.causes(*self.other_order(offset=60)), what)
            self.assertEqual(self.causes(*self.other_order(body=61)), what)
            self.assertEqual(self.causes(*self.other_order(nested=True)), [])
            ours, vendor = self.other_order()
            spent = accept.return_split(ours, vendor)["exception_cycles"]
            ours["log"]["handlers"][0]["begin"] -= spent[1] - spent[0]
            vendor["log"]["handlers"][1]["end"] += 100
            self.assertEqual(self.causes(ours, vendor), [])
            ours["log"]["handlers"][0]["begin"] -= 1
            self.assertEqual(self.causes(ours, vendor), what)

    def test_a_change_between_two_kinds_no_class_names_is_unmatched(self):
        ours = handled(handler(19, 1, 100, 170, "elsewhere"), handler(20, 1, 300, 320))
        row = accept.return_split(ours, self.apart())
        self.assertEqual(row["unmatched"], [["(19, 1, 1)", "elsewhere against rom", 24, 24]])


@support.needs_clang
class TickReaders(unittest.TestCase):
    def test_only_the_tick_handler_and_the_wait_load_the_tick(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            for cfg in ("vendor", "S"):
                summary, _ = support.build.build(cfg, tmp)
                readers, unresolved = accept.loads_of(Path(summary["image"]), accept.TICK_RAM)
                _, _, insns, _, _, _ = accept.thumb_code(Path(summary["image"]))
                self.assertEqual([insns[at].mnemonic for name, at in readers if name == "irq1_tick"], ["ldrb"],
                                 unresolved)
                waits = [(name, at) for name, at in readers if name != "irq1_tick"]
                self.assertEqual([insns[at].mnemonic for _, at in waits], ["ldrb", "ldm"], unresolved)
                self.assertEqual(len({name for name, _ in waits}), 1)
                self.assertEqual([insns[at].mnemonic for at in range(waits[0][1] - 2, waits[1][1] + 2, 2)],
                                 ["wfi", "ldrb", "cmp", "beq", "ldm"])


class RecordedSources(unittest.TestCase):
    def test_the_cost_and_span_of_a_handler_leave_out_the_one_nested_in_it(self):
        from types import SimpleNamespace
        chip = SimpleNamespace(t=0, insn_t0=0, cycle_ps=1, flash_read_ps=0, fetch_model=True, active=[],
                               fetch_counts=dict.fromkeys(accept.COUNT_KEYS, 0), irq_prio=[0] * 32,
                               mu=SimpleNamespace(reg_read=lambda reg: accept.ROM_CODE),
                               fetch_word=None, fetch_mask=~3, cur_t0=0,
                               config=SimpleNamespace(flash_ws_model="word", exc_entry_cycles=16, exc_return_cycles=16,
                                                      tail_chain_cycles=6))
        chip.irq_prio[1], chip.irq_prio[3], chip.irq_prio[4] = 0, 0x80, 0x40
        log = accept.SourceLog.__new__(accept.SourceLog)
        log.__dict__.update(chip=chip, pc=0, reloads=[], ticks=[], entries=[], returns=[], handlers=[], open=[],
                            last=(0,) * 5, expiry=None, pended={}, held=(0x40, 0x40), returning=0x40,
                            flash_insns=lambda: chip.fetch_counts["fetches"] * 2,
                            events=SimpleNamespace(interrupted=lambda data: "rom", sources={}))

        def at(t, fetches, event, insn=None, **data):
            chip.t, chip.insn_t0 = t, t if insn is None else insn
            chip.cur_t0 = chip.insn_t0 + 2 * (event == "exception" and t == 250)
            chip.fetch_counts["fetches"] = fetches
            if event == "exception":
                chip.fetch_counts["vectors"] += 1
            log.on_event(event, t, data)
        at(100, 10, "exception", exc=19)
        at(150, 13, "exception", exc=20, tail_chain=False)
        at(200, 20, "exception_return", insn=176, exc=20)
        at(220, 21, "int", level=0)
        at(250, 24, "exception", insn=240, exc=20, tail_chain=True)
        at(300, 30, "exception_return", insn=280, exc=20)
        outer, nested, chained = log.handlers
        self.assertEqual([handler["marks"] for handler in log.handlers],
                         [[("INT edge", (4, 0, 1, 0, 0), 1), ("return", (7, 0, 1, 0, 0), 1)],
                          [("return", (7, 0, 1, 0, 0), 0)], [("return", (6, 0, 1, 0, 0), 0)]])
        self.assertEqual([handler["to"] for handler in log.handlers], ["chain", "rom", "rom"])
        self.assertEqual((nested["outer"], chained["outer"], chained["behind"]), (outer, None, outer))
        self.assertEqual([handler["cost"] for handler in log.handlers],
                         [(7, 0, 1, 0, 0), (7, 0, 1, 0, 0), (6, 0, 1, 0, 0)])
        self.assertEqual([(handler["begin"], handler["end"], handler["last"]) for handler in log.handlers],
                         [(84, 244, 4), (134, 184, 8), (244, 284, 4)])
        self.assertEqual([handler["blocks"] for handler in log.handlers], [False, True, True])
        self.assertEqual([handler["again"] for handler in log.handlers], [2, 0, 0])
        self.assertEqual([handler["insns"] for handler in log.handlers], [28, 14, 12])
        self.assertEqual([handler["resumed"] for handler in log.handlers], [244, 200, 300])
        self.assertIsNone(log.entries[0]["return"])
        self.assertIs(log.entries[1]["behind"], outer)
        self.assertEqual([(back["from"], back["decided"], back["end"]) for back in log.returns],
                         [(176, 184, 200), (280, 284, 300)])


@unittest.skipUnless(has_rom(), "the ROM dump is not in TOUCHFW_LOCAL")
@support.needs_clang
class InjectedLostWakeUps(unittest.TestCase):
    def test_a_byte_changed_between_its_load_and_the_wfi_is_one_lost_wake_up(self):
        import tempfile
        from pathlib import Path
        from unittest import mock
        injected, waits = {}, {}

        class Injected(accept.FrameEvents):
            def polled(self, address):
                return next(((target, value) for target, (at, _, value) in self.loads.items()
                             if 0 < address - at <= accept.WAIT_LOOP_BYTES), None)

            def on_insn(self, address):
                super().on_insn(address)
                if self.chip.active:
                    return
                self.before = address, self.polled(address)
                place = waits.get(self.before)
                if place is not None and place not in injected:
                    target, value = self.before[1]
                    self.chip.write_ram(target, bytes([value[0] ^ 1]) + value[1:])
                    injected[place] = len(self.wfi_keys)

            def slept(self):
                super().slept()
                if self.before[1]:
                    waits[self.before] = self.wfi_keys[-1][-2] >= accept.ROM_CODE

        readers = set()

        class Read(accept.SourceLog):
            def on_tick_use(self, uc, access, *rest):
                super().on_tick_use(uc, access, *rest)
                if not self.tick_uses[-1]["write"]:
                    readers.add(uc.reg_read(self.pc))

        with tempfile.TemporaryDirectory() as tmp:
            summary, _ = support.build.build("vendor", tmp)
            known = accept.loads_of(Path(summary["image"]), accept.TICK_RAM)[0]
            publish = accept.map_symbols(Path(tmp) / "app.map")["publish"]
            with mock.patch.object(accept, "FrameEvents", Injected), mock.patch.object(accept, "SourceLog", Read):
                run = accept.frames_run(summary["image"], publish, ("idle", (), 320, False), {}, accept.BASE_CORNER, 2)
        self.assertEqual(set(injected), {False, True})
        self.assertGreater(len(run["wfi_keys"]), 20)
        keys = [run["wfi_keys"][sleep] for sleep in injected.values()]
        self.assertEqual(run["lost_all"], [(key[0],) + key[-2:] for key in keys])
        self.assertEqual([key[-2] >= accept.ROM_CODE for key in keys], list(injected))
        clean = dict(run, lost=[], lost_all=[], lost_ps=[])
        self.assertTrue(accept.frames_rows(run, clean, 0.0)["wfi"]["lost_over"])
        self.assertFalse(accept.frames_rows(clean, run, 0.0)["wfi"]["lost_over"])
        self.assertEqual(readers, {address for _, address in known})
        self.check_log(run)

    def check_log(self, run):
        log, cycle = run["log"], run["cycle_ps"]
        for exc in accept.TAKEN_EXCEPTIONS:
            times = run["events_all"].get(f"exception {exc}", [])
            begins = [handler["begin"] for handler in log["handlers"] if handler["exc"] == exc]
            self.assertEqual(len(begins), len(times))
            self.assertTrue(all(abs(t - begin - run["entry_cycles"] * cycle) < cycle
                                for t, begin in zip(times, begins)))
        self.assertGreater(len(log["ticks"]), 5)
        self.assertEqual(len(run["return_counts"]), 7)
        for tick in log["ticks"]:
            reload = log["reloads"][tick["reload"]]
            self.assertLess(abs(tick["expiry"] - reload["t"] - tick["key"][2] * reload["period"]), cycle)
            self.assertGreaterEqual(tick["t"], tick["expiry"])
            before = [(t, kind) for kind, times in run["events_all"].items() for t in times
                      if t < tick["t"] and (kind == "wfi" or kind.startswith("exception"))]
            self.assertEqual(tick["woke"], bool(before) and max(before)[1] == "wfi")
        self.assertEqual({tick["woke"] for tick in log["ticks"]}, {False, True})
        self.assertEqual([t for t, _ in log["states"]], run["events_all"]["frame_start"])
        self.assertTrue(all(abs(back["end"] - back["decided"] - 16 * cycle) < 2 for back in log["returns"]))
        self.assertGreater(len(log["starts"]), 100)
        marks = [kind for handler in log["handlers"] if handler["exc"] == 19 for kind, *_ in handler["marks"]]
        self.assertEqual(set(marks), {"conversion start", "return"})
        self.assertEqual(marks.count("return"), sum(handler["exc"] == 19 for handler in log["handlers"]))
        self.assertTrue(0 < marks.count("conversion start") < len(log["starts"]))
        uses = log["tick_uses"]
        self.assertFalse([use for use in uses if use["rom"] and not use["write"]])
        self.assertEqual({use["value"] for use in uses if use["rom"]}, {0, 1})
        self.assertEqual(sum(use["write"] and not use["rom"] and use["t"] > log["states"][0][0] for use in uses),
                         sum(tick["t"] > log["states"][0][0] for tick in log["ticks"]))
        for handler in (tick["handler"] for tick in log["ticks"]):
            self.assertEqual(sum(handler["begin"] < t < handler["end"] for t in log["feeds"]), 1)
        self.assertTrue(accept.async_slope_rows(run, run)["pass"])
        self.assertTrue(accept.return_rows(run, run)["pass"])
        self.assertEqual({(handler["exc"], handler["blocks"]) for handler in log["handlers"]},
                         {(17, True), (19, False)})


@unittest.skipUnless(has_rom(), "the ROM dump is not in TOUCHFW_LOCAL")
@support.needs_clang
class Exposure(unittest.TestCase):
    OURS = {17: {0: {11}, 1: {19}, 2: {27}}, 19: {0: {5, 7}, 1: {9, 13}, 2: {13, 19}}, 20: {0: 29, 1: 48, 2: 67}}
    LIMITS = {17: {0: 11, 1: 19, 2: 27}, 20: {0: 30, 1: 49, 2: 68}}

    def runs(self, scenario, corners):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            image = Path(support.build.build("vendor", tmp)[0]["image"])
            publish = accept.map_symbols(image.with_suffix(".map"))["publish"]
            return {corner: accept.frames_run(image, publish, scenario, {}, corner, 2) for corner in corners}

    def test_the_exposure_of_the_three_handlers_is_pinned_within_the_limits_and_no_nested_entry_changes_it(self):
        corners = {f"word N={n} b=1 p=1" if n else accept.BASE_CORNER: n for n in (0, 1, 2)}
        nested = 0
        for corner, run in self.runs(("driver", (), 500, True), corners).items():
            log, n = run["log"]["handlers"], corners[corner]
            outer = {id(handler["outer"]) for handler in log if handler["outer"]}
            for exc, pick in ((17, set), (19, set), (20, min)):
                handlers = [handler for handler in log if handler["exc"] == exc and handler["to"]]
                nested += exc == 19 and sum(id(handler) in outer for handler in handlers)
                found = {round(handler["exposure"], 2) for handler in handlers}
                self.assertEqual(pick(found), self.OURS[exc][n], (corner, exc, found))
                if exc in self.LIMITS:
                    self.assertLessEqual(max(found) if exc == 17 else min(found), self.LIMITS[exc][n], (corner, exc))
        self.assertGreater(nested, 0)

    def test_without_the_word_model_no_exposure_is_known_and_no_word_is_credited(self):
        for run in self.runs(("driver", (), 130, True), ("line 8 N=2", "uniform ws=0.5")).values():
            self.assertEqual({handler["exposure"] for handler in run["log"]["handlers"]}, {None})
            self.assertFalse(accept.exposed_no_more(*run["log"]["handlers"][:2]))

    def test_no_handler_of_ours_returns_through_a_flash_pop_so_none_is_fetched_again(self):
        corner = "word N=2 b=1 p=1"
        corners = corner, corner + accept.RETURN_CORNER + "tail_chain"
        for run in self.runs(("three", accept.WAIT_THREE_FINGERS, 600, True), corners).values():
            self.assertEqual((run["return_counts"]["pop"], run["return_counts"]["branch"]), (0, 0))
            self.assertGreater(run["return_counts"]["unstacking"], 0)
            self.assertEqual([handler for handler in run["log"]["handlers"] if handler["again"]], [])


@unittest.skipUnless(has_rom(), "the ROM dump is not in TOUCHFW_LOCAL")
@support.needs_clang
class BootOrder(unittest.TestCase):
    CORNERS = (accept.BASE_CORNER, "word N=2 b=1 p=1", "uniform ws=1.0")
    HORIZON_MS = 150

    def test_every_afe_interrupt_of_every_boot_comes_after_the_reset_loads_its_constants_and_sees_them(self):
        import tempfile
        from pathlib import Path
        import rom
        from unicorn.arm_const import UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10
        _, _, _, system = accept.sim_imports()
        from host import mainline_driver
        constants = [0x40001050, rom.BY_SYMBOL["rom_irq3_line_done"].target | 1, -0xC250 & 0xFFFFFFFF]
        with tempfile.TemporaryDirectory() as tmp:
            image = Path(support.build.build("vendor", tmp)[0]["image"])
            loaded_at = accept.map_symbols(image.with_suffix(".map"))["mode_loop"]
            for corner in self.CORNERS:
                for name, fingers, _, driver in accept.wait_scenarios() + accept.quiet_scenarios():
                    sim = system.vendor_system(str(image), panel=accept.replay_panel(fingers, {}), take_point="instr",
                                               **accept.corner_options(corner))
                    chip, seen = sim.chip, {}

                    class Loaded:
                        def on_entry(self, c):
                            seen.setdefault("loaded", c.now())

                    class Enabling:
                        def on_entry(self, c):
                            seen.setdefault("nvic_init", [c.mu.reg_read(r) for r in
                                                          (UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10)])

                    def on_event(event, t, data):
                        if event == "exception" and data["exc"] == 19:
                            seen.setdefault("irq3", []).append(
                                (t, [chip.mu.reg_read(r) for r in (UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10)]))
                    chip.add_call_watch(loaded_at, Loaded())
                    chip.add_call_watch(rom.BY_SYMBOL["rom_nvic_init"].target, Enabling())
                    chip.listen(on_event)
                    if driver:
                        sim.host.start("driver", mainline_driver)
                    sim.run_ms(self.HORIZON_MS)
                    self.assertIn("irq3", seen, (corner, name))
                    self.assertEqual(seen["nvic_init"], constants, (corner, name))
                    self.assertLess(seen["loaded"], seen["irq3"][0][0], (corner, name))
                    self.assertEqual({tuple(values) for _, values in seen["irq3"]}, {tuple(constants)}, (corner, name))


class StaleIrq3(unittest.TestCase):
    CORNERS = BootOrder.CORNERS
    HORIZON_MS = 150
    REWIND_WINDOW = (0xC24E, 0xC272)

    @classmethod
    def setUpClass(cls):
        import tempfile
        from pathlib import Path
        cls.tmp = tempfile.TemporaryDirectory()
        cls.image = Path(support.build.build("vendor", cls.tmp.name)[0]["image"])

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def boot(self, corner, stale):
        import struct
        import rom
        from unicorn.arm_const import UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_SP
        _, _, _, system = accept.sim_imports()
        from periph import AFE_STATUS
        name, fingers, _, _ = accept.quiet_scenarios()[0]
        sim = system.vendor_system(str(self.image), panel=accept.replay_panel(fingers, {}), take_point="instr",
                                   **accept.corner_options(corner))
        chip, seen = sim.chip, {"irq3": [], "frames": [], "line_done": []}

        class Inject:
            def on_entry(self, c):
                if stale and "injected" not in seen:
                    seen["injected"] = c.now()
                    sim.afe.put(AFE_STATUS, 2, sim.afe.get(AFE_STATUS, 2) | 0x80)
                    c.pend_irq(3)

        class Mark:
            def __init__(self, key):
                self.key = key

            def on_entry(self, c):
                seen[self.key].append(c.now())

        def on_event(event, t, data):
            if event == "exception" and data["exc"] == 19:
                sp = chip.mu.reg_read(UC_ARM_REG_SP)
                stacked = struct.unpack("<I", bytes(chip.read_ram(sp + 24, 4)))[0]
                seen["irq3"].append((t, [chip.mu.reg_read(r) for r in (UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10)],
                                     stacked))
        chip.add_call_watch(rom.BY_SYMBOL["rom_nvic_init"].target, Inject())
        chip.add_call_watch(rom.BY_SYMBOL["rom_frame_start"].target, Mark("frames"))
        chip.add_call_watch(rom.BY_SYMBOL["rom_irq3_line_done"].target, Mark("line_done"))
        chip.listen(on_event)
        sim.run_ms(self.HORIZON_MS)
        return seen, list(chip.findings)

    def test_a_line_done_left_pending_before_nvic_init_takes_the_elsewhere_path_once_and_the_scan_runs_on(self):
        import rom
        constants = [0x40001050, rom.BY_SYMBOL["rom_irq3_line_done"].target | 1, -0xC250 & 0xFFFFFFFF]
        for corner in self.CORNERS:
            clean, clean_findings = self.boot(corner, False)
            stale, stale_findings = self.boot(corner, True)
            self.assertEqual((clean_findings, stale_findings), ([], []), corner)
            first = stale["frames"][0]
            early = [entry for entry in stale["irq3"] if entry[0] < first]
            self.assertEqual([entry for entry in clean["irq3"] if entry[0] < clean["frames"][0]], [], corner)
            self.assertEqual(len(early), 1, corner)
            t, values, stacked = early[0]
            self.assertGreaterEqual(t, stale["injected"], corner)
            self.assertFalse(self.REWIND_WINDOW[0] <= stacked <= self.REWIND_WINDOW[1], (corner, hex(stacked)))
            self.assertEqual(values, constants, corner)
            self.assertEqual(len([d for d in stale["line_done"] if t <= d < first]), 1, corner)
            self.assertEqual({tuple(v) for _, v, _ in stale["irq3"]}, {tuple(constants)}, corner)
            self.assertEqual(len(stale["frames"]), len(clean["frames"]), corner)
            self.assertEqual(len(stale["irq3"]) - 1, len(clean["irq3"]), corner)


class PathTraceAccess(unittest.TestCase):
    def test_a_read_is_logged_without_a_value_and_a_write_with_its_masked_value(self):
        from types import SimpleNamespace
        trace = accept.PathTrace.__new__(accept.PathTrace)
        trace.target = SimpleNamespace(chip=SimpleNamespace(now=lambda: 7))
        trace.events, trace.ack, trace.reads0 = [], None, 0
        address = accept.PATH_RAM[0] + 0x800
        trace.access(None, "r", address, 2, None)
        trace.access(None, "w", address, 1, 0x1234)
        self.assertEqual(trace.events, [(7, "r", address, 2, None), (7, "w", address, 1, 0x34)])


if __name__ == "__main__":
    unittest.main()
