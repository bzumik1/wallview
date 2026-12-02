import argparse
import glob
import json
import os
import subprocess
import sys
import tempfile

BYTE_MS = 0.09
EDGE_TOL_MS = 1.0
DRIFT_TOL_MS = 5.0
COUNTER_TOL = 2


def classify(b):
    if all(x == 0xA5 for x in b):
        return None
    zero = lambda lo, hi: all(x == 0 for x in b[lo:hi + 1])
    if len(b) == 152:
        if b[104:107] == bytes([0xB4, 0x00, 0x40]):
            return 4, 0
        if zero(104, 151):
            return 1, 0
        if b[103:106] == bytes([0xB4, 0x00, 0x40]):
            return 4, 1
        return (1, 1) if zero(103, 150) else None
    small = sum(1 for x in b[:103] if x <= 2 or x >= 253)
    if zero(208, 210):
        return (1 if zero(104, 207) and small < 90 else 5), 0
    if zero(207, 209):
        return (1 if zero(103, 206) and small < 90 else 5), 1
    return None


def counter(hexstr):
    b = bytes.fromhex(hexstr)
    return int.from_bytes(b[0:4], "big")


def host_format2(run):
    lines = run["lines"]
    resets = [l[0] for l in lines if l[1] == "Z"]
    t_z0 = resets[0]
    edges = [("R" if level else "F", t + t_z0) for t, level in run["int"]]
    host = [(t, "Z", "10", None) for t in resets]
    previous, after_dump = None, False
    for tr in run["transactions"]:
        t0, kind = tr[0] + t_z0, tr[2]
        if kind == "w":
            host.append((t0, "W", tr[3], None))
            previous = tr[3]
            continue
        data = tr[5] if len(tr) > 5 else ""
        if not tr[4]:
            expect = ("N",)
        elif previous == "8001":
            expect = ("P", None, data)
            after_dump = True
        elif previous == "d040":
            expect = ("C", data, after_dump)
            after_dump = False
        elif previous == "d000":
            expect = ("D", data)
        else:
            expect = ("X", data)
        host.append((t0, "R", str(tr[3]), expect))
    host.append((lines[-1][0], "END", "", None))
    return host, edges, t_z0


def build(run, fmt=1):
    if fmt >= 2:
        host, edges, t_z0 = host_format2(run)
        return anchor(host, edges, t_z0)
    lines = run["lines"]
    z0 = next(i for i, l in enumerate(lines) if l[1] == "Z")
    t_z0 = lines[z0][0]
    edges, host = [], []
    after_dump = False
    for line in lines[z0:]:
        t, tag = line[0], line[1]
        if tag == "Z":
            host.append((t, "Z", "10", None))
        elif tag in ("R", "F"):
            edges.append((tag, t))
        elif tag == "C":
            start = t - 14 * BYTE_MS - 0.03
            host.append((start, "W", "d040", None))
            host.append((start + 3 * BYTE_MS, "R", "11", ("C", line[2], after_dump)))
            after_dump = False
        elif tag == "K":
            host.append((t - 0.30, "W", "d1%02x" % line[2], None))
        elif tag == "P":
            mode, t_req0, t_rd1, plen, data = line[2], line[3], line[5], line[6], line[7]
            host.append((t_req0, "W", "8001", None))
            host.append((t_rd1 - (plen + 1) * BYTE_MS, "R", str(plen), ("P", mode, data)))
            after_dump = True
        elif tag == "D":
            t0, t1, data = line[2], line[3], line[4]
            host.append((t0, "W", "d000", None))
            host.append((t1 - 29 * BYTE_MS, "R", "28", ("D", data)))
            host.append((t1 + 0.05, "W", "d000ab", None))
        elif tag == "END":
            host.append((t, "END", "", None))
    return anchor(host, edges, t_z0)


