from chip import MS, US

ADDRESS = 0x5A
FORBIDDEN_HIGH_BYTE = 0xA0
CHECKCODE_HIGH = 0xCACA0000
VERSION_INVALID = 0xA5A5A5A5


class Program:
    def __init__(self, runner, name, gen):
        self.runner, self.name, self.gen = runner, name, gen
        self.wait = None
        self.token = 0
        self.edges = {"fall": [], "rise": []}
        self.consumed = {"fall": 0, "rise": 0}
        self.done = False


class HostRunner:
    def __init__(self, chip, slave, gpio, latency_ps=150 * US, address=ADDRESS, bus_timeout_ps=1000 * MS):
        self.chip, self.slave, self.gpio = chip, slave, gpio
        self.latency_ps = latency_ps
        self.bus_timeout_ps = bus_timeout_ps
        self.address = address
        self.programs = []
        self.lines = []
        self.transactions = []
        self.errors = []
        gpio.int_watchers.append(self._on_int)

    def start(self, name, gen_fn, at_ps=0, **kwargs):
        prog = Program(self, name, None)
        prog.gen = gen_fn(self, prog, **kwargs)
        self.programs.append(prog)
        self.chip.schedule(at_ps, self._resume, prog, prog.token, None, owner="host")
        return prog

    def level(self):
        return self.gpio.int_level

    def log(self, *fields):
        self.lines.append(fields)

    def _on_int(self, level, t):
        kind = "rise" if level else "fall"
        self.log("R" if level else "F", t // 1000)
        for prog in self.programs:
            prog.edges[kind].append(t)
            w = prog.wait
            if w and w[0] == "edge" and w[1] == kind:
                prog.consumed[kind] = len(prog.edges[kind])
                self._wake(prog, t + self.latency_ps, "edge")

    def _wake(self, prog, t, value):
        prog.wait = None
        prog.token += 1
        self.chip.schedule(t, self._resume, prog, prog.token, value, owner="host")

    def _resume(self, prog, token, value):
        if token != prog.token or prog.done:
            return
        try:
            cond = prog.gen.send(value)
        except StopIteration:
            prog.done = True
            return
        self._arm(prog, cond)

    def _arm(self, prog, cond):
        kind = cond[0]
        now = self.chip.event_now()
        if kind == "sleep":
            self._wake(prog, now + cond[1], None)
        elif kind == "until":
            self._wake(prog, max(now, cond[1]), None)
        elif kind == "edge":
            edge, deadline, latch = cond[1], cond[2], cond[3] if len(cond) > 3 else False
            if latch and len(prog.edges[edge]) > prog.consumed[edge]:
                prog.consumed[edge] = len(prog.edges[edge])
                self._wake(prog, now, "edge")
                return
            prog.consumed[edge] = len(prog.edges[edge])
            prog.wait = ("edge", edge)
            prog.token += 1
            if deadline is not None:
                self.chip.schedule(max(deadline, now), self._timeout, prog, prog.token, owner="host")
        elif kind == "xfer":
            messages = cond[1]
            for k, data in messages:
                if k == "w" and data and data[0] == FORBIDDEN_HIGH_BYTE:
                    raise ValueError("0xA0xx transactions are refused by the simulator")
            prog.wait = ("xfer",)
            prog.token += 1
            token = prog.token
            box = {}
            box["tr"] = self.slave.begin(self.address, messages, lambda tr: self._xfer_done(prog, token, tr, box))
            if not box.get("done") and self.bus_timeout_ps:
                box["timeout"] = self.chip.schedule(now + self.bus_timeout_ps, self._bus_timeout, prog, box,
                                                    owner="host")
        elif kind == "reset":
            self.log("Z", now // 1000)
            self.chip.set_reset_line(True)
            self.chip.schedule(now + cond[1], self._release, prog, owner="host")
        else:
            raise ValueError(f"unknown host condition {cond!r}")

    def _bus_timeout(self, prog, box):
        if box.get("done"):
            return
        tr = box["tr"]
        self.chip.finding("bus_timeout", f"{prog.name}: transfer {tr['messages'][0][0]} "
                                         f"{bytes(tr['messages'][0][1] if tr['messages'][0][0] == 'w' else b'').hex()} "
                                         f"not finished after {self.bus_timeout_ps / MS:.0f} ms")
        self.slave.abort(tr, "timeout")

    def _timeout(self, prog, token):
        if token == prog.token and prog.wait and prog.wait[0] == "edge":
            prog.wait = None
            prog.token += 1
            self.chip.schedule(self.chip.t, self._resume, prog, prog.token, "timeout", owner="host")

    def _release(self, prog):
        self.chip.set_reset_line(False)
        self._wake(prog, self.chip.event_now(), None)

    def _xfer_done(self, prog, token, tr, box):
        box["done"] = True
        self.chip.cancel(box.get("timeout"))
        self.transactions.append({"program": prog.name, "messages": [(k, list(d) if k == "w" else d)
                                                                     for k, d in tr["messages"]],
                                  "ok": tr["ok"], "error": tr["error"], "reads": [list(r) for r in tr["reads"]],
                                  "t0": tr.get("t0"), "t1": tr.get("t1")})
        if not tr["ok"]:
            self.errors.append((prog.name, tr["error"]))
        if token == prog.token:
            self._wake(prog, self.chip.event_now() + self.latency_ps // 5, tr)


def read_reg(reg, n):
    return ("xfer", [("w", [reg >> 8, reg & 0xFF]), ("r", n)])


def write_bytes(*data):
    return ("xfer", [("w", list(data))])


def report_line(tr, runner):
    buf = tr["reads"][0] if tr["ok"] and tr["reads"] else []
    if len(buf) < 28:
        runner.log("E", tr["t0"] // 1000)
        return buf
    x = (buf[1] << 4) | (buf[3] >> 4)
    y = (buf[2] << 4) | (buf[3] & 0x0F)
    runner.log("D", tr["t0"] // 1000, tr["t1"] // 1000, buf[5] & 0x7F, (buf[0] & 0x0F) >> 1, x, y, buf[6],
               bytes(buf).hex())
    return buf


def probe_failed(runner, why):
    runner.log("I", "probe_failed", why)
    runner.chip.finding("probe_failed", why)


def mainline_driver(runner, prog, reset_ms=20, probe_wait_ms=60, irq_latency_ps=200 * US, patch_0004=True,
                    latch=True, write_retries=2):
    yield ("reset", reset_ms * MS)
    yield ("sleep", probe_wait_ms * MS)
    tr = yield from _write_retry(runner, [0xD1, 0x01], write_retries)
    if not tr["ok"]:
        probe_failed(runner, f"D1 01: {tr['error']}")
        return
    yield ("sleep", 10_500 * US)
    tr = yield read_reg(0xD1FC, 4)
    runner.log("I", "chkcode", bytes(tr["reads"][0]).hex() if tr["ok"] else "error")
    if not tr["ok"]:
        probe_failed(runner, f"check code read: {tr['error']}")
        return
    chk = int.from_bytes(bytes(tr["reads"][0]), "little")
    if chk & 0xFFFF0000 != CHECKCODE_HIGH:
        probe_failed(runner, f"check code {chk:#010x}")
        return
    yield ("sleep", 10_500 * US)
    tr = yield read_reg(0xD208, 4)
    runner.log("I", "version", bytes(tr["reads"][0]).hex() if tr["ok"] else "error")
    if not tr["ok"]:
        probe_failed(runner, f"version read: {tr['error']}")
        return
    if int.from_bytes(bytes(tr["reads"][0]), "little") == VERSION_INVALID:
        probe_failed(runner, "version 0xa5a5a5a5")
        return
    tr = yield from _write_retry(runner, [0xD1, 0x09], write_retries)
    if not tr["ok"]:
        probe_failed(runner, f"D1 09: {tr['error']}")
        return
    yield ("sleep", 5_500 * US)
    runner.log("I", "irq_requested")
    prog.consumed["fall"] = len(prog.edges["fall"])
    while True:
        res = yield ("edge", "fall", None, latch)
        if res != "edge":
            continue
        yield ("sleep", max(0, irq_latency_ps - runner.latency_ps))
        tr = yield read_reg(0xD000, 28)
        buf = report_line(tr, runner)
        valid = len(buf) == 28 and buf[6] == 0xAB and buf[0] != 0xAB
        if valid or patch_0004:
            yield from _write_retry(runner, [0xD0, 0x00, 0xAB], write_retries)


def _write_retry(runner, data, retries):
    for _ in range(retries):
        tr = yield ("xfer", [("w", data)])
        if tr["ok"]:
            return tr
    return tr


def frame_counter(runner, prog, period_ms=200, start_ms=0):
    if start_ms:
        yield ("until", start_ms * MS)
    while True:
        tr = yield read_reg(0xD040, 6)
        if tr["ok"]:
            b = tr["reads"][0]
            count = (b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3]
            ok = ((b[0] + b[1] + b[2] + b[3] + 0xA5) & 0xFFFF) == ((b[4] << 8) | b[5])
            runner.log("C", tr["t0"] // 1000, count, int(ok))
        else:
            runner.log("CE", tr["t0"] // 1000)
        yield ("sleep", period_ms * MS)


def scripted(runner, prog, actions):
    for t_ms, kind, data in actions:
        yield ("until", round(t_ms * MS))
        if kind == "write":
            tr = yield ("xfer", [("w", list(data))])
            runner.log("K", tr["t0"] // 1000, bytes(data).hex(), int(tr["ok"]))
        elif kind == "read":
            reg, n = data
            tr = yield read_reg(reg, n)
            runner.log("X", tr["t0"] // 1000, f"{reg:04x}", bytes(tr["reads"][0]).hex() if tr["ok"] else "error")
        elif kind == "reset":
            yield ("reset", round(data * MS))
