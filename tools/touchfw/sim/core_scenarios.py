from chip import MS
from frontend import AffinePanel, Finger
from host import frame_counter, mainline_driver, scripted

SCENARIOS = {}


def scenario(name):
    def register(fn):
        SCENARIOS[name] = fn
        return fn
    return register


@scenario("idle")
def idle(seed=1):
    return AffinePanel(seed=seed), [("driver", mainline_driver, {})], 3000


@scenario("standard")
def standard(seed=1):
    fingers = [
        Finger(700, 1500, 6.3, 3.4, 120),
        Finger(1800, 2800, 2.0, 1.0, 110, row_end=10.5, col_end=6.5),
        Finger(3000, 3600, 3.0, 2.0, 100),
        Finger(3000, 3600, 9.5, 5.5, 100),
        Finger(3000, 3600, 6.5, 6.8, 45),
        Finger(3800, 4000, 6.0, 3.5, 160, sigma=2.5),
        Finger(4600, 4900, 12.0, 7.0, 90),
        Finger(5000, 5300, 4.0, 2.0, -60, sigma=1.0),
    ]
    actions = [(400, "write", [0xD0, 0x4B, 0x01]), (4200, "write", [0xD1, 0x05]), (4300, "write", [0xD1, 0x06])]
    programs = [("driver", mainline_driver, {}), ("commands", scripted, {"actions": actions}),
                ("counter", frame_counter, {"period_ms": 200, "start_ms": 400})]
    return AffinePanel(seed=seed, fingers=fingers), programs, 7600


@scenario("watchdog")
def watchdog(seed=1):
    fingers = [Finger(700, 1100, 6.3, 3.4, 120)]
    actions = [(1500, "write", [0xD1, 0x0E])]
    programs = [("driver", mainline_driver, {}), ("commands", scripted, {"actions": actions})]
    return AffinePanel(seed=seed, fingers=fingers), programs, 2200


@scenario("targeted")
def targeted(seed=1):
    fingers = [Finger(700, 1900, 2.0, 2.0, 300), Finger(700, 1900, 2.0, 6.0, 300), Finger(700, 1900, 5.0, 4.0, 300)]
    for k, amp in enumerate((55, 62, 70, 80)):
        t0 = 700 + 300 * k
        fingers += [Finger(t0, t0 + 300, 8.0, 1.5, amp), Finger(t0, t0 + 300, 8.0, 6.0, amp)]
    fingers += [Finger(2100, 2600, 6.0, 3.5, 220, sigma=3.0), Finger(2100, 2600, 11.5, 6.5, -250, sigma=0.8)]
    fingers += [Finger(2750, 2950, 1.0, 1.0, 150, row_end=12.0, col_end=7.0),
                Finger(2950, 3150, 12.0, 1.0, 150, row_end=1.0, col_end=7.0)]
    for k, amp in enumerate(range(8, 32)):
        t0 = 3200 + 60 * k
        fingers.append(Finger(t0, t0 + 60, 1.5, 3.5, amp, sigma=2.0))
    actions = [(400, "write", [0xD0, 0x4B, 0x01])]
    programs = [("driver", mainline_driver, {}), ("commands", scripted, {"actions": actions})]
    return AffinePanel(seed=seed, fingers=fingers), programs, 4900


def counter_ok(tr):
    if not tr["ok"]:
        return None, False
    b = tr["reads"][0]
    return (b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3], ((0xA5 + sum(b[:4])) & 0xFFFF) == ((b[4] << 8) | b[5])


def read_d040(n):
    tr = yield ("xfer", [("w", [0xD0, 0x40])])
    if not tr["ok"]:
        return tr
    tr = yield ("xfer", [("r", n)])
    return tr


def tool_reset_info(runner):
    yield ("reset", 10 * MS)
    yield ("sleep", 60 * MS)
    yield ("xfer", [("w", [0xD1, 0x01])])
    yield ("sleep", 10 * MS)
    for reg in (0xD1F4, 0xD1F8, 0xD1FC, 0xD200, 0xD204, 0xD208, 0xD20C):
        yield ("xfer", [("w", [reg >> 8, reg & 0xFF])])
        yield ("xfer", [("r", 4)])
    yield ("xfer", [("w", [0xD1, 0x09])])