def anchor(host, edges, t_z0):
    host.sort(key=lambda h: h[0])
    reads = []
    actions = []
    nz = 0
    zt = []
    for t, op, arg, kind in host:
        cands = [("E", i, te) for i, (_, te) in enumerate(edges) if te < t - 0.01 or (te <= t and op != "Z")]
        cands += [("Z", i, tz) for i, tz in enumerate(zt) if tz <= t]
        name, idx, at = max(cands, key=lambda c: c[2]) if cands else ("T", 0, t_z0 - 100.0)
        actions.append((t, "%s%d" % (name, idx), round(t - at, 4), op, arg))
        if kind:
            reads.append(kind)
        if op == "Z":
            zt.append(t)
            nz += 1
    return actions, edges, reads, t_z0


def run_replay(binary, actions, env):
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as f:
        for _, anchor, off, op, arg in actions:
            f.write("%s %.4f %s %s\n" % (anchor, max(off, 0.0), op, arg))
        path = f.name
    try:
        out = subprocess.run([binary, "--replay", path], env=dict(os.environ, FAKEBUS=env, FAKEBUS_LOG="/dev/null"),
                             capture_output=True, text=True, timeout=120).stdout
    finally:
        os.unlink(path)
    edges, reads, problems = [], [], []
    for line in out.splitlines():
        f = line.split()
        if f[0] == "E":
            edges.append((f[1], float(f[2])))
        elif f[0] == "S":
            reads.append(bytes.fromhex(f[3]) if len(f) > 3 else b"")
        elif f[0] == "N":
            reads.append(None)
        elif f[0] == "MISSING":
            problems.append("missing chip edge %s" % f[1])
    return edges, reads, problems


def compare(expect_edges, got_edges, expect_reads, got_reads, t_z0, base_shift):
    problems = []
    got = [(k, t - base_shift) for k, t in got_edges]
    if [k for k, _ in got] != [k for k, _ in expect_edges]:
        problems.append("edge sequence differs: twin %s, fake %s" % ("".join(k for k, _ in expect_edges),
                                                                    "".join(k for k, _ in got)))
    else:
        prev = None
        for (k, te), (_, tg) in zip(expect_edges, got):
            if abs(te - tg) > DRIFT_TOL_MS or (prev and abs((te - prev[0]) - (tg - prev[1])) > EDGE_TOL_MS):
                problems.append("edge %s at %.3f ms in the twin, %.3f ms in the fake" % (k, te - t_z0, tg - t_z0))
                break
            prev = (te, tg)
    if len(got_reads) != len(expect_reads):
        problems.append("read count differs: twin %d, fake %d" % (len(expect_reads), len(got_reads)))
    for exp, got_b in zip(expect_reads, got_reads):
        if exp[0] == "N":
            if got_b is not None:
                problems.append("the twin refused a read that the fake served")
            continue
        if got_b is None:
            problems.append("fake NACKed a %s read" % exp[0])
            continue
        if exp[0] == "P":
            want, have = classify(bytes.fromhex(exp[2])), classify(got_b)
            if want != have:
                problems.append("dump class differs: twin %s (mode %s), fake %s" % (want, exp[1], have))
        elif exp[0] == "C":
            want, have = counter(exp[1]), int.from_bytes(got_b[0:4], "big")
            if (want != have) if exp[2] else abs(want - have) > COUNTER_TOL:
                problems.append("counter differs: twin %d, fake %d%s" % (want, have, " (after a dump)" if exp[2] else ""))
        elif exp[0] == "D":
            want = bytes.fromhex(exp[1])
            if want[5] != got_b[5] or want[6] != got_b[6]:
                problems.append("report bytes 5-6 differ: twin %s, fake %s" % (want[5:7].hex(), got_b[5:7].hex()))
    return problems


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--fake", required=True)
    p.add_argument("--twin", required=True)
    p.add_argument("--pattern", default="pS-*.json")
    p.add_argument("--fault", choices=["edgeoffer", "stopflip"])
    p.add_argument("--closed", default="pS-snap.json")
    a = p.parse_args()
    files = sorted(glob.glob(os.path.join(a.twin, a.pattern)))
    if not files:
        print("twin replay: no trace files")
        return 1
    failures = 0
    total = 0
    for path in files:
        data = json.load(open(path))
        opts = data.get("opts", {})
        stop = 1 if opts.get("stop_event") else 0
        if a.fault == "stopflip":
            stop ^= 1
        extra = ",edgeoffer=1" if a.fault == "edgeoffer" else ""
        if data.get("format", 1) >= 2:
            extra += ",intpull=1,resetedges=1"
        for run in data["runs"]:
            total += 1
            actions, expect_edges, expect_reads, t_z0 = build(run, data.get("format", 1))
            base = t_z0 - 100.0
            shifted = [(t - base, an, off, op, arg) for t, an, off, op, arg in actions]
            divs = [0] if opts.get("ram") == "zero" else [0, 1, 2]
            best = None
            for div in divs:
                edges, reads, problems = run_replay(a.fake, shifted, "stop=%d,div=%d,ram=%d%s" % (
                    stop, div, 0 if opts.get("ram") == "zero" else 1, extra))
                problems += compare(expect_edges, edges, expect_reads, reads, t_z0, -base)
                if best is None or len(problems) < len(best[1]):
                    best = (div, problems)
                if not problems:
                    break
            name = "%s %s" % (os.path.basename(path), run["run"])
            if best[1]:
                failures += 1
                print("twin replay FAIL %s: %s" % (name, "; ".join(best[1][:4])))
            else:
                print("twin replay ok   %s (divider %d, %d edges, %d reads)" % (name, best[0], len(expect_edges),
                                                                                 len(expect_reads)))
    print("twin replay: %d runs, %d disagreements" % (total, failures))
    if not a.fault:
        failures += closed_loop(a.fake, sorted(glob.glob(os.path.join(a.twin, a.closed))))
    return 1 if failures else 0


