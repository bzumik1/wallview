import argparse
import hashlib
import json
import os
import struct
import sys
import tempfile
import time
from bisect import bisect_left, bisect_right
from collections import Counter
from pathlib import Path

import accept
import mainscan

HERE = Path(__file__).resolve().parent
MAX_JOBS = 4
LATENCY_PS = 200 * 10 ** 6
EARLIEST_CYCLES = -1200
BYTE_PS = 90 * 10 ** 6
PERIOD_CYCLES = 2177
TAIL_MS = 1
SPARE_MS = 12
TICK_LEAD_PS = 10 ** 9
EDGE_BEFORE, EDGE_AFTER = 64, 16
BURST_LEAD = 30000
PROBE_STEP, PROBE_REACH = 200, 4000
REFINE_MARGIN = 10
FINGERS = accept.WAIT_THREE_FINGERS
SCENARIOS = {
    "driver": {"fingers": accept.FIRST_FRAMES_FINGER, "after_ms": 0, "frames": 3, "end_ms": 350, "host": True},
    "three": {"fingers": FINGERS, "after_ms": 299, "frames": 12, "end_ms": 718, "host": True},
    "palm": {"fingers": accept.PALM_RUN_FINGERS, "after_ms": 1699, "frames": 12, "end_ms": 2150, "host": True},
    "idle host-off": {"fingers": (), "after_ms": 299, "frames": 12, "end_ms": 480, "host": False},
    "three host-off": {"fingers": FINGERS, "after_ms": 299, "frames": 12, "end_ms": 1050, "host": False},
    "palm host-off": {"fingers": accept.PALM_RUN_FINGERS, "after_ms": 1699, "frames": 12, "end_ms": 2450,
                      "host": False}}
SOURCES = ("hostsweep.py", "mainscan.py", "accept.py", "rom.py", "../sim/chip.py", "../sim/periph.py",
           "../sim/host.py", "../sim/system.py", "../sim/frontend.py")
POINT = ("host", "periods", "frame", "row", "offset")
LOOPS = ("main_scan", "noise_listen")
WINDOW_RESUME = 0xC250
STACKED_PC = 24
MIN_UNIFORM = 12
EPS = 1e-9
GATE_REGIONS = ("rom thread loop", "rom WFI", "cb_row", "flash thread other", "flash handler", "rom handler")
OUR_REGIONS = ("cb_row", "flash thread other", "flash handler")
EXCLUDED = ("blocked", "disabled", "other")
GATED_W = ("mean W", "max W", "P(W>=1)", "P(W>=2)", "P(W>=3)")


class Swept(Exception):
    pass


def source_digest():
    h = hashlib.sha256()
    for name in SOURCES:
        h.update((HERE / name).read_bytes())
    return h.hexdigest()


def point_key(point):
    return tuple(point.get(name) or 0 if name in ("host", "periods") else point.get(name) for name in POINT)


def in_order(key):
    return tuple(float("-inf") if value is None else value for value in key)


class CallLog:
    def __init__(self, sim, log, entries):
        from unicorn import arm_const
        self.chip, self.log, self.entries = sim.chip, log, {address: name for name, address in entries.items()}
        self.lr = arm_const.UC_ARM_REG_LR
        self.calls = {name: [] for name in entries}
        self.sleeps, self.asleep, self.open = [], None, None
        sim.chip.insn_listeners.append(self.on_insn)
        sim.chip.listen(self.on_event)

    def woke(self, t):
        if self.asleep is not None:
            self.sleeps.append((self.asleep, t))
            self.asleep = None

    def on_insn(self, address):
        self.woke(self.chip.insn_t0)
        if self.chip.active:
            return
        if self.open and address == self.open[1]:
            self.calls[self.open[0]].append((self.open[2], self.chip.insn_t0))
            self.open = None
        if self.open is None and address in self.entries:
            self.open = (self.entries[address], self.chip.mu.reg_read(self.lr) & ~1, self.chip.insn_t0)

    def on_event(self, event, t, data):
        if event == "sleep":
            self.asleep = self.chip.now()
        elif event == "exception":
            self.woke(self.log.handlers[-1]["begin"])
        elif event in ("reset", "app_start"):
            self.asleep = self.open = None


def region_of(ins, depth, in_cb):
    if ins.address < accept.FLASH_CODE_END:
        return "flash handler" if depth else ("cb_row" if in_cb else "flash thread other")
    if ins.address >= accept.ROM_CODE:
        if depth:
            return "rom handler"
        return "rom WFI" if ins.mnemonic == "wfi" else "rom thread loop"
    return "other"


class GateLog:
    def __init__(self, sim, events, profile, log, calls):
        self.chip, self.events, self.profile, self.log, self.calls = sim.chip, events, profile, log, calls
        self.wcalls, self.unblocks, self.state, self.was_blocked = {}, [], "disabled", profile.blocked
        settled = profile.settled

        def settle(ins, start, end):
            self.settle(ins, start, end)
            settled(ins, start, end)
        profile.settled = settle
        sim.chip.insn_listeners.append(self.on_insn)
        sim.chip.listen(self.on_event)

    def settle(self, ins, start, end):
        call = self.calls.open
        if call is None or call[2] > start:
            return
        _, depth, in_cb, _ = self.profile.prev
        region = self.state or region_of(ins, depth, in_cb)
        cycles = round((end - start) / self.chip.cycle_ps, 2)
        cycles = int(cycles) if cycles == int(cycles) else cycles
        hist = self.wcalls.setdefault((call[0], call[2]), {}).setdefault(region, {})
        hist[cycles] = hist.get(cycles, 0) + 1

    def note_unblock(self):
        if self.was_blocked and not self.profile.blocked:
            self.unblocks.append(self.profile.t_last)
        self.was_blocked = self.profile.blocked

    def on_insn(self, address):
        chip = self.chip
        if not chip.enabled >> accept.IRQ4_LINE & 1:
            self.state = "disabled"
        elif chip.execution_priority() <= chip.irq_prio[accept.IRQ4_LINE]:
            self.state = "blocked"
        else:
            self.state = None
        self.note_unblock()

    def on_event(self, event, t, data):
        chip, profile = self.chip, self.profile
        if event == "exception":
            if data["exc"] == mainscan.CONVERSION:
                sp = chip.mu.reg_read(self.events.sp)
                self.log.handlers[-1]["pc"] = struct.unpack("<I", bytes(chip.read_ram(sp + STACKED_PC, 4)))[0]
            if data.get("tail_chain") and profile.t_last is not None:
                profile.track_blocking(max(profile.t_last, chip.now() - chip.config.tail_chain_cycles * chip.cycle_ps
                                           - (chip.flash_read_ps if chip.fetch_model else 0)))
        elif event == "exception_return":
            profile.track_blocking(chip.now())
        self.note_unblock()


class Forks:
    def __init__(self, points, after_ps, host, jobs, last_frame=None):
        self.points, self.after_ps, self.host, self.jobs = points, after_ps, host, jobs
        self.last_frame, self.hits, self.counted = last_frame, {}, {}
        self.point, self.at, self.failed, self.started = {}, None, 0, None

    def attach(self, sim, events, profile, log):
        import rom
        self.sim, self.profile = sim, profile
        self.frames = lambda: len(events.events.get("frame_start", ()))
        self.calls = CallLog(sim, log, {name: rom.BY_SYMBOL[f"rom_{name}"].address
                                        for name in ("main_scan", "noise_listen")})
        if self.last_frame is not None:
            sim.panel.judged = lambda t0_ns: self.frames() <= self.last_frame
        sim.chip.listen(self.count)
        if not self.host or any(point.get("tick") is not None for point in self.points):
            sim.chip.schedule(self.after_ps, self.split, owner="accept")
        self.gate = GateLog(sim, events, profile, log, self.calls)

    def count(self, event, t, data):
        if event == "exception" and (self.last_frame is None or self.frames() <= self.last_frame):
            self.counted = dict(self.sim.chip.return_counts)

    def __sub__(self, other):
        if self.at is None and self.sim.chip.event_now() >= self.after_ps:
            self.split()
        return LATENCY_PS + self.shift_ps() - other

    def shift_ps(self):
        return self.point.get("host", 0) * self.sim.chip.cycle_ps + self.point.get("periods", 0) * BYTE_PS

    def split(self):
        if self.at is not None:
            return
        self.at = self.sim.chip.event_now(), self.frames()
        if self.points:
            self.fan_out()
        self.profile.longest_ps = 0
        self.hits = dict(self.sim.chip.return_counts)
        self.started = time.process_time()
        if self.point.get("tick") is not None:
            self.sim.timer._arm(self.point["tick"] * self.sim.chip.cycle_ps)

    def fan_out(self):
        running = {}
        waiting = list(self.points)[::-1]
        while waiting or running:
            while waiting and len(running) < self.jobs:
                point = waiting.pop()
                sys.stdout.flush()
                sys.stderr.flush()
                pid = os.fork()
                if not pid:
                    self.point = point
                    return
                running[pid] = point
            pid, status = os.wait()
            if pid in running:
                point = running.pop(pid)
                if status:
                    self.failed += 1
                    print(f"point {point}: exit status {status}", file=sys.stderr)
        raise Swept


