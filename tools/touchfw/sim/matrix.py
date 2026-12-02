import hashlib
import json
import os
import statistics
from concurrent.futures import ProcessPoolExecutor

from chip import MS

DUMP_RUNS = [("record", "4", 10, 1, "early"), ("record", "1", 2, 20, "early"), ("record", "15", 120, 10, "late")]

ROWS = [
    ("0x40001080 trigger", "standard", [({"trigger": "H-a"}, "base"), ({"trigger": "H-b"}, "identical"),
                                        ({"trigger": "H-c"}, "identical"), ({"trigger": "H-d"}, "hang")]),
    ("start while busy (H-b)", "standard", [({"trigger": "H-b", "busy": "restart"}, "base"),
                                            ({"trigger": "H-b", "busy": "ignore"}, "slow-frames"),
                                            ({"trigger": "H-b", "busy": "ignore", "irq_lines": "pulse"}, "hang"),
                                            ({"trigger": "H-b", "busy": "queue"}, "differ")]),
    ("watchdog count K", "watchdog", [({"watchdog_k": 1}, "base"), ({"watchdog_k": 0}, "early-reset"),
                                      ({"watchdog_k": 2}, "times")]),
    ("timer reload restarts the period", "watchdog", [({"reload_restarts": True}, "base"),
                                                      ({"reload_restarts": False}, "differ")]),
    ("STOP event", "standard", [({"stop_event": False}, "base"), ({"stop_event": True}, "differ")]),
    ("RAM at reset", "standard", [({"ram_policy": "zero"}, "base"), ({"ram_policy": "kept"}, "identical"),
                                  ({"ram_policy": "random", "ram_seed": 1}, "differ"),
                                  ({"ram_policy": "random", "ram_seed": 2}, "differ"),
                                  ({"ram_policy": "random", "ram_seed": 3}, "differ")]),
    ("interrupt take point", "standard", [({"take_point": "block"}, "base"), ({"take_point": "instr"}, "differ")]),
    ("I2C stretch or deadline", "standard", [({"i2c_timing": "stretch"}, "base"),
                                             ({"i2c_timing": "deadline"}, "identical")]),
    ("listen conversion length", "standard", [({"q_listen_us": 60}, "base"), ({"q_listen_us": 30}, "differ"),
                                              ({"q_listen_us": 120}, "differ")]),
    ("CPU clock and flash wait states", "standard", [({}, "base"), ({"flash_fetch_ws": 0.74}, "differ"),
                                                     ({"f_cpu_hz": 16_130_000}, "differ")]),
    ("interrupt lines level or pulse", "standard", [({"irq_lines": "level"}, "base"),
                                                    ({"irq_lines": "pulse"}, "identical")]),
    ("mode-6 conversion duration (0x40001086 = 0x81)", "mode6stay", [({"d81_us": 0}, "watchdog-reset"),
                                                                     ({"d81_us": 60}, "no-watchdog")]),
    ("mode 1, then D1 09 (probe runs 72, 73)", "probe72", [({}, "no-watchdog")]),
    ("timer after a deep-sleep wake (probe runs 100-102)", "sleepreads", [({"timer_after_wake": "reload"}, "no-watchdog"),
                                                                         ({"timer_after_wake": "resume"},
                                                                          "watchdog-reset")]),
    ("dumps: STOP event", "dumps", [({"stop_event": False}, "base"), ({"stop_event": True}, "shifted")]),
    ("dumps: RAM at reset", "dumps", [({"ram_policy": "zero"}, "base"), ({"ram_policy": "kept"}, "differ"),
                                      ({"ram_policy": "random", "ram_seed": 1}, "frame4"),
                                      ({"ram_policy": "random", "ram_seed": 2}, "frame4")]),
    ("dumps: 0x40001080 trigger", "dumps", [({"trigger": "H-a"}, "base"), ({"trigger": "H-b"}, "identical"),
                                            ({"trigger": "H-c"}, "identical")]),
    ("dumps: start while busy (H-b)", "dumps", [({"trigger": "H-b", "busy": "restart"}, "base"),
                                                ({"trigger": "H-b", "busy": "queue"}, "differ")]),
    ("dumps: I2C stretch or deadline", "dumps", [({"i2c_timing": "stretch"}, "base"),
                                                 ({"i2c_timing": "deadline"}, "identical")]),
]