TOOL_SCHEDULE = {"4": "4", "41": "4"}


def tool_lines(fake, args, env):
    out = subprocess.run([fake] + args, env=dict(os.environ, FAKEBUS=env, FAKEBUS_LOG="/dev/null"),
                         capture_output=True, text=True, timeout=120).stdout
    return [l.split() for l in out.splitlines()]


def closed_loop(fake, files):
    failures = 0
    for path in files:
        data = json.load(open(path))
        opts = data.get("opts", {})
        for run in data["runs"]:
            sched, cap_ms, maxd, entry = run["run"]
            if sched not in TOOL_SCHEDULE:
                continue
            args = ["record", TOOL_SCHEDULE[sched], str(cap_ms // 1000), str(maxd), entry]
            env = "stop=%d,div=0,ram=0%s" % (1 if opts.get("stop_event") else 0,
                                             ",intpull=1" if data.get("format", 1) >= 2 else "")
            mine = tool_lines(fake, args, env)
            lines = run["lines"]
            twin_k = [l[2] for l in lines if l[1] == "K"]
            tool_k = [int(f[2][2:], 16) for f in mine if f[0] == "K" and f[3] == "sent"]
            twin_p = [(l[2], 152 if l[6] <= 152 else 270) for l in lines if l[1] == "P"]
            tool_p = [(int(f[1]), int(f[6])) for f in mine if f[0] == "P"]
            last_z = max(i for i, l in enumerate(lines) if l[1] == "Z")
            twin_restore = [l[1] for l in lines[last_z:] if l[1] in ("D", "C")]
            zs = [i for i, f in enumerate(mine) if f[0] == "Z"]
            tool_restore = [f[0] for f in mine[zs[-1]:] if f[0] in ("D", "C")] if zs else []
            problems = []
            if twin_k != tool_k:
                problems.append("mode commands: twin %s, tool %s" % (twin_k, tool_k))
            if twin_p != tool_p:
                problems.append("dumps: twin %s, tool %s" % (twin_p, tool_p))
            if twin_restore != tool_restore:
                problems.append("restore: twin %s, tool %s" % (twin_restore, tool_restore))
            name = "%s %s" % (os.path.basename(path), run["run"])
            if problems:
                failures += 1
                print("closed loop FAIL %s: %s" % (name, "; ".join(problems)))
            else:
                print("closed loop ok   %s as %s" % (name, " ".join(args)))
    return failures


if __name__ == "__main__":
    sys.exit(main())
