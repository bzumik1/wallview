import copy
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest import mock

import support
from test_accept import has_rom

import accept
import mainscan

FIRST, SECOND, TICK = (19, (1, 1), 1), (19, (1, 2), 1), (17, (1, 0, 1), 1)
BYTE = (20, (1, 5), 1)
PASS = (18, 9, 9, 0, 0)
WORK = "no more work, duration or ROM code outside the loop than the vendor's"
RETURNED = "every call of ours that began before the end of the run returned"
LATE = "no call, conversion or callback later than the vendor's"
MATCHED = "every sleep is matched to one interrupt of the other image"
WHOLE = ("the ROM loop differs by whole passes, conversions, callbacks and, without host traffic, interrupts are "
         "equal")


def sleep(t, done, by, end, entered, wfi, again):
    return {"t": t, "call": 0, "done": done, "entered": entered, "rows": done, "wfi": wfi, "by": by, "end": end,
            "pass_ps": 31 if again else 20, "resumed": end + 50, "sums": PASS if again else (15, 8, 8, 0, 0), "again": again}


def hit(t, done, asleep, entered, calls=1, inside=True):
    return {"t": t, "calls": calls, "inside": inside, "done": done, "asleep": asleep, "entered": entered}


def image(sleeps, hits, passes, flash=100, wfi=697):
    call = {"t0": 0, "t1": 1000, "insns": {"loop": 33 + 18 * passes, "rom": 10, "flash": 50},
            "ps": {"loop": 43 + 31 * passes, "rom": 10, "flash": flash}, "wfi": wfi, "handlers": 100, "residual": 0,
            "taken": Counter({19: 2, 17: 1}), "ends": [400, 900], "starts": [50, 410], "cb": [450, 950],
            "returns": [480, 980]}
    thread = {"insns": 100 + 18 * passes, "wait": 50 + 9 * passes, "w1": 50 + 9 * passes, "tail": 0, "w3": 0, "max": 3}
    frames = [{"regions": {"rom thread": dict(thread)}} for _ in range(2)]
    return {"main_scan": {"calls": [call], "sleeps": sleeps, "hits": hits, "open": None}, "cycle_ps": 1, "end_ps": 1000,
            "lost": [], "lost_ps": [], "events_all": {"frame_start": [0, 1100]}, "rom_frames": frames,
            "rom_frames_all": frames, "log": {"ticks": [], "handlers": [], "read_cycles": 2}}


def ours():
    return image([sleep(100, 0, TICK, 200, 90, 4, True), sleep(240, 0, FIRST, 400, 90, 5, False),
                  sleep(500, 1, SECOND, 900, 490, 6, False)],
                 {TICK: hit(200, 0, True, 90), FIRST: hit(400, 0, True, 90), SECOND: hit(900, 1, True, 490)}, 3)


def vendor():
    return image([sleep(250, 0, FIRST, 400, 230, 4, False), sleep(500, 1, SECOND, 900, 490, 5, False)],
                 {TICK: hit(200, 0, False, None), FIRST: hit(400, 0, True, 230), SECOND: hit(900, 1, True, 490)}, 2,
                 flash=200, wfi=600)


