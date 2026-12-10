from bisect import bisect_left, bisect_right
from collections import Counter

ENTRY = 0xC2C8
LOOP = (0xC24E, 0xC272)
LOOP_WFI = 0xC24E
PASS_INSNS = 18
PASS_CYCLES = 31
ROM_CODE = 0x8000
TICK, CONVERSION, BYTE = 17, 19, 20
SUMS = ("insns", "wait", "w1", "tail", "w3")
PLACES = ("loop", "rom", "flash")
LOST_JUDGED_BY_SWEEP = False


def instruction_sums(cycles):
    return 1, cycles * (cycles - 1) // 2, max(cycles - 1, 0), max(cycles - 2, 0), max(cycles - 3, 0)


def added(a, b, sign=1):
    return tuple(x + sign * y for x, y in zip(a, b))


class ScanLog:
    def __init__(self, sim, profile, log):
        from unicorn import arm_const
        self.chip, self.profile, self.log = sim.chip, profile, log
        self.pc, self.lr = arm_const.UC_ARM_REG_PC, arm_const.UC_ARM_REG_LR
        self.calls, self.sleeps, self.hits, self.seen = [], [], {}, Counter()
        self.call = self.asleep = self.passing = self.ended = None
        self.settle = profile.settle
        profile.settle = self.settled
        sim.chip.insn_listeners.append(self.on_insn)
        sim.chip.listen(self.on_event)

    def settled(self, end):
        ins, depth, _, start = self.profile.prev
        self.settle(end)
        self.ended = end
        call = self.call
        if call is None or depth:
            return
        place = "loop" if LOOP[0] <= ins.address <= LOOP[1] else "rom" if ins.address >= ROM_CODE else "flash"
        call["insns"][place] += 1
        call["ps"][place] += end - start
        if place == "loop":
            if call["entered"] is None:
                call["entered"] = start
            if self.passing is not None:
                if self.passing["resumed"] is None:
                    self.passing["resumed"] = start
                self.passing["pass_ps"] += end - start
                self.passing["sums"] = added(self.passing["sums"],
                                             instruction_sums(round((end - start) / self.chip.cycle_ps)))
        else:
            call["entered"] = self.passing = None

    def on_insn(self, address):
        chip = self.chip
        if chip.active:
            return
        call = self.call
        if call is None:
            if address == ENTRY:
                self.call = {"t0": chip.insn_t0, "return": chip.mu.reg_read(self.lr) & ~1, "done": 0, "entered": None,
                             "insns": dict.fromkeys(PLACES, 0), "ps": dict.fromkeys(PLACES, 0), "wfi": 0, "t1": None,
                             "cb": [], "handlers": len(self.log.handlers), "starts": len(self.log.starts),
                             "rows": len(self.profile.row_times)}
                self.calls.append(self.call)
        elif address == call["return"]:
            call.update(t1=chip.insn_t0, handlers=(call["handlers"], len(self.log.handlers)),
                        starts=(call["starts"], len(self.log.starts)),
                        rows=(call["rows"], len(self.profile.row_times)))
            self.call = self.passing = None
        elif address == self.profile.cb_entry:
            call["cb"].append(chip.insn_t0)

    def on_event(self, event, t, data):
        if event == "sleep":
            at = self.chip.mu.reg_read(self.pc) - 2 & ~1
            if self.call is not None and not self.chip.active and at == LOOP_WFI:
                rest = self.chip.now() - self.ended
                self.call["ps"]["loop"] += rest
                if self.passing is not None:
                    self.passing["pass_ps"] += rest
                    self.passing["again"] = True
                self.passing = None
                self.asleep = {"t": self.chip.now(), "call": len(self.calls) - 1, "done": self.call["done"],
                               "entered": self.call["entered"], "rows": len(self.profile.row_times)
                               - self.call["rows"], "wfi": len(self.log.events.wfi_keys) - 1, "by": None,
                               "end": None, "resumed": None, "pass_ps": 0, "sums": (0,) * len(SUMS), "again": False}
                self.sleeps.append(self.asleep)
        elif event == "exception" and data["exc"] in (TICK, CONVERSION, BYTE):
            handler = self.log.handlers[-1]
            key = data["exc"], handler["source"]
            self.seen[key] += 1
            key += (self.seen[key],)
            call = self.call
            self.hits[key] = {"t": handler["begin"], "calls": len(self.calls), "inside": call is not None,
                              "done": call["done"] if call else None, "asleep": self.asleep is not None,
                              "entered": call["entered"] if call else None}
            if self.asleep is not None:
                self.asleep.update(by=key, end=handler["begin"])
                call["wfi"] += handler["begin"] - self.asleep["t"]
                self.passing, self.asleep = self.asleep, None
            if call and data["exc"] == CONVERSION:
                call["done"] += 1

        elif event == "exception_return" and not self.chip.active:
            self.ended = self.chip.t

    def result(self):
        starts, rows, handlers = self.log.starts, self.profile.row_times, self.log.handlers
        calls = []
        for call in self.calls:
            if call["t1"] is None:
                continue
            inside = handlers[slice(*call["handlers"])]
            outer = [h for h in inside if h["outer"] is None]
            spans = sum((h["resumed"] if h["to"] != "chain" else h["end"]) - h["begin"] for h in outer)
            total = call["t1"] - call["t0"]
            calls.append({"t0": call["t0"], "t1": call["t1"], "insns": call["insns"], "ps": call["ps"],
                          "wfi": call["wfi"], "handlers": spans,
                          "residual": total - sum(call["ps"].values()) - call["wfi"] - spans,
                          "taken": Counter(h["exc"] for h in inside),
                          "ends": [h["begin"] for h in inside if h["exc"] == CONVERSION],
                          "starts": [s["t"] for s in starts[slice(*call["starts"])]],
                          "cb": call["cb"], "returns": rows[slice(*call["rows"])]})
        return {"calls": calls, "sleeps": self.sleeps, "hits": self.hits, "open": self.call and self.call["t0"]}


