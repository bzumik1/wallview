import copy
import json
import shutil
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path

import support
from test_accept import has_rom

import hostsweep
import mainscan

PAIR = {"n": 2, "cycles": [200, 110], "active": [150, 80]}


def lost(conversion=1, frame=0, by=mainscan.BYTE, left=5, slept=900, last_row=False, carried=False, entry=1900):
    row = {"frame": frame, "conversion": conversion, "by": by, "last_row": last_row, "slept": slept, "cb_entry": entry,
           "cb_return": entry + 1200, "carried": carried}
    return {**row, "left": left, "transfer": 31} if by == mainscan.BYTE else row


def record(host, rows=(), **changes):
    kind = {"n": 3, "entry": 54, "body": 300, "return": 48, "longest": 140, "longest_entry": 18, "wait": 6,
            "longest_wait": 3,
            "refetched": 0, "again": 0, "exposure": 4, "to": {"rom": 3}}
    mark = {"n": 2, "at": [5000, 2600], "in_frame": [400, 210]}
    out = {"host": host, "whole": True, "from": 0, "to": 9000, "frames": PAIR, "publish": mark, "int_low": mark,
           "calls": {"main_scan": PAIR, "noise_listen": PAIR}, "exceptions": {"20": kind}, "chains": {}, "nested": {},
           "exception_cycles": 402, "conversions": 26, "overlapped": 4, "transfers": 2, "lost": list(rows),
           "lost_elsewhere": [], "fetch": {"fetches": 10}, "blocked": [5, 2], "instructions": {"rom thread": 7},
           "by_frame": {"start": [0, 4500, 9000], "publish": [[190], [210]], "int_low": [[200], [215]]},
           "flash_and_handlers": [60, 35], "return_hits": {"stall": 0, "pop": 0}, "open_stalls": 0,
           "findings": 0, "misses": 0, "cpu_s": 1}
    return copy.deepcopy({**out, **changes})


def failed(ours, vendor, host=True):
    result = hostsweep.judge(ours, vendor, host)
    return sorted(name for name, ok in result["conditions"].items() if not ok)


