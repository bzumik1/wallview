import hashlib
import json
import types

from unicorn import arm_const

from chip import MS, RAM_BASE, RAM_USED_END, US

Q_PS = 770 * US
HOST_CONTEXT = 20
SIMPLE = (int, float, str, bytes, bool, type(None))


def host_events(system, since=0):
    ev = [(t, "R" if level else "F", None, None) for t, level in system.int_edges if t >= since]
    for tr in system.host.transactions:
        if tr["t0"] is not None and tr["t0"] >= since:
            ev.append((tr["t0"], "T", json.dumps([tr["messages"], tr["ok"], tr["reads"]]), tr["t1"]))
    ev += [(t, "X", None, None) for t, cause in system.chip.resets if cause != "reset line" and t >= since]
    ev.sort(key=lambda e: (e[0], e[1]))
    return ev


def done_at(e):
    return e[3] if e[3] is not None else e[0]


def settled_prefixes(a_events, b_events, t, q_ps):
    settled = t - 2 * q_ps
    a = [e for e in a_events if done_at(e) <= t and e[0] < settled]
    b = [e for e in b_events if done_at(e) <= t and e[0] < settled]
    n = min(len(a), len(b))
    late = [e for e in a[n:] + b[n:] if done_at(e) < settled - q_ps]
    return a, b, n, late


def describe(e):
    if e is None:
        return None
    out = {"t_ms": round(e[0] / MS, 6), "kind": e[1]}
    if e[1] == "T":
        out["transaction"] = json.loads(e[2])
        out["t1_ms"] = round(e[3] / MS, 6)
    return out


def events_digest(events):
    return hashlib.sha256(json.dumps(events).encode()).hexdigest()[:16]


def compare(a, b, q_ps=Q_PS, tol_ps=0):
    shift = 0
    for i in range(min(len(a), len(b))):
        x, y = a[i], b[i]
        if x[1] != y[1] or x[2] != y[2]:
            return verdict("host", i, "content or order", a, b, shift)
        d = abs(x[0] - y[0])
        if x[3] is not None and y[3] is not None:
            d = max(d, abs(x[3] - y[3]))
        if d > q_ps:
            return verdict("host", i, f"time shift {d / US:.1f} us", a, b, max(shift, d))
        shift = max(shift, d)
    if len(a) != len(b):
        return verdict("host", min(len(a), len(b)), "event count", a, b, shift)
    if shift > tol_ps:
        return verdict("timing", None, f"largest time shift {shift / US:.3f} us", a, b, shift)
    return verdict("identical", None, "", a, b, shift)


def verdict(kind, index, reason, a, b, shift):
    out = {"verdict": kind, "reason": reason, "max_shift_us": round(shift / US, 3), "events": [len(a), len(b)]}
    if index is not None:
        out["index"] = index
        out["reference"] = describe(a[index] if index < len(a) else None)
        out["candidate"] = describe(b[index] if index < len(b) else None)
        out["context"] = [describe(e) for e in a[max(0, index - HOST_CONTEXT):index]]
    return out


def gen_position(gen):
    pos = []
    while gen is not None:
        frame = gen.gi_frame
        pos.append((gen.gi_code.co_name, frame.f_lasti if frame is not None else -1))
        gen = gen.gi_yieldfrom if isinstance(gen, types.GeneratorType) else None
    return tuple(pos)


REGS = ("IPSR", "PRIMASK", "CONTROL", "MSP", "PSP", "SP", "R0", "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8",
        "R9", "R10", "R11", "R12", "LR", "PC", "XPSR")
PERIPHERAL_FIELDS = {
    "SystemBlock": ("mem",),
    "Timer": ("mem", "status", "wdt", "handle", "next_t", "paused", "expiries", "reload_count"),
    "Gpio": ("mem", "driven", "int_level"),
    "Afe": ("mem", "running", "queued", "gen", "conversions"),
    "I2cSlave": ("mem", "event", "transfer", "queue", "overruns"),
}
PROGRAM_FIELDS = ("wait", "token", "edges", "consumed", "done")


class NotQuiescent(Exception):
    pass


