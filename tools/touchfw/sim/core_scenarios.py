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


def build(system_factory, name, seed=1, **options):
    panel, programs, duration_ms = SCENARIOS[name](seed)
    system = system_factory(panel=panel, **options)
    for prog_name, fn, kwargs in programs:
        system.host.start(prog_name, fn, **kwargs)
    return system, duration_ms
