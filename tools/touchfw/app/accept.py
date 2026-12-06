#!/usr/bin/env python3
import argparse
import datetime
import hashlib
import json
import platform
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SIM = REPO / "tools" / "touchfw" / "sim"
ATTESTATIONS = HERE / "attestation"
HASHED = ("tools/touchfw/app", "tools/touchfw/sim", "tools/touchfw/cstimg.py")
SKIPPED = ("tools/touchfw/app/attestation/", "tools/touchfw/sim/attestation/")
RAM_POLICIES = ("zero", "kept", "random")
CFG_FRAME_PERIOD = 0x1604 + 0x6B


def source_files(repo=REPO):
    out = []
    for top in HASHED:
        root = repo / top
        paths = [root] if root.is_file() else sorted(root.rglob("*"))
        for path in paths:
            rel = path.relative_to(repo).as_posix()
            if (not path.is_file() or rel.startswith(SKIPPED) or "__pycache__" in path.parts
                    or path.name.startswith(".") or path.suffix == ".pyc"):
                continue
            out.append(rel)
    return out


def source_hash(repo=REPO):
    h = hashlib.sha256()
    for rel in source_files(repo):
        h.update(f"{rel}\0{hashlib.sha256((repo / rel).read_bytes()).hexdigest()}\n".encode())
    return h.hexdigest()


def check(step, repo=REPO):
    path = repo / "tools" / "touchfw" / "app" / "attestation" / f"{step}.json"
    if not path.is_file():
        print(f"no attestation for {step}; run tools/touchfw/app/accept.py run --step {step} locally")
        return 1
    att = json.loads(path.read_text())
    problems = []
    tree = source_hash(repo)
    if att.get("source_sha256") != tree:
        problems.append(f"source hash {tree[:16]} does not match the attested {str(att.get('source_sha256'))[:16]}")
    failed = [c["name"] for c in att.get("checks", []) if not c.get("pass")]
    if failed:
        problems.append("failed in the attestation: " + ", ".join(failed))
    if not att.get("checks"):
        problems.append("the attestation lists no checks")
    problems += image_problems(att)
    for p in problems:
        print(p)
    print(f"{step} attestation of {att.get('date')}: {'matches the tree' if not problems else 'NOT valid'}")
    return 1 if problems else 0


def image_problems(att):
    sys.path.insert(0, str(HERE))
    import build
    compiler = build.compiler_version()
    if compiler != att.get("compiler"):
        print(f"image not rebuilt: this compiler ({compiler}) is not the attested one ({att.get('compiler')})")
        return []
    with tempfile.TemporaryDirectory() as tmp:
        summary, _ = build.build(att.get("variant", "vendor"), tmp)
        image = Path(summary["image"]).read_bytes()
    digest = hashlib.sha256(image).hexdigest()
    if digest != att.get("image_sha256"):
        return [f"a fresh build gives image {digest[:16]}, the attested image is {str(att.get('image_sha256'))[:16]}"]
    print(f"a fresh build reproduces the attested image {digest[:16]}")
    return []


def sim_imports():
    sys.path.insert(0, str(SIM))
    import chip
    import core_scenarios
    import recording
    import system
    return chip, core_scenarios, recording, system


def run_scenario(image_path, name, ram_policy):
    chip, core_scenarios, _, system = sim_imports()
    factory = lambda panel=None, **options: system.vendor_system(str(image_path), panel=panel, **options)
    sim, duration = core_scenarios.build(factory, name, 1, ram_policy=ram_policy)
    sim.run_ms(duration)
    resets = [(round(t / chip.MS, 2), cause) for t, cause in sim.chip.resets]
    return sim, resets