def metrics(system):
    lines = system.host.lines
    d_lines = [l for l in lines if l[0] == "D"]
    edges = system.int_edges
    lows = [(f, r) for (f, lf), (r, lr) in zip(edges, edges[1:]) if lf == 0 and lr == 1]
    rises = [(r, f) for (r, lr), (f, lf) in zip(edges, edges[1:]) if lr == 1 and lf == 0]
    rest = [f - r for r, f in rises if 750 * MS < r < 1500 * MS]
    first_low = next(((round(f / MS, 3), round((r - f) / MS, 3)) for f, r in lows if f > 100 * MS), None)
    starts = [t for t in system.frame_starts if 300 * MS <= t <= 650 * MS]
    idle = [(b - a) / MS for a, b in zip(starts, starts[1:])]
    return {
        "content": system.host_digest(False),
        "times": system.host_digest(True),
        "reports": len(d_lines),
        "pressed": sum(1 for l in d_lines if l[3] > 0),
        "resets": [(round(t / MS, 2), c) for t, c in system.chip.resets],
        "first_low_ms": first_low,
        "rise_to_fall_ms": round(statistics.median(rest) / MS, 4) if rest else None,
        "idle_period_ms": round(statistics.median(idle), 3) if idle else None,
        "frames": system.timer.reload_count,
        "findings": sorted({f["kind"] for f in system.chip.findings}),
        "overruns": system.i2c.overruns,
    }


def digest(obj):
    return hashlib.sha256(json.dumps(obj, default=str).encode()).hexdigest()[:16]


def dump_metrics(system, tool):
    trs = system.host.transactions
    content = [(tr["messages"], tr["ok"], tr["reads"]) for tr in trs]
    times = [(tr["t0"], tr["t1"]) for tr in trs] + system.int_edges
    runs = []
    for run in tool.runs:
        lo, hi = run["records"]
        records = tool.records[lo:hi]
        dumps = [r[1] for r in records if r[0] == "P" and r[1]["len"] == 270]
        ps = [r[1] for r in records if r[0] == "P"]
        gaps = [(b["t0"] - a["t2"]) / MS for a, b in zip(dumps, dumps[1:])]
        falls = [(p["tf"] - p["t2"]) / MS for p in ps if p["tf"]]
        first_c = ps[0]["counter"] if ps else None
        runs.append({"run": " ".join(str(x) for x in run["run"]), "rc": run["rc"], "dumps": run["expect"]["dumps"],
                     "snapshots": run["expect"]["snapshots"], "shift1": run["expect"]["shift1"],
                     "frame4": run["expect"]["frame4"], "first_c": first_c,
                     "gap_ms": round(statistics.median(gaps), 3) if gaps else None,
                     "fall_ms": round(statistics.median(falls), 3) if falls else None})
    return {
        "content": digest(content),
        "times": digest(times),
        "reports": sum(r["dumps"] for r in runs),
        "pressed": 0,
        "resets": [(round(t / MS, 2), c) for t, c in system.chip.resets if c != "reset line"],
        "first_low_ms": None,
        "rise_to_fall_ms": None,
        "idle_period_ms": None,
        "frames": system.timer.reload_count,
        "findings": sorted({f["kind"] for f in system.chip.findings}),
        "overruns": system.i2c.overruns,
        "runs": runs,
    }


def run_variant(image, scenario, opts):
    from system import vendor_system
    if scenario == "dumps":
        import recording
        system = vendor_system(image, **opts)
        tool = recording.run_batch(system, DUMP_RUNS)
        return dump_metrics(system, tool)
    import core_scenarios
    system, duration = core_scenarios.build(lambda panel=None, **o: vendor_system(image, panel=panel, **o),
                                            scenario, **opts)
    system.run_ms(duration)
    return metrics(system)