def probe72(runner, prog, first=0x0A, second=0x09, stay_ms=4000, reads=100):
    yield from tool_reset_info(runner)
    yield ("sleep", 200 * MS)
    tr = yield from read_d040(6)
    tr = yield ("xfer", [("w", [0xD1, first])])
    runner.log("K", tr["t0"] // 1000, f"d1{first:02x}")
    yield ("sleep", stay_ms * MS)
    for _ in range(5):
        tr = yield from read_d040(6)
        if not counter_ok(tr)[1]:
            runner.log("V", tr["t0"] // 1000, "rc3")
            yield ("sleep", 10 * MS)
            continue
        tr = yield ("xfer", [("w", [0xD1, second])])
        runner.log("K", tr["t0"] // 1000, f"d1{second:02x}")
        for _ in range(reads):
            yield ("sleep", 100 * MS)
            tr = yield from read_d040(11)
            c, ok = counter_ok(tr)
            runner.log("C", tr["t0"] // 1000, c, "ok" if ok else "BAD")
        break


@scenario("probe72")
def probe72_scenario(seed=1):
    return AffinePanel(seed=seed), [("tool", probe72, {})], 15000


@scenario("mode6stay")
def mode6stay(seed=1):
    actions = [(1700, "write", [0xD1, 0x05]), (1750, "write", [0xD1, 0x06]), (2100, "write", [0xD1, 0x20]),
               (2230, "write", [0xD1, 0x09])]
    programs = [("driver", mainline_driver, {}), ("commands", scripted, {"actions": actions})]
    return AffinePanel(seed=seed), programs, 3000


@scenario("edges")
def edges(seed=1):
    fingers = [Finger(700, 1000, 0.0, 0.0, 150), Finger(1050, 1350, 0.0, 7.0, 150), Finger(1400, 1700, 12.0, 0.0, 150),
               Finger(1750, 2050, 12.0, 7.0, 150), Finger(2100, 2500, 0.2, 0.0, 140, col_end=7.0),
               Finger(2550, 2950, 0.0, 7.0, 140, row_end=12.0), Finger(3000, 3300, 0.4, 3.6, 120),
               Finger(3000, 3300, 11.6, 0.4, 120), Finger(3350, 3550, 12.0, 7.0, 150, row_end=0.0, col_end=0.0)]
    programs = [("driver", mainline_driver, {})]
    return AffinePanel(seed=seed, fingers=fingers), programs, 3700


@scenario("palm")
def palm(seed=1):
    fingers = [Finger(700, 1500, 6.5, 2.0, 200, sigma=2.2), Finger(1600, 2300, 6.0, 2.5, 230, sigma=2.6),
               Finger(1900, 2300, 3.0, 6.5, 150), Finger(2400, 2700, 5.0, 5.0, 150)]
    for k, amp in enumerate(range(6, 30, 2)):
        t0 = 2800 + 50 * k
        fingers.append(Finger(t0, t0 + 50, 1.0, 3.0, amp, sigma=2.5))
    for k, amp in enumerate(range(30, 6, -3)):
        t0 = 3500 + 60 * k
        fingers.append(Finger(t0, t0 + 60, 2.0, 4.0, amp, sigma=2.5))
    actions = [(400, "write", [0xD0, 0x4B, 0x01]), (4100, "write", [0xD0, 0x4B, 0x00]), (4200, "write", [0xD0, 0x4B, 0x01])]
    programs = [("driver", mainline_driver, {}), ("commands", scripted, {"actions": actions})]
    return AffinePanel(seed=seed, fingers=fingers), programs, 4800


@scenario("recal")
def recal(seed=1):
    fingers = [Finger(700, 6700, 4.0, 3.0, 140), Finger(1500, 3500, 9.0, 5.0, -120, sigma=1.2),
               Finger(7000, 7400, 6.0, 4.0, 150), Finger(7600, 8400, 6.0, 4.0, 150)]
    programs = [("driver", mainline_driver, {}), ("counter", frame_counter, {"period_ms": 500, "start_ms": 400})]
    return AffinePanel(seed=seed, fingers=fingers), programs, 8600


def i2c_tour(runner, prog):
    import recording
    tool = recording.RecTool(runner)
    yield from tool.batch([("reset",), ("record", "4", 10, 1, "early"), ("record", "15", 2, 12, "late"),
                           ("record", "5", 1, 6, "late"), ("record", "0", 1, 0, "none")], gap_ps=200 * MS)
    yield ("reset", 10 * MS)
    yield ("sleep", 400 * MS)
    steps = [[("w", [])], [("r", 8)], [("w", [0xD0])], [("w", [0xD0, 0x40]), ("r", 40)],
             [("w", [0xD0, 0x00]), ("r", 64)], [("w", [0xD0, 0x00, 0xAB])], [("w", [0xD1, 0xF0]), ("r", 16)],
             [("w", [0xD2, 0x20]), ("r", 16)], [("w", [0xD0, 0x4B, 0x01])], [("w", [0xD0, 0x4B]), ("r", 2)],
             [("w", [0xD0, 0x4B, 0x00])], [("w", [0xD0, 0x60, 0x12, 0x34])], [("w", [0xD0, 0x60]), ("r", 4)],
             [("w", [0xD3, 0x00]), ("r", 4)], [("w", [0x12, 0x34]), ("r", 4)], [("w", [0xD1, 0xFC]), ("r", 300)],
             [("w", [0xD0, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06])]]
    for messages in steps:
        tr = yield ("xfer", messages)
        runner.log("X", tr["t0"] // 1000, int(tr["ok"]))
        yield ("sleep", 7 * MS)
    yield ("sleep", 300 * MS)
    yield ("xfer", [("w", [0xD1, 0x05])])
    yield ("sleep", 600 * MS)
    for _ in range(3):
        yield ("xfer", [("w", [0xD0, 0x40]), ("r", 6)])
        yield ("sleep", 100 * MS)
    yield ("xfer", [("w", [0xD1, 0x06])])
    yield ("sleep", 600 * MS)
    yield ("xfer", [("w", [0xD1, 0x0E])])
    yield ("sleep", 400 * MS)


def sleep_reads(runner, prog):
    yield ("reset", 10 * MS)
    yield ("sleep", 1780 * MS)
    yield ("xfer", [("w", [0xD1, 0x05])])
    yield ("sleep", 300 * MS)
    for _ in range(20):
        tr = yield ("xfer", [("w", [0xD0, 0x40]), ("r", 6)])
        runner.log("C", tr["t0"] // 1000, bytes(tr["reads"][0]).hex() if tr["ok"] else "error")
        yield ("sleep", 100 * MS)
    yield ("xfer", [("w", [0xD1, 0x06])])
    for _ in range(31):
        tr = yield ("xfer", [("w", [0xD0, 0x40]), ("r", 6)])
        runner.log("C", tr["t0"] // 1000, bytes(tr["reads"][0]).hex() if tr["ok"] else "error")
        yield ("sleep", 100 * MS)


@scenario("sleepreads")
def sleepreads(seed=1):
    return AffinePanel(seed=seed), [("tool", sleep_reads, {})], 7400


@scenario("i2c")
def i2c(seed=1):
    return AffinePanel(seed=seed, fingers=[Finger(5500, 9000, 5.0, 3.0, 140)]), [("tour", i2c_tour, {})], 13000


def build(system_factory, name, seed=1, **options):
    panel, programs, duration_ms = SCENARIOS[name](seed)
    system = system_factory(panel=panel, **options)
    for prog_name, fn, kwargs in programs:
        system.host.start(prog_name, fn, **kwargs)
    return system, duration_ms