def scenario_check(image_path, name, ram_policy, expected_resets):
    sim, resets = run_scenario(image_path, name, ram_policy)
    causes = sorted({cause for _, cause in resets})
    unexpected = [r for r in resets if r[1] not in expected_resets]
    ok = not sim.chip.findings and not unexpected and sim.timer.reload_count > 0
    return {"name": f"{name} ram={ram_policy}", "pass": ok, "frames": sim.timer.reload_count,
            "findings": [f["kind"] for f in sim.chip.findings[:10]], "reset_causes": causes,
            "unexpected_resets": unexpected, "host_errors": len(sim.host.errors),
            "host_content_digest": sim.host_digest(False)}


def step0_probe(runner, prog, out):
    MS = 10 ** 9

    def read(reg, n):
        tr = yield ("xfer", [("w", [reg >> 8, reg & 0xFF]), ("r", n)])
        return bytes(tr["reads"][0]) if tr["ok"] and tr["reads"] else None

    def write(*data):
        tr = yield ("xfer", [("w", list(data))])
        return tr

    yield ("reset", 10 * MS)
    yield ("sleep", 60 * MS)
    out["d101"] = (yield from write(0xD1, 0x01))["ok"]
    yield ("sleep", 10 * MS)
    out["d1f0"] = yield from read(0xD1F0, 32)
    out["d220"] = yield from read(0xD220, 33)
    out["block1"] = yield from read(0xD040, 13)
    yield ("sleep", 100 * MS)
    out["block2"] = yield from read(0xD040, 6)
    out["outside_d300"] = yield from read(0xD300, 4)
    out["outside_1234"] = yield from read(0x1234, 4)
    yield from write(0xD0, 0x4B, 0x01)
    out["d04b_written"] = yield from read(0xD04B, 1)
    yield from write(0xD0, 0x4B, 0x00)
    out["d109"] = (yield from write(0xD1, 0x09))["ok"]
    yield ("sleep", 50 * MS)
    out["before_halt"] = yield from read(0xD040, 6)
    tr = yield from write(0xD1, 0x0E)
    out["d10e"] = tr["ok"]
    out["d10e_t_ps"] = tr["t1"]
    yield ("sleep", 100 * MS)
    out["after_halt"] = yield from read(0xD040, 6)


def counter(block):
    if block is None or len(block) < 6:
        return None, False
    value = int.from_bytes(block[:4], "big")
    return value, ((sum(block[:4]) + 0xA5) & 0xFFFF) == int.from_bytes(block[4:6], "big")