def within(calls, end_ps, t):
    return t <= end_ps or any(call["t0"] <= end_ps and (call["t1"] is None or t <= call["t1"]) for call in calls)


def ahead(mine, theirs):
    return (mine["calls"], not mine["inside"], mine["done"] or 0) > (
        theirs["calls"], not theirs["inside"], theirs["done"] or 0)


def same_place(a, b):
    return a["inside"] and b["inside"] and (a["calls"], a["done"]) == (b["calls"], b["done"])


def not_later(mine, theirs):
    return mine["entered"] is not None and (theirs["entered"] is None or mine["entered"] <= theirs["entered"])


def our_sleep(sleep, hit, other):
    if hit is None or other is None:
        return "unproven"
    if other["asleep"]:
        return "moved" if ahead(hit, other) else "unproven"
    if sleep["by"][0] in (TICK, BYTE) and same_place(hit, other) and not_later(hit, other):
        return "extra"
    return "unproven"


def vendor_sleep(sleep, hit, other):
    if hit is None or other is None:
        return "unproven"
    if other["asleep"]:
        return "moved" if ahead(other, hit) else "unproven"
    if ahead(other, hit) or same_place(hit, other) and not_later(other, hit):
        return "extra"
    return "unproven"


def lost_sleeps(run):
    lost = run["lost_ps"]
    return [bisect_right(lost, sleep["t"]) > bisect_left(lost, sleep["t"]) for sleep in run["main_scan"]["sleeps"]]


def verdicts(ours, vendor, pairs=()):
    runs, lost = (ours["main_scan"], vendor["main_scan"]), (lost_sleeps(ours), lost_sleeps(vendor))
    out = [["lost" if gone else None for gone in side] for side in lost]
    ended = {sleep["by"]: j for j, sleep in enumerate(runs[1]["sleeps"]) if sleep["by"]}
    at = [{sleep["wfi"]: k for k, sleep in enumerate(run["sleeps"])} for run in runs]
    same = [(i, ended[sleep["by"]]) for i, sleep in enumerate(runs[0]["sleeps"]) if sleep["by"] in ended
            and same_place(*(run["hits"][sleep["by"]] for run in runs))]
    keyed = [(at[0][i], at[1][j]) for i, j in pairs if i in at[0] and j in at[1]]
    taken = set(), set()
    for kind, found in (("same", same), ("paired", keyed)):
        for i, j in found:
            if i not in taken[0] and j not in taken[1]:
                out[0][i], out[1][j] = "lost partner" if lost[0][i] > lost[1][j] else kind, kind
                taken[0].add(i)
                taken[1].add(j)
    for side, (run, other, judge) in zip(out, ((*runs, our_sleep), (*runs[::-1], vendor_sleep))):
        for k, sleep in enumerate(run["sleeps"]):
            if side[k] is None:
                side[k] = judge(sleep, run["hits"].get(sleep["by"]), other["hits"].get(sleep["by"]))
    return out