class Judging(unittest.TestCase):
    def test_equal_sweeps_pass(self):
        side = [record(0), record(1, [lost()]), record(2, [lost()]), record(3)]
        self.assertEqual(failed(side, side), [])
        self.assertEqual(hostsweep.summary(side)["widest_window"], 2)

    def test_the_place_of_a_window_is_free_and_its_width_is_not(self):
        ours = [record(0, [lost()]), record(1), record(2), record(3)]
        vendor = [record(0), record(1), record(2), record(3, [lost()])]
        self.assertEqual(failed(ours, vendor), [])
        ours = [record(0, [lost()]), record(1, [lost()]), record(2), record(3)]
        vendor = [record(0), record(1, [lost(), lost(7)]), record(2), record(3, [lost()])]
        self.assertEqual(failed(ours, vendor), ["no wider collision window"])

    def test_a_lead_at_the_start_of_the_window_hides_no_later_mark_in_a_frame(self):
        late = {"start": [0, 4500, 9000], "publish": [[190], [211]], "int_low": [[200], [215]]}
        result = hostsweep.judge([record(0, **{"from": -7000}, by_frame=late)], [record(0)])
        self.assertEqual(result["later_marks"], ["publish 1 0 in frame"])

    def test_a_sweep_with_holes_fails(self):
        side = [record(0), record(2)]
        wanted = {hostsweep.point_key({"host": host}) for host in range(3)}
        result = hostsweep.judge(side, side, True, wanted)
        self.assertFalse(result["conditions"]["every point that was asked for is there"])

    def test_every_edge_needs_a_hit_of_its_own_in_the_last_row(self):
        points = [{"host": 1, "edges": ["report last event, last row", "report last event, middle row"]},
                  {"host": 2, "edges": ["acknowledge last event, last row"]}]
        hit = [record(1, [lost(last_row=True)]), record(2, [lost(last_row=True)])]
        half = [record(1, [lost(last_row=True)]), record(2, [lost()])]
        self.assertEqual(hostsweep.unreached(points, hit, hit), [])
        self.assertEqual(hostsweep.unreached(points, hit, half), ["acknowledge last event, last row"])

    def test_a_window_is_measured_only_with_both_neighbours_of_a_hit(self):
        def coarse(hosts, **changes):
            return hostsweep.clusters([record(host, [lost()] if host == 5 else [], **changes) for host in hosts])[1]
        self.assertEqual([coarse(hosts) for hosts in ((4, 5, 6), (3, 4, 5, 7), (3, 4, 5), (3, 5))], [0, 1, 0, 1])
        self.assertEqual(coarse((3, 4, 5, 7), edges={}), 0)

    def test_a_hit_of_the_model_asks_for_the_other_variant_once(self):
        a = hostsweep.summary([record(0)])
        b = hostsweep.summary([record(0, return_hits={"stall": 0, "pop": 13}, open_stalls=2)])
        self.assertEqual(hostsweep.variants(a, a, {"corner": "c", "early": False}), [])
        self.assertEqual(hostsweep.variants(a, b, {"corner": "c", "early": False}), ["c return=tail_chain", "--early"])
        self.assertEqual(hostsweep.variants(a, b, {"corner": "c return=tail_chain", "early": True}), [])

    def test_one_worse_number_fails_its_own_condition(self):
        base = [record(0), record(1, [lost()])]
        for what, ours in (
                ("no more points with a lost wake-up", [record(0, [lost()]), record(1, [])]),
                ("cb_row entry after a lost conversion no later (sum, max)",
                 [record(0), record(1, [lost(entry=1901)])]),
                ("a lost sleep inside a pass that a byte ends delays nothing after its row",
                 [record(0), record(1, [lost(carried=True)])]),
                ("lost sleeps in the last row of a pass: no more, no longer",
                 [record(0), record(1, [lost(last_row=True)])]),
                ("lost sleeps ended by a tick: no more, no longer", [record(0), record(1, [lost(by=mainscan.TICK)])]),
                ("lost sleeps ended by a last byte: no more, no longer", [record(0), record(1, [lost(left=0)])]),
                ("no lost wake-up in our flash loops", [record(0, lost_elsewhere=[[0, 0, 3]]), base[1]]),
                ("no lost wake-up in another ROM loop where the vendor has none",
                 [record(0, lost_elsewhere=[[0, 0xC000, 3]]), base[1]]),
                ("main_scan: active cycles no more (mean, max)",
                 [record(0, calls={"main_scan": {**PAIR, "active": [150, 81]}, "noise_listen": PAIR}), base[1]]),
                ("frame start, publish and INT edge of every frame no later (mean, max)",
                 [record(0, by_frame={**base[0]["by_frame"], "publish": [[191], [210]]}), base[1]]),
                ("every window holds the same frames, calls, reports and ticks",
                 [record(0, calls={"main_scan": {**PAIR, "n": 5}, "noise_listen": PAIR}), base[1]]),
                ("no panel data missed and no finding of the simulator", [record(0, misses=1), base[1]]),
                ("no panel data missed and no finding of the simulator", [record(0, findings=1), base[1]]),
                ("every collision window is measured in steps of one cycle", [record(0), record(5, [lost()])])):
            vendor = [record(0, [lost()]), base[1]] if what.startswith("no more points") else base
            if what.startswith("no more points"):
                ours, vendor = vendor, base
            self.assertIn(what, failed(ours, vendor), what)

    def test_a_missing_point_or_a_short_window_fails(self):
        both = "both images ran the same points and every window is whole"
        self.assertIn(both, failed([record(0)], [record(0), record(1)]))
        self.assertIn(both, failed([], []))
        self.assertIn(both, failed([record(0), {"host": 1, "whole": False, "frame_starts": 3, "cpu_s": 1}],
                                   [record(0), record(1)]))

    def test_without_host_traffic_nothing_may_be_lost(self):
        side = [record(0, [lost(by=mainscan.TICK)])]
        self.assertEqual(failed(side, side, host=False), ["no lost wake-up without host traffic"])

    def test_a_moved_tick_is_judged_point_by_point(self):
        call = {"starts": [101, 120], "ends": [110, 130], "cb": [112, 132], "returns": [115, 135], "from": 100,
                "to": 140}

        def side(rows=(), offset=-5, **changes):
            return [record(0, rows, frame=1, row=1, offset=offset, **{"call": call, **changes}),
                    record(0, frame=1, row=1, offset=offset + 1, call=call)]
        self.assertEqual(failed(side(), side()), [])
        self.assertEqual(failed(side([lost(7)]), side()), ["no wider collision window"])
        ahead = {what: value - 90 if isinstance(value, int) else [t - 90 for t in value]
                 for what, value in call.items()}
        for what, changes in (
                ("no conversion, callback or return later in its call", {"call": {**ahead, "cb": [22, 43]}}),
                ("exception 20 blocked no more, no longer", {"blocked": [6, 2]}),
                ("no more flash and handler cycles", {"flash_and_handlers": [61, 35]}),
                ("no lost wake-up in the row of the tick that the vendor has not", {"rows": [lost(1)]})):
            self.assertIn(f"moved tick, every step: {what}", failed(side(**changes), side()), what)
        both = [side([lost(1)])[0], side()[1]], [side()[0], record(0, [lost(1)], frame=1, row=1, offset=-4, call=call)]
        self.assertEqual(failed(*both), [f"moved tick, every step: no lost wake-up in the row of the tick that the "
                                         f"vendor has not"])


