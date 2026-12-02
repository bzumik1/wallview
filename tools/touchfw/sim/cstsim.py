import argparse
import json
import sys
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import core_scenarios
import matrix
from system import DEFAULTS, REPO, RE_SIM, vendor_system

OUT = REPO / "out" / "touchfw-sim"


def parse_value(text):
    for conv in (int, float):
        try:
            return conv(text, 0) if conv is int else conv(text)
        except ValueError:
            pass
    if text in ("true", "false"):
        return text == "true"
    return text


def options_from(pairs):
    opts = {}
    for pair in pairs or ():
        key, _, value = pair.partition("=")
        if key not in DEFAULTS:
            raise SystemExit(f"unknown option {key}; known: {', '.join(sorted(DEFAULTS))}")
        opts[key] = parse_value(value)
    return opts


def factory(image):
    return lambda panel=None, **options: vendor_system(image, panel=panel, **options)


def cmd_run(args):
    system, duration = core_scenarios.build(factory(args.image), args.scenario, args.seed, **options_from(args.opt))
    t0 = time.time()
    system.run_ms(args.ms or duration)
    wall = time.time() - t0
    out = system.write_outputs(args.out or OUT / f"run-{args.image}-{args.scenario}")
    s = system.summary()
    print(json.dumps({"out": str(out), "wall_s": round(wall, 1), "simulated_ms": s["t_ms"], "frames": s["frames"],
                      "conversions": s["conversions"], "resets": s["resets"], "findings": len(s["findings"]),
                      "reports": sum(1 for line in system.host.lines if line[0] == "D"),
                      "host_digest": s["host_digest"]}, indent=1))
    return 0


def cmd_check(args):
    sys.path.insert(0, str(RE_SIM))
    import insitu
    rows = []
    failed = 0
    for image in args.images:
        system, duration = core_scenarios.build(factory(image), args.scenario, args.seed, **options_from(args.opt))
        watches = insitu.attach(system, fault=args.fault, only=args.only)
        t0 = time.time()
        system.run_ms(args.ms or duration)
        wall = time.time() - t0
        print(f"{image}: {args.scenario}, {system.chip.t / 1e9:.0f} ms simulated in {wall:.1f} s wall, "
              f"findings {len(system.chip.findings)}, resets {[(round(t / 1e9, 1), c) for t, c in system.chip.resets]}")
        for w in watches:
            r = w.stats.row()
            r["image"] = image
            rows.append(r)
            flag = ""
            if args.fault:
                flag = "  fault caught" if r["mismatches"] else ("  FAULT NOT CAUGHT" if r["compared"] else "  not exercised")
                failed += r["compared"] > 0 and r["mismatches"] == 0
            else:
                failed += r["mismatches"] > 0
            print(f"  {r['check']:<20} {r['function']:<28} calls {r['calls']:<6} compared {r['compared']:<6} "
                  f"mismatches {r['mismatches']:<4} preempted {r['preempted']:<4} (with difference "
                  f"{r['preempted_with_difference']}) skipped {r['skipped']}{flag}")
            for ex in r["examples"][:1]:
                if not args.fault:
                    print("     example", ex)
    if args.json:
        Path(args.json).write_text(json.dumps(rows, indent=1, default=str))
    return 1 if failed else 0


def cmd_matrix(args):
    return matrix.main(args, factory(args.image))


def cmd_selftest(args):
    suite = unittest.defaultTestLoader.discover(str(HERE / "tests"), pattern="test_core.py",
                                                top_level_dir=str(HERE / "tests"))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def main():
    p = argparse.ArgumentParser(description="CST226SE touch controller simulator")
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run", help="run one image on a core scenario")
    r.add_argument("--image", default="S")
    r.add_argument("--scenario", default="standard", choices=sorted(core_scenarios.SCENARIOS))
    r.add_argument("--ms", type=float)
    r.add_argument("--seed", type=int, default=1)
    r.add_argument("--opt", action="append", help="model option key=value")
    r.add_argument("--out")
    r.set_defaults(fn=cmd_run)
    c = sub.add_parser("check", help="V2: the re/emu per-function models inside a whole run")
    c.add_argument("--images", nargs="+", default=["vendor", "S"])
    c.add_argument("--scenario", default="standard", choices=sorted(core_scenarios.SCENARIOS))
    c.add_argument("--ms", type=float)
    c.add_argument("--seed", type=int, default=1)
    c.add_argument("--opt", action="append")
    c.add_argument("--only", nargs="*")
    c.add_argument("--fault", action="store_true", help="plant each model's deliberate error; every check must fail")
    c.add_argument("--json")
    c.set_defaults(fn=cmd_check)
    m = sub.add_parser("matrix", help="V8: fault-injection matrix of model choices")
    m.add_argument("--image", default="S")
    m.add_argument("--rows", nargs="*")
    m.add_argument("--json")
    m.set_defaults(fn=cmd_matrix)
    t = sub.add_parser("selftest", help="V1: core tests on the open test firmware")
    t.set_defaults(fn=cmd_selftest)
    args = p.parse_args()
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