def image_of(name, folder=None):
    if name == "vendor":
        return "vendor", accept.VENDOR_PUBLISH
    if name == "build":
        import build
        summary, _ = build.build("vendor", str(folder))
        name = summary["image"]
    symbols = accept.map_symbols(Path(name).parent / "app.map")
    return str(name), symbols["publish"]


def image_digest(image):
    accept.sim_imports()
    import system
    return hashlib.sha256(system.load_image(image)[0]).hexdigest()


def run_point(image, publish, name, corner, table, forks, end_ms=None, early=False):
    spec = SCENARIOS[name]
    scenario = (name, spec["fingers"], end_ms or spec["end_ms"], spec["host"])
    return accept.frames_run(image, publish, scenario, table, corner, TAIL_MS, early, (),
                             irq_latency_ps=forks, attach=forks.attach)


def both(values):
    return [round(sum(values), 2), round(max(values, default=0), 2)]


def inside(times, low, high):
    return times[bisect_left(times, low):bisect_left(times, high)]


def transfer_events(run):
    out = {}
    for handler in run["log"]["handlers"]:
        if handler["exc"] == mainscan.BYTE and handler["source"]:
            out.setdefault(handler["source"][0], []).append(handler)
    return {transfer: handlers[0]["source"][1] for transfer, handlers in out.items()}


def lost_rows(run, frame_of):
    scan, cycle_ps, totals = run["main_scan"], run["cycle_ps"], transfer_events(run)
    out = []
    for sleep, lost in zip(scan["sleeps"], mainscan.lost_sleeps(run)):
        if not lost or sleep["call"] >= len(scan["calls"]) or sleep["by"] is None:
            continue
        call, done, rows = scan["calls"][sleep["call"]], sleep["done"], sleep["rows"]
        if not done or rows >= len(call["returns"]):
            out.append({"frame": frame_of(sleep["t"]), "conversion": None})
            continue
        ended = call["ends"][done - 1]
        exc, source, _ = sleep["by"]
        row = {"frame": frame_of(sleep["t"]), "conversion": done - 1, "by": exc,
               "last_row": bisect_right(call["starts"], sleep["t"]) == done,
               "slept": round((sleep["end"] - sleep["t"]) / cycle_ps, 2),
               "cb_entry": round((call["cb"][rows] - ended) / cycle_ps, 2),
               "cb_return": round((call["returns"][rows] - ended) / cycle_ps, 2),
               "carried": done < len(call["ends"]) and call["returns"][rows] >= call["ends"][done]}
        if exc == mainscan.BYTE:
            row.update(left=source[1], transfer=totals[source[0]] + 1)
        out.append(row)
    return out


def exception_rows(run, low, high):
    cycle_ps, inner = run["cycle_ps"], accept.nested_handlers(run)
    kinds, chains, nested = {}, Counter(), Counter()
    for handler in run["log"]["handlers"]:
        if not low <= handler["begin"] < high or handler["to"] is None:
            continue
        own = [accept.own_time(handler, inner, handler[until]) / cycle_ps for until in ("end", "resumed")]
        row = kinds.setdefault(str(handler["exc"]), {"n": 0, "entry": 0, "body": 0, "return": 0, "longest": 0,

                                                     "longest_entry": 0, "wait": 0, "longest_wait": 0,
                                                     "refetched": 0, "again": 0,
                                                     "exposure": 0, "to": Counter()})
        row["n"] += 1
        row["entry"] += handler["entry"]
        row["body"] += own[0] - handler["entry"]
        row["return"] += own[1] - own[0]
        row["longest"] = max(row["longest"], own[1])
        row["longest_entry"] = max(row["longest_entry"], handler["entry"])
        if handler["arrival"] is not None:
            wait = (handler["begin"] - handler["arrival"]) / cycle_ps
            row["wait"] += wait
            row["longest_wait"] = max(row["longest_wait"], wait)
        row["refetched"] += handler["refetched"]
        row["again"] += bool(handler["again"])
        if None in (row["exposure"], handler["exposure"]):
            row["exposure"] = None
        else:
            row["exposure"] += handler["exposure"]
        row["to"][handler["to"]] += 1
        if handler["behind"]:
            chains[f"{handler['exc']} behind {handler['behind']['exc']}"] += 1
        if handler["outer"]:
            nested[f"{handler['exc']} in {handler['outer']['exc']}"] += 1
    for row in kinds.values():
        row.update({key: round(value, 2) for key, value in row.items() if key != "to" and value is not None})
    return {"exceptions": kinds, "chains": chains, "nested": nested,
            "exception_cycles": round(sum(row[part] for row in kinds.values()
                                          for part in ("entry", "body", "return")), 2)}


def summarise(run, forks, first, frames):
    cycle_ps = run["cycle_ps"]
    starts = run["events_all"].get("frame_start", [])
    whole = len(starts) > first + frames
    if not whole:
        return {"whole": False, "frame_starts": len(starts)}
    window = starts[first:first + frames + 1]
    low, high = window[0], window[-1]
    sleeps = [sleep for sleep in forks.calls.sleeps if sleep[1] > low and sleep[0] < high]

    def slept(a, b):
        return sum(max(min(end, b) - max(t, a), 0) for t, end in sleeps)

    def frame_of(t):
        return bisect_right(starts, t) - 1 - first

    def spans(pairs):
        return {"n": len(pairs), "cycles": both([(b - a) / cycle_ps for a, b in pairs]),
                "active": both([(b - a - slept(a, b)) / cycle_ps for a, b in pairs])}
    marks, by_frame = {}, {"start": [round((t - low) / cycle_ps, 2) for t in window]}
    for what, kind in (("publish", "publish"), ("int_low", "int 0")):
        times = inside(run["events_all"].get(kind, []), low, high)
        marks[what] = {"n": len(times), "at": both([t / cycle_ps for t in times]),
                       "in_frame": both([(t - starts[frame_of(t) + first]) / cycle_ps for t in times])}
        by_frame[what] = [[round((t - a) / cycle_ps, 2) for t in inside(times, a, b)]
                          for a, b in zip(window, window[1:])]
    lost = [row for row in lost_rows(run, frame_of) if 0 <= row["frame"] < frames]
    elsewhere = [[frame_of(t), loop, row] for t, (_, loop, row) in zip(run["lost_ps"], run["lost_all"])
                 if loop != mainscan.LOOP_WFI and low <= t < high]
    scans = [call for call in run["main_scan"]["calls"] if low <= call["t0"] < high]
    ends = [t for call in run["main_scan"]["calls"] for t in call["ends"] if low <= t < high]
    stalls = accept.stall_hits({"stalls": [hit for hit in run["stalls"] if low <= hit["t"] < high]}, names=False)
    bursts = [(t0, t1) for t0, t1, _ in transfers(run) if t1 > low and t0 < high]
    counts = [run["counts"]["frame_start"][at] for at in (first, first + frames)]
    regions = [run["rom_frames_all"][at] for at in (first, first + frames)]
    return {
        "whole": True, "from": round(low / cycle_ps, 2), "to": round(high / cycle_ps, 2),
        "frames": spans(list(zip(window, window[1:]))), **marks, "by_frame": by_frame,
        "calls": {name: spans([pair for pair in pairs if low <= pair[0] < high])
                  for name, pairs in forks.calls.calls.items()},
        "flash_and_handlers": both([(call["ps"]["flash"] + call["handlers"]) / cycle_ps for call in scans]),
        "return_hits": {place: forks.counted.get(place, 0) - forks.hits.get(place, 0)
                        for place in accept.RETURN_PLACES},
        "open_stalls": sum(stalls["open"].values()),
        **exception_rows(run, low, high), "conversions": len(ends),
        "overlapped": sum(any(a <= t <= b for a, b in bursts) for t in ends), "transfers": len(bursts),
        "lost": lost, "lost_elsewhere": elsewhere,
        "fetch": dict(zip(accept.COUNT_KEYS, (b - a for a, b in zip(*counts)))),
        "blocked": [round(regions[1]["blocked"]["cycles"] - regions[0]["blocked"]["cycles"], 2),
                    round(regions[1]["blocked"]["longest"], 2)],
        "instructions": {**{region: regions[1]["regions"][region]["insns"] - regions[0]["regions"][region]["insns"]
                            for region in accept.ROM_REGIONS},
                         "flash handler": regions[1]["flash handler"] - regions[0]["flash handler"]},
        "findings": len(run["findings"]), "misses": run["misses"],
        **scan_fields(run, first, frames), "loops": loop_calls(run, forks, low, high),
        "wprof": merged_profile(forks.gate.wcalls, low, high),
        "w20s": sampled_waits(run, forks, forks.gate.unblocks, low, high)}