class TimerWakeUps(unittest.TestCase):
    def failed(self, mine=None, theirs=None, host=False, pairs=[(5, 4), (6, 5)]):
        row = mainscan.scan_rows(mine or ours(), theirs or vendor(), host, pairs)
        return sorted(name for name, ok in row["conditions"].items() if not ok)

    def test_a_tick_in_our_sleep_while_the_vendor_still_works_is_one_proven_pass(self):
        for host in (False, True):
            row = mainscan.scan_rows(ours(), vendor(), host, [(5, 4), (6, 5)])
            self.assertTrue(row["pass"], row)
            self.assertEqual(row["sleeps"], {"ours": {"extra": 1, "same": 2}, "vendor": {"same": 2}})
        self.assertEqual(mainscan.settled_wfi(ours(), vendor(), [(5, 4), (6, 5)]), [{4, 5, 6}, {4, 5}])

    def test_the_pass_is_not_proven_when_a_condition_of_the_arrival_fails(self):
        for where in (hit(200, 1, False, None), hit(200, 0, False, 80), hit(200, 0, False, None, calls=2),
                      hit(200, None, False, None, inside=False)):
            theirs = vendor()
            theirs["main_scan"]["hits"][TICK] = where
            self.assertEqual(self.failed(theirs=theirs, host=True), [MATCHED], where)
            self.assertEqual(self.failed(theirs=theirs), sorted([MATCHED, WHOLE]), where)
        theirs = vendor()
        del theirs["main_scan"]["hits"][TICK]
        self.assertEqual(self.failed(theirs=theirs, host=True), [MATCHED])

    def test_a_sleep_a_conversion_ends_is_never_an_extra_pass(self):
        theirs = vendor()
        theirs["main_scan"]["hits"][FIRST]["asleep"] = False
        del theirs["main_scan"]["sleeps"][0]
        theirs["main_scan"]["calls"][0]["insns"]["loop"] -= 18
        self.assertEqual(self.failed(theirs=theirs, host=True, pairs=()), [MATCHED])
        self.assertEqual(mainscan.verdicts(ours(), theirs)[0], ["extra", "unproven", "same"])

    def test_the_interrupt_that_ended_a_sleep_pairs_before_the_key(self):
        mine, theirs = vendor(), ours()
        mine["main_scan"]["hits"][TICK] = hit(200, 0, False, 90)
        sides = mainscan.verdicts(mine, theirs, [(4, 4), (5, 6)])
        self.assertEqual(sides, [["same", "same"], ["extra", "same", "same"]])

    def test_a_sleep_of_the_vendor_is_explained_only_when_we_are_not_behind(self):
        for where, proven in ((hit(200, 1, False, None), True), (hit(200, 0, False, 90), True),
                              (hit(200, None, False, None, inside=False), True), (hit(200, 0, False, None), False),
                              (hit(200, 0, False, 120), False)):
            mine, theirs = vendor(), ours()
            mine["main_scan"]["hits"][TICK] = where
            theirs["main_scan"]["hits"][TICK]["entered"] = 110
            kinds = mainscan.verdicts(mine, theirs)[1]
            self.assertEqual(kinds[0], "extra" if proven else "unproven", where)

    def test_the_same_tick_in_two_sleeps_is_one_to_one_only_with_ours_ahead(self):
        mine, theirs = ours(), ours()
        mine["main_scan"]["hits"][TICK] = hit(600, 1, True, 490)
        self.assertEqual([side[0] for side in mainscan.verdicts(mine, theirs)], ["moved", "moved"])
        self.assertEqual([side[0] for side in mainscan.verdicts(theirs, mine)], ["unproven", "unproven"])
        for run in (mine, theirs):
            run["main_scan"]["hits"][BYTE] = run["main_scan"]["hits"].pop(TICK)
            run["main_scan"]["sleeps"][0]["by"] = BYTE
        self.assertEqual([side[0] for side in mainscan.verdicts(theirs, mine)], ["unproven", "unproven"])

    def test_a_call_the_end_of_the_run_cuts_off_fails_until_it_returns(self):
        mine = ours()
        mine["main_scan"]["open"] = 1000
        self.assertEqual(self.failed(mine, host=True), [RETURNED])
        mine["main_scan"]["open"] = 1001
        self.assertEqual(self.failed(mine, host=True), [])

    def test_the_call_that_runs_over_the_end_is_judged_to_its_return(self):
        mine, theirs = ours(), vendor()
        for run in (mine, theirs):
            run["end_ps"] = 80
        self.assertEqual(self.failed(mine, theirs), [])
        mine["main_scan"]["calls"][0]["cb"][1] += 1
        self.assertEqual(self.failed(mine, theirs), [LATE])
        theirs["main_scan"]["hits"][TICK] = hit(200, 0, False, 80)
        self.assertIn(MATCHED, self.failed(ours(), theirs, host=True))

    def test_a_lost_wake_up_after_the_end_counts_inside_a_call_that_began_before_it(self):
        calls = [{"t0": 0, "t1": 100}, {"t0": 200, "t1": 500}, {"t0": 600, "t1": None}]
        for end, inside, outside in ((300, (0, 300, 301, 500), (501, 700)), (150, (150,), (151, 200, 300)),
                                     (600, (600, 900), ())):
            self.assertEqual([mainscan.within(calls, end, t) for t in inside + outside],
                             [True] * len(inside) + [False] * len(outside), end)

    def test_every_condition_of_the_call_can_fail(self):
        def change(path, value):
            def apply(run):
                target = run["main_scan"]["calls"][0]
                for key in path[:-1]:
                    target = target[key]
                target[path[-1]] = value
            return apply
        for what, host, apply in (
                (LATE, True, change(("ends", 0), 401)), (LATE, True, change(("starts", 1), 411)),
                (LATE, True, change(("cb", 1), 951)), (LATE, True, change(("returns", 0), 481)),
                (LATE, True, change(("t0",), 1)), (WORK, True, change(("insns", "rom"), 11)),
                (WORK, True, change(("ps", "flash"), 201)), (WORK, False, change(("handlers",), 201)),
                (WORK, False, change(("starts", 0), 49)), (WORK, False, change(("wfi",), 599)),
                (WHOLE, True, change(("insns", "loop"), 33 + 18 * 3 + 1)), (WHOLE, False, change(("taken", 17), 2)),
                (WHOLE, True, change(("ends",), [400])),
                ("the cycles of every call add up", True, change(("residual",), 1))):
            mine = ours()
            apply(mine)
            self.assertIn(what, self.failed(mine, host=host), (what, host))

    def test_a_lost_wake_up_excuses_its_callback_to_the_length_of_its_sleep_with_host_traffic(self):
        mine = ours()
        mine["lost"], mine["lost_ps"] = [(1, mainscan.LOOP_WFI, 0)], [240]
        returns = mine["main_scan"]["calls"][0]["returns"]
        returns[0] = 480 + 210
        self.assertEqual(self.failed(mine, host=True), [LATE])
        with mock.patch.object(mainscan, "LOST_JUDGED_BY_SWEEP", True):
            self.assertEqual(self.failed(mine, host=True), [])
            self.assertEqual(self.failed(mine), sorted([LATE, "no lost wake-up without host traffic"]))
            returns[0] += 1
            self.assertEqual(self.failed(mine, host=True), [LATE])
            returns[:] = [480, 981]
            self.assertEqual(self.failed(mine, host=True), [LATE])

    def test_the_vendors_own_lost_wait_leaves_the_allowance(self):
        mine, theirs = ours(), vendor()
        mine["lost_ps"], theirs["lost_ps"] = [240], [250]
        mine["main_scan"]["calls"][0]["returns"][0] = 480 + 10
        with mock.patch.object(mainscan, "LOST_JUDGED_BY_SWEEP", True):
            self.assertEqual(self.failed(mine, theirs, host=True), [])
            mine["main_scan"]["calls"][0]["returns"][0] += 1
            self.assertEqual(self.failed(mine, theirs, host=True), [LATE])

    def test_one_tick_more_of_the_vendor_in_a_call_is_no_margin(self):
        mine, theirs = vendor(), vendor()
        call = theirs["main_scan"]["calls"][0]
        call["taken"][17], call["handlers"] = 2, 160
        for spans, read, limit in ((), 0, 260), ((58,), 2, 200), ((40, 58), 2, 200):
            theirs["log"].update(read_cycles=read, handlers=[
                {"exc": exc, "begin": 10, "resumed": 10 + span, "to": "rom"} for span in spans for exc in (17, 19)])
            for flash, failed in ((limit, []), (limit + 1, [WORK])):
                mine["main_scan"]["calls"][0]["ps"]["flash"] = flash
                self.assertEqual(self.failed(mine, theirs, host=True, pairs=()), failed, (spans, flash))

    def test_a_call_the_vendor_began_before_the_end_and_we_after_it_fails(self):
        partner = "every call has its partner"
        mine, theirs = ours(), vendor()
        for run in (mine, theirs):
            run["main_scan"]["calls"].append(dict(run["main_scan"]["calls"][0], t0=2001, t1=2500))
            run["end_ps"] = 2000
        self.assertEqual(self.failed(mine, theirs), [])
        theirs["main_scan"]["calls"][1]["t0"] = 2000
        for host in (False, True):
            self.assertEqual(self.failed(mine, theirs, host=host), [partner])
        del theirs["main_scan"]["calls"][1]
        theirs["main_scan"]["open"] = 2000
        self.assertEqual(self.failed(mine, theirs), [partner])

    def test_a_lost_sleep_of_ours_is_settled_only_by_the_sweep(self):
        mine, theirs = ours(), vendor()
        mine["lost_ps"] = theirs["lost_ps"] = [100, 250]
        self.assertEqual([side[0] for side in mainscan.verdicts(mine, theirs)], ["lost", "same"])
        sides = mainscan.verdicts(mine, theirs, [(6, 5)])
        for judged in (False, True):
            with mock.patch.object(mainscan, "LOST_JUDGED_BY_SWEEP", judged):
                self.assertEqual(mainscan.settled_wfi(mine, theirs, [(6, 5)]), [{4, 5, 6} if judged else {5, 6}, {4, 5}])
                self.assertEqual(mainscan.without_passes(mine, sides[0]) is mine, not judged)

    def test_a_pass_of_another_length_fails(self):
        mine = ours()
        mine["main_scan"]["sleeps"][0]["pass_ps"] = 32
        self.assertEqual(self.failed(mine), ["every pass that sleeps again costs the same"])

    def test_the_rom_sums_lose_exactly_the_proven_passes(self):
        mine, theirs = ours(), vendor()
        sides = mainscan.verdicts(mine, theirs, [(5, 4), (6, 5)])
        frames = mainscan.without_passes(mine, sides[0])["rom_frames"]
        self.assertEqual([frame["regions"]["rom thread"]["insns"] for frame in frames], [154, 136])
        self.assertEqual(frames[1]["regions"]["rom thread"], theirs["rom_frames_all"][1]["regions"]["rom thread"])
        theirs["main_scan"]["hits"][TICK]["done"] = 1
        self.assertIs(mainscan.without_passes(mine, mainscan.verdicts(mine, theirs)[0]), mine)

    def test_the_frames_check_takes_only_proven_sleeps_out_of_the_unpaired(self):
        mine, theirs = ours(), vendor()
        for run in (mine, theirs):
            sleeps = run["main_scan"]["sleeps"]
            for at, entry in enumerate(sleeps):
                entry["wfi"] = at
            run.update(events={"wfi": [entry["t"] for entry in sleeps]}, events_all={
                "frame_start": [0, 1100], "wfi": [entry["t"] for entry in sleeps]}, wfi_keys=[
                (1, int(entry["end"] > 200), entry["done"], 0, mainscan.LOOP_WFI, entry["done"]) for entry in sleeps])
        for where, left in ((None, 0), (80, 1)):
            theirs["main_scan"]["hits"][TICK]["entered"] = where
            row, a, b = accept.scanned(mine, theirs, False)
            self.assertEqual(row["pass"], not left)
            self.assertEqual(len(accept.wfi_pairs(a, b, 0)[1]["unpaired_ours"]), left)


