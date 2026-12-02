import json
import os
import statistics
from concurrent.futures import ProcessPoolExecutor

from chip import MS

ROWS = [
    ("0x40001080 trigger", "standard", [{"trigger": "H-a"}, {"trigger": "H-b"}, {"trigger": "H-c"}, {"trigger": "H-d"}]),
    ("start while busy (H-b)", "standard", [{"trigger": "H-b", "busy": "restart"}, {"trigger": "H-b", "busy": "ignore"},
                                            {"trigger": "H-b", "busy": "queue"}]),
    ("watchdog count K", "watchdog", [{"watchdog_k": 1}, {"watchdog_k": 0}, {"watchdog_k": 2}]),
    ("timer reload restarts the period", "watchdog", [{"reload_restarts": True}, {"reload_restarts": False}]),
    ("STOP event", "standard", [{"stop_event": False}, {"stop_event": True}]),
    ("RAM at reset", "standard", [{"ram_policy": "zero"}, {"ram_policy": "kept"}, {"ram_policy": "random", "ram_seed": 1},
                                  {"ram_policy": "random", "ram_seed": 2}, {"ram_policy": "random", "ram_seed": 3}]),
    ("interrupt take point", "standard", [{"take_point": "block"}, {"take_point": "instr"}]),
    ("I2C stretch or deadline", "standard", [{"i2c_timing": "stretch"}, {"i2c_timing": "deadline"}]),
    ("listen conversion length", "standard", [{"q_listen_us": 60}, {"q_listen_us": 30}, {"q_listen_us": 120}]),
    ("CPU clock and flash wait states", "standard", [{}, {"flash_fetch_ws": 0.74}, {"f_cpu_hz": 16_130_000}]),
]


def metrics(system):
    lines = system.host.lines
    d_lines = [l for l in lines if l[0] == "D"]
    edges = system.int_edges
    lows = [(f, r) for (f, lf), (r, lr) in zip(edges, edges[1:]) if lf == 0 and lr == 1]
    rises = [(r, f) for (r, lr), (f, lf) in zip(edges, edges[1:]) if lr == 1 and lf == 0]
    rest = [f - r for r, f in rises if 750 * MS < r < 1500 * MS]
    first_low = next(((round(f / MS, 3), round((r - f) / MS, 3)) for f, r in lows if f > 100 * MS), None)
    return {
        "content": system.host_digest(False),
        "times": system.host_digest(True),
        "reports": len(d_lines),
        "pressed": sum(1 for l in d_lines if l[3] > 0),
        "resets": [(round(t / MS, 2), c) for t, c in system.chip.resets],
        "first_low_ms": first_low,
        "rise_to_fall_ms": round(statistics.median(rest) / MS, 4) if rest else None,
        "frames": system.timer.reload_count,
        "findings": sorted({f["kind"] for f in system.chip.findings}),
        "overruns": system.i2c.overruns,
    }


def run_variant(image, scenario, opts):
    import core_scenarios
    from system import vendor_system
    system, duration = core_scenarios.build(lambda panel=None, **o: vendor_system(image, panel=panel, **o),
                                            scenario, **opts)
    system.run_ms(duration)
    return metrics(system)


def verdict(base, other):
    if other["content"] != base["content"]:
        host = "host bytes differ"
    elif other["times"] != base["times"]:
        host = "same host bytes, times differ"
    else:
        host = "host identical"
    extra = [k for k in ("resets", "findings", "overruns") if other[k] != base[k]]
    return host + (f" ({', '.join(extra)} differ)" if extra else "")


def main(args, factory):
    rows = [r for r in ROWS if not args.rows or r[0] in args.rows]
    jobs = []
    workers = max(1, (os.cpu_count() or 2) // 2)
    with ProcessPoolExecutor(max_workers=workers) as pool:
        for name, scenario, variants in rows:
            for opts in variants:
                jobs.append((name, scenario, opts, pool.submit(run_variant, args.image, scenario, opts)))
        results = [(name, scenario, opts, fut.result()) for name, scenario, opts, fut in jobs]
    table = []
    base = {}
    for name, scenario, opts, m in results:
        if name not in base:
            base[name] = m
        v = "baseline" if base[name] is m else verdict(base[name], m)
        table.append({"row": name, "scenario": scenario, "variant": opts, "verdict": v, **m})
        print(f"{name:<34} {json.dumps(opts):<44} {v:<30} reports {m['reports']:<4} pressed {m['pressed']:<4} "
              f"resets {m['resets']} first_low {m['first_low_ms']} rise_to_fall {m['rise_to_fall_ms']} "
              f"frames {m['frames']} findings {m['findings']}")
    if args.json:
        with open(args.json, "w") as f:
            json.dump(table, f, indent=1)
    return 0