class ExceptionRows(unittest.TestCase):
    @staticmethod
    def handler(begin, exposure):
        return {"exc": 19, "begin": begin, "end": begin + 300, "resumed": begin + 340, "entry": 3, "arrival": None,
                "refetched": 0, "again": False, "exposure": exposure, "to": "rom", "behind": None, "outer": None}

    def rows(self, *exposures):
        run = {"cycle_ps": 10, "log": {"handlers": [self.handler(1000 * k, e) for k, e in enumerate(exposures)]}}
        return hostsweep.exception_rows(run, 0, 10 ** 6)["exceptions"]["19"]

    def test_the_exposures_of_the_word_model_are_summed(self):
        self.assertEqual(self.rows(2, 3)["exposure"], 5)

    def test_a_model_without_an_exposure_gives_none_and_the_summary_leaves_it_out(self):
        row = self.rows(None, None)
        self.assertIsNone(row["exposure"])
        self.assertEqual(row["n"], 2)
        self.assertIsNone(self.rows(2, None)["exposure"])
        kind = {key: value for key, value in record(0)["exceptions"]["20"].items()}
        kind["exposure"] = None
        totals = hostsweep.summary([record(0, exceptions={"20": kind}), record(1, exceptions={"20": kind})])
        self.assertNotIn("exposure", totals["exceptions"]["20"])
        self.assertEqual(totals["exceptions"]["20"]["n"], 6)


