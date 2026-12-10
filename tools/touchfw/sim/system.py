import hashlib
import json
import os
import platform
import sys
from pathlib import Path

from chip import MS, Chip, Config
from frontend import AffinePanel
from host import HostRunner
from periph import Afe, Gpio, I2cSlave, SystemBlock, Timer

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
RE_SIM = REPO / "tools" / "touchfw" / "re" / "sim"
LOCAL = Path(os.environ.get("TOUCHFW_LOCAL", REPO / "local" / "firmware" / "hynitron"))
ROM_PATH = LOCAL / "rom" / "rom.bin"
IMAGES = {"vendor": LOCAL / "cst226se-vendor-0x03000001.bin", "S": LOCAL / "snap-P.bin"}

DEFAULTS = {
    "trigger": "H-a",
    "busy": "restart",
    "watchdog_k": 1,
    "reload_restarts": True,
    "stop_event": False,
    "i2c_timing": "stretch",
    "ram_policy": "zero",
    "ram_seed": 1,
    "boot_residue": "none",
    "take_point": "block",
    "alignment_check": False,
    "f_cpu_hz": 24_190_000,
    "flash_fetch_ws": 0.0,
    "flash_ws_model": "uniform",
    "flash_refill_branch": 1,
    "flash_refill_busy": 1,
    "flash_line_bytes": 16,
    "return_arrival": "preempt",
    "q_listen_us": 60,
    "timer_unit_us": 993,
    "timer_fixed_us": 150,
    "host_latency_us": 150,
    "bus_timeout_ms": 1000,
    "irq_lines": "level",
    "wake_nack": False,
    "d81_us": 0,
    "timer_after_wake": "reload",
}


def load_vendor_params():
    path = RE_SIM / "vendor_params.json"
    if not path.is_file():
        raise SystemExit(f"{path}: vendor parameters missing; vendor-image runs need tools/touchfw/re/sim/")
    params = json.loads(path.read_text())
    params["wiring"] = parse_hex(params["wiring"])
    return params


def parse_hex(value):
    if isinstance(value, str) and value.startswith("0x"):
        return int(value, 16)
    if isinstance(value, list):
        return [parse_hex(v) for v in value]
    if isinstance(value, dict):
        return {k: parse_hex(v) for k, v in value.items()}
    return value


def boot_residue_spec(name):
    if isinstance(name, (tuple, list)):
        return tuple((int(ram), int(flash), int(length)) for ram, flash, length in name)
    if name == "none":
        return ()
    if name != "checksum":
        raise ValueError("boot_residue is none or checksum")
    spec = parse_hex(load_vendor_params()["boot_residue"])
    return ((spec["ram"], spec["flash"], spec["length"]),)


def load_image(name):
    path = Path(IMAGES.get(name, name))
    if not path.is_file():
        raise SystemExit(f"{path}: not found (vendor images live in the git-ignored local/)")
    return path.read_bytes(), path


def load_rom():
    if not ROM_PATH.is_file():
        raise SystemExit(f"{ROM_PATH}: not found (the ROM dump lives in the git-ignored local/)")
    return ROM_PATH.read_bytes()


def sha256(data):
    return hashlib.sha256(data).hexdigest()