def settling(mine):
    return ("same", "paired", "extra", "moved") + (() if mine and not LOST_JUDGED_BY_SWEEP else ("lost", "lost partner"))


def settled_wfi(ours, vendor, pairs=()):
    return [{sleep["wfi"] for sleep, verdict in zip(run["main_scan"]["sleeps"], side) if verdict in settling(mine)}
            for mine, run, side in zip((True, False), (ours, vendor), verdicts(ours, vendor, pairs))]


def pass_cost(run):
    passes = Counter((sleep["sums"], sleep["pass_ps"]) for sleep in run["main_scan"]["sleeps"] if sleep["again"])
    return passes.most_common()


def without_passes(run, side, mine=True):
    key = "rom_frames" if mine else "rom_frames_all"
    cost = pass_cost(run)
    gone = [kind for kind in settling(mine) if kind in ("extra", "lost")]
    extra = [sleep["end"] for sleep, verdict in zip(run["main_scan"]["sleeps"], side) if verdict in gone]
    if not cost or not extra:
        return run
    frames = []
    for frame, t in zip(run[key], run["events_all"]["frame_start"]):
        n = bisect_left(extra, t)
        thread = dict(frame["regions"]["rom thread"])
        for what, value in zip(SUMS, cost[0][0][0]):
            thread[what] -= n * value
        frames.append(dict(frame, regions={**frame["regions"], "rom thread": thread}))
    return dict(run, **{key: frames})


def call_sleeps(run, side, wanted=None):
    return Counter(sleep["call"] for sleep, verdict in zip(run["main_scan"]["sleeps"], side)
                   if wanted is None or verdict == wanted)


def lost_waits(run):
    out = {}
    for sleep, lost in zip(run["main_scan"]["sleeps"], lost_sleeps(run)):
        if lost and sleep["resumed"] is not None:
            key = sleep["call"], sleep["rows"]
            out[key] = out.get(key, 0) + sleep["resumed"] - sleep["t"]
    return out


def lost_allowance(ours, vendor):
    mine, theirs = lost_waits(ours), lost_waits(vendor)
    return {key: wait - theirs.get(key, 0) for key, wait in mine.items() if wait > theirs.get(key, 0)}


def longest_tick(run):
    log = run["log"]
    spans = [handler["resumed"] - handler["begin"] for handler in log.get("every_handler", log["handlers"])
             if handler["exc"] == TICK and handler["to"]]
    return max(spans, default=0) + log["read_cycles"] * run["cycle_ps"]