class Points(unittest.TestCase):
    CALL = {"from": 1000, "to": 5000, "starts": [1000, 1200, 1400, 1600, 1900, 2100, 2300],
            "ends": [1190, 1390, 1590, 1790, 2090, 2290, 2490], "cb": [1200, 1400, 1600, 1800, 2100, 2300, 2500],
            "returns": [1250, 1450, 1650, 1850, 2150, 2350, 2550]}
    REF = {"host": 70000, "geometry": {"calls": [CALL, CALL], "transfers": [[900, 1300, 31], [1330, 1400, 4]],
                                       "ticks": [], "tick_handler": 60, "byte_handler": 100}}

    def test_the_rows(self):
        self.assertEqual(hostsweep.conversions_of(self.CALL), {"last": 3, "middle": 2})

    def test_the_edges_are_aimed_with_probes_because_the_conversion_moves_with_the_host(self):
        names = hostsweep.edge_targets(self.REF)
        self.assertEqual(len(names), 8)
        self.assertEqual(names["report last event, last row"], {"transfer": 0, "side": 1, "row": 3, "host": 70490})

        def probe(host):
            late = host - 70000 - 900
            return {"host": host, "whole": True, "edges": {"transfers": [[900 + late, 1300 + late], [1330 + late,
                    1400 + late]], "ends": self.CALL["ends"]}}
        probes = [probe(point["host"]) for point in hostsweep.probe_points(self.REF)]
        spans = hostsweep.edge_spans(self.REF, probes, 100)
        low, high = spans["report last event, last row"]
        self.assertLessEqual(low, 70490 + 900 - 164)
        self.assertGreaterEqual(high, 70490 + 900 + 16)
        self.assertLess(high - low, 180 + 3 * hostsweep.PROBE_STEP)
        with self.assertRaises(SystemExit):
            hostsweep.edge_spans(self.REF, [probe(70490)], 100)

    def test_the_ticks_are_placed_by_the_conversions_of_each_image(self):
        other = copy.deepcopy(self.REF)
        for what in ("starts", "ends", "cb", "returns"):
            other["geometry"]["calls"][1][what] = [t + 5000 for t in self.CALL[what]]
        points = hostsweep.tick_points([self.REF, other], 1, "last")
        self.assertEqual({point["host"] for point in points}, {70000})
        offsets = {point["offset"] for point in points}
        self.assertLessEqual(set(range(-140 - 60, -140 + 17)) | set(range(-60 - 64, 17)), offsets)
        self.assertLess(len(offsets), 400)
        self.assertEqual(hostsweep.anchored(other, points[0]) - hostsweep.anchored(self.REF, points[0]), 5000)
        with self.assertRaises(SystemExit):
            hostsweep.tick_points([self.REF, other], 1, "last", read=True)
        pinned = {"image": "a", "host": 70000, "scenario": "three", "corner": "c", "early": False, "first": 1,
                  "table": []}
        self.assertIsNone(hostsweep.own_reference(None, pinned, "b", [{"host": 3}]))
        self.assertEqual(hostsweep.own_reference(None, pinned, "a", points), pinned)
        with self.assertRaises(SystemExit):
            hostsweep.own_reference(None, pinned, "b", points)

    def test_the_refined_points_surround_every_hit(self):
        hosts = [point["host"] for point in hostsweep.refined([record(50, [lost()]), record(90)], 12)]
        self.assertEqual(hosts, list(range(50 - 22, 50 + 23)))

    def test_the_point_list_of_the_command_line(self):
        self.assertEqual([point["host"] for point in hostsweep.points_from("0:10:4,20")], [0, 4, 8, 20])

    def test_a_file_is_resumed_and_a_foreign_one_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sweep.jsonl"
            self.assertEqual(hostsweep.existing(path, {"image": "a"}), set())
            hostsweep.append(path, record(4))
            with open(path, "a") as out:
                out.write('{"host": 5, "who')
            self.assertEqual(hostsweep.existing(path, {"image": "a"}), {(4, 0, None, None, None)})
            hostsweep.append(path, record(5))
            self.assertEqual(len(hostsweep.load(path)[1]), 2)
            with self.assertRaises(SystemExit):
                hostsweep.existing(path, {"image": "b"})


PLANTED = """    uint32_t seen = I2C_INDEX;
    if (seen > 1 && seen < 26)
        wait_for_interrupt();
"""


GRID = list(range(0, 2177, 121))
FLAT = {"rom thread loop": [[1, 50], [2, 10]]}


def gate_record(host, duration, active=None, waits=(0.0,), extra_byte=False, profile=FLAT):
    active = duration / 2 if active is None else active
    handlers = {"20": [len(waits) + extra_byte, 168.0 * (len(waits) + extra_byte), 168.0]}
    call = {"t": duration, "wfi": duration - active, "thread": {"flash": 10.0, "loop": 5.0, "rom": 20.0},
            "h": handlers, "w20": list(waits), "windows": 0, "conversions": 31}
    loops = {"main_scan": [call, dict(call, t=duration - 10, wfi=duration - 10 - active)],
             "noise_listen": [dict(call, t=100.0, wfi=0.0, thread={"code": 100.0})] * 2}
    return copy.deepcopy({
        "host": host, "whole": True, "findings": 0, "misses": 0, "lost": [], "lost_elsewhere": [],
        "blocked": [100.0, 50.0], "flash_and_handlers": [40.0, 25.0],
        "calls": {"main_scan": {"n": 2, "cycles": [2 * duration - 10, duration], "active": [2 * active, active]},
                  "noise_listen": {"n": 2, "cycles": [200.0, 100.0], "active": [200.0, 100.0]}},
        "loops": loops, "wprof": {"main_scan": profile, "noise_listen": {"rom thread loop": [[1, 10]]}},
        "w20s": {"main_scan": list(waits), "noise_listen": []}})