def object_map(src, dst):
    m = {id(src.chip): dst.chip, id(src.host): dst.host, id(src.panel): dst.panel}
    for p, q in zip(src.chip.peripherals, dst.chip.peripherals):
        m[id(p)] = q
    for p, q in zip(src.host.programs, dst.host.programs):
        m[id(p)] = q
    return m


def translate(obj, m):
    if id(obj) in m:
        return m[id(obj)]
    if isinstance(obj, SIMPLE):
        return obj
    if isinstance(obj, tuple):
        return tuple(translate(x, m) for x in obj)
    if isinstance(obj, list):
        return [translate(x, m) for x in obj]
    if isinstance(obj, set):
        return {translate(x, m) for x in obj}
    if isinstance(obj, dict):
        return {k: translate(v, m) for k, v in obj.items()}
    if isinstance(obj, types.MethodType):
        return getattr(translate(obj.__self__, m), obj.__name__)
    raise NotQuiescent(f"cannot transfer {type(obj).__name__}")


def check_quiescent(src, dst):
    for s in (src, dst):
        if s.i2c.transfer is not None or s.i2c.queue or s.i2c.event is not None:
            raise NotQuiescent("I2C transfer in flight")
        if s.chip.reset_held or not s.chip.app_running:
            raise NotQuiescent("chip in reset")
        for prog in s.host.programs:
            if not prog.done and prog.wait is not None and prog.wait[0] == "xfer":
                raise NotQuiescent("host transfer in flight")
        for t, seq, owner, fn, args in s.chip.events:
            if owner == "host" and seq not in s.chip.cancelled and any(isinstance(a, dict) for a in args):
                raise NotQuiescent("host program holds an unconsumed transfer result")
    for p, q in zip(src.host.programs, dst.host.programs):
        if p.done != q.done or (not p.done and gen_position(p.gen) != gen_position(q.gen)):
            raise NotQuiescent("host programs at different positions")


COMPONENTS = ("chip", "events", "nvic", "exceptions", "registers", "ram", "mmio", "peripherals", "host")
CHIP_ONLY = ("t", "event_t", "seq", "scr", "sleeping", "deep", "prev_cond", "halted_until", "app_running",
             "reset_held", "fetch_word", "fetch_prev", "fetch_prev_after_load", "fetch_from", "unstacked_at")


def transfer_state(src, dst, skip=frozenset()):
    check_quiescent(src, dst)
    m = object_map(src, dst)
    a, b = src.chip, dst.chip
    if "events" not in skip:
        b.events = [(t, seq, owner, translate(fn, m), translate(args, m)) for t, seq, owner, fn, args in a.events
                    if seq not in a.cancelled]
        b.cancelled = set()
    if "chip" not in skip:
        for name in CHIP_ONLY:
            setattr(b, name, getattr(a, name))
        b.poll_loop = None
        b.poll_stored = False
    if "nvic" not in skip:
        b.enabled, b.pending, b.svc_prio = a.enabled, a.pending, a.svc_prio
        b.irq_prio = list(a.irq_prio)
    if "exceptions" not in skip:
        b.active = list(a.active)
    b.stop_req = None
    b.boundary_pending = False
    b.boundary_hit = False
    b.stopped = False
    if "registers" not in skip:
        for name in REGS:
            reg = getattr(arm_const, f"UC_ARM_REG_{name}")
            b.mu.reg_write(reg, a.mu.reg_read(reg))
    if "ram" not in skip:
        b.mu.mem_write(RAM_BASE, bytes(a.mu.mem_read(RAM_BASE, 0x1000)))
    if "mmio" not in skip:
        b.mu.mem_write(0x40000000, bytes(a.mu.mem_read(0x40000000, 0x3000)))
        b.io_store = dict(a.io_store)
    if "peripherals" not in skip:
        for p, q in zip(a.peripherals, b.peripherals):
            for name in PERIPHERAL_FIELDS[type(p).__name__]:
                setattr(q, name, translate(_copy(getattr(p, name)), m))
    if "host" not in skip:
        for p, q in zip(src.host.programs, dst.host.programs):
            for name in PROGRAM_FIELDS:
                setattr(q, name, _copy(getattr(p, name)))