def probe_check(image_path):
    chip, _, _, system = sim_imports()
    image = image_path.read_bytes()
    sim = system.vendor_system(str(image_path))
    out = {}
    prog = sim.host.start("step0", step0_probe, out=out)
    while not prog.done and sim.chip.t < 2000 * chip.MS:
        sim.run_ms(sim.chip.t / chip.MS + 50)
    c1, ok1 = counter(out.get("block1"))
    c2, ok2 = counter(out.get("block2"))
    c3, ok3 = counter(out.get("before_halt"))
    c4, ok4 = counter(out.get("after_halt"))
    block1 = out.get("block1") or bytes(13)
    second = int.from_bytes(block1[7:11], "little")
    halt_t = out.get("d10e_t_ps") or 0
    watchdog = [t for t, cause in sim.chip.resets if cause == "watchdog" and t >= halt_t]
    reset_after_ms = (watchdog[0] - halt_t) / chip.MS if watchdog else None
    per_100ms = (c2 - c1) if c1 is not None and c2 is not None else None
    expected_per_100ms = 100 / (image[CFG_FRAME_PERIOD] * 0.993 + 0.15)
    items = {
        "D101 accepted": out.get("d101") is True,
        "D1F0-D20F equal image 0x1de0-0x1dff": out.get("d1f0") == image[0x1DE0:0x1E00],
        "D220-D240 equal image 0x1dc0-0x1de0": out.get("d220") == image[0x1DC0:0x1DE1],
        "D040 check bytes valid": ok1 and ok2 and ok3 and ok4,
        "D040 counter rate": per_100ms is not None and abs(per_100ms - expected_per_100ms) <= 2,
        "D046 = 2, D04B = 0, D04C = 0xa8": block1[6] == 2 and block1[11] == 0 and block1[12] == 0xA8,
        "D047-D04A second counter next to D040": c1 is not None and abs(second - c1) <= 1,
        "A5 filler outside the windows": out.get("outside_d300") == b"\xa5" * 4
                                         and out.get("outside_1234") == b"\xa5" * 4,
        "D04B writable": out.get("d04b_written") == b"\x01",
        "D109 accepted": out.get("d109") is True,
        "D10E resets through the watchdog within 3 ms": out.get("d10e") is True and reset_after_ms is not None
                                                         and reset_after_ms <= 3.0,
        "counter restarts after the D10E reset": c4 is not None and c3 is not None and c4 < c3 and c4 < 20,
        "no findings": not sim.chip.findings,
    }
    return {"name": "step0 probe", "pass": all(items.values()), "items": items,
            "d040_per_100ms": per_100ms, "expected_per_100ms": round(expected_per_100ms, 2),
            "d10e_reset_after_ms": None if reset_after_ms is None else round(reset_after_ms, 3),
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def record_check(image_path):
    _, _, recording, system = sim_imports()
    sim = system.vendor_system(str(image_path))
    tool = recording.run_batch(sim, [("reset",)])
    rcs = [r["rc"] for r in tool.runs]
    return {"name": "record twin reset (info rows)", "pass": rcs == [0] and not sim.chip.findings, "rc": rcs,
            "findings": [f["kind"] for f in sim.chip.findings[:10]]}


def run(step, image_path, variant, write):
    _, _, _, system = sim_imports()
    sys.path.insert(0, str(HERE))
    import build
    image = image_path.read_bytes()
    checks = []
    for policy in RAM_POLICIES:
        checks.append(scenario_check(image_path, "idle", policy, {"reset line"}))
        checks.append(scenario_check(image_path, "i2c", policy, {"reset line", "watchdog"}))
    checks.append(probe_check(image_path))
    checks.append(record_check(image_path))
    for c in checks:
        print(f"{'PASS' if c['pass'] else 'FAIL'} {c['name']}" + (
            f" frames {c['frames']} findings {c['findings']} resets {c['reset_causes']}" if "frames" in c else ""))
        for item, ok in c.get("items", {}).items():
            print(f"     {'ok ' if ok else 'BAD'} {item}")
    att = {"format": 1, "step": step, "date": datetime.date.today().isoformat(),
           "source_sha256": source_hash(), "variant": variant, "compiler": build.compiler_version(),
           "image_sha256": hashlib.sha256(image).hexdigest(),
           "rom_sha256": hashlib.sha256(system.load_rom()).hexdigest(),
           "python": sys.version.split()[0], "platform": f"{platform.system()} {platform.machine()}",
           "checks": checks}
    if write:
        ATTESTATIONS.mkdir(exist_ok=True)
        (ATTESTATIONS / f"{step}.json").write_text(json.dumps(att, indent=1, default=str) + "\n")
    return 0 if all(c["pass"] for c in checks) else 1


def main():
    p = argparse.ArgumentParser(description="emulator acceptance of the route A application (our image only)")
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--step", default="step0", choices=["step0"])
    r.add_argument("--cfg", default="vendor", choices=["vendor", "S"])
    r.add_argument("--image", help="default: out/touchfw-app/<cfg>/app.bin")
    r.add_argument("--write", action="store_true", help="write tools/touchfw/app/attestation/<step>.json")
    c = sub.add_parser("check")
    c.add_argument("--step", default="step0")
    args = p.parse_args()
    if args.cmd == "check":
        return check(args.step)
    image = Path(args.image or REPO / "out" / "touchfw-app" / args.cfg / "app.bin")
    return run(args.step, image, args.cfg, args.write)


if __name__ == "__main__":
    sys.exit(main())