def gate_files(ours, ref):
    folder = Path(tempfile.mkdtemp())
    paths = []
    for name, image, records in (("ours.jsonl", "a", ours), ("ref.jsonl", "b", ref)):
        header = {"scenario": "three", "corner": "c", "frames": 12, "end_ms": 1, "reference": "r", "source": "s",
                  "early": False, "edges": False, "image": image}
        (folder / name).write_text("\n".join(json.dumps(line) for line in [header, *records]) + "\n")
        paths.append(folder / name)
    return paths


def gated(ours, ref):
    lines = []
    ok, positive = hostsweep.gate(*gate_files(ours, ref), out=lines.append)
    return ok, positive, lines


def verdict(lines, label):
    return next(line for line in lines if line.startswith(label)).split()[-1]


class Insn:
    def __init__(self, address, mnemonic="adds"):
        self.address, self.mnemonic = address, mnemonic


class UniformGrid(unittest.TestCase):
    def test_step_11_with_extras(self):
        step, grid = hostsweep.uniform_points(list(range(0, 2177, 11)) + [60, 500, 540, 580, 620, 700])
        self.assertEqual((step, len(grid), grid[-1]), (11, 198, 2167))

    def test_the_driver_grid_of_step_20_with_its_extras(self):
        step, grid = hostsweep.uniform_points(list(range(0, 2161, 20)) + list(range(505, 546)))
        self.assertEqual((step, len(grid)), (20, 109))

    def test_an_incomplete_grid_is_refused(self):
        self.assertEqual(hostsweep.uniform_points([p for p in GRID if p != 968]), (None, []))