def scan_fields(run, first, frames):
    cycle_ps, scan = run["cycle_ps"], run["main_scan"]
    starts = run["events_all"]["frame_start"][first:first + frames + 1]
    thread = [run["rom_frames_all"][at]["regions"]["rom thread"] for at in range(first, first + frames + 1)]
    sleeps = Counter(sleep["call"] for sleep in scan["sleeps"])
    scans = [{"insns": call["insns"], "cycles": {part: value / cycle_ps for part, value in call["ps"].items()},
              "t": (call["t1"] - call["t0"]) / cycle_ps, "wfi": call["wfi"] / cycle_ps, "at": call["t0"] / cycle_ps,
              "ends": [t / cycle_ps for t in call["ends"]], "sleeps": sleeps[at]}
             for at, call in enumerate(scan["calls"]) if starts[0] <= call["t0"] < starts[-1]]
    bursts = transfers(run)
    phase = [next((round((t * cycle_ps - a) % BYTE_PS / cycle_ps) for a, b, _ in bursts if a <= t * cycle_ps <= b),
                  None) for call in scans for t in call["ends"][:1]]
    windows = [[at, sum(end < handler["begin"] / cycle_ps for end in call["ends"]), handler["pc"]]
               for at, call in enumerate(scans) for handler in run["log"]["handlers"]
               if in_window(handler) and call["at"] <= handler["begin"] / cycle_ps < call["at"] + call["t"]]
    return {"thread": [[part[key] for key in ("insns", "cycles", "wait", "w1", "tail", "w3", "max")] for part in thread],
            "scans": scans, "phase": phase, "windows": windows}


def handler_class(handler):
    key = str(handler["exc"])
    pc = handler.get("pc")
    if handler["exc"] == mainscan.CONVERSION and pc is not None:
        key += f" {pc:#x}" if pc >= accept.ROM_CODE else " flash"
    if handler.get("behind"):
        key += " chained"
    if handler.get("outer"):
        key += f" in {handler['outer']['exc']}"
    return key


def in_window(handler):
    pc = handler.get("pc")
    return (handler["exc"] == mainscan.CONVERSION and pc is not None and mainscan.LOOP[0] <= pc <= mainscan.LOOP[1]
            and pc != WINDOW_RESUME)


def loop_calls(run, forks, low, high):
    cycle_ps = run["cycle_ps"]
    handlers = [handler for handler in run["log"]["handlers"] if handler["to"] is not None]
    inner = accept.nested_handlers(run)
    threads = {call["t0"]: call for call in run["main_scan"]["calls"]}
    out = {}
    for name in LOOPS:
        rows = []
        for t0, t1 in forks.calls.calls[name]:
            if not low <= t0 < high:
                continue
            classes, waits, windows, total = {}, [], 0, 0.0
            for handler in handlers:
                if not t0 <= handler["begin"] < t1:
                    continue
                own = accept.own_time(handler, inner, handler["resumed"]) / cycle_ps
                total += own
                row = classes.setdefault(handler_class(handler), [0, 0.0, 0.0])
                row[0] += 1
                row[1] = round(row[1] + own, 2)
                row[2] = round(max(row[2], own), 2)
                windows += in_window(handler)
                if handler["exc"] == mainscan.BYTE and handler["arrival"] is not None:
                    waits.append(round((handler["begin"] - handler["arrival"]) / cycle_ps, 3))
            t = (t1 - t0) / cycle_ps
            scan = threads.get(t0) if name == "main_scan" else None
            wfi = scan["wfi"] / cycle_ps if scan else 0.0
            thread = ({part: round(value / cycle_ps, 2) for part, value in scan["ps"].items()} if scan
                      else {"code": round(t - wfi - total, 2)})
            rows.append({"t": round(t, 2), "wfi": round(wfi, 2), "thread": thread, "h": classes, "w20": waits,
                         "windows": windows, "conversions": len(scan["ends"]) if scan else None})
        out[name] = rows
    return out


def merged_profile(wcalls, low, high):
    out = {name: {} for name in LOOPS}
    for (name, t0), regions in wcalls.items():
        if name not in out or not low <= t0 < high:
            continue
        for region, hist in regions.items():
            into = out[name].setdefault(region, {})
            for cycles, n in hist.items():
                into[cycles] = into.get(cycles, 0) + n
    return {name: {region: sorted([cycles, n] for cycles, n in hist.items()) for region, hist in regions.items()}
            for name, regions in out.items()}


def sampled_waits(run, forks, unblocks, low, high):
    cycle_ps = run["cycle_ps"]
    out = {name: [] for name in LOOPS}
    for name in LOOPS:
        windows = [(t0, t1) for t0, t1 in forks.calls.calls[name] if low <= t0 < high]
        for handler in run["log"]["handlers"]:
            if handler["exc"] != mainscan.BYTE or handler["arrival"] is None:
                continue
            if not any(t0 <= handler["begin"] < t1 for t0, t1 in windows):
                continue
            if handler.get("behind"):
                out[name].append(0.0)
                continue
            at = bisect_right(unblocks, handler["begin"]) - 1
            since = max(handler["arrival"], unblocks[at] if at >= 0 else handler["arrival"])
            out[name].append(round(max(handler["begin"] - since, 0) / cycle_ps, 3))
    return out


def transfers(run):
    out, totals = {}, transfer_events(run)
    for handler in run["log"]["handlers"]:
        if handler["exc"] == mainscan.BYTE and handler["source"] and handler["arrival"] is not None:
            out.setdefault(handler["source"][0], []).append(handler["arrival"])
    return [(times[0], times[-1], totals[key] + 1) for key, times in sorted(out.items())]


def geometry(run, forks, first, frames):
    cycle_ps, starts, handlers = run["cycle_ps"], run["events_all"]["frame_start"], run["log"]["handlers"]
    low, high = starts[first], starts[first + frames]

    def cycles(times):
        return [round(t / cycle_ps, 2) for t in times]

    def longest(exc):
        return round(max((h["resumed"] - h["begin"] for h in handlers if h["exc"] == exc and h["to"]), default=0)
                     / cycle_ps, 2)
    return {"calls": [{"from": round(call["t0"] / cycle_ps, 2), "to": round(call["t1"] / cycle_ps, 2),
                       **{what: cycles(call[what]) for what in ("starts", "ends", "cb", "returns")}}
                      for call in run["main_scan"]["calls"] if low <= call["t0"] < high],
            "transfers": [[*cycles((t0, t1)), n] for t0, t1, n in transfers(run) if low <= t0 < high],
            "listens": cycles([t1 for t0, t1 in forks.calls.calls["noise_listen"] if low <= t0 < high]),
            "ticks": cycles([h["begin"] for h in handlers if h["exc"] == mainscan.TICK and low <= h["begin"] < high]),
            "tick_handler": longest(mainscan.TICK), "byte_handler": longest(mainscan.BYTE)}


def reference(image, publish, name, corner, pinned=None, host=0, end_ms=None, early=False):
    spec = SCENARIOS[name]
    table = {tuple(key): (t0, t1, kind, tuple(rows)) for key, t0, t1, kind, rows in pinned["table"]} if pinned else {}
    forks = Forks((), spec["after_ms"] * accept.MS_PS, spec["host"], 1,
                  pinned["first"] + spec["frames"] if pinned else None)
    forks.point = {"host": host}
    run = run_point(image, publish, name, corner, table, forks, end_ms, early)
    first = pinned["first"] if pinned else max(forks.at[1] - 1, 0)
    record = summarise(run, forks, first, spec["frames"])
    if not record["whole"]:
        raise SystemExit(f"{name}, {corner}: {record['frame_starts']} frame starts, "
                         f"{first + spec['frames'] + 1} needed")
    return {"scenario": name, "corner": corner, "image": image_digest(image), "host": host,
            "early": early, "first": first,
            "frames": spec["frames"], "cycle_ps": run["cycle_ps"],
            "frame_starts": [round(t / run["cycle_ps"], 2) for t in
                             run["events_all"]["frame_start"][first:first + spec["frames"] + 1]],
            "geometry": geometry(run, forks, first, spec["frames"]),
            "record": record, "table": [[key, *value] for key, value in table.items()]}


