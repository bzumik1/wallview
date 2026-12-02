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

RESULT = 0x20000300
WORDS = 128
CASES = [("exceptions, nesting, tail-chain, stacking", ("FIXED_MODE=1",)),
         ("frame, flags, LR, realignment", ("FIXED_MODE=13",)),
         ("equal priority and PRIMASK", ("FIXED_MODE=14", "NO_TIMER_PHASE")),
         ("SYSRESETREQ", ("FIXED_MODE=3",))]


def simulate(image, rom):
    s = System(image, rom, TEST_WIRING, panel=RowPanel(), ram_policy="kept")
    s.run_ms(200)
    return list(struct.unpack(f"<{WORDS}I", s.chip.read_ram(RESULT, 4 * WORDS)))


def qemu(image, wait_s):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "fw.bin"
        path.write_bytes(image)
        p = subprocess.Popen([shutil.which("qemu-system-arm"), "-M", "microbit", "-kernel", str(path), "-nographic",
                              "-monitor", "stdio", "-serial", "none"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, text=True)
        time.sleep(wait_s)
        out, _ = p.communicate(f"xp /{WORDS}wx {RESULT:#x}\nquit\n", timeout=30)
    words = []
    for line in out.splitlines():
        if line.startswith("2000") and ":" in line:
            words += [int(w, 16) for w in line.split(":", 1)[1].split()]
    return words[:WORDS]


def main():
    p = argparse.ArgumentParser(description="differential run of the open test firmware on qemu-system-arm -M microbit")
    p.add_argument("--wait", type=float, default=1.0)
    args = p.parse_args()
    if not shutil.which("qemu-system-arm"):
        print("qemu-system-arm not found (development tool, not a dependency)")
        return 2
    failed = 0
    for name, defines in CASES:
        image, rom = fwbuild.build(defines=defines)
        a, b = simulate(image, rom), qemu(image, args.wait)
        diff = [(RESULT + 4 * i, x, y) for i, (x, y) in enumerate(zip(a, b)) if x != y]
        ok = len(b) == WORDS and not diff
        failed += not ok
        print(f"{'identical' if ok else 'DIFFERENT'}  {name:<44} {' '.join(defines)}"
              + ("" if ok else f"  {[(hex(ad), hex(x), hex(y)) for ad, x, y in diff[:6]]}"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