class Gate(unittest.TestCase):
    def test_an_unpaired_alias_passes_and_stays_in_the_paired_table(self):
        ours = [gate_record(h, 1050.0 if h == 484 else 1000.0) for h in GRID]
        ref = [gate_record(h, 1060.0 if h == 1089 else 1001.0) for h in GRID]
        ok, positive, lines = gated(ours, ref)
        self.assertTrue(ok, "\n".join(lines))
        self.assertIn((484, "main_scan max"), positive)

    def test_a_higher_max_fails(self):
        ours = [gate_record(h, 1070.0 if h == 484 else 1000.0) for h in GRID]
        ref = [gate_record(h, 1060.0 if h == 1089 else 1001.0) for h in GRID]
        ok, _, lines = gated(ours, ref)
        self.assertFalse(ok)
        self.assertEqual(verdict(lines, "main_scan: (a) duration max"), "FAIL")

    def test_extras_count_for_the_max_and_not_for_the_mean(self):
        ours = [gate_record(h, 1000.0) for h in GRID] + [gate_record(60, 1050.0)]
        ref = [gate_record(h, 1001.0) for h in GRID] + [gate_record(60, 1040.0)]
        ok, _, lines = gated(ours, ref)
        self.assertFalse(ok)
        mean = next(line for line in lines if line.startswith("main_scan: (b) duration mean"))
        self.assertTrue(mean.endswith("PASS"))
        self.assertIn("-1.000000", mean)

    def test_different_point_sets_are_unsound(self):
        ok, _, lines = gated([gate_record(h, 1000.0) for h in GRID], [gate_record(h, 1001.0) for h in GRID[:-1]])
        self.assertFalse(ok)
        self.assertTrue(any(line.startswith("UNSOUND: point sets differ") for line in lines))

    def test_a_record_without_the_w_profile_is_unsound(self):
        ours = [gate_record(h, 1000.0) for h in GRID]
        del ours[0]["wprof"]
        ok, _, lines = gated(ours, [gate_record(h, 1001.0) for h in GRID])
        self.assertFalse(ok)
        self.assertTrue(any(line.startswith("UNSOUND") for line in lines))

    def test_equal_profiles_pass(self):
        profile = {"rom thread loop": [[1, 50], [2, 10]], "cb_row": [[1, 20]]}
        ok, _, lines = gated([gate_record(h, 1000.0, profile=profile) for h in GRID],
                             [gate_record(h, 1001.0, profile=profile) for h in GRID])
        self.assertTrue(ok, "\n".join(lines))

    def test_blocked_cycles_are_no_instruction_wait(self):
        ours = {"rom thread loop": [[1, 50], [2, 10]], "blocked": [[17, 40]]}
        ok, _, lines = gated([gate_record(h, 1000.0, profile=ours) for h in GRID],
                             [gate_record(h, 1001.0) for h in GRID])
        self.assertTrue(ok, "\n".join(lines))

    def test_a_sampled_entry_wait_is_information_only(self):
        ok, _, lines = gated([gate_record(h, 1000.0, waits=(0.0, 17.0)) for h in GRID],
                             [gate_record(h, 1001.0, waits=(0.0, 0.5)) for h in GRID])
        self.assertTrue(ok, "\n".join(lines))
        self.assertTrue(any("max 17.000/0.500" in line for line in lines))

    def test_a_longer_instruction_fails_the_max_wait(self):
        ours = {"rom thread loop": [[1, 50], [2, 9], [3, 1]]}
        ok, _, lines = gated([gate_record(h, 1000.0, profile=ours) for h in GRID],
                             [gate_record(h, 1001.0) for h in GRID])
        self.assertFalse(ok)
        self.assertEqual(verdict(lines, "main_scan: (e) max W"), "FAIL")

    def test_an_extra_point_counts_for_the_max_wait_only(self):
        worse = {"rom thread loop": [[1, 50], [2, 10], [3, 1]]}
        ours = [gate_record(h, 1000.0) for h in GRID] + [gate_record(60, 1000.0, profile=worse)]
        ok, _, lines = gated(ours, [gate_record(h, 1001.0) for h in GRID + [60]])
        self.assertFalse(ok)
        self.assertEqual([line[:48].strip() for line in lines if line.endswith("  FAIL")], ["main_scan: (e) max W"])

    def test_a_worse_mean_wait_and_wait_probability_fail(self):
        ours = {"rom thread loop": [[1, 40], [2, 20]]}
        ok, _, lines = gated([gate_record(h, 1000.0, profile=ours) for h in GRID],
                             [gate_record(h, 1001.0) for h in GRID])
        self.assertFalse(ok)
        self.assertEqual([line[:48].strip() for line in lines if line.endswith("  FAIL")],
                         ["main_scan: (e) mean W", "main_scan: (e) P(W>=1)"])

    def test_the_attribution_of_an_unsound_sweep_fails(self):
        paths = gate_files([gate_record(h, 1000.0) for h in GRID], [gate_record(h, 1001.0) for h in GRID[:-1]])
        lines = []
        self.assertFalse(hostsweep.attribute(*paths, out=lines.append))
        self.assertEqual(lines, ["ATTRIBUTION: UNSOUND (run gate for the reason)"])

    def test_a_mixture_only_failure_names_no_region(self):
        ref = {"rom thread loop": [[2, 10]], "cb_row": [[1, 80]]}
        ours = {"rom thread loop": [[2, 20]], "cb_row": [[1, 60]]}
        ok, _, lines = gated([gate_record(h, 1000.0, profile=ours) for h in GRID],
                             [gate_record(h, 1001.0, profile=ref) for h in GRID])
        self.assertFalse(ok)
        self.assertIn("per-region worse in our code: none", lines)
        self.assertIn("per-region worse in ROM code: none", lines)


class WaitProfileStatistics(unittest.TestCase):
    def test_the_formulas_of_the_wait_profile(self):
        stats = hostsweep.wait_stats({1: 4, 3: 2})
        self.assertEqual((stats["cycles"], stats["max W"]), (10, 2))
        self.assertAlmostEqual(stats["mean W"], 6 / 10)
        self.assertAlmostEqual(stats["P(W>=1)"], 4 / 10)
        self.assertAlmostEqual(stats["P(W>=2)"], 2 / 10)
        self.assertAlmostEqual(stats["P(W>=3)"], 0.0)

    def test_an_empty_profile(self):
        self.assertEqual(hostsweep.wait_stats({})["cycles"], 0)

    def test_the_regions(self):
        def region(address, depth=0, in_cb=False, mnemonic="adds"):
            return hostsweep.region_of(Insn(address, mnemonic), depth, in_cb)
        self.assertEqual(region(0x100, in_cb=True), "cb_row")
        self.assertEqual(region(0x100), "flash thread other")
        self.assertEqual(region(0x100, depth=1), "flash handler")
        self.assertEqual(region(0x9000), "rom thread loop")
        self.assertEqual(region(0x9000, mnemonic="wfi"), "rom WFI")
        self.assertEqual(region(0x9000, depth=1), "rom handler")
        self.assertEqual(region(0x2000), "other")


