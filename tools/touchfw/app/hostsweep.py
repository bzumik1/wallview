import argparse
import hashlib
import json
import os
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
REFINE_MARGIN = 10
FINGERS = accept.WAIT_THREE_FINGERS
SCENARIOS = {
    "driver": {"fingers": accept.FIRST_FRAMES_FINGER, "after_ms": 0, "frames": 3, "end_ms": 350, "host": True},
    "three": {"fingers": FINGERS, "after_ms": 299, "frames": 12, "end_ms": 718, "host": True},
    "palm": {"fingers": accept.PALM_RUN_FINGERS, "after_ms": 999, "frames": 12, "end_ms": 1275, "host": True},
    "idle host-off": {"fingers": (), "after_ms": 299, "frames": 12, "end_ms": 480, "host": False},
    "three host-off": {"fingers": FINGERS, "after_ms": 299, "frames": 12, "end_ms": 900, "host": False},
    "palm host-off": {"fingers": accept.PALM_RUN_FINGERS, "after_ms": 999, "frames": 12, "end_ms": 1500,
                      "host": False}}
SOURCES = ("hostsweep.py", "mainscan.py", "accept.py", "rom.py", "../sim/chip.py", "../sim/periph.py",
           "../sim/host.py", "../sim/system.py", "../sim/frontend.py")
POINT = ("host", "periods", "tick")


class Swept(Exception):
    pass


def source_digest():
    h = hashlib.sha256()
    for name in SOURCES:
        h.update((HERE / name).read_bytes())
    return h.hexdigest()


def point_key(point):
    return tuple(point.get(name) or 0 if name != "tick" else point.get(name) for name in POINT)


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


class Forks:
    def __init__(self, points, after_ps, host, jobs):
        self.points, self.after_ps, self.host, self.jobs = points, after_ps, host, jobs
        self.point, self.at, self.failed, self.started = {}, None, 0, None

    def attach(self, sim, events, profile, log):
        import rom
        self.sim, self.profile = sim, profile
        self.frames = lambda: len(events.events.get("frame_start", ()))
        self.calls = CallLog(sim, log, {name: rom.BY_SYMBOL[f"rom_{name}"].address
                                        for name in ("main_scan", "noise_listen")})
        if not self.host or any(point.get("tick") is not None for point in self.points):
            sim.chip.schedule(self.after_ps, self.split, owner="accept")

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


def run_point(image, publish, name, corner, table, forks, end_ms=None):
    spec = SCENARIOS[name]
    scenario = (name, spec["fingers"], end_ms or spec["end_ms"], spec["host"])
    return accept.frames_run(image, publish, scenario, table, corner, TAIL_MS, irq_latency_ps=forks,
                             attach=forks.attach)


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
                                                     "wait": 0, "longest_wait": 0, "refetched": 0, "again": 0,
                                                     "exposure": 0, "to": Counter()})
        row["n"] += 1
        row["entry"] += handler["entry"]
        row["body"] += own[0] - handler["entry"]
        row["return"] += own[1] - own[0]
        row["longest"] = max(row["longest"], own[1])
        if handler["arrival"] is not None:
            wait = (handler["begin"] - handler["arrival"]) / cycle_ps
            row["wait"] += wait
            row["longest_wait"] = max(row["longest_wait"], wait)
        row["refetched"] += handler["refetched"]
        row["again"] += bool(handler["again"])
        row["exposure"] += handler["exposure"]
        row["to"][handler["to"]] += 1
        if handler["behind"]:
            chains[f"{handler['exc']} behind {handler['behind']['exc']}"] += 1
        if handler["outer"]:
            nested[f"{handler['exc']} in {handler['outer']['exc']}"] += 1
    for row in kinds.values():
        row.update({key: round(value, 2) for key, value in row.items() if key != "to"})
    return {"exceptions": kinds, "chains": chains, "nested": nested,
            "exception_cycles": round(sum(row[part] for row in kinds.values() for part in ("entry", "body", "return")),
                                      2)}