def state_digest(system):
    chip = system.chip
    parts = {
        "chip": [getattr(chip, n) for n in CHIP_ONLY],
        "events": [(t, seq, owner, getattr(fn, "__name__", str(fn)), _describe_args(args))
                   for t, seq, owner, fn, args in sorted(chip.events) if seq not in chip.cancelled],
        "nvic": [chip.enabled, chip.pending, chip.svc_prio, list(chip.irq_prio)],
        "exceptions": list(chip.active),
        "registers": [chip.mu.reg_read(getattr(arm_const, f"UC_ARM_REG_{n}")) for n in REGS],
        "ram": hashlib.sha256(bytes(chip.mu.mem_read(RAM_BASE, 0x1000))).hexdigest(),
        "mmio": [hashlib.sha256(bytes(chip.mu.mem_read(0x40000000, 0x3000))).hexdigest(), sorted(chip.io_store.items())],
        "peripherals": [[_describe_args(getattr(p, n)) for n in PERIPHERAL_FIELDS[type(p).__name__]]
                        for p in chip.peripherals],
        "host": [[_describe_args(getattr(p, n)) for n in PROGRAM_FIELDS] + [gen_position(p.gen) if not p.done else None]
                 for p in system.host.programs],
    }
    return {k: hashlib.sha256(json.dumps(v, default=str).encode()).hexdigest()[:16] for k, v in parts.items()}


def _describe_args(v):
    if isinstance(v, SIMPLE):
        return v
    if isinstance(v, (list, tuple)):
        return [_describe_args(x) for x in v]
    if isinstance(v, set):
        return sorted(_describe_args(x) for x in v)
    if isinstance(v, dict):
        return {str(k): _describe_args(x) for k, x in sorted(v.items(), key=lambda kv: str(kv[0]))}
    return type(v).__name__


def _copy(v):
    if isinstance(v, dict):
        return {k: _copy(x) for k, x in v.items()}
    if isinstance(v, list):
        return [_copy(x) for x in v]
    return v


class DeepRecorder:
    def __init__(self, system, names=None):
        self.system = system
        self.names = names or {}
        self.frames = []
        self.writes = hashlib.sha256()
        self.nwrites = 0
        system.chip.boundary_listeners.append(self.boundary)
        system.chip.mmio_listeners.append(self.mmio)

    def mmio(self, address, size, value):
        self.writes.update(f"{address:x}:{size}:{value:x};".encode())
        self.nwrites += 1

    def boundary(self):
        chip = self.system.chip
        ram = chip.read_ram(RAM_BASE, RAM_USED_END - RAM_BASE)
        self.frames.append({"t": chip.now(), "ram": ram, "mmio": self.writes.hexdigest()[:16], "writes": self.nwrites})
        self.writes = hashlib.sha256()
        self.nwrites = 0


def deep_compare(ref, cand, names):
    out = []
    for k, (x, y) in enumerate(zip(ref.frames, cand.frames)):
        diff = [i for i in range(len(x["ram"])) if x["ram"][i] != y["ram"][i]]
        if diff or x["mmio"] != y["mmio"]:
            addrs = [RAM_BASE + i for i in diff]
            out.append({"frame": k, "t_ms": round(x["t"] / MS, 3), "ram_bytes": len(diff),
                        "ram": [{"address": f"{a:#010x}", "name": names.get(a)} for a in addrs[:16]],
                        "mmio_writes_differ": x["mmio"] != y["mmio"]})
    if len(ref.frames) != len(cand.frames):
        out.append({"frame": min(len(ref.frames), len(cand.frames)), "frame_count": [len(ref.frames),
                                                                                    len(cand.frames)]})
    return out


