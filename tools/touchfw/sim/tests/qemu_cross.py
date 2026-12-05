import argparse
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

import fwbuild
from system import System
from test_core import RowPanel, TEST_WIRING

RES = 0x20000300
LOGN = 0x2000037C
LOG = 0x20000380
RESF = 0x20000340
BOOTS = 0x20000404
DONE = 0xD0E
WORDS = {
    "exceptions": [RES + 4 * k for k in range(4, 11)],
    "frame": [RESF + 4 * k for k in range(8)],
    "priority": [],
    "reset": [BOOTS],
}
CASES = [("exceptions, nesting, tail-chain, stacking", "exceptions", ("FIXED_MODE=1",), True),
         ("frame, flags, LR, realignment", "frame", ("FIXED_MODE=13",), True),
         ("equal priority and PRIMASK", "priority", ("FIXED_MODE=14", "NO_TIMER_PHASE"), True),
         ("SYSRESETREQ", "reset", ("FIXED_MODE=3",), True),
         ("negative control: IRQ priorities swapped in the simulated build only", "priority",
          ("FIXED_MODE=14", "NO_TIMER_PHASE"), False)]


def observe(read_word, read_bytes, kind):
    out = {"done": read_word(RES)}
    for address in WORDS[kind]:
        out[f"{address:#010x}"] = read_word(address)
    n = min(read_word(LOGN), 64)
    out["log"] = list(read_bytes(LOG, n)) if n else []
    return out


def simulate(image, rom, kind):
    s = System(image, rom, TEST_WIRING, panel=RowPanel(), ram_policy="kept")
    s.run_ms(200)
    word = lambda a: struct.unpack("<I", s.chip.read_ram(a, 4))[0]
    return observe(word, s.chip.read_ram, kind)


class Qemu:
    def __init__(self, image):
        self.tmp = tempfile.TemporaryDirectory()
        path = Path(self.tmp.name) / "fw.bin"
        path.write_bytes(image)
        self.p = subprocess.Popen([shutil.which("qemu-system-arm"), "-M", "microbit", "-kernel", str(path),
                                   "-nographic", "-monitor", "stdio", "-serial", "none"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=0)
        self._until_prompt()

    def _until_prompt(self):
        buf = ""
        while not buf.endswith("(qemu) "):
            ch = self.p.stdout.read(1)
            if not ch:
                raise RuntimeError("qemu exited")
            buf += ch
        return buf

    def words(self, address, n):
        self.p.stdin.write(f"xp /{n}wx {address:#x}\n")
        text = self._until_prompt()
        values = []
        for line in text.splitlines():
            if ":" in line and line.strip().startswith("2000"):
                values += [int(w, 16) for w in line.split(":", 1)[1].split()]
        return values[:n]

    def word(self, address):
        return self.words(address, 1)[0]

    def read_bytes(self, address, n):
        data = b"".join(struct.pack("<I", w) for w in self.words(address & ~3, (n + 3) // 4 + 1))
        return data[address & 3:(address & 3) + n]

    def close(self):
        self.p.stdin.write("quit\n")
        self.p.wait(timeout=30)
        self.tmp.cleanup()


def qemu(image, kind, timeout_s):
    q = Qemu(image)
    try:
        t0 = time.monotonic()
        while q.word(RES) != DONE and time.monotonic() - t0 < timeout_s:
            time.sleep(0.05)
        return observe(q.word, q.read_bytes, kind)
    finally:
        q.close()


def main():
    p = argparse.ArgumentParser(description="differential run of the open test firmware on qemu-system-arm -M microbit")
    p.add_argument("--timeout", type=float, default=10.0)
    args = p.parse_args()
    if not shutil.which("qemu-system-arm"):
        print("qemu-system-arm not found (development tool, not a dependency)")
        return 2
    failed = 0
    for name, kind, defines, must_match in CASES:
        image, rom = fwbuild.build(defines=defines)
        sim_image = image if must_match else fwbuild.build(defines=defines + ("SWAP_PRIO",))[0]
        a, b = simulate(sim_image, rom, kind), qemu(image, kind, args.timeout)
        diff = {k: (a[k], b.get(k)) for k in a if a[k] != b.get(k)}
        compared = sum(len(v) if isinstance(v, list) else 1 for v in a.values())
        nonzero = sum(sum(1 for x in v if x) if isinstance(v, list) else int(bool(v)) for v in a.values())
        ok = (not diff and a["done"] == DONE) if must_match else bool(diff)
        failed += not ok
        verdict = ("identical" if not diff else "DIFFERENT") if must_match else ("differs as it must" if diff else
                                                                                 "CONTROL DID NOT DIFFER")
        print(f"{verdict:<20} {name:<66} {compared} values, {nonzero} non-zero"
              + (f"  {list(diff.items())[:3]}" if (diff and must_match) else ""))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