@unittest.skipUnless(has_rom(), "the ROM dump is not in TOUCHFW_LOCAL")
@support.needs_clang
class RecordedScan(unittest.TestCase):
    def test_a_run_goes_on_until_the_cut_call_and_its_partner_returned(self):
        with tempfile.TemporaryDirectory() as tmp:
            summary, _ = support.build.build("vendor", tmp)
            publish = accept.map_symbols(Path(tmp) / "app.map")["publish"]

            def run(duration, extra, table, **options):
                scenario = "touch", accept.FIRST_FRAMES_FINGER, duration, False
                return accept.frames_run(summary["image"], publish, scenario, table, "word N=1 b=0 p=0", extra,
                                         **options)
            whole = run(380, 2, {})["main_scan"]
            call = next(call for call in whole["calls"][4:] if call["t1"] - call["t0"] > 6 * accept.MS_PS)
            end = call["t0"] // accept.MS_PS + 2
            judged = [known for known in whole["calls"] if known["t0"] <= call["t0"]]
            table = {}
            vendor = run(end, 1, table)
            self.assertEqual((vendor["main_scan"]["calls"], vendor["main_scan"]["open"]), (judged, None))
            self.assertLess(vendor["horizon_ps"], call["t1"])
            mine = run(end, 1, table, partners=vendor["main_scan"]["calls"])
            self.assertEqual(mine["main_scan"]["calls"], judged)
            self.assertEqual(mine["misses"], 0)
            self.assertTrue(mainscan.scan_rows(mine, vendor, False)["pass"])
            later = [dict(known, t1=known["t1"] + 3 * accept.MS_PS) for known in judged]
            longer = run(end, 1, table, partners=later)
            self.assertGreaterEqual(longer["events_all"]["wfi"][-1], later[-1]["t1"] - accept.MS_PS)
            with mock.patch.object(accept, "SCAN_RETURN_LIMIT_MS", 0):
                cut = run(end, 1, table, partners=vendor["main_scan"]["calls"])
            self.assertEqual(cut["main_scan"]["open"], call["t0"])
            self.assertFalse(mainscan.scan_rows(cut, vendor, False)["conditions"][RETURNED])

    def test_the_cycles_of_our_image_add_up_and_the_loop_is_the_pinned_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            summary, _ = support.build.build("vendor", tmp)
            publish = accept.map_symbols(Path(tmp) / "app.map")["publish"]
            run = accept.frames_run(summary["image"], publish, ("three", accept.WAIT_THREE_FINGERS, 380, True), {},
                                    "word N=2 b=1 p=0", 2)
        scan = run["main_scan"]
        self.assertGreater(len(scan["calls"]), 4)
        self.assertTrue(all(abs(call["residual"]) < run["cycle_ps"] / 2 for call in scan["calls"]))
        self.assertEqual({sums[0] for (sums, _), _ in mainscan.pass_cost(run)}, {mainscan.PASS_INSNS})
        self.assertEqual({key[-2] for key in run["wfi_keys"] if key[-2]}, {mainscan.LOOP_WFI})
        self.assertEqual(len([key for key in run["wfi_keys"] if key[-2]]), len(scan["sleeps"]))
        self.assertTrue({sleep["by"][0] for sleep in scan["sleeps"] if sleep["by"]} >= {17, 19, 20})
        row = accept.scanned(run, copy.copy(run), True)[0]
        self.assertTrue(row["pass"], row)


if __name__ == "__main__":
    unittest.main()