class Lockstep:
    def __init__(self, reference, candidate, start, profile="host", resync=False, q_ps=Q_PS, tol_ps=0, names=None):
        if profile not in ("host", "deep"):
            raise ValueError("profile is host or deep")
        self.ref, self.cand = reference, candidate
        self.profile, self.resync = profile, resync
        self.q_ps, self.tol_ps = q_ps, tol_ps
        self.names = names or {}
        start(reference)
        start(candidate)
        self.deep = (DeepRecorder(reference), DeepRecorder(candidate)) if profile == "deep" else None
        self.syncs = 0
        self.skipped = []
        self.frame_diffs = []
        self.frame_timing = 0

    def run(self, duration_ms, slice_ms=20, stop_on_divergence=False):
        end = round(duration_ms * MS)
        if self.resync:
            return self._run_resync(end)
        t = 0
        stopped_early = False
        while t < end:
            t = min(end, t + round(slice_ms * MS))
            self.ref.chip.run(t)
            self.cand.chip.run(t)
            if stop_on_divergence and self._diverged(t):
                stopped_early = True
                break
            if self.ref.chip.stopped and self.cand.chip.stopped:
                break
        return self.result(stopped_early)

    def _diverged(self, t):
        a, b, n, late = settled_prefixes(host_events(self.ref), host_events(self.cand), t, self.q_ps)
        r = compare(a[:n], b[:n], self.q_ps, self.tol_ps)
        return r["verdict"] == "host" or bool(late)

    def _run_resync(self, end):
        a, b = self.ref, self.cand
        a.chip.stop_at_boundaries = True
        last = 0
        while a.chip.t < end and not a.chip.stopped:
            a.chip.run(end)
            if not a.chip.boundary_hit:
                break
            a.chip.boundary_hit = False
            b.chip.run(a.chip.t)
            ea, eb = host_events(a, last), host_events(b, last)
            r = compare(ea, eb, self.q_ps, self.tol_ps)
            if r["verdict"] == "host":
                self.frame_diffs.append({"from_ms": round(last / MS, 3), "to_ms": round(a.chip.t / MS, 3), **r})
            elif r["verdict"] == "timing":
                self.frame_timing += 1
            try:
                transfer_state(a, b)
                self.syncs += 1
            except NotQuiescent as err:
                self.skipped.append((round(a.chip.t / MS, 3), str(err)))
            last = a.chip.t
        b.chip.run(a.chip.t)
        return self.result(False)

    def result(self, stopped_early):
        ea, eb = host_events(self.ref), host_events(self.cand)
        r = compare(ea, eb, self.q_ps, self.tol_ps)
        r["profile"] = self.profile
        r["stopped_early"] = stopped_early
        r["digests"] = [events_digest(ea), events_digest(eb)]
        r["candidate_findings"] = [f["kind"] for f in self.cand.chip.findings]
        r["candidate_crashed"] = self.cand.chip.stopped
        if self.resync:
            r["resync"] = {"syncs": self.syncs, "skipped": self.skipped[:20], "skipped_count": len(self.skipped),
                           "frames_with_difference": len(self.frame_diffs), "frames_timing_only": self.frame_timing,
                           "first": self.frame_diffs[:3]}
        if self.deep:
            r["deep"] = deep_compare(self.deep[0], self.deep[1], self.names)
        return r


def mmio_text(system):
    lines = []
    for (address, kind, size), (n, values, pc) in sorted(system.chip.mmio_log.items()):
        vs = " ".join(f"{v:#x}" for v in sorted(values)) if kind == "W" else ""
        lines.append(f"{address:#010x} {kind} w{size * 8:<2} n={n:<8} first_pc={pc:#06x} {vs}")
    return "\n".join(lines) + "\n"


def coverage_text(system):
    return "\n".join(f"{a:#06x}" for a in sorted(system.chip.coverage)) + "\n"


def write_outputs(out, lock, result):
    out.mkdir(parents=True, exist_ok=True)
    (out / "divergence.json").write_text(json.dumps(result, indent=1, default=str))
    (out / "candidate-mmio.txt").write_text(mmio_text(lock.cand))
    (out / "candidate-coverage.txt").write_text(coverage_text(lock.cand))
    if lock.profile == "deep":
        (out / "reference-mmio.txt").write_text(mmio_text(lock.ref))
        (out / "reference-coverage.txt").write_text(coverage_text(lock.ref))
        with open(out / "frames.jsonl", "w") as f:
            for k, (x, y) in enumerate(zip(lock.deep[0].frames, lock.deep[1].frames)):
                f.write(json.dumps({"frame": k, "t_ms": round(x["t"] / MS, 3),
                                    "ram_equal": x["ram"] == y["ram"], "mmio": [x["mmio"], y["mmio"]]}) + "\n")