def existing(path, header):
    done = set()
    if not path.exists():
        path.write_text(json.dumps(header, sort_keys=True) + "\n")
        return done
    text = path.read_text()
    lines = text.splitlines()
    if not lines or json.loads(lines[0]) != json.loads(json.dumps(header)):
        raise SystemExit(f"{path}: written by another image, reference, corner or version of the tool")
    if not text.endswith("\n"):
        with open(path, "a") as out:
            out.write("\n")
    for line in lines[1:]:
        try:
            done.add(point_key(json.loads(line)))
        except ValueError:
            continue
    return done


def append(path, record):
    fd = os.open(path, os.O_WRONLY | os.O_APPEND)
    os.write(fd, (json.dumps(record, sort_keys=True, separators=(",", ":")) + "\n").encode())
    os.close(fd)


def window_end(pinned, frames):
    last = min(frames, len(pinned["frame_starts"]) - 1)
    return round(pinned["frame_starts"][last] * pinned["cycle_ps"] / accept.MS_PS) + SPARE_MS


def anchored(own, point):
    return own["geometry"]["calls"][point["frame"]]["ends"][point["row"]] + point["offset"]


def own_reference(own, pinned, image, points):
    if not any(point.get("offset") is not None for point in points):
        return None
    own = own or pinned
    if own["image"] != image or any(
            own[key] != pinned[key] for key in ("scenario", "corner", "early", "first", "table")):
        raise SystemExit("a moved tick is placed by the conversions of the image itself: give its own reference, "
                         "taken with --pinned")
    if any(point.get("host", 0) != own["host"] for point in points):
        raise SystemExit("the points and the image's own reference have another host phase")
    return own


def sweep(image, publish, pinned, points, path, jobs=MAX_JOBS, frames=None, end_ms=None, own=None, edges=False):
    name, corner, digest = pinned["scenario"], pinned["corner"], image_digest(image)
    spec, frames, early = SCENARIOS[name], frames or pinned["frames"], pinned["early"]
    own = own_reference(own, pinned, digest, points)
    at = max((point["frame"] for point in points if point.get("offset") is not None), default=0)
    end_ms = end_ms or window_end(pinned, at + frames)
    table = {tuple(key): (t0, t1, kind, tuple(rows)) for key, t0, t1, kind, rows in pinned["table"]}
    content = {key: pinned[key] for key in ("scenario", "corner", "first", "table")}
    header = {"scenario": name, "corner": corner, "frames": frames, "end_ms": end_ms, "image": digest,
              "edges": edges, "early": early, "source": source_digest(),
              "reference": hashlib.sha256(json.dumps(content).encode()).hexdigest(),
              "own": own and hashlib.sha256(json.dumps(own["geometry"]).encode()).hexdigest()}
    done = existing(Path(path), header)
    groups, failed = {}, 0
    for point in points:
        key = point_key(point)
        if key not in done:
            done.add(key)
            if point.get("offset") is None:
                groups.setdefault(None, []).append(point)
            else:
                groups.setdefault((point["frame"], point["row"]), []).append({**point, "tick": anchored(own, point)})
    for group in groups.values():
        tick = min((point["tick"] for point in group if "tick" in point), default=None)
        first = pinned["first"] + (0 if tick is None else group[0]["frame"])
        after = spec["after_ms"] * accept.MS_PS if tick is None else round(tick * pinned["cycle_ps"]) - TICK_LEAD_PS
        forks = Forks(group, after, spec["host"], min(jobs, MAX_JOBS), first + frames)
        forks.point = {"host": 0 if tick is None else group[0].get("host", 0)}
        parent = os.getpid()
        try:
            run = run_point(image, publish, name, corner, table, forks, end_ms, early)
            record = summarise(run, forks, first, frames)
            if record["whole"] and (edges or tick is not None):
                shape = geometry(run, forks, first, frames)
                record.update({"edges": {"ends": shape["calls"][0]["ends"], "transfers": shape["transfers"][:2]}}
                              if edges else {"call": shape["calls"][0]})
            append(path, {**forks.point, **record, "cpu_s": round(time.process_time() - forks.started, 2)})
        except Swept:
            failed += forks.failed
        except BaseException:
            if os.getpid() == parent:
                raise
            import traceback
            traceback.print_exc()
            sys.stderr.flush()
            os._exit(1)
        if os.getpid() != parent:
            os._exit(0)
    return failed


def last_rows(call):
    return [at for at in range(1, len(call["returns"]))
            if at + 1 >= len(call["starts"]) or call["starts"][at + 1] > call["returns"][at]]