class GateRecords(unittest.TestCase):
    def test_handler_classes_and_the_wait_loop_window(self):
        conversion = {"exc": mainscan.CONVERSION, "pc": 0xC260}
        self.assertEqual(hostsweep.handler_class({**conversion, "behind": {"exc": 20}, "outer": {"exc": 17}}),
                         "19 0xc260 chained in 17")
        self.assertEqual(hostsweep.handler_class({**conversion, "pc": 0x0E94}), "19 flash")
        self.assertEqual(hostsweep.handler_class({"exc": mainscan.BYTE}), "20")
        self.assertTrue(hostsweep.in_window({**conversion, "pc": 0xC24E}))
        self.assertFalse(hostsweep.in_window({**conversion, "pc": 0xC250}))
        self.assertFalse(hostsweep.in_window({**conversion, "pc": 0xC274}))
        self.assertFalse(hostsweep.in_window({"exc": mainscan.BYTE, "pc": 0xC260}))

    def test_a_sampled_wait_starts_at_the_end_of_the_last_blocked_stretch(self):
        def byte(begin, arrival, behind=None):
            return {"exc": mainscan.BYTE, "begin": begin, "arrival": arrival, "behind": behind}
        handlers = [byte(110, 100), byte(130, 100), byte(150, 140, behind={"exc": 19}), byte(400, 390),
                    byte(170, None)]
        run = {"cycle_ps": 2, "log": {"handlers": handlers}}
        forks = types.SimpleNamespace(calls=types.SimpleNamespace(calls={"main_scan": [(100, 200), (390, 500)],
                                                                         "noise_listen": [(300, 350)]}))
        waits = hostsweep.sampled_waits(run, forks, [120], 0, 380)
        self.assertEqual(waits, {"main_scan": [5.0, 5.0, 0.0], "noise_listen": []})


class Attribution(unittest.TestCase):
    def call(self, **changes):
        return dict(gate_record(0, 1000.0)["loops"]["main_scan"][0], **changes)

    def test_an_extra_entry_is_a_count_and_no_path(self):
        ref = [self.call()]
        parts = hostsweep.delta_parts([gate_record(0, 1184.0, extra_byte=True)["loops"]["main_scan"][0]], ref, ref)
        self.assertEqual((parts["count"], parts["flags"]), ({"20": 168.0}, []))

    def test_a_longer_handler_is_a_path_cost(self):
        ref = [self.call()]
        parts = hostsweep.delta_parts([self.call(h={"20": [1, 170.0, 170.0]})], ref, ref)
        self.assertTrue(any(flag.startswith("handler 20") for flag in parts["flags"]))

    def test_longer_flash_code_is_a_path_cost(self):
        ref = [self.call()]
        parts = hostsweep.delta_parts([self.call(thread={"flash": 12.0, "loop": 5.0, "rom": 20.0})], ref, ref)
        self.assertTrue(any(flag.startswith("thread flash") for flag in parts["flags"]))


def planted_image(folder):
    tree = Path(folder) / "tools" / "touchfw"
    for part in ("app", "sim", "cstimg.py"):
        source = support.APP.parent / part
        if source.is_dir():
            shutil.copytree(source, tree / part, ignore=shutil.ignore_patterns("__pycache__", "tests", "attestation"))
        else:
            shutil.copy(source, tree / part)
    loop = tree / "app" / "src" / "loop.c"
    text = loop.read_text()
    before, call, after = text.partition("    rom_noise_listen();\n")
    if not call:
        raise AssertionError("loop.c has no noise_listen call to plant the defect after")
    loop.write_text(before + call + PLANTED + after)
    built = subprocess.run([sys.executable, "-B", "-c", "import sys; sys.path.insert(0, sys.argv[1]); import build; "
                            "print(build.build('vendor', sys.argv[2])[0]['image'])", str(tree / "app"),
                            str(Path(folder) / "out")], capture_output=True, text=True)
    if built.returncode:
        raise AssertionError(built.stderr)
    return built.stdout.strip()


