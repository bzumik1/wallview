import argparse
import datetime
import json
import os
import subprocess
import sys
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import core_scenarios
import lockstep
import matrix
import recording
from system import DEFAULTS, REPO, RE_SIM, load_image, load_rom, sha256, vendor_system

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
        totals = {}
        for scenario in args.scenarios:
            system, duration = core_scenarios.build(factory(image), scenario, args.seed, **options_from(args.opt))
            watches = insitu.attach(system, fault=args.fault, only=args.only)
            t0 = time.time()
            system.run_ms(args.ms or duration)
            wall = time.time() - t0
            print(f"{image}: {scenario}, {system.chip.t / 1e9:.0f} ms simulated in {wall:.1f} s wall, "
                  f"findings {len(system.chip.findings)}, "
                  f"resets {[(round(t / 1e9, 1), c) for t, c in system.chip.resets]}")
            for w in watches:
                r = w.stats.row()
                r["image"], r["scenario"] = image, scenario
                rows.append(r)
                tot = totals.setdefault(r["check"], {"compared": 0, "mismatches": 0, "calls": 0})
                for k in tot:
                    tot[k] += r[k]
                if not args.fault:
                    failed += r["mismatches"] > 0
                print(f"  {r['check']:<20} {r['function']:<28} calls {r['calls']:<6} compared {r['compared']:<6} "
                      f"mismatches {r['mismatches']:<4} excluded {r['preempted']:<3} (with difference "
                      f"{r['preempted_with_difference']}) replayed {r['replayed']} skipped {r['skipped']}")
                for ex in r["excluded"]:
                    print(f"     excluded at {ex['t_ms']:.3f} ms: interrupt changed {ex['changed_by_interrupt']}; "
                          f"model difference {ex['fields']}")
                for ex in r["examples"][:1]:
                    if not args.fault:
                        print("     example", ex)
        print(f"{image}: calls {sum(t['calls'] for t in totals.values())}, compared "
              f"{sum(t['compared'] for t in totals.values())} over {len(totals)} functions and "
              f"{len(args.scenarios)} scenarios (calls = function entries seen by the call watches)")
        if args.fault:
            for name, tot in totals.items():
                verdict = "fault caught" if tot["mismatches"] else (
                    "FAULT NOT CAUGHT" if tot["compared"] else "not exercised")
                failed += not tot["mismatches"]
                print(f"  {image} {name:<20} {verdict}")
    if args.json:
        Path(args.json).write_text(json.dumps(rows, indent=1, default=str))
    return 1 if failed else 0


def ram_names():
    names = {}
    path = REPO / "tools" / "touchfw" / "re" / "symbols.tsv"
    for line in path.read_text().splitlines()[1:]:
        f = line.split("\t")
        if len(f) > 2 and f[1] == "ram" and "-" not in f[0]:
            names[int(f[0], 16)] = f[2]
    return names


def cmd_lockstep(args):
    panel, programs, duration = core_scenarios.SCENARIOS[args.scenario](args.seed)
    opts = options_from(args.opt)
    ref = vendor_system(args.a, panel=panel, **opts)
    cand = vendor_system(args.b, panel=panel, **{**opts, **options_from(args.b_opt)})

    def start(system):
        for name, fn, kwargs in programs:
            system.host.start(name, fn, **kwargs)

    names = ram_names() if args.profile == "deep" else None
    lock = lockstep.Lockstep(ref, cand, start, profile=args.profile, resync=args.resync,
                             tol_ps=round(args.time_tol_us * 1e6), names=names)
    t0 = time.time()
    result = lock.run(args.ms or duration)
    result["wall_s"] = round(time.time() - t0, 1)
    result["reproduce"] = {"a": args.a, "b": args.b, "a_sha256": sha256(ref.flash), "b_sha256": sha256(cand.flash),
                           "rom_sha256": sha256(ref.rom), "scenario": args.scenario, "seed": args.seed,
                           "options": ref.options, "b_options": cand.options, "resync": args.resync,
                           "profile": args.profile}
    out = Path(args.out or OUT / f"lockstep-{args.a}-{args.b}-{args.scenario}")
    lockstep.write_outputs(out, lock, result)
    brief = {k: result[k] for k in ("verdict", "reason", "max_shift_us", "events", "digests", "wall_s")}
    if "resync" in result:
        brief["resync"] = {k: result["resync"][k] for k in ("syncs", "skipped_count", "frames_with_difference",
                                                            "frames_timing_only")}
    if "deep" in result:
        brief["deep_frames_with_difference"] = len(result["deep"])
    print(json.dumps({"out": str(out), **brief}, indent=1))
    return 0