def summarise(run, calls, first, frames):
    cycle_ps = run["cycle_ps"]
    starts = run["events_all"].get("frame_start", [])
    whole = len(starts) > first + frames
    if not whole:
        return {"whole": False, "frame_starts": len(starts)}
    window = starts[first:first + frames + 1]
    low, high = window[0], window[-1]
    sleeps = [sleep for sleep in calls.sleeps if sleep[1] > low and sleep[0] < high]

    def slept(a, b):
        return sum(max(min(end, b) - max(t, a), 0) for t, end in sleeps)

    def frame_of(t):
        return bisect_right(starts, t) - 1 - first

    def spans(pairs):
        return {"n": len(pairs), "cycles": both([(b - a) / cycle_ps for a, b in pairs]),
                "active": both([(b - a - slept(a, b)) / cycle_ps for a, b in pairs])}
    marks = {}
    for what, kind in (("publish", "publish"), ("int_low", "int 0")):
        times = inside(run["events_all"].get(kind, []), low, high)
        marks[what] = {"n": len(times), "at": both([t / cycle_ps for t in times]),
                       "in_frame": both([(t - starts[frame_of(t) + first]) / cycle_ps for t in times])}
    lost = [row for row in lost_rows(run, frame_of) if 0 <= row["frame"] < frames]
    elsewhere = [[frame_of(t), loop, row] for t, (_, loop, row) in zip(run["lost_ps"], run["lost_all"])
                 if loop != mainscan.LOOP_WFI and low <= t < high]
    ends = [t for call in run["main_scan"]["calls"] for t in call["ends"] if low <= t < high]
    bursts = [(t0, t1) for t0, t1, _ in transfers(run) if t1 > low and t0 < high]
    counts = [run["counts"]["frame_start"][at] for at in (first, first + frames)]
    regions = [run["rom_frames_all"][at] for at in (first, first + frames)]
    return {
        "whole": True, "from": round(low / cycle_ps, 2), "to": round(high / cycle_ps, 2),
        "frames": spans(list(zip(window, window[1:]))), **marks,
        "calls": {name: spans([pair for pair in pairs if low <= pair[0] < high]) for name, pairs in calls.calls.items()},
        **exception_rows(run, low, high), "conversions": len(ends),
        "overlapped": sum(any(a <= t <= b for a, b in bursts) for t in ends), "transfers": len(bursts),
        "lost": lost, "lost_elsewhere": elsewhere,
        "fetch": dict(zip(accept.COUNT_KEYS, (b - a for a, b in zip(*counts)))),
        "blocked": [round(regions[1]["blocked"]["cycles"] - regions[0]["blocked"]["cycles"], 2),
                    round(regions[1]["blocked"]["longest"], 2)],
        "instructions": {**{region: regions[1]["regions"][region]["insns"] - regions[0]["regions"][region]["insns"]
                            for region in accept.ROM_REGIONS},
                         "flash handler": regions[1]["flash handler"] - regions[0]["flash handler"]},
        "findings": len(run["findings"]), "misses": run["misses"]}


def transfers(run):
    out, totals = {}, transfer_events(run)
    for handler in run["log"]["handlers"]:
        if handler["exc"] == mainscan.BYTE and handler["source"] and handler["arrival"] is not None:
            out.setdefault(handler["source"][0], []).append(handler["arrival"])
    return [(times[0], times[-1], totals[key] + 1) for key, times in sorted(out.items())]


def geometry(run, calls, first, frames):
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
            "listens": cycles([t1 for t0, t1 in calls.calls["noise_listen"] if low <= t0 < high]),
            "ticks": cycles([h["begin"] for h in handlers if h["exc"] == mainscan.TICK and low <= h["begin"] < high]),
            "tick_handler": longest(mainscan.TICK), "byte_handler": longest(mainscan.BYTE)}


