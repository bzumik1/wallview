import copy
import json
import shutil
import subprocess
import sys
import tempfile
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
    kind = {"n": 3, "entry": 54, "body": 300, "return": 48, "longest": 140, "wait": 6, "longest_wait": 3,
            "refetched": 0, "again": 0, "exposure": 4, "to": {"rom": 3}}
    mark = {"n": 2, "at": [5000, 2600], "in_frame": [400, 210]}
    out = {"host": host, "whole": True, "from": 0, "to": 9000, "frames": PAIR, "publish": mark, "int_low": mark,
           "calls": {"main_scan": PAIR, "noise_listen": PAIR}, "exceptions": {"20": kind}, "chains": {}, "nested": {},
           "exception_cycles": 402, "conversions": 26, "overlapped": 4, "transfers": 2, "lost": list(rows),
           "lost_elsewhere": [], "fetch": {"fetches": 10}, "blocked": [5, 2], "instructions": {"rom thread": 7},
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

    def test_one_worse_number_fails_its_own_condition(self):
        base = [record(0), record(1, [lost()])]
        for what, ours in (
                ("no more points with a lost wake-up", [record(0, [lost()]), record(1, [])]),
                ("cb_row entry after a lost conversion no later (sum, max)", [record(0), record(1, [lost(entry=1901)])]),
                ("a lost sleep inside a pass that a byte ends delays nothing after its row",
                 [record(0), record(1, [lost(carried=True)])]),
                ("lost sleeps in the last row of a pass: no more, no longer",
                 [record(0), record(1, [lost(last_row=True)])]),
                ("lost sleeps ended by a tick: no more, no longer", [record(0), record(1, [lost(by=mainscan.TICK)])]),
                ("lost sleeps ended by a last byte: no more, no longer", [record(0), record(1, [lost(left=0)])]),
                ("no lost wake-up in our flash loops", [record(0, lost_elsewhere=[[0, 0, 3]]), base[1]]),
                ("no lost wake-up in another ROM loop where the vendor has none",
                 [record(0, lost_elsewhere=[[0, 0xC000, 3]]), base[1]]),
                ("the window ends no later (sum, max)", [record(0, to=9001), base[1]]),
                ("main_scan: active cycles no more (mean, max)",
                 [record(0, calls={"main_scan": {**PAIR, "active": [150, 81]}, "noise_listen": PAIR}), base[1]]),
                ("publish: as often and no later (mean, max)",
                 [record(0, publish={"n": 2, "at": [5001, 2600], "in_frame": [400, 210]}), base[1]])):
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
        call = {"starts": [1, 20], "ends": [10, 30], "cb": [12, 32], "returns": [15, 35], "from": 0, "to": 40}
        vendor = [record(0, tick=5, call=call)]
        self.assertEqual(failed(vendor, vendor), [])
        late = [record(0, tick=5, call={**call, "cb": [12, 33]})]
        self.assertEqual(failed(late, vendor), ["no conversion, callback or return later with a moved tick"])


class Points(unittest.TestCase):
    CALL = {"from": 1000, "to": 5000, "starts": [1000, 1200, 1400, 1600, 1900, 2100, 2300],
            "ends": [1190, 1390, 1590, 1790, 2090, 2290, 2490], "cb": [1200, 1400, 1600, 1800, 2100, 2300, 2500],
            "returns": [1250, 1450, 1650, 1850, 2150, 2350, 2550]}
    REF = {"host": 0, "geometry": {"calls": [CALL, CALL], "transfers": [[900, 1300, 31], [1330, 1400, 4]], "ticks": [],
                                   "tick_handler": 60, "byte_handler": 100}}

    def test_the_rows(self):
        self.assertEqual(hostsweep.conversions_of(self.CALL), {"last": 3, "middle": 2})

    def test_the_edges_reach_from_before_the_handler_to_after_the_conversion(self):
        spans = hostsweep.edge_points(self.REF, 100)
        self.assertEqual(spans["report last event, last row"], [1790 - 1300 - 164, 1790 - 1300 + 16])
        self.assertEqual(len(spans), 8)

    def test_the_ticks_cover_the_row_work_and_the_conversion_end_of_both_images(self):
        other = copy.deepcopy(self.REF)
        other["geometry"]["calls"][1]["returns"][2] = 1700
        ticks = {point["tick"] for point in hostsweep.tick_points([self.REF, other], 1, "last")}
        self.assertLessEqual(set(range(1590, 1717)) | set(range(1790 - 60 - 64, 1790 + 17)), ticks)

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
            self.assertEqual(hostsweep.existing(path, {"image": "a"}), {(4, 0, None)})
            hostsweep.append(path, record(5))
            self.assertEqual(len(hostsweep.load(path)[1]), 2)
            with self.assertRaises(SystemExit):
                hostsweep.existing(path, {"image": "b"})


PLANTED = """    uint32_t seen = I2C_INDEX;
    if (seen > 1 && seen < 26)
        wait_for_interrupt();
"""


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