def expected(kind, base, m, verdict_text):
    watchdog = [t for t, c in m["resets"] if c == "watchdog"]
    if kind == "base":
        return verdict_text == "baseline"
    if kind == "identical":
        return verdict_text.startswith("host identical")
    if kind == "times":
        return verdict_text.startswith("same host bytes, times differ")
    if kind == "differ":
        return verdict_text.startswith("host bytes differ")
    if kind == "hang":
        return m["reports"] == 0 and bool(watchdog)
    if kind == "early-reset":
        return bool(watchdog) and watchdog[0] < 20 + 110
    if kind == "shifted":
        return verdict_text.startswith("host bytes differ") and all(
            r["shift1"] == r["dumps"] + r["snapshots"] and r["fall_ms"] < 1 for r in m["runs"])
    if kind == "slow-frames":
        return bool(m["idle_period_ms"]) and m["idle_period_ms"] > 1.2 * base["idle_period_ms"]
    if kind == "watchdog-reset":
        return bool(watchdog)
    if kind == "no-watchdog":
        return not watchdog
    if kind == "frame4":
        return verdict_text.startswith("host bytes differ") and any(r["frame4"] for r in m["runs"])
    raise ValueError(kind)


def verdict(base, other):
    if other["content"] != base["content"]:
        host = "host bytes differ"
    elif other["times"] != base["times"]:
        host = "same host bytes, times differ"
    else:
        host = "host identical"
    extra = [k for k in ("resets", "findings", "overruns") if other[k] != base[k]]
    return host + (f" ({', '.join(extra)} differ)" if extra else "")


QUICK = ("0x40001080 trigger", "watchdog count K", "timer reload restarts the period",
         "mode-6 conversion duration (0x40001086 = 0x81)", "mode 1, then D1 09 (probe runs 72, 73)",
         "timer after a deep-sleep wake (probe runs 100-102)")


def main(args, factory):
    wanted = args.rows or (QUICK if getattr(args, "quick", False) else None)
    rows = [r for r in ROWS if not wanted or r[0] in wanted]
    jobs = []
    workers = max(1, (os.cpu_count() or 2) // 2)
    with ProcessPoolExecutor(max_workers=workers) as pool:
        for name, scenario, variants in rows:
            for opts, kind in variants:
                jobs.append((name, scenario, opts, kind, pool.submit(run_variant, args.image, scenario, opts)))
        results = [(name, scenario, opts, kind, fut.result()) for name, scenario, opts, kind, fut in jobs]
    table = []
    base = {}
    failures = 0
    for name, scenario, opts, kind, m in results:
        if name not in base:
            base[name] = m
        v = "baseline" if base[name] is m else verdict(base[name], m)
        ok = expected(kind, base[name], m, v)
        failures += not ok
        v = v if ok else f"UNEXPECTED (expected {kind}): {v}"
        table.append({"row": name, "scenario": scenario, "variant": opts, "expected": kind, "verdict": v, **m})
        if "runs" in m:
            print(f"{name:<34} {json.dumps(opts):<44} {v:<30} resets {m['resets']} findings {m['findings']}")
            for r in m["runs"]:
                print(f"    {r['run']:<20} rc {r['rc']} dumps {r['dumps']:<3} snapshots {r['snapshots']} "
                      f"shift1 {r['shift1']:<3} frame4 {r['frame4']!s:<5} first C {r['first_c']} "
                      f"gap {r['gap_ms']} ms read end to fall {r['fall_ms']} ms")
            continue
        print(f"{name:<34} {json.dumps(opts):<44} {v:<30} reports {m['reports']:<4} pressed {m['pressed']:<4} "
              f"resets {m['resets']} first_low {m['first_low_ms']} rise_to_fall {m['rise_to_fall_ms']} "
              f"idle_period {m['idle_period_ms']} frames {m['frames']} findings {m['findings']}")
    if args.json:
        with open(args.json, "w") as f:
            json.dump(table, f, indent=1)
    print(f"{len(table)} runs, {failures} unexpected")
    return 1 if failures else 0
