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


class ExtraTick(unittest.TestCase):
    RELOADS = (100, 250, 400, 580)
    EARLIER = (100, 250, 390, 480)
    TAKEN = ((210, 0), (360, 1), (450, 2), (510, 2))
    ONE, TWO = (1, 0, 100), (2, 0, 100)

    def run_of(self, reloads, taken, last_state, slept=(50,) * 5):
        handlers = [{"exc": 17, "begin": t - 2, "cost": (9, 4, 1, 2, 1)} for t, _ in taken]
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
        self.assertEqual(proof["state"], {"frame_start": 2, "ours": self.ONE, "vendor": self.TWO,
                                          "vendor without the extra tick": self.ONE, "taken from the reload": (1, 0)})

    def test_every_condition_of_the_proof_can_fail(self):
        def reload(side, k, **values):
            getattr(self, side)["log"]["reloads"][k].update(values)
        hit = {"address": accept.TIMER_RELOAD, "same": False, "takeable": False}
        unproven = "every vendor tick without a partner proven by our earlier reload"
        late, overrun = "no paired tick", "our next reload precedes the expiry, the vendor's follows the tick"
        for change, expected in (
                (lambda: reload("ours", 3, t=495), [overrun]),
                (lambda: reload("vendor", 3, t=509), [overrun]),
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

    def test_the_state_is_taken_after_the_tick(self):
        self.ours["log"]["states"][2] = (475, (2, 1, 100))
        self.assertEqual(len(self.failed()), 2)
        self.setUp()
        for run, t in ((self.ours, 470), (self.vendor, 500)):
            run["log"]["states"][2] = (t, self.ONE)
            run["log"]["states"].append((t + 150, self.ONE if run is self.ours else self.TWO))
        self.assertEqual(accept.state_after(self.vendor["log"], 510), (3, self.TWO))
        self.vendor["log"]["states"][2] = (500, self.TWO)
        self.assertEqual(len(self.failed()), 2)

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

    def test_the_state_without_the_tick_comes_from_a_reload_with_our_number_of_ticks(self):
        self.vendor["log"]["reloads"][1]["ticks"] = 2
        self.assertEqual(len(self.failed()), 2)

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

    def gate(self, *on, arm=None):
        from unittest import mock
        corner, scenario = "word N=1 b=0 p=0", ("idle", (), 1, False)
        for run in (self.ours, self.vendor):
            run.update(findings=[], misses=0, poll_counts={}, lost=[], lost_all=[], lost_ps=[])
            run["log"].update(entries=[], arrivals=[], chain_cycles=6, return_cycles=16)
        pair, judged, against = (self.ours, self.vendor, arm), accept.frames_rows, []

        def rows(ours, vendor, ws):
            against.append(len(vendor["events"]["exception 17"]))
            return judged(ours, vendor, ws)
        patches = [mock.patch.object(accept, switch, True) for switch in on] + [
            mock.patch.object(accept, "gate_pairs", lambda *a: [(scenario, corner, accept.CORNERS[corner], pair)]),
            mock.patch.object(accept, "insn_items", lambda *a: {}),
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
        self.assertEqual(failed(self.behind_return(130, 25), vendor), ["longest", "total"])
        late = self.behind_return(130)
        late["events_all"]["exception 20"] = [157]
        self.assertEqual(failed(late, vendor), ["no"])
        twice = self.behind_return(130)
        twice["log"]["returns"] *= 2
        self.assertEqual(failed(twice, vendor), ["total", "returns", "blocked"])
        blocked = self.behind_return(130)
        blocked["rom_frames_all"] = [{"blocked": {"cycles": 1, "longest": 0}}]
        self.assertEqual(failed(blocked, vendor), ["blocked"])

    def test_the_return_class_takes_the_entry_out_of_rom_only_when_it_gates(self):
        from unittest import mock
        run = self.behind_return(130)
        self.assertEqual(accept.frames_rows(run, run, 0.0)["exception 20"]["rom"]["n"], 1)
        with mock.patch.object(accept, "GATE_RETURN_CLASS", True):
            row = accept.frames_rows(run, run, 0.0)["exception 20"]
        self.assertEqual((row["rom"]["n"], row["return"]["n"]), (0, 1))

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


class ReturnVariants(unittest.TestCase):
    def run_of(self, t, prio=0x40):
        return {"log": {"arrivals": [(t, accept.IRQ4_LINE, prio)],
                        "handlers": [{"end": 150, "last": 20, "prio": 0xC0}, {"end": 200, "last": 8, "prio": 0x80}]}}

    def test_only_a_higher_priority_inside_the_returning_instruction_counts(self):
        hits = [t for t in range(180, 210) if accept.arrivals_in_returns(self.run_of(t)["log"])]
        self.assertEqual((hits[0], hits[-1], len(hits)), (192, 200, 9))
        self.assertEqual(accept.arrivals_in_returns(self.run_of(195, 0x80)["log"]), [])

    def test_a_variant_runs_where_either_image_has_such_an_arrival(self):
        from unittest import mock
        hit, clean = self.run_of(195), self.run_of(185)
        self.assertEqual(accept.return_corners("word N=0", (hit, clean, None)), [])
        with mock.patch.object(accept, "RETURN_VARIANTS", {"preempt": {"return_arrival": "preempt"}}):
            self.assertEqual(accept.return_corners("word N=0", (clean, clean, None)), [])
            for pair in ((hit, clean, None), (clean, hit, None), (clean, clean, (clean, hit))):
                self.assertEqual(accept.return_corners("word N=0", pair), ["word N=0 return=preempt"])
            self.assertEqual(accept.corner_options("word N=0 return=preempt"),
                             dict(accept.CORNERS["word N=0"], return_arrival="preempt"))
        self.assertEqual(accept.corner_options("word N=0"), accept.CORNERS["word N=0"])


class AsynchronousSlopes(unittest.TestCase):
    def run_of(self, mark, kind="exception 19", sleep=20):
        return dict(frames({}, [], wfi_keys=[(0, 0, 0, 0), (0, 0, 1, 0)],
                           counts={kind: [(mark,) + (0,) * 4], "wfi": [(5, 0, 0, 0, 0), (sleep, 0, 0, 0, 0)]}),
                    sleeps={kind: [1], "wfi": [0, 1]}, log={"reloads": []})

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

    def test_the_timer_reload_counts_in_the_report_and_not_in_the_gate(self):
        def run(fetches):
            return dict(self.run_of(10), log={"reloads": [{"counts": (fetches,) + (0,) * 4, "sleeps": 1}]})
        self.assertFalse(accept.async_slope_rows(run(13), run(12))["pass"])
        self.assertEqual({row["excess"] for row in accept.slope_rows(run(13), run(12), True).values()}, {0})

    def test_an_excess_at_a_mark_of_the_thread_fails(self):
        row = accept.async_slope_rows(self.run_of(11, "publish"), self.run_of(10, "publish"))
        self.assertEqual((row["pass"], row["marks_over"]), (False, {}))


class RecordedSources(unittest.TestCase):
    def test_the_cost_and_span_of_a_handler_leave_out_the_one_nested_in_it(self):
        from types import SimpleNamespace
        chip = SimpleNamespace(t=0, insn_t0=0, cycle_ps=1, flash_read_ps=0, fetch_model=True, active=[],
                               fetch_counts=dict.fromkeys(accept.COUNT_KEYS, 0), irq_prio=[0] * 32,
                               mu=SimpleNamespace(reg_read=lambda reg: accept.ROM_CODE),
                               config=SimpleNamespace(exc_entry_cycles=16, exc_return_cycles=16, tail_chain_cycles=6))
        chip.irq_prio[1], chip.irq_prio[3], chip.irq_prio[4] = 0, 0x80, 0x40
        log = accept.SourceLog.__new__(accept.SourceLog)
        log.__dict__.update(chip=chip, pc=0, reloads=[], ticks=[], entries=[], returns=[], handlers=[], open=[],
                            last=(0,) * 5, expiry=None, events=SimpleNamespace(interrupted=lambda data: "rom"))

        def at(t, fetches, event, insn=None, **data):
            chip.t, chip.insn_t0 = t, t if insn is None else insn
            chip.fetch_counts["fetches"] = fetches
            if event == "exception":
                chip.fetch_counts["vectors"] += 1
            log.on_event(event, t, data)
        at(100, 10, "exception", exc=19)
        at(150, 13, "exception", exc=20, tail_chain=False)
        at(200, 20, "exception_return", insn=176, exc=20)
        at(250, 24, "exception", insn=240, exc=20, tail_chain=True)
        at(300, 30, "exception_return", insn=280, exc=20)
        outer, nested, chained = log.handlers
        self.assertEqual([handler["cost"] for handler in log.handlers],
                         [(7, 0, 1, 0, 0), (7, 0, 1, 0, 0), (6, 0, 1, 0, 0)])
        self.assertEqual([(handler["begin"], handler["end"], handler["last"]) for handler in log.handlers],
                         [(84, 244, 4), (134, 184, 8), (244, 284, 4)])
        self.assertEqual([handler["blocks"] for handler in log.handlers], [False, True, True])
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

        with tempfile.TemporaryDirectory() as tmp:
            summary, _ = support.build.build("vendor", tmp)
            publish = accept.map_symbols(Path(tmp) / "app.map")["publish"]
            with mock.patch.object(accept, "FrameEvents", Injected):
                run = accept.frames_run(summary["image"], publish, ("idle", (), 320, False), {}, accept.BASE_CORNER, 2)
        self.assertEqual(set(injected), {False, True})
        self.assertGreater(len(run["wfi_keys"]), 20)
        keys = [run["wfi_keys"][sleep] for sleep in injected.values()]
        self.assertEqual(run["lost_all"], [(key[0],) + key[-2:] for key in keys])
        self.assertEqual([key[-2] >= accept.ROM_CODE for key in keys], list(injected))
        clean = dict(run, lost=[], lost_all=[], lost_ps=[])
        self.assertTrue(accept.frames_rows(run, clean, 0.0)["wfi"]["lost_over"])
        self.assertFalse(accept.frames_rows(clean, run, 0.0)["wfi"]["lost_over"])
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
        self.assertEqual({(handler["exc"], handler["blocks"]) for handler in log["handlers"]},
                         {(17, True), (19, False)})


if __name__ == "__main__":
    unittest.main()