def cmd_record(args):
    runs = recording.parse_runs(args.runs) if args.runs else recording.BATCHES[args.batch]
    system = vendor_system(args.image, **options_from(args.opt))
    t0 = time.time()
    tool = recording.run_batch(system, runs)
    wall = time.time() - t0
    out = Path(args.out or OUT / f"record-{args.image}-{args.batch if not args.runs else 'custom'}")
    out.mkdir(parents=True, exist_ok=True)
    (out / "record.txt").write_text("\n".join(tool.out) + "\n")
    trace = recording.trace_json(system, tool, args.image, sha256(system.flash))
    (out / "trace.json").write_text(json.dumps(trace))
    (out / "summary.json").write_text(json.dumps(system.summary(), indent=1, default=str))
    for run in trace["runs"]:
        e = run["expect"]
        print(f"{run['tool']:<6} {' '.join(str(x) for x in run['run']):<22} rc {run['rc']}  dumps {e['dumps']:<5} "
              f"snapshots {e['snapshots']} shift1 {e['shift1']} frame4 {e['frame4']} touch {e['touch']}")
    print(f"{out}: {system.chip.t / 1e9:.0f} ms simulated in {wall:.1f} s wall, findings {len(system.chip.findings)}, "
          f"resets {len(system.chip.resets)}")
    return 0


def twin_set(name, image, options, runs, out):
    system = vendor_system(image, **options)
    tool = recording.run_batch(system, runs)
    trace = recording.trace_json(system, tool, image, sha256(system.flash))
    data = json.dumps(trace).encode()
    (Path(out) / f"{name}.json").write_bytes(data)
    return name, image, options, [r["rc"] for r in trace["runs"]], sha256(data)


def cmd_twin(args):
    import attest
    from concurrent.futures import ProcessPoolExecutor
    out = Path(args.out or OUT / "twin")
    out.mkdir(parents=True, exist_ok=True)
    sets = [s for s in recording.TWIN_SETS if not args.sets or s[0] in args.sets]
    rows = []
    with ProcessPoolExecutor(max_workers=args.jobs) as pool:
        futures = [pool.submit(twin_set, name, image, opts, runs, str(out)) for name, image, opts, runs in sets]
        for fut in futures:
            name, image, opts, rcs, digest = fut.result()
            rows.append({"file": f"{name}.json", "image": image, "options": opts, "rc": rcs, "sha256": digest})
            print(f"{name:<12} {image:<7} rc {rcs} {digest[:16]}", flush=True)
    manifest = {"format": 2, "source_sha256": attest.source_hash(),
                "images": {"vendor": sha256(load_image("vendor")[0]), "S": sha256(load_image("S")[0])},
                "rom_sha256": sha256(load_rom()), "traces": rows}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1) + "\n")
    print(f"{len(rows)} trace files, {sum(len(r['rc']) for r in rows)} runs in {out}")
    return 0 if all(rc == 0 for r in rows for rc in r["rc"]) else 1


def cmd_mutate(args):
    sys.path.insert(0, str(RE_SIM))
    import mutants
    if args.triage:
        return mutants.triage(args, args.json)
    return mutants.run(args, args.json)


def run_step(name, argv, out_json=None):
    t0 = time.time()
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
    r = subprocess.run([sys.executable, "-B", *argv], cwd=REPO, capture_output=True, text=True, env=env)
    data = None
    if out_json and Path(out_json).is_file():
        data = json.loads(Path(out_json).read_text())
    tail = [line for line in (r.stdout + r.stderr).splitlines() if line.strip()][-1:]
    print(f"{'pass' if r.returncode == 0 else 'FAIL'}  {name:<44} {time.time() - t0:7.1f} s  {tail[0][:90] if tail else ''}",
          flush=True)
    return {"name": name, "pass": r.returncode == 0, "wall_s": round(time.time() - t0, 1)}, data