@unittest.skipUnless(has_rom(), "the ROM dump is not in TOUCHFW_LOCAL")
@support.needs_clang
class Swept(unittest.TestCase):
    CORNER = "word N=2 b=1 p=1"

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.folder = Path(cls.tmp.name)
        cls.clean, cls.publish = hostsweep.image_of("build", cls.folder / "clean")
        cls.pinned = hostsweep.reference(cls.clean, cls.publish, "driver", cls.CORNER)

    def run_points(self, name, points, image=None, pinned=None, **window):
        image, publish = (image, hostsweep.image_of(image, None)[1]) if image else (self.clean, self.publish)
        path = self.folder / f"{name}.jsonl"
        self.assertEqual(hostsweep.sweep(image, publish, pinned or self.pinned, points, path, **window), 0)
        return {(record["host"], record.get("periods", 0)): record for record in hostsweep.load(path)[1]}

    def test_a_fork_gives_the_result_of_a_run_of_its_own(self):
        record = self.run_points("fork", [{"host": 0}, {"host": 700}])[0, 0]
        for key, value in self.pinned["record"].items():
            self.assertEqual(json.loads(json.dumps(value)), record[key], key)

    def test_the_gate_records_of_both_loops_agree_with_the_call_counts(self):
        record = self.pinned["record"]
        self.assertEqual(len(record["scans"]), record["calls"]["main_scan"]["n"])
        for name in hostsweep.LOOPS:
            regions = record["wprof"][name]
            self.assertLessEqual(set(regions), set(hostsweep.GATE_REGIONS + hostsweep.EXCLUDED))
            takeable = sum(c * n for region in hostsweep.GATE_REGIONS for c, n in regions.get(region, ()))
            every = sum(c * n for rows in regions.values() for c, n in rows)
            self.assertTrue(0 < takeable <= every <= record["calls"][name]["active"][0], name)
            self.assertEqual(len(record["loops"][name]), record["calls"][name]["n"])
            self.assertEqual(len(record["w20s"][name]), sum(len(call["w20"]) for call in record["loops"][name]))

    def test_a_planted_lost_wake_up_that_only_a_narrow_phase_window_shows_is_found(self):
        planted = planted_image(self.folder / "planted")
        pinned = hostsweep.reference(planted, hostsweep.image_of(planted, None)[1], "driver", self.CORNER)

        def hits_of(points):
            runs.update(self.run_points("planted", points, planted, pinned, **short))
            return sorted(host for (host, _), record in runs.items() if any(
                not loop for _, loop, _ in record["lost_elsewhere"]))
        runs, short = {}, {"frames": 1}
        rough = hits_of([{"host": host} for host in range(0, hostsweep.PERIOD_CYCLES, 8)])
        self.assertTrue(rough)
        hits = hits_of([{"host": host} for host in range(rough[0] - 12, rough[-1] + 13)])
        self.assertTrue(0 < len(hits) <= 16, hits)
        clean = self.run_points("clean", [{"host": host} for host in hits[:2]], **short)
        self.assertFalse(any(record["lost_elsewhere"] for record in clean.values()))
        result = hostsweep.judge([runs[host, 0] for host in hits[:2]], [clean[host, 0] for host in hits[:2]])
        self.assertFalse(result["conditions"]["no lost wake-up in our flash loops"])

    def test_a_full_period_moves_every_byte_by_one_and_loses_the_same_wake_ups(self):
        hosts = (57044, 57238, 58014, 58111)
        runs = self.run_points("period", [{"host": host, "periods": n} for host in hosts for n in (0, 1)])
        found = 0
        for host in hosts:
            one, two = runs[host, 0], runs[host, 1]
            self.assertEqual([(row["conversion"], row["left"] + 1, row["slept"]) for row in one["lost"]],
                             [(row["conversion"], row["left"], row["slept"]) for row in two["lost"]])
            found += len(one["lost"])
        self.assertGreater(found, 0)


if __name__ == "__main__":
    unittest.main()
