import argparse
import os
import re
import statistics
import sys

BAD_V = ("framing", "eaten", "norelease")
S2_FALL_MS = (-0.2, 1.1)


def lines_of(path):
    try:
        return [l.split() for l in open(path, errors="replace").read().splitlines() if l.strip()]
    except OSError:
        return None


def items(run):
    out = []
    for raw in open(os.path.join(run, "batch")).read().splitlines():
        words = raw.split()
        if not words:
            continue
        if words[0] == "at":
            words = words[2:]
        if words and words[0] == "ifnot-frame4":
            words = words[1:]
        out.append(words)
    return out


def runs_after_resets(rows):
    parts, cur = [], None
    for f in rows:
        if f[0] == "Z":
            cur = []
            parts.append(cur)
        elif cur is not None:
            cur.append(f)
    return parts


def restore_counters_ok(part):
    cs = [f for f in part if f[0] == "C"]
    if len(cs) < 3:
        return "fewer than three counter reads after the reset"
    c = [int(f[3]) for f in cs[-3:]]
    if any(f[4] != "ok" for f in cs[-3:]):
        return "a bad check sum in the restore check"
    if c[0] > 60 or any(x >= 200 for x in c) or c[1] < c[0] + 5 or c[2] < c[1] + 5:
        return "restore counters %s do not start low and rise by 5" % c
    return None


def not_s2(rows):
    end = next((f for f in rows if f[0] == "T" and len(f) > 4 and f[3] == "end"), None)
    if end is None:
        return "no end line"
    shift1 = dict(x.split("=", 1) for x in end[6:] if "=" in x).get("shift1")
    if shift1 != "0":
        return "shift1=%s" % shift1
    for f in rows:
        if f[0] != "P":
            continue
        if f[5] == "0":
            return "a P line without a fall"
        fall = (int(f[5]) - int(f[4])) / 1e6
        if not S2_FALL_MS[0] <= fall <= S2_FALL_MS[1]:
            return "read end to fall %.2f ms" % fall
    return None


def last_try(run, n):
    t = 1
    while os.path.exists(os.path.join(run, "out", "%d-%d.txt" % (n, t + 1))):
        t += 1
    return t


def measured(rows):
    ms = lambda a, b: (int(b) - int(a)) / 1e6
    out = {}
    ks = [i for i, f in enumerate(rows) if f[0] == "K" and f[2] == "d10c" and f[3] == "sent"]
    if ks:
        r = next((f for f in rows[ks[0]:] if f[0] == "R"), None)
        if r:
            out["SIM-U2-3 K d10c to next R (ms)"] = "%.2f" % ms(rows[ks[0]][1], r[1])
    p1 = [i for i, f in enumerate(rows) if f[0] == "P" and f[1] == "1"]
    if p1:
        c = next((f for f in rows[p1[0]:] if f[0] == "C"), None)
        if c:
            out["SIM-U2-6 first C after first P 1"] = c[3]
        gaps = [ms(rows[a][4], rows[b][2]) for a, b in zip(p1, p1[1:])]
        if gaps:
            out["SIM-U2-9 median req_start(k+1) - read_end(k) (ms)"] = "%.2f" % statistics.median(gaps)
        falls = [ms(rows[i][4], rows[i][5]) for i in p1 if rows[i][5] != "0"]
        if falls:
            out["SIM-U2-10 median read_end to fall (ms)"] = "%.2f" % statistics.median(falls)
    return out