def cmd_verify_all(args):
    import attest
    import platform
    import capstone
    import unicorn
    sim = "tools/touchfw/sim"
    work = OUT / "verify-all"
    work.mkdir(parents=True, exist_ok=True)
    tests, outputs = [], {}
    steps = [
        ("V1 self-tests and frame-source tests", ["-m", "unittest", "discover", "-s", f"{sim}/tests", "-t", f"{sim}/tests"]),
        ("V1 engine mutants", [f"{sim}/tests/engine_mutants.py"]),
        ("vendor parameters against the images", ["-m", "unittest", "discover", "-s", "tools/touchfw/re/sim", "-p",
                                                  "test_vendor_params.py"]),
        ("V2 in-situ checks", [f"{sim}/cstsim.py", "check", "--json", str(work / "check.json")], work / "check.json"),
        ("V2 planted faults", [f"{sim}/cstsim.py", "check", "--fault"]),
        ("V3 null test S against S, re-synchronised", [f"{sim}/cstsim.py", "lockstep", "--a", "S", "--b", "S", "--resync",
                                                       "--out", str(work / "null")], work / "null" / "divergence.json"),
        ("V3 vendor against S", [f"{sim}/cstsim.py", "lockstep", "--a", "vendor", "--b", "S", "--out",
                                 str(work / "vendor-S")], work / "vendor-S" / "divergence.json"),
        ("V8 matrix" + (" (quick rows)" if args.tier == "quick" else ""),
         [f"{sim}/cstsim.py", "matrix", "--json", str(work / "matrix.json")] + (["--quick"] if args.tier == "quick" else []),
         work / "matrix.json"),
        ("V4 calibration mutants", [f"{sim}/cstsim.py", "mutate", "--population", "calibration", "--json",
                                    str(work / "calibration.json")], work / "calibration.json"),
        ("study h3 (S, S6, S7, two fault images)", ["tools/touchfw/re/sim/study_hold.py", "--dev", "h3"]),
        ("study gaps (S, S7, two repetitions)", ["tools/touchfw/re/sim/study_hold.py", "--dev", "gaps", "--images",
                                                 "S,S7", "--reps", "2"]),
        ("study w5b (S, S7, one repetition)", ["tools/touchfw/re/sim/study_hold.py", "--dev", "w5b", "--reps", "1"]),
    ]
    if args.tier == "full":
        steps += [
            ("V4 flash sample", [f"{sim}/cstsim.py", "mutate", "--population", "sample", "--json",
                                 str(work / "sample.json")], work / "sample.json"),
            ("recording twin, short batch", [f"{sim}/cstsim.py", "record", "--batch", "short", "--out",
                                             str(work / "record")], work / "record" / "summary.json"),
            ("V1 QEMU cross-check", [f"{sim}/tests/qemu_cross.py"]),
        ]
    for step in steps:
        name, argv = step[0], step[1]
        result, data = run_step(name, argv, step[2] if len(step) > 2 else None)
        if name.startswith("V3 null") and data:
            result["pass"] = result["pass"] and data["verdict"] == "identical" and len(set(data["digests"])) == 1
            outputs["null_test_digest"] = data["digests"][0]
            outputs["null_test_syncs"] = data["resync"]["syncs"]
        if name.startswith("V3 vendor") and data:
            outputs["vendor_S_verdict"] = data["verdict"]
            outputs["vendor_S_digests"] = data["digests"]
        if name.startswith("V2 in-situ") and data:
            outputs["v2_calls"] = {img: sum(r["calls"] for r in data if r["image"] == img) for img in ("vendor", "S")}
            outputs["v2_mismatches"] = sum(r["mismatches"] for r in data)
        if name.startswith("V4") and data:
            outputs[name] = {"counts": data["counts"], "gate": data["gate"]}
            if name == "V4 flash sample":
                result["pass"] = result["pass"] and data["gate"]["pass"]
        tests.append(result)
    clang = subprocess.run(["clang", "--version"], capture_output=True, text=True).stdout.splitlines()[:1]
    flash_v, flash_s = load_image("vendor")[0], load_image("S")[0]
    att = {
        "tier": args.tier,
        "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d"),
        "source_sha256": attest.source_hash(),
        "images": {"vendor": sha256(flash_v), "S": sha256(flash_s), "rom": sha256(load_rom())},
        "versions": {"python": platform.python_version(), "unicorn": unicorn.__version__,
                     "capstone": capstone.__version__, "clang": clang[0] if clang else None},
        "platform": f"{platform.system()} {platform.machine()}",
        "tests": tests,
        "outputs": outputs,
    }
    path = REPO / attest.ATTESTATIONS / f"{args.tier}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(att, indent=1) + "\n")
    print(f"attestation written to {path.relative_to(REPO)}; {sum(t['pass'] for t in tests)} of {len(tests)} passed")
    return 0 if all(t["pass"] for t in tests) else 1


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
    c.add_argument("--scenarios", nargs="+", default=["standard", "targeted"], choices=sorted(core_scenarios.SCENARIOS))
    c.add_argument("--ms", type=float)
    c.add_argument("--seed", type=int, default=1)
    c.add_argument("--opt", action="append")
    c.add_argument("--only", nargs="*")
    c.add_argument("--fault", action="store_true", help="plant each model's deliberate error; every check must fail")
    c.add_argument("--json")
    c.set_defaults(fn=cmd_check)
    mu = sub.add_parser("mutate", help="V4: vendor mutants against the vendor image in lockstep")
    mu.add_argument("--population", default="calibration", choices=["calibration", "sample"])
    mu.add_argument("--functions", nargs="*")
    mu.add_argument("--per-function", type=int, default=15)
    mu.add_argument("--seed", type=int, default=1)
    mu.add_argument("--scenarios", nargs="+", default=["standard", "targeted", "edges", "palm", "recal", "i2c"])
    mu.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    mu.add_argument("--json")
    mu.add_argument("--triage", help="classify the non-killed mutants of a previous --json result")
    mu.set_defaults(fn=cmd_mutate)
    m = sub.add_parser("matrix", help="V8: fault-injection matrix of model choices")
    m.add_argument("--image", default="S")
    m.add_argument("--rows", nargs="*")
    m.add_argument("--quick", action="store_true", help="only the rows of the quick verification tier")
    m.add_argument("--json")
    m.set_defaults(fn=cmd_matrix)
    ls = sub.add_parser("lockstep", help="two images on the same host script and panel")
    ls.add_argument("--a", default="vendor")
    ls.add_argument("--b", default="S")
    ls.add_argument("--scenario", default="standard", choices=sorted(core_scenarios.SCENARIOS))
    ls.add_argument("--seed", type=int, default=1)
    ls.add_argument("--ms", type=float)
    ls.add_argument("--profile", default="host", choices=["host", "deep"])
    ls.add_argument("--resync", action="store_true", help="copy A's state to B at every quiescent frame boundary")
    ls.add_argument("--time-tol-us", type=float, default=0.0)
    ls.add_argument("--opt", action="append")
    ls.add_argument("--b-opt", action="append")
    ls.add_argument("--out")
    ls.set_defaults(fn=cmd_lockstep)
    k = sub.add_parser("record", help="twin of the recording tool (cstfw-rec) on the engine")
    k.add_argument("--image", default="S")
    k.add_argument("--batch", default="short", choices=sorted(recording.BATCHES))
    k.add_argument("--runs", help="custom runs: 'reset;1,10,300,early;0,60,0,none'")
    k.add_argument("--opt", action="append")
    k.add_argument("--out")
    k.set_defaults(fn=cmd_record)
    tw = sub.add_parser("twin", help="trace set of the recording-tool twin for the fake-bus test (tests/touchfw)")
    tw.add_argument("--out")
    tw.add_argument("--sets", nargs="*")
    tw.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    tw.set_defaults(fn=cmd_twin)
    va = sub.add_parser("verify-all", help="run the verification tier and write the attestation file")
    va.add_argument("--tier", default="quick", choices=["quick", "full"])
    va.set_defaults(fn=cmd_verify_all)
    t = sub.add_parser("selftest", help="V1: core tests on the open test firmware")
    t.set_defaults(fn=cmd_selftest)
    args = p.parse_args()
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