def scan_rows(ours, vendor, host, pairs=()):
    sides = verdicts(ours, vendor, pairs)
    cycle_ps = vendor["cycle_ps"]
    mine, theirs = ours["main_scan"]["calls"], vendor["main_scan"]["calls"]
    whole = [call for call in mine if call["t0"] <= ours["end_ps"]]
    cut = ours["main_scan"]["open"]
    pairs = list(zip(whole, theirs))
    costs = pass_cost(ours), pass_cost(vendor)
    sleeps = [call_sleeps(run, side) for run, side in zip((ours, vendor), sides)]
    extras = call_sleeps(ours, sides[0], "extra")
    skipped = lost_allowance(ours, vendor) if host and LOST_JUDGED_BY_SWEEP else {}
    begun = [call["t0"] for call in theirs] + [vendor["main_scan"]["open"]]
    begun = sum(t is not None and t <= vendor["end_ps"] for t in begun)
    tick = longest_tick(vendor)
    late, over, uneven, longer, phase = [], [], [], [], 0

    def compare(k, what, a, b, skip={}):
        for n, (x, y) in enumerate(zip(a, b)):
            if x - skip.get((k, n), 0) > y:
                late.append([k, what, n, round((x - y) / cycle_ps)])

    def more(k, what, a, b):
        if a > b:
            over.append([k, what, round((a - b) / cycle_ps) if what.endswith("cycles") else a - b])
    for k, (a, b) in enumerate(pairs):
        for what in ("ends", "starts", "cb", "returns"):
            if len(a[what]) != len(b[what]):
                uneven.append([k, what, len(a[what]), len(b[what])])
            compare(k, what, a[what], b[what], skipped if what in ("cb", "returns") else {})
        compare(k, "call", [a["t0"], a["t1"]], [b["t0"], b["t1"]],
                {(k, 1): skipped.get((k, len(a["returns"]) - 1), 0)})
        if a["insns"]["loop"] - b["insns"]["loop"] != PASS_INSNS * (sleeps[0][k] - sleeps[1][k]):
            uneven.append([k, "passes", a["insns"]["loop"] - b["insns"]["loop"], sleeps[0][k] - sleeps[1][k]])
        more(k, "other ROM instructions", a["insns"]["rom"], b["insns"]["rom"])
        spare = max(b["taken"][TICK] - a["taken"][TICK], 0) * tick
        work = [sum(call["ps"].values()) + call["handlers"] for call in (a, b)]
        work[1] -= spare
        if host and a["taken"][BYTE] != b["taken"][BYTE]:
            phase += 1
            continue
        more(k, "flash and handler cycles", a["ps"]["flash"] + a["handlers"],
             b["ps"]["flash"] + b["handlers"] - spare)
        if host and not extras[k] and a["t1"] - a["t0"] > b["t1"] - b["t0"]:
            longer.append([k, round((a["t1"] - a["t0"] - b["t1"] + b["t0"]) / cycle_ps)])
        if not host or extras[k]:
            more(k, "duration cycles", a["t1"] - a["t0"], b["t1"] - b["t0"])
            more(k, "active cycles", *work)
        if not host:
            for n, (x, y) in enumerate(zip(zip(a["starts"], a["starts"][1:]), zip(b["starts"], b["starts"][1:]))):
                more(k, f"interval {n} cycles", x[1] - x[0], y[1] - y[0])
            more(k, "shorter sleep cycles", b["wfi"], a["wfi"])
            for exc in (TICK, CONVERSION):
                if a["taken"][exc] != b["taken"][exc]:
                    uneven.append([k, f"exception {exc}", a["taken"][exc], b["taken"][exc]])
            if not 0 <= sleeps[0][k] - sleeps[1][k] <= extras[k]:
                uneven.append([k, "sleeps beyond the extra passes", sleeps[0][k] - sleeps[1][k], extras[k]])
    residual = max((abs(call["residual"]) for call in whole + theirs), default=cycle_ps) / cycle_ps
    judged = [[sleep["call"] < len(whole) or sleep["t"] <= run["end_ps"] for sleep in run["main_scan"]["sleeps"]]
              for run in (ours, vendor)]
    unproven = [[side, list(sleep["by"] or ()), sleep["call"], sleep["done"]]
                for side, run, verdict, inside in zip(("ours", "vendor"), (ours, vendor), sides, judged)
                for sleep, kind, known in zip(run["main_scan"]["sleeps"], verdict, inside)
                if known and kind == "unproven"]
    conditions = {
        "every call of ours that began before the end of the run returned": cut is None or cut > ours["end_ps"],
        "every call has its partner": bool(whole) and begun <= len(whole) <= len(theirs),
        "the cycles of every call add up": residual < 0.5,
        "every sleep is matched to one interrupt of the other image": not unproven,
        "every pass that sleeps again costs the same": all(
            sums[0] == PASS_INSNS and abs(ps / cycle_ps - PASS_CYCLES) < 0.01 for cost in costs for (sums, ps), _ in cost),
        "the ROM loop differs by whole passes, conversions, callbacks and, without host traffic, interrupts are equal":
            not uneven,
        "no call, conversion or callback later than the vendor's": not late,
        "no more work, duration or ROM code outside the loop than the vendor's": not over}
    if not host:
        conditions["no lost wake-up without host traffic"] = not ours["lost"]
    kinds = [Counter(side) for side in sides]
    return {"pass": all(conditions.values()), "conditions": conditions, "calls": len(pairs),
            "sleeps": {"ours": dict(kinds[0]), "vendor": dict(kinds[1])}, "unproven": unproven, "late": late,
            "over": over, "uneven": uneven, "residual": residual, "calls_with_other_byte_count": phase,
            "longer_calls_without_an_extra_pass": longer,
            "waits_with_a_lost_wake_up": len(lost_waits(ours)) if host else 0,
            "pass_cost": [[list(sums), ps, n] for cost in costs for (sums, ps), n in cost]}