class System:
    def __init__(self, flash, rom, wiring, panel=None, **options):
        opts = dict(DEFAULTS)
        unknown = set(options) - set(opts)
        if unknown:
            raise ValueError(f"unknown options {sorted(unknown)}")
        opts.update(options)
        self.options = opts
        self.flash, self.rom = flash, rom
        self.wiring = wiring
        cfg = Config(f_cpu_hz=opts["f_cpu_hz"], take_point=opts["take_point"],
                     alignment_check=opts["alignment_check"], ram_policy=opts["ram_policy"],
                     ram_seed=opts["ram_seed"], flash_fetch_ws=opts["flash_fetch_ws"],
                     flash_ws_model=opts["flash_ws_model"], flash_refill_branch=opts["flash_refill_branch"],
                     flash_refill_busy=opts["flash_refill_busy"], flash_line_bytes=opts["flash_line_bytes"],
                     return_arrival=opts["return_arrival"],
                     boot_residue=boot_residue_spec(opts["boot_residue"]))
        self.chip = chip = Chip(flash, rom, cfg)
        self.panel = panel or AffinePanel()
        self.sysblock = chip.attach(SystemBlock())
        self.timer = chip.attach(Timer(unit_ps=opts["timer_unit_us"] * 10 ** 6, fixed_ps=opts["timer_fixed_us"] * 10 ** 6,
                                       watchdog_k=opts["watchdog_k"], reload_restarts=opts["reload_restarts"],
                                       after_wake=opts["timer_after_wake"]))
        self.gpio = chip.attach(Gpio(int_bit=wiring["int_bit"]))
        self.afe = chip.attach(Afe(wiring, self.panel, trigger=opts["trigger"], busy=opts["busy"],
                                   q_listen_ps=opts["q_listen_us"] * 10 ** 6,
                                   frame_counter=lambda: self.timer.reload_count))
        if opts["d81_us"]:
            self.afe.durations[0x81] = round(opts["d81_us"] * 10 ** 6)
        self.i2c = chip.attach(I2cSlave(stop_event=opts["stop_event"], timing=opts["i2c_timing"], gpio=self.gpio,
                                        wake_nack=opts["wake_nack"]))
        if opts["irq_lines"] == "level":
            chip.irq_line(1, self.timer.irq_level)
            chip.irq_line(3, self.afe.irq_level)
            chip.irq_line(4, self.i2c.irq_level)
        elif opts["irq_lines"] != "pulse":
            raise ValueError("irq_lines is level or pulse")
        self.host = HostRunner(chip, self.i2c, self.gpio, latency_ps=opts["host_latency_us"] * 10 ** 6,
                               address=wiring["i2c_address"], bus_timeout_ps=opts["bus_timeout_ms"] * MS)
        self.frame_starts = []
        chip.boundary_listeners.append(lambda: self.frame_starts.append(chip.now()))
        self.int_edges = []
        self.gpio.int_watchers.append(lambda level, t: self.int_edges.append((t, level)))

    def run_ms(self, ms):
        return self.chip.run(round(ms * MS))

    def host_stream(self):
        return [line for line in self.host.lines]

    def host_digest(self, with_times=True):
        content = []
        for line in self.host.lines:
            if line[0] in ("R", "F", "Z"):
                content.append(line if with_times else (line[0],))
            elif line[0] == "D":
                content.append(line if with_times else ("D",) + tuple(line[3:]))
            else:
                content.append(line if with_times else tuple(x for i, x in enumerate(line) if i != 1))
        return sha256(json.dumps(content, default=str).encode())[:16]

    def summary(self):
        chip = self.chip
        return {
            "flash_sha256": sha256(self.flash),
            "rom_sha256": sha256(self.rom),
            "options": self.options,
            "t_ms": chip.t / MS,
            "resets": [(t / MS, cause) for t, cause in chip.resets],
            "findings": chip.findings[:200],
            "conversions": self.afe.conversions,
            "conversion_kinds": self.afe.kinds,
            "frames": self.timer.reload_count,
            "host_errors": self.host.errors[:50],
            "host_digest": self.host_digest(True),
            "host_content_digest": self.host_digest(False),
            "python": sys.version.split()[0],
            "platform": f"{platform.system()} {platform.machine()}",
        }

    def write_outputs(self, out_dir):
        out = Path(out_dir)
        out.mkdir(parents=True, exist_ok=True)
        with open(out / "capture.txt", "w") as f:
            for line in self.host.lines:
                f.write(" ".join(str(x) for x in line) + "\n")
        with open(out / "mmio.txt", "w") as f:
            for (address, kind, size), (n, values, pc) in sorted(self.chip.mmio_log.items()):
                vs = " ".join(f"{v:#x}" for v in sorted(values)) if kind == "W" else ""
                f.write(f"{address:#010x} {kind} w{size * 8:<2} n={n:<8} first_pc={pc:#06x} {vs}\n")
        (out / "summary.json").write_text(json.dumps(self.summary(), indent=1, default=str))
        return out


def vendor_system(image="S", panel=None, **options):
    flash, path = load_image(image)
    params = load_vendor_params()
    return System(flash, load_rom(), params["wiring"], panel=panel, **options)