def reference(image, publish, name, corner, pinned=None, host=0):
    spec = SCENARIOS[name]
    table = {tuple(key): (t0, t1, kind, tuple(rows)) for key, t0, t1, kind, rows in pinned["table"]} if pinned else {}
    forks = Forks((), spec["after_ms"] * accept.MS_PS, spec["host"], 1)
    forks.point = {"host": host}
    run = run_point(image, publish, name, corner, table, forks)
    first = pinned["first"] if pinned else max(forks.at[1] - 1, 0)
    record = summarise(run, forks.calls, first, spec["frames"])
    if not record["whole"]:
        raise SystemExit(f"{name}, {corner}: {record['frame_starts']} frame starts, {first + spec['frames'] + 1} needed")
    return {"scenario": name, "corner": corner, "image": image_digest(image), "host": host, "first": first,
            "frames": spec["frames"], "cycle_ps": run["cycle_ps"],
            "frame_starts": [round(t / run["cycle_ps"], 2) for t in
                             run["events_all"]["frame_start"][first:first + spec["frames"] + 1]], "geometry": geometry(run, forks.calls, first, spec["frames"]),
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


def sweep(image, publish, pinned, points, path, jobs=MAX_JOBS, frames=None, end_ms=None):
    name, corner = pinned["scenario"], pinned["corner"]
    spec, frames = SCENARIOS[name], frames or pinned["frames"]
    at = max((frame_at(pinned, point["tick"]) for point in points if point.get("tick") is not None), default=0)
    end_ms = end_ms or window_end(pinned, at + frames)
    table = {tuple(key): (t0, t1, kind, tuple(rows)) for key, t0, t1, kind, rows in pinned["table"]}
    content = {key: pinned[key] for key in ("scenario", "corner", "first", "table")}
    header = {"scenario": name, "corner": corner, "frames": frames, "end_ms": end_ms, "image": image_digest(image),
              "source": source_digest(), "reference": hashlib.sha256(json.dumps(content).encode()).hexdigest()}
    done = existing(Path(path), header)
    groups, failed = {}, 0
    for point in points:
        key = point_key(point)
        if key not in done:
            done.add(key)
            groups.setdefault(point.get("host", 0) if point.get("tick") is not None else None, []).append(point)
    for host, group in groups.items():
        after = spec["after_ms"] * accept.MS_PS if host is None else (
            min(point["tick"] for point in group) * pinned["cycle_ps"] - TICK_LEAD_PS)
        forks = Forks(group, after, spec["host"], min(jobs, MAX_JOBS))
        forks.point = {"host": host or 0}
        parent = os.getpid()
        try:
            run = run_point(image, publish, name, corner, table, forks, end_ms)
            first = pinned["first"]
            if host is not None:
                first += frame_at(pinned, group[0]["tick"])
            record = summarise(run, forks.calls, first, frames)
            if host is not None and record["whole"]:
                record["call"] = geometry(run, forks.calls, first, frames)["calls"][0]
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


def frame_at(pinned, tick):
    calls = pinned["geometry"]["calls"]
    return max(bisect_right([call["from"] for call in calls], tick) - 1, 0)


def last_rows(call):
    return [at for at in range(1, len(call["returns"]))
            if at + 1 >= len(call["starts"]) or call["starts"][at + 1] > call["returns"][at]]


def conversions_of(call):
    last = last_rows(call)[0]
    return {"last": last, "middle": (last + 1) // 2}


def edge_points(pinned, longest_handler):
    call, out = pinned["geometry"]["calls"][0], {}
    last = last_rows(call)
    rows = {"last": last, "middle": [at for at in range(1, len(call["ends"])) if at not in last]}
    bursts = [burst for burst in pinned["geometry"]["transfers"] if burst[0] < call["to"]][:2]
    for what, wanted in rows.items():
        for name, (start, end, _) in zip(("report", "acknowledge"), bursts):
            for edge, at in (("first", start), ("last", end)):
                shifts = [call["ends"][row] - at for row in wanted
                          if call["ends"][row] - at - longest_handler - EDGE_BEFORE > EARLIEST_CYCLES]
                if shifts:
                    out[f"{name} {edge} event, {what} row"] = [round(min(shifts) - longest_handler) - EDGE_BEFORE,
                                                               round(min(shifts)) + EDGE_AFTER]
    return out


def tick_points(refs, frame, what, host=0):
    calls = [ref["geometry"]["calls"][frame] for ref in refs]
    handler = max(ref["geometry"]["tick_handler"] for ref in refs)
    at = conversions_of(calls[0])[what]
    ended = [call["returns"][at - 1] for call in calls]
    converted = [call["ends"][at] for call in calls]
    spans = [(round(ended[0] - handler), round(max(ended)) + EDGE_AFTER),
             (round(min(converted) - handler) - EDGE_BEFORE, round(max(converted)) + EDGE_AFTER)]
    return [{"host": host, "tick": tick} for tick in sorted({tick for low, high in spans
                                                             for tick in range(low, high + 1)})]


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
    return json.loads(lines[0]), [out[key] for key in sorted(out, key=lambda key: (key[0], key[1], key[2] or 0))]


def total(rows):
    rows = list(rows)
    return {"n": len(rows), "cycles": round(sum(row["slept"] for row in rows), 2),
            "longest": max((row["slept"] for row in rows), default=0)}


def ended_by(row):
    if row["by"] != mainscan.BYTE:
        return {mainscan.TICK: "tick", mainscan.CONVERSION: "conversion"}[row["by"]]
    return "last byte" if not row["left"] else "byte"


def clusters(records):
    seen = {}
    for record in records:
        for row in record["lost"]:
            seen.setdefault((row["frame"], row["conversion"]), set()).add(record["host"])
    out = {}
    for key, hosts in seen.items():
        widths, hosts = [], sorted(hosts)
        for host in hosts:
            if widths and host == last + 1:
                widths[-1] += 1
            else:
                widths.append(1)
            last = host
        out[key] = max(widths)
    return out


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
    widths = clusters(whole)
    kinds = sorted({exc for record in whole for exc in record["exceptions"]})
    return {
        "points": len(records), "whole": len(whole), "points_with_a_lost_wake_up": sum(bool(r["lost"]) for r in whole),
        "lost": total(known), "unexplained": len(lost) - len(known), "conversions": sum(r["conversions"] for r in whole),
        "overlapped": overlapped, "lost_per_overlapped": len(known) / overlapped if overlapped else 0,
        "ended_by": {kind: total(row for row in known if ended_by(row) == kind)
                     for kind in ("byte", "last byte", "conversion", "tick")},
        "last_row": total(last),
        "cb_entry": both([row["cb_entry"] for row in known]), "cb_return": both([row["cb_return"] for row in known]),
        "pass_end": both([row["cb_return"] for row in last]),
        "carried": sum(row["carried"] and not row["last_row"] and ended_by(row) == "byte" for row in known),
        "widest_window": max(widths.values(), default=0), "windows": len(widths),
        "lost_in_flash": sum(not loop for r in whole for _, loop, _ in r["lost_elsewhere"]),
        "lost_in_other_rom": sum(bool(loop) for r in whole for _, loop, _ in r["lost_elsewhere"]),
        "frames": {what: averaged(whole, "frames", what) for what in ("cycles", "active")},
        "publish": {what: averaged(whole, "publish", what) for what in ("at", "in_frame")},
        "int_low": {what: averaged(whole, "int_low", what) for what in ("at", "in_frame")},
        "calls": {name: {what: averaged(whole, "calls", name, what) for what in ("cycles", "active")}
                  for name in ("main_scan", "noise_listen")},
        "window_end": both([record["to"] for record in whole]),
        "exception_cycles": both([record["exception_cycles"] for record in whole]),
        "exceptions": {exc: summed([r["exceptions"].get(exc, {}) for r in whole],
                                   lambda row: {key: row[key] for key in ("n", "entry", "body", "return", "wait",
                                                                          "refetched", "again", "exposure") if row})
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
        if "call" not in a or "call" not in b:
            continue
        for what in ("starts", "ends", "cb", "returns", "to"):
            mine, theirs = (side["call"][what] if what != "to" else [side["call"]["to"]] for side in (a, b))
            out += [[a["host"], a["tick"], what, at, round(x - y, 2)]
                    for at, (x, y) in enumerate(zip(mine, theirs)) if x > y]
            if len(mine) != len(theirs):
                out.append([a["host"], a["tick"], what, "count", len(mine) - len(theirs)])
    return out


def judge(ours, vendor, host=True):
    a, b = summary(ours), summary(vendor)
    paired = [point_key(record) for record in ours] == [point_key(record) for record in vendor]

    def no_more(*path, parts):
        mine, theirs = a, b
        for key in path:
            mine, theirs = mine[key], theirs[key]
        return all(mine[part] <= theirs[part] for part in parts)

    def loops(record):
        return Counter(tuple(entry) for entry in record["lost_elsewhere"] if entry[1])
    amount, spread, pair = ("n", "cycles", "longest"), ("mean", "max"), (0, 1)
    conditions = {
        "both images ran the same points and every window is whole": paired and bool(ours) and (
            a["whole"] == a["points"] and b["whole"] == b["points"]),
        "no lost wake-up in our flash loops": not a["lost_in_flash"],
        "no lost wake-up in another ROM loop where the vendor has none": paired and not any(
            loops(x) - loops(y) for x, y in zip(ours, vendor) if x["whole"] and y["whole"]),
        "every lost wake-up is explained": not a["unexplained"]}
    if host:
        conditions.update({
            "no more points with a lost wake-up": a["points_with_a_lost_wake_up"] <= b["points_with_a_lost_wake_up"],
            "no more lost wake-ups, lost cycles, and no longer lost sleep": no_more("lost", parts=amount),
            "no more lost wake-ups per overlapped conversion": a["lost_per_overlapped"] <= b["lost_per_overlapped"],
            **{f"lost sleeps ended by a {kind}: no more, no longer": no_more("ended_by", kind, parts=amount)
               for kind in a["ended_by"]},
            "lost sleeps in the last row of a pass: no more, no longer": no_more("last_row", parts=amount),
            "cb_row entry after a lost conversion no later (sum, max)": no_more("cb_entry", parts=pair),
            "cb_row return after a lost conversion no later (sum, max)": no_more("cb_return", parts=pair),
            "pass end after a lost conversion no later (sum, max)": no_more("pass_end", parts=pair),
            "a lost sleep inside a pass that a byte ends delays nothing after its row": not a["carried"],
            "no wider collision window": a["widest_window"] <= b["widest_window"]})
    else:
        conditions["no lost wake-up without host traffic"] = not a["lost"]["n"]
    for what in ("frames", "main_scan", "noise_listen"):
        path = (what,) if what == "frames" else ("calls", what)
        for part, words in (("cycles", "duration"), ("active", "active cycles")):
            conditions[f"{what}: {words} no more (mean, max)"] = no_more(*path, part, parts=spread)
    for what in ("publish", "int_low"):
        conditions[f"{what}: as often and no later (mean, max)"] = a[what]["at"]["n"] == b[what]["at"]["n"] and (
            no_more(what, "at", parts=spread))
    conditions["the window ends no later (sum, max)"] = no_more("window_end", parts=pair)
    moved = later(ours, vendor) if paired else []
    if any("call" in record for record in ours):
        conditions["no conversion, callback or return later with a moved tick"] = paired and not moved
    return {"pass": all(conditions.values()), "conditions": conditions, "later": moved, "ours": a, "vendor": b}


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
    ref.add_argument("--out", required=True)
    run = sub.add_parser("sweep")
    run.add_argument("--image", default="build")
    run.add_argument("--reference", required=True)
    run.add_argument("--points", default=f"0:{PERIOD_CYCLES + 1}")
    run.add_argument("--frames", type=int)
    run.add_argument("--end-ms", type=int)
    run.add_argument("--jobs", type=int, default=MAX_JOBS)
    run.add_argument("--out", required=True)
    edges = sub.add_parser("edges")
    edges.add_argument("references", nargs="+")
    edges.add_argument("--handler", type=float, default=0)
    edges.add_argument("--out", required=True)
    tick = sub.add_parser("ticks")
    tick.add_argument("references", nargs="+")
    tick.add_argument("--frame", type=int, default=1)
    tick.add_argument("--row", choices=("last", "middle"), default="last")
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
    gate = sub.add_parser("judge")
    gate.add_argument("ours")
    gate.add_argument("vendor")
    args = parser.parse_args()
    if args.command in ("reference", "sweep"):
        with tempfile.TemporaryDirectory() as tmp:
            image, publish = image_of(args.image, tmp)
            if args.command == "reference":
                pinned = json.loads(Path(args.pinned).read_text()) if args.pinned else None
                write(args.out, reference(image, publish, args.scenario, args.corner, pinned, args.host))
                return 0
            pinned = json.loads(Path(args.reference).read_text())
            return int(bool(sweep(image, publish, pinned, points_from(args.points), args.out, args.jobs, args.frames,
                                  args.end_ms)))
    if args.command == "edges":
        refs = [json.loads(Path(path).read_text()) for path in args.references]
        handler = max([args.handler] + [one["geometry"]["byte_handler"] for one in refs])
        spans = [edge_points(one, handler) for one in refs]
        print(json.dumps(spans, indent=1))
        write(args.out, [{"host": host} for host in sorted({
            host for one in spans for low, high in one.values() for host in range(low, high + 1)})])
    elif args.command == "ticks":
        refs = [json.loads(Path(path).read_text()) for path in args.references]
        write(args.out, tick_points(refs, args.frame, args.row, refs[0]["host"]))
    elif args.command == "host-over":
        print(host_over(json.loads(Path(args.reference).read_text()), args.frame, args.row))
    elif args.command == "refine":
        write(args.out, refined([record for path in args.sweeps for record in load(path)[1]], args.window))
    elif args.command == "summary":
        header, records = load(args.sweep)
        print(json.dumps({**header, **summary(records)}, indent=1))
    else:
        (mine, ours), (theirs, vendor) = load(args.ours), load(args.vendor)
        same = all(mine[key] == theirs[key] for key in mine if key != "image")
        result = judge(ours, vendor, SCENARIOS[mine["scenario"]]["host"])
        result["conditions"]["one reference, corner and version of the tool"] = same
        result["pass"] = result["pass"] and same
        print(json.dumps(result, indent=1))
        return int(not result["pass"])
    return 0


if __name__ == "__main__":
    sys.exit(main())