def conversions_of(call):
    last = last_rows(call)[0]
    return {"last": last, "middle": (last + 1) // 2}


def edge_targets(ref):
    call, out = ref["geometry"]["calls"][0], {}
    last = last_rows(call)
    rows = {"last": last, "middle": [at for at in range(1, len(call["ends"])) if at not in last]}
    bursts = [burst for burst in ref["geometry"]["transfers"] if burst[0] < call["to"]][:2]
    for what, wanted in rows.items():
        for which, name in zip(range(len(bursts)), ("report", "acknowledge")):
            for side, edge in enumerate(("first", "last")):
                shifts = [(call["ends"][row] - bursts[which][side], row) for row in wanted]
                shifts = [one for one in shifts if ref["host"] + one[0] - PROBE_REACH > EARLIEST_CYCLES]
                if shifts:
                    shift, row = min(shifts)
                    out[f"{name} {edge} event, {what} row"] = {"transfer": which, "side": side, "row": row,
                                                               "host": ref["host"] + round(shift)}
    return out


def probe_points(ref, step=PROBE_STEP):
    middles = [target["host"] for target in edge_targets(ref).values()]
    return [{"host": host} for host in sorted({host for middle in middles for host in range(
        middle - PROBE_REACH, middle + PROBE_REACH + 1, step)})]


def edge_spans(ref, probes, longest_handler):
    out, low, high = {}, -longest_handler - EDGE_BEFORE, EDGE_AFTER
    for name, target in edge_targets(ref).items():
        near = []
        for record in probes:
            if record["whole"] and abs(record["host"] - target["host"]) <= PROBE_REACH:
                shape = record["edges"]
                near.append((record["host"], shape["transfers"][target["transfer"]][target["side"]]
                             - shape["ends"][target["row"]]))
        near.sort()
        reached = [host for host, gap in near if gap >= low]
        early = [host for host, _ in near if reached and host < reached[0]]
        passed = [host for host, gap in near if gap <= high]
        late = [host for host, _ in near if passed and host > passed[-1]]
        if not early or not late:
            raise SystemExit(f"{name}: the probes do not reach over the conversion end")
        out[name] = [early[-1], late[0]]
    return out


def tick_points(refs, frame, what, read=False):
    calls = [ref["geometry"]["calls"][frame] for ref in refs]
    handler = max(ref["geometry"]["tick_handler"] for ref in refs)
    rows = {conversions_of(call)[what] for call in calls}
    if len(rows) > 1 or len({len(call["ends"]) for call in calls}) > 1 or len({ref["host"] for ref in refs}) > 1:
        raise SystemExit("the references differ in the rows of the frame or in the host phase")
    row = rows.pop()
    if read and not all(any(a <= call["returns"][row - 1] and call["ends"][row] <= b
                            for a, b, _ in ref["geometry"]["transfers"]) for ref, call in zip(refs, calls)):
        raise SystemExit("no host transfer covers the row: take the references at the phase of host-over")
    worked = [call["returns"][row - 1] - call["ends"][row] for call in calls]
    spans = [(round(min(worked) - handler), round(max(worked)) + EDGE_AFTER),
             (round(-handler) - EDGE_BEFORE, EDGE_AFTER)]
    return [{"host": refs[0]["host"], "frame": frame, "row": row, "offset": offset}
            for offset in sorted({offset for low, high in spans for offset in range(low, high + 1)})]


def host_over(ref, frame, what):
    call = ref["geometry"]["calls"][frame]
    target = call["ends"][conversions_of(call)[what]]
    near = [burst for burst in ref["geometry"]["transfers"] if call["from"] - BURST_LEAD <= burst[0] < call["to"]]
    if not near:
        raise SystemExit(f"{ref['scenario']}: no host transfer around frame {frame}")
    start, end, _ = near[0]
    return ref["host"] + max(round(target - (start + end) / 2), EARLIEST_CYCLES)


def refined(records, window):
    hits = {record["host"] for record in records if record.get("lost")}
    reach = window + REFINE_MARGIN
    return [{"host": host} for host in sorted({host for hit in hits for host in range(hit - reach, hit + reach + 1)})]


def load(path):
    lines = Path(path).read_text().splitlines()
    out = {}
    for line in lines[1:]:
        try:
            record = json.loads(line)
        except ValueError:
            continue
        out[point_key(record)] = record
    return json.loads(lines[0]), [out[key] for key in sorted(out, key=in_order)]


def total(rows):
    rows = list(rows)
    return {"n": len(rows), "cycles": round(sum(row["slept"] for row in rows), 2),
            "longest": max((row["slept"] for row in rows), default=0)}


def ended_by(row):
    if row["by"] != mainscan.BYTE:
        return {mainscan.TICK: "tick", mainscan.CONVERSION: "conversion"}[row["by"]]
    return "last byte" if not row["left"] else "byte"


def swept_value(record):
    moved = record.get("offset") is not None
    return record["offset" if moved else "host"], (moved, record.get("periods", 0), record.get("frame"),
                                                   record.get("row"), record["host"] if moved else None)


def clusters(records):
    seen, run = {}, {}
    for record in records:
        value, group = swept_value(record)
        run.setdefault(group, set()).add(value)
        for row in record["lost"]:
            seen.setdefault((group, row["frame"], row["conversion"]), set()).add(value)
    widths, coarse, edges = {}, 0, any("edges" in record for record in records)
    for key, values in seen.items():
        widest = width = 0
        for value in sorted(values):
            width = width + 1 if value - 1 in values else 1
            widest = max(widest, width)
            beside = [value + step in run[key[0]] for step in (-1, 1)]
            cut = edges or value in (min(run[key[0]]), max(run[key[0]]))
            coarse += not any(beside) if cut else not all(beside)
        widths[key] = widest
    return widths, coarse


def frame_marks(records):
    out = {}
    for record in records:
        shape = record["by_frame"]
        for at, start in enumerate(shape["start"]):
            out.setdefault(f"start {at}", []).append(start)
        for what in ("publish", "int_low"):
            for at, times in enumerate(shape[what]):
                for nth, t in enumerate(times):
                    out.setdefault(f"{what} {at} {nth} in frame", []).append(t)
                    out.setdefault(f"{what} {at} {nth}", []).append(record["from"] + shape["start"][at] + t)
    return {key: {"n": len(values), "mean": round(sum(values) / len(values), 3), "max": round(max(values), 2)}
            for key, values in out.items()}


def averaged(records, *path):
    n = value = top = 0
    for record in records:
        for key in path[:-1]:
            record = record[key]
        n += record["n"]
        value += record[path[-1]][0]
        top = max(top, record[path[-1]][1])
    return {"n": n, "mean": round(value / n, 3) if n else 0, "max": top}


def summed(records, pick):
    out = Counter()
    for record in records:
        out.update(pick(record))
    return {key: round(value, 2) for key, value in sorted(out.items())}


def summary(records):
    whole = [record for record in records if record["whole"]]
    lost = [row for record in whole for row in record["lost"]]
    known = [row for row in lost if row["conversion"] is not None]
    overlapped = sum(record["overlapped"] for record in whole)
    last = [row for row in known if row["last_row"]]
    widths, coarse = clusters(whole)
    kinds = sorted({exc for record in whole for exc in record["exceptions"]})
    return {
        "points": len(records), "whole": len(whole),
        "points_with_a_lost_wake_up": sum(bool(r["lost"]) for r in whole),
        "lost": total(known), "unexplained": len(lost) - len(known),
        "conversions": sum(r["conversions"] for r in whole),
        "overlapped": overlapped, "lost_per_overlapped": len(known) / overlapped if overlapped else 0,
        "ended_by": {kind: total(row for row in known if ended_by(row) == kind)
                     for kind in ("byte", "last byte", "conversion", "tick")},
        "last_row": total(last),
        "cb_entry": both([row["cb_entry"] for row in known]), "cb_return": both([row["cb_return"] for row in known]),
        "pass_end": both([row["cb_return"] for row in last]),
        "carried": sum(row["carried"] and not row["last_row"] and ended_by(row) == "byte" for row in known),
        "widest_window": max(widths.values(), default=0), "windows": len(widths),
        "hits_between_steps": coarse,
        "lost_in_flash": sum(not loop for r in whole for _, loop, _ in r["lost_elsewhere"]),
        "lost_in_other_rom": sum(bool(loop) for r in whole for _, loop, _ in r["lost_elsewhere"]),
        "frames": {what: averaged(whole, "frames", what) for what in ("cycles", "active")},
        "publish": {what: averaged(whole, "publish", what) for what in ("at", "in_frame")},
        "int_low": {what: averaged(whole, "int_low", what) for what in ("at", "in_frame")},
        "calls": {name: {what: averaged(whole, "calls", name, what) for what in ("cycles", "active")}
                  for name in ("main_scan", "noise_listen")},
        "by_frame": frame_marks(whole), "window_end": both([record["to"] for record in whole]),
        "flash_and_handlers": both([record["flash_and_handlers"][0] for record in whole]),
        "return_hits": summed(whole, lambda r: r["return_hits"]), "open_stalls": sum(r["open_stalls"] for r in whole),
        "exception_cycles": both([record["exception_cycles"] for record in whole]),
        "exceptions": {exc: summed([r["exceptions"].get(exc, {}) for r in whole],
                                   lambda row: {key: row[key] for key in ("n", "entry", "body", "return", "wait",
                                                                          "refetched", "again", "exposure")
                                                  if row.get(key) is not None})
                       for exc in kinds},
        "returns_to": {exc: summed([r["exceptions"].get(exc, {}) for r in whole], lambda row: row.get("to", {}))
                       for exc in kinds},
        "chains": summed(whole, lambda r: r["chains"]), "nested": summed(whole, lambda r: r["nested"]),
        "fetch": summed(whole, lambda r: r["fetch"]), "blocked": both([r["blocked"][0] for r in whole]),
        "longest_blocked": max((r["blocked"][1] for r in whole), default=0),
        "instructions": summed(whole, lambda r: r["instructions"]),
        "findings": sum(r["findings"] for r in whole), "misses": sum(r["misses"] for r in whole),
        "cpu_s": both([record["cpu_s"] for record in records])}


def later(ours, vendor):
    out = []
    for a, b in zip(ours, vendor):
        mine, theirs = a.get("call"), b.get("call")
        if not mine or not theirs:
            out.append([a["offset"], "window"])
            continue
        for what in ("starts", "ends", "cb", "returns", "to"):
            x, y = ([t - call["from"] for t in (call[what] if what != "to" else [call["to"]])]
                    for call in (mine, theirs))
            out += [[a["offset"], what, at, round(s - t, 2)] for at, (s, t) in enumerate(zip(x, y)) if s - t > 0.01]
            if len(x) != len(y):
                out.append([a["offset"], what, "count", len(x) - len(y)])
    return out


def over(ours, vendor, pick):
    out = []
    for a, b in zip(ours, vendor):
        if a["whole"] and b["whole"]:
            mine, theirs = pick(a), pick(b)
            out += [[a.get("offset", a["host"]), key, round(value - theirs.get(key, 0), 2)]
                    for key, value in mine.items() if value > theirs.get(key, 0)]
    return out


def moved_row(record):
    rows = [row for row in record["lost"] if row["conversion"] is None or (
        row["frame"] == 0 and record["row"] - 1 <= row["conversion"] <= record["row"])]
    return {"lost": len(rows), "cycles": sum(row.get("slept", 0) for row in rows)}


def tick_conditions(ours, vendor, host):
    rows = {"later": later(ours, vendor), "lost": over(ours, vendor, moved_row),
            "blocked": over(ours, vendor, lambda r: dict(zip(("cycles", "longest"), r["blocked"]))),
            "flash_and_handlers": over(ours, vendor, lambda r: dict(zip(("sum", "max"), r["flash_and_handlers"]))),
            "entry": over(ours, vendor, lambda r: {key: row["longest_entry"] for key, row in r["exceptions"].items()})}
    if not host:
        rows["lost elsewhere"] = over(ours, vendor, lambda r: {"lost": len(r["lost"])})
    words = {"later": "no conversion, callback or return later in its call",
             "lost": "no lost wake-up in the row of the tick that the vendor has not",
             "blocked": "exception 20 blocked no more, no longer", "entry": "no longer exception entry",
             "flash_and_handlers": "no more flash and handler cycles",
             "lost elsewhere": "no lost wake-up in any row that the vendor has not"}
    return rows, {f"moved tick, every step: {words[what]}": not found for what, found in rows.items()}


def host_conditions(a, b, no_more):
    amount, pair = ("n", "cycles", "longest"), (0, 1)
    return {
        "no more points with a lost wake-up": a["points_with_a_lost_wake_up"] <= b["points_with_a_lost_wake_up"],
        "no more lost wake-ups, lost cycles, and no longer lost sleep": no_more("lost", parts=amount),
        "no more lost wake-ups per overlapped conversion": a["lost_per_overlapped"] <= b["lost_per_overlapped"],
        **{f"lost sleeps ended by a {kind}: no more, no longer": no_more("ended_by", kind, parts=amount)
           for kind in a["ended_by"]},
        "lost sleeps in the last row of a pass: no more, no longer": no_more("last_row", parts=amount),
        "cb_row entry after a lost conversion no later (sum, max)": no_more("cb_entry", parts=pair),
        "cb_row return after a lost conversion no later (sum, max)": no_more("cb_return", parts=pair),
        "pass end after a lost conversion no later (sum, max)": no_more("pass_end", parts=pair),
        "a lost sleep inside a pass that a byte ends delays nothing after its row": not a["carried"]}


def same_work(a, b):
    ticks = [side["exceptions"].get(str(mainscan.TICK), {}).get("n", 0) for side in (a, b)]
    return abs(ticks[0] - ticks[1]) <= 1 and all(
        x["n"] == y["n"] for x, y in ((a["frames"], b["frames"]), (a["publish"], b["publish"]),
                                      (a["int_low"], b["int_low"]),
                                      *((a["calls"][name], b["calls"][name]) for name in a["calls"])))


def judge(ours, vendor, host=True, wanted=None):
    a, b = summary(ours), summary(vendor)
    keys = [point_key(record) for record in ours]
    paired = keys == [point_key(record) for record in vendor]

    def no_more(*path, parts):
        mine, theirs = a, b
        for key in path:
            mine, theirs = mine[key], theirs[key]
        return all(mine[part] <= theirs[part] for part in parts)

    def loops(record):
        return Counter(tuple(entry) for entry in record["lost_elsewhere"] if entry[1])
    spread, pairs = ("mean", "max"), [(x, y) for x, y in zip(ours, vendor) if x["whole"] and y["whole"]]
    ticks = any(record.get("offset") is not None for record in ours)
    conditions = {
        "both images ran the same points and every window is whole": paired and bool(ours) and (
            a["whole"] == a["points"] and b["whole"] == b["points"]),
        "every window holds the same frames, calls, reports and ticks": all(same_work(x, y) for x, y in pairs),
        "no panel data missed and no finding of the simulator": not any(
            side[what] for side in (a, b) for what in ("findings", "misses")),
        "no lost wake-up in our flash loops": not a["lost_in_flash"],
        "no lost wake-up in another ROM loop where the vendor has none": paired and not any(
            loops(x) - loops(y) for x, y in pairs),
        "every lost wake-up is explained": not a["unexplained"] and not b["unexplained"]}
    if ticks or host:
        conditions.update({
            "every collision window is measured in steps of one cycle": not a["hits_between_steps"] + b[
                "hits_between_steps"],
            "no wider collision window": a["widest_window"] <= b["widest_window"]})
    if wanted is not None:
        conditions["every point that was asked for is there"] = wanted <= set(keys)
    found = {}
    if ticks:
        found, rows = tick_conditions(ours, vendor, host) if paired else ({}, {"moved tick: the same points": False})
        conditions.update(rows)
    elif host:
        conditions.update(host_conditions(a, b, no_more))
    else:
        conditions["no lost wake-up without host traffic"] = not a["lost"]["n"]
    for what in ("frames", "main_scan", "noise_listen"):
        path = (what,) if what == "frames" else ("calls", what)
        for part, words in (("cycles", "duration"), ("active", "active cycles")):
            conditions[f"{what}: {words} no more (mean, max)"] = no_more(*path, part, parts=spread)
    marks = sorted(key for key in a["by_frame"] if key not in b["by_frame"] or any(
        a["by_frame"][key][part] > b["by_frame"][key][part] for part in spread))
    conditions["frame start, publish and INT edge of every frame no later (mean, max)"] = not marks
    return {"pass": all(conditions.values()), "conditions": conditions, "over": found, "later_marks": marks,
            "ours": a, "vendor": b}


def variants(a, b, header):
    out = []
    if accept.RETURN_CORNER not in header["corner"] and any(any(side["return_hits"].values()) for side in (a, b)):
        out += [f"{header['corner']}{accept.RETURN_CORNER}{variant}" for variant in accept.RETURN_VARIANTS]
    if not header["early"] and (a["open_stalls"] or b["open_stalls"]):
        out.append("--early")
    return out


def unreached(points, ours, vendor):
    rows = [{record["host"] for record in side if record["whole"] and any(row.get("last_row") for row in
                                                                        record["lost"])} for side in (ours, vendor)]
    spans = {}
    for point in points:
        for name in point.get("edges", ()):
            spans.setdefault(name, set()).add(point["host"])
    return sorted(name for name, hosts in spans.items() if name.endswith("last row")
                  and not all(hosts & hit for hit in rows))


def load_hosts(path):
    lines = Path(path).read_text().splitlines()
    records = {}
    for line in lines[1:]:
        try:
            record = json.loads(line)
        except ValueError:
            continue
        records[record["host"]] = record
    return json.loads(lines[0]), records


def uniform_points(points, period=PERIOD_CYCLES):
    points = sorted(set(points))
    if not points:
        return None, []
    base, present, best = points[0], set(points), None
    for step in sorted({point - base for point in points if point > base}):
        grid = [base + k * step for k in range(-(-period // step))]
        if len(grid) >= MIN_UNIFORM and all(point in present for point in grid):
            if best is None or len(grid) > len(best[1]):
                best = (step, grid)
    return best if best else (None, [])


def gate_soundness(header_o, header_r, ours, ref):
    problems = [f"headers differ in {key}" for key in ("scenario", "corner", "frames", "end_ms", "reference", "source",
                                                       "early", "edges") if header_o.get(key) != header_r.get(key)]
    if header_o.get("image") == header_r.get("image"):
        problems.append("both files are of the same image")
    if set(ours) != set(ref):
        problems.append(f"point sets differ: {len(set(ours) ^ set(ref))} shifts in one file only")
    for side, records in (("ours", ours), ("reference", ref)):
        for host, record in records.items():
            if not record.get("whole"):
                problems.append(f"{side} {host}: window not whole")
            elif record.get("findings") or record.get("misses"):
                problems.append(f"{side} {host}: findings {record.get('findings')} misses {record.get('misses')}")
            elif "wprof" not in record or "loops" not in record:
                problems.append(f"{side} {host}: no W profile or loop records")
    return problems


def duration_stats(records, uniform, name):
    calls = [records[host]["calls"][name] for host in sorted(records)]
    mean_rows = [records[host]["calls"][name] for host in uniform]
    n = sum(row["n"] for row in mean_rows)
    return {"(a) duration max": max(row["cycles"][1] for row in calls),
            "(b) duration mean": sum(row["cycles"][0] for row in mean_rows) / n,
            "(c) active max": max(row["active"][1] for row in calls),
            "(d) active mean": sum(row["active"][0] for row in mean_rows) / n}


def wait_stats(hist):
    cycles = sum(c * n for c, n in hist.items())
    if not cycles:
        return {"cycles": 0, "insns": 0, "mean W": 0.0, "max W": 0, "P(W>=1)": 0.0, "P(W>=2)": 0.0,
                "P(W>=3)": 0.0, "fractional insns": 0}
    return {"cycles": cycles, "insns": sum(hist.values()),
            "mean W": sum(c * (c - 1) // 2 * n for c, n in hist.items()) / cycles,
            "max W": max(hist) - 1,
            **{f"P(W>={k})": sum((c - k) * n for c, n in hist.items() if c > k) / cycles for k in (1, 2, 3)},
            "fractional insns": sum(n for c, n in hist.items() if c != int(c))}


def gathered(records, hosts, name, regions):
    out = {}
    for host in hosts:
        for region, rows in records[host]["wprof"][name].items():
            if region in regions:
                for cycles, n in rows:
                    out[cycles] = out.get(cycles, 0) + n
    return out


def instruction_wait(records, uniform, hosts, name):
    out = wait_stats(gathered(records, uniform, name, GATE_REGIONS))
    out["max W"] = wait_stats(gathered(records, hosts, name, GATE_REGIONS))["max W"]
    return out


def other_stats(records, uniform):
    hosts = sorted(records)
    calls = sum(records[host]["calls"]["main_scan"]["n"] for host in uniform)
    return {
        "lost wake-ups": sum(len(records[host]["lost"]) for host in hosts),
        "lost_elsewhere": sum(len(records[host]["lost_elsewhere"]) for host in hosts),
        "IRQ4 blocked cycles mean per run": sum(records[host]["blocked"][0] for host in uniform) / len(uniform),
        "IRQ4 blocked longest stretch": max(records[host]["blocked"][1] for host in hosts),
        "handler+flash in main_scan max": max(records[host]["flash_and_handlers"][1] for host in hosts),
        "handler+flash in main_scan mean": sum(records[host]["flash_and_handlers"][0] for host in uniform) / calls}


def gate_rows(ours, ref, uniform, hosts):
    rows = []
    for name in LOOPS:
        o, r = duration_stats(ours, uniform, name), duration_stats(ref, uniform, name)
        rows += [(f"{name}: {key}", o[key], r[key]) for key in o]
        o, r = instruction_wait(ours, uniform, hosts, name), instruction_wait(ref, uniform, hosts, name)
        rows += [(f"{name}: (e) {key}", o[key], r[key]) for key in GATED_W]
    o, r = other_stats(ours, uniform), other_stats(ref, uniform)
    return rows + [(key, o[key], r[key]) for key in o]


def gate(ours_path, ref_path, out=print):
    header_o, ours = load_hosts(ours_path)
    header_r, ref = load_hosts(ref_path)
    problems = gate_soundness(header_o, header_r, ours, ref)
    hosts = sorted(set(ours) & set(ref))
    step, uniform = uniform_points(hosts)
    if step is None:
        problems.append(f"no uniform grid of at least {MIN_UNIFORM} points over 0..{PERIOD_CYCLES}")
    out(f"{header_o['scenario']}, {header_o['corner']}: {len(hosts)} shifts, uniform step {step} "
        f"({len(uniform)} points, mean), {len(hosts) - len(uniform)} extra (max only)")
    for problem in problems:
        out(f"UNSOUND: {problem}")
    if problems:
        return False, None
    ok = True
    out(f"{'statistic':48} {'ours':>16} {'reference':>16} {'delta':>13}  verdict")
    for label, a, b in gate_rows(ours, ref, uniform, hosts):
        good = a <= b + EPS and not (label in ("lost wake-ups", "lost_elsewhere") and a != 0)
        ok &= good
        out(f"{label:48} {a:16.6f} {b:16.6f} {a - b:+13.6f}  {'PASS' if good else 'FAIL'}")
    for name in LOOPS:
        for side, records in (("ours", ours), ("reference", ref)):
            excluded = {region: sum(c * n for c, n in gathered(records, uniform, name, (region,)).items())
                        for region in EXCLUDED}
            out(f"{name}: {side} cycles not takeable or outside the regions (uniform): "
                + ", ".join(f"{key} {value:.2f}" for key, value in excluded.items()))
    out("not in this sweep: host-off duration <= reference (judged by the host-off runs)")
    out(f"GATE: {'PASS' if ok else 'FAIL'}")
    out("")
    out("Everything below is information, not a gate.")
    region_table(ours, ref, uniform, out)
    sampled_table(ours, ref, uniform, hosts, out)
    return ok, paired_table(ours, ref, out)


def region_table(ours, ref, uniform, out=print):
    out("")
    out("Decomposition by region (uniform points): share of takeable cycles, per-cycle profile")
    verdicts = {}
    for name in LOOPS:
        total = [sum(wait_stats(gathered(records, uniform, name, (region,)))["cycles"] for region in GATE_REGIONS)
                 for records in (ours, ref)]
        out(f"{name}")
        for region in GATE_REGIONS:
            o = wait_stats(gathered(ours, uniform, name, (region,)))
            r = wait_stats(gathered(ref, uniform, name, (region,)))
            worse = [key for key in GATED_W if o["cycles"] and r["cycles"] and o[key] > r[key] + EPS]
            if o["cycles"] and not r["cycles"]:
                worse = [key for key in GATED_W if o[key] > EPS]
            verdicts[(name, region)] = worse
            out(f"  {region:19} share {o['cycles'] / (total[0] or 1):.4f}/{r['cycles'] / (total[1] or 1):.4f} "
                f"cycles {o['cycles']:.0f}/{r['cycles']:.0f} "
                + " ".join(f"{key} {o[key]:.4f}/{r[key]:.4f}" for key in GATED_W)
                + (f"  WORSE: {', '.join(worse)}" if worse else ""))
        for region in GATE_REGIONS:
            o, r = gathered(ours, uniform, name, (region,)), gathered(ref, uniform, name, (region,))
            out(f"    {region} histogram cycles:insns ours/ref "
                + " ".join(f"{c}:{o.get(c, 0)}/{r.get(c, 0)}" for c in sorted(set(o) | set(r))))
    ours_worse = sorted(f"{name} {region}: {', '.join(keys)}" for (name, region), keys in verdicts.items()
                        if keys and region in OUR_REGIONS)
    rom_worse = sorted(f"{name} {region}: {', '.join(keys)}" for (name, region), keys in verdicts.items()
                       if keys and region not in OUR_REGIONS)
    out("per-region worse in our code: " + ("; ".join(ours_worse) or "none"))
    out("per-region worse in ROM code: " + ("; ".join(rom_worse) or "none"))
    return ours_worse, rom_worse


def sampled_table(ours, ref, uniform, hosts, out=print):
    out("")
    out("Sampled per-entry W (information, not a gate)")
    for name in LOOPS:
        rows = []
        for records in (ours, ref):
            waits = [w for host in uniform for w in records[host]["w20s"][name]]
            every = [w for host in hosts for w in records[host]["w20s"][name]]
            n = len(waits) or 1
            rows.append((len(waits), sum(waits) / n, max(every, default=0.0),
                         *(sum(w >= k - EPS for w in waits) / n for k in (1, 2, 3))))
        out(f"  {name}: entries {rows[0][0]}/{rows[1][0]} mean {rows[0][1]:.4f}/{rows[1][1]:.4f} "
            f"max {rows[0][2]:.3f}/{rows[1][2]:.3f} P(W>=1..3) "
            + " ".join(f"{a:.4f}/{b:.4f}" for a, b in zip(rows[0][3:], rows[1][3:])))


PAIRED = (
    ("main_scan max", lambda r: r["calls"]["main_scan"]["cycles"][1]),
    ("main_scan mean", lambda r: r["calls"]["main_scan"]["cycles"][0] / r["calls"]["main_scan"]["n"]),
    ("active max", lambda r: r["calls"]["main_scan"]["active"][1]),
    ("active mean", lambda r: r["calls"]["main_scan"]["active"][0] / r["calls"]["main_scan"]["n"]),
    ("noise_listen max", lambda r: r["calls"]["noise_listen"]["cycles"][1]),
    ("noise_listen mean", lambda r: r["calls"]["noise_listen"]["cycles"][0] / r["calls"]["noise_listen"]["n"]),
    ("handler+flash max", lambda r: r["flash_and_handlers"][1]),
    ("blocked longest", lambda r: r["blocked"][1]))


def paired_table(ours, ref, out=print):
    out("")
    out("Per-shift paired deltas (ours - reference): information, not a gate")
    out(f"{'shift':>6} " + " ".join(f"{name:>17}" for name, _ in PAIRED) + "  lost o/r")
    positive = []
    for host in sorted(set(ours) & set(ref)):
        deltas = [pick(ours[host]) - pick(ref[host]) for _, pick in PAIRED]
        out(f"{host:6d} " + " ".join(f"{d:+17.2f}" for d in deltas)
            + f"  {len(ours[host]['lost'])}/{len(ref[host]['lost'])}")
        positive += [(host, name) for (name, _), d in zip(PAIRED, deltas) if d > EPS]
    counts = {name: sum(1 for _, n in positive if n == name) for name, _ in PAIRED}
    out("shifts with delta > 0: " + ", ".join(f"{key} {value}" for key, value in counts.items()))
    return positive


def worst_by_class(calls):
    out = {}
    for call in calls:
        for key, (_, _, longest) in call["h"].items():
            out[key] = max(out.get(key, 0.0), longest)
    return out


def delta_parts(o_calls, r_calls, r_all):
    def summed_part(calls, part):
        return sum(call["thread"].get(part, 0.0) for call in calls)
    parts = sorted({key for call in o_calls + r_calls for key in call["thread"]})
    out = {"t": sum(call["t"] for call in o_calls) - sum(call["t"] for call in r_calls),
           "wfi": sum(call["wfi"] for call in o_calls) - sum(call["wfi"] for call in r_calls),
           "thread": {part: round(summed_part(o_calls, part) - summed_part(r_calls, part), 2) for part in parts},
           "count": {}, "length": {}, "flags": []}
    classes = {}
    for side, calls in ((0, o_calls), (1, r_calls)):
        for call in calls:
            for key, (n, total, _) in call["h"].items():
                row = classes.setdefault(key, [0, 0.0, 0, 0.0])
                row[2 * side] += n
                row[2 * side + 1] += total
    for key, (no, so, nr, sr) in classes.items():
        mr = sr / nr if nr else (so / no if no else 0.0)
        mo = so / no if no else mr
        if no != nr:
            out["count"][key] = round((no - nr) * mr, 2)
        if no and abs(mo - mr) > EPS:
            out["length"][key] = round(no * (mo - mr), 2)
    worst_o, worst_r = worst_by_class(o_calls), worst_by_class(r_all)
    base_r = {}
    for key, value in worst_r.items():
        base = key.split(" ")[0]
        base_r[base] = max(base_r.get(base, 0.0), value)
    for key, value in worst_o.items():
        bound = worst_r.get(key, base_r.get(key.split(" ")[0]))
        if bound is None or value > bound + EPS:
            out["flags"].append(f"handler {key} longest {value} > reference {bound}")
    conversions = [sum(call["conversions"] or 0 for call in calls) for calls in (o_calls, r_calls)]
    for part in ("flash", "rom", "code"):
        if part in out["thread"] and out["thread"][part] > EPS and conversions[0] <= conversions[1]:
            out["flags"].append(f"thread {part} {out['thread'][part]:+.2f} with conversions "
                                f"{conversions[0]}/{conversions[1]}")
    out["windows"] = [sum(call["windows"] for call in o_calls), sum(call["windows"] for call in r_calls)]
    out["conversions"] = conversions
    out["residual"] = round(out["t"] - out["wfi"] - sum(out["thread"].values())
                            - sum(out["count"].values()) - sum(out["length"].values()), 2)
    return out


def attribute(ours_path, ref_path, out=print):
    _, ours = load_hosts(ours_path)
    _, ref = load_hosts(ref_path)
    _, positive = gate(ours_path, ref_path, out=lambda *_: None)
    if positive is None:
        out("ATTRIBUTION: UNSOUND (run gate for the reason)")
        return False
    out(f"Attribution of every per-shift delta > 0 ({len(positive)} shift and statistic pairs)")
    path_costs = 0
    for host, stat in positive:
        loop = "noise_listen" if stat.startswith("noise_listen") else "main_scan"
        o, r = ours[host]["loops"][loop], ref[host]["loops"][loop]
        if stat.endswith("max") and not stat.startswith(("handler", "blocked")):
            key = (lambda call: call["t"] - call["wfi"]) if stat.startswith("active") else (lambda call: call["t"])
            ko = max(range(len(o)), key=lambda at: key(o[at]))
            kr = max(range(len(r)), key=lambda at: key(r[at]))
            parts, which = delta_parts([o[ko]], [r[kr]], r), f"call {ko} vs {kr}"
        else:
            parts, which = delta_parts(o, r, r), "all calls"
        path_costs += bool(parts["flags"])
        out(f"{host:5d} {stat:17} {which:12} dt {parts['t']:+9.2f} wfi {parts['wfi']:+9.2f} thread {parts['thread']} "
            f"entries {parts['count']} lengths {parts['length']} windows {parts['windows']} "
            f"conv {parts['conversions']} residual {parts['residual']:+.2f}"
            + (f" PATH COST: {'; '.join(parts['flags'])}" if parts["flags"] else ""))
    out(f"ATTRIBUTION: {'FAIL' if path_costs else 'PASS'} ({path_costs} with a path of ours longer)")
    return path_costs == 0


def points_from(text):
    if Path(text).is_file():
        return json.loads(Path(text).read_text())
    out = []
    for part in text.split(","):
        ends = [int(value) for value in part.split(":")]
        out += range(ends[0], ends[1], ends[2] if len(ends) > 2 else 1) if len(ends) > 1 else ends
    return [{"host": host} for host in out]


def write(path, value):
    Path(path).write_text(json.dumps(value, separators=(",", ":")) + "\n")


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="command", required=True)
    ref = sub.add_parser("reference")
    ref.add_argument("--image", default="build")
    ref.add_argument("--scenario", choices=SCENARIOS, required=True)
    ref.add_argument("--corner", required=True)
    ref.add_argument("--pinned")
    ref.add_argument("--host", type=int, default=0)
    ref.add_argument("--end-ms", type=int)
    ref.add_argument("--early", action="store_true")
    ref.add_argument("--out", required=True)
    run = sub.add_parser("sweep")
    run.add_argument("--image", default="build")
    run.add_argument("--reference", required=True)
    run.add_argument("--points", default=f"0:{PERIOD_CYCLES + 1}")
    run.add_argument("--frames", type=int)
    run.add_argument("--end-ms", type=int)
    run.add_argument("--own")
    run.add_argument("--edges", action="store_true")
    run.add_argument("--jobs", type=int, default=MAX_JOBS)
    run.add_argument("--out", required=True)
    probe = sub.add_parser("probe")
    probe.add_argument("reference")
    probe.add_argument("--step", type=int, default=PROBE_STEP)
    probe.add_argument("--out", required=True)
    edges = sub.add_parser("edges")
    edges.add_argument("reference")
    edges.add_argument("probes", nargs="+")
    edges.add_argument("--handler", type=float, default=0)
    edges.add_argument("--out", required=True)
    tick = sub.add_parser("ticks")
    tick.add_argument("references", nargs="+")
    tick.add_argument("--frame", type=int, default=1)
    tick.add_argument("--row", choices=("last", "middle"), default="last")
    tick.add_argument("--read", action="store_true")
    tick.add_argument("--out", required=True)
    over = sub.add_parser("host-over")
    over.add_argument("reference")
    over.add_argument("--frame", type=int, default=1)
    over.add_argument("--row", choices=("last", "middle"), default="last")
    fine = sub.add_parser("refine")
    fine.add_argument("sweeps", nargs="+")
    fine.add_argument("--window", type=int, required=True)
    fine.add_argument("--out", required=True)
    show = sub.add_parser("summary")
    show.add_argument("sweep")
    paired_judge = sub.add_parser("judge")
    paired_judge.add_argument("ours")
    paired_judge.add_argument("vendor")
    paired_judge.add_argument("--points", default=f"0:{PERIOD_CYCLES + 1}")
    for command in ("gate", "attribute"):
        unpaired = sub.add_parser(command)
        unpaired.add_argument("ours")
        unpaired.add_argument("reference")
    args = parser.parse_args()
    if args.command == "gate":
        return 0 if gate(args.ours, args.reference)[0] else 1
    if args.command == "attribute":
        return 0 if attribute(args.ours, args.reference) else 1
    if args.command in ("reference", "sweep"):
        with tempfile.TemporaryDirectory() as tmp:
            image, publish = image_of(args.image, tmp)
            if args.command == "reference":
                pinned = json.loads(Path(args.pinned).read_text()) if args.pinned else None
                write(args.out, reference(image, publish, args.scenario, args.corner, pinned, args.host,
                                          args.end_ms, args.early))
                return 0
            pinned = json.loads(Path(args.reference).read_text())
            own = json.loads(Path(args.own).read_text()) if args.own else None
            return int(bool(sweep(image, publish, pinned, points_from(args.points), args.out, args.jobs, args.frames,
                                  args.end_ms, own, args.edges)))
    if args.command == "probe":
        write(args.out, probe_points(json.loads(Path(args.reference).read_text()), args.step))
    elif args.command == "edges":
        ref = json.loads(Path(args.reference).read_text())
        handler = max(args.handler, ref["geometry"]["byte_handler"])
        spans = [edge_spans(ref, load(path)[1], handler) for path in args.probes]
        print(json.dumps(spans, indent=1))
        named = {}
        for one in spans:
            for name, (low, high) in one.items():
                for host in range(low, high + 1):
                    named.setdefault(host, set()).add(name)
        write(args.out, [{"host": host, "edges": sorted(names)} for host, names in sorted(named.items())])
    elif args.command == "ticks":
        refs = [json.loads(Path(path).read_text()) for path in args.references]
        write(args.out, tick_points(refs, args.frame, args.row, args.read))
    elif args.command == "host-over":
        print(host_over(json.loads(Path(args.reference).read_text()), args.frame, args.row))
    elif args.command == "refine":
        write(args.out, refined([record for path in args.sweeps for record in load(path)[1]], args.window))
    elif args.command == "summary":
        header, records = load(args.sweep)
        print(json.dumps({**header, **summary(records)}, indent=1))
    else:
        (mine, ours), (theirs, vendor) = load(args.ours), load(args.vendor)
        same = all(mine[key] == theirs[key] for key in mine if key not in ("image", "own"))
        points = points_from(args.points)
        spec = SCENARIOS[mine["scenario"]]
        result = judge(ours, vendor, spec["host"], {point_key(point) for point in points})
        missed = unreached(points, ours, vendor)
        moved = any(point.get("edges") or point.get("offset") is not None for point in points)
        result["conditions"].update({
            "one reference, corner and version of the tool": same,
            "two different images": mine["image"] != theirs["image"],
            "as many frames as the scenario asks for": moved or mine["frames"] >= spec["frames"],
            "every edge reaches a lost wake-up in the last row of a pass on both images": not missed})
        result.update({"pass": all(result["conditions"].values()), "edges_without_a_hit": missed,
                       "also_run": variants(result["ours"], result["vendor"], mine)})
        print(json.dumps(result, indent=1))
        return 1 if not result["pass"] else 2 if result["also_run"] else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