def check(run, dmesg):
    stops = {k: [] for k in range(1, 6)}
    result = open(os.path.join(run, "guard.result")).read().strip() if os.path.exists(os.path.join(run, "guard.result")) else ""
    log = open(os.path.join(run, "guard.log")).read().splitlines() if os.path.exists(os.path.join(run, "guard.log")) else []
    if not result.startswith("ok; driver bound, input device yes"):
        stops[1].append("guard.result is '%s'" % result)
    if not log or not log[0].endswith(" root /"):
        stops[1].append("first guard.log line does not end with 'root /'")
    if not any(l.endswith(" lock released") for l in log):
        stops[1].append("guard.log has no 'lock released'")
    if dmesg != "clean":
        stops[1].append("dmesg shows touch errors")
    files = sorted(os.listdir(os.path.join(run, "out")))
    for name in files:
        rows = lines_of(os.path.join(run, "out", name)) or []
        if any(f[0] == "V" and len(f) > 2 and f[2] == "stopmodel" for f in rows):
            why = not_s2(rows)
            if why:
                stops[3].append("%s: V stopmodel, not S2 (%s)" % (name, why))
        for f in rows:
            if f[0] in ("U", "X", "M"):
                stops[3].append("%s: %s line" % (name, f[0]))
            elif f[0] == "V" and len(f) > 2 and f[2] in BAD_V:
                stops[3].append("%s: V %s" % (name, f[2]))
            elif f[0] == "T" and len(f) > 4 and f[3] == "restore" and f[4] != "ok":
                stops[2].append("%s: restore %s" % (name, f[4]))
        if "restore" in name:
            for part in runs_after_resets(rows):
                why = restore_counters_ok(part)
                if why:
                    stops[2].append("%s: %s" % (name, why))
    report = {}
    for n, it in enumerate(items(run), 1):
        if it[0] != "record":
            continue
        t = last_try(run, n)
        name = "%d-%d.txt" % (n, t)
        rows = lines_of(os.path.join(run, "out", name))
        if rows is None:
            stops[2].append("%s missing" % name)
            continue
        for k in range(1, t + 1):
            m = [l for l in log if re.search(r" item %d try %d rc (\d+):" % (n, k), l)]
            rc = re.search(r" rc (\d+):", m[-1]).group(1) if m else None
            if rc != "0":
                stops[2].append("item %d try %d exit code %s" % (n, k, rc))
        parts = runs_after_resets(rows)
        if parts:
            why = restore_counters_ok(parts[-1])
            if why:
                stops[2].append("%s own restore: %s" % (name, why))
        end = next((f for f in rows if f[0] == "T" and len(f) > 4 and f[3] == "end"), None)
        if end is None:
            stops[5 if it[1] != "0" else 4].append("%s has no end line" % name)
            continue
        fields = dict(x.split("=", 1) for x in end[6:] if "=" in x)
        if it[1] in ("0", "0t"):
            first = [f for f in (parts[0] if parts else []) if f[0] == "D"]
            if not any(len(f) > 3 and len(f[3]) >= 14 and f[3][10:12] == "00" and f[3][12:14] == "ab" for f in first):
                stops[4].append("%s: no release report (count 0, byte 6 ab)" % name)
            if fields.get("touch") != "0":
                stops[4].append("%s: touch=%s" % (name, fields.get("touch")))
        if it[1] == "1":
            maxd = int(it[3])
            p = [f for f in rows if f[0] == "P"]
            p1 = [f for f in p if f[1] == "1" and f[6] == "270"]
            p4 = [f for f in p if f[1] == "4" and f[6] == "152"]
            if len(p1) != maxd or len(p4) != 1 or len(p) != maxd + 1:
                stops[5].append("%s: %d P 1/270, %d P 4/152, %d P lines (want %d, 1)" % (name, len(p1), len(p4), len(p), maxd))
            if fields.get("shift1") not in ("0", str(len(p))):
                stops[5].append("%s: shift1=%s (want 0 or %d)" % (name, fields.get("shift1"), len(p)))
            if end[4] != "count":
                stops[5].append("%s: end reason %s" % (name, end[4]))
            report.update(measured(rows))
    return stops, report


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run")
    ap.add_argument("--dmesg", choices=["clean", "errors"], required=True)
    a = ap.parse_args()
    stops, report = check(a.run, a.dmesg)
    for k in range(1, 6):
        print("criterion %d: %s" % (k, "STOP " + "; ".join(stops[k][:4]) if stops[k] else "ok"))
    for key, val in report.items():
        print("result (not a stop) %s: %s" % (key, val))
    bad = [str(k) for k in range(1, 6) if stops[k]]
    print("pilot: %s" % ("STOP (criteria %s)" % ", ".join(bad) if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
