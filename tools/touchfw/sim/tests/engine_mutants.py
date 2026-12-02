import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
SIM = HERE.parent

MUTANTS = [
    ("chip.py", "LR on entry always 0xFFFFFFF9",
     "mu.reg_write(A.UC_ARM_REG_LR, 0xFFFFFFF1 if self.active else 0xFFFFFFF9)",
     "mu.reg_write(A.UC_ARM_REG_LR, 0xFFFFFFF9)"),
    ("chip.py", "no stack realignment at entry", "realign = sp & 4", "realign = 0"),
    ("chip.py", "LR not restored at return", "for r, v in zip(SAVED, vals[:6]):", "for r, v in zip(SAVED, vals[:5]):"),
    ("chip.py", "equal priority preempts", "return best if best[1] < level else None",
     "return best if best[1] <= level else None"),
    ("chip.py", "higher IRQ number first among equal priorities", "if best is None or p < best[1]:",
     "if best is None or p <= best[1]:"),
    ("chip.py", "loads and stores 1 cycle", "    if m in LOADS_STORES:\n        return 2",
     "    if m in LOADS_STORES:\n        return 1"),
    ("chip.py", "pop {pc} 3 + N cycles", "            return 4 + n", "            return 3 + n"),
    ("chip.py", "bl 3 cycles", "    if m == \"bl\":\n        return 4", "    if m == \"bl\":\n        return 3"),
    ("chip.py", "unstacking ignores the realignment bit", "(sp + 32 + (4 if frame_xpsr & 0x200 else 0)) & 0xFFFFFFFF",
     "(sp + 32) & 0xFFFFFFFF"),
    ("chip.py", "PRIMASK ignored", "        if self.mu.reg_read(A.UC_ARM_REG_PRIMASK) & 1:\n            prio = min(prio, 0)",
     "        if False:\n            prio = min(prio, 0)"),
    ("chip.py", "wfi wake blocked by PRIMASK",
     "        level = THREAD_PRIORITY\n        for exc, p in self.active:\n            level = min(level, p)\n        return best[1] < level",
     "        return best[1] < self.execution_priority()"),
    ("chip.py", "no tail-chaining", "        best = self._takeable(level)\n        if best is not None:",
     "        best = None\n        if best is not None:"),
    ("chip.py", "flags not stacked", "frame_xpsr = (xpsr & 0xF0000000) | (1 << 24)", "frame_xpsr = (1 << 24)"),
    ("chip.py", "flags not restored", "mu.reg_write(A.UC_ARM_REG_XPSR, (frame_xpsr & 0xF0000000) | (1 << 24) | ipsr)",
     "mu.reg_write(A.UC_ARM_REG_XPSR, (1 << 24) | ipsr)"),
    ("chip.py", "no taken-branch penalty",
     "        if self.prev_cond is not None and address == self.prev_cond:\n            self.t += 2 * self.cycle_ps\n        self.cur_t0 = self.t\n        self.cur_block = block",
     "        self.cur_t0 = self.t\n        self.cur_block = block"),
    ("chip.py", "pending bit kept at entry",
     "        self._enter_exception(IRQ_BASE + best[0], best[1], self.mu.reg_read(A.UC_ARM_REG_PC))\n        self.pending &= ~(1 << best[0])",
     "        self._enter_exception(IRQ_BASE + best[0], best[1], self.mu.reg_read(A.UC_ARM_REG_PC))"),
    ("chip.py", "b, bx, blx 2 cycles", "    if m in (\"b\", \"bx\", \"blx\"):\n        return 3",
     "    if m in (\"b\", \"bx\", \"blx\"):\n        return 2"),
    ("chip.py", "mrs, msr, barriers 1 cycle", "    if m in (\"mrs\", \"msr\", \"dmb\", \"dsb\", \"isb\"):\n        return 4",
     "    if m in (\"mrs\", \"msr\", \"dmb\", \"dsb\", \"isb\"):\n        return 1"),
    ("chip.py", "exception entry free", "self.t += self.config.exc_entry_cycles * self.cycle_ps", "self.t += 0"),
    ("chip.py", "exception return free", "self.t += self.config.exc_return_cycles * self.cycle_ps", "self.t += 0"),
    ("chip.py", "tail-chain costs a full entry", "self.t += self.config.tail_chain_cycles * self.cycle_ps",
     "self.t += self.config.exc_entry_cycles * self.cycle_ps"),
    ("chip.py", "level lines not sampled at exception return",
     "        returning = self.active.pop()\n        self.sample_lines()",
     "        returning = self.active.pop()"),
    ("chip.py", "instruction guard faults at the block start",
     "        if block.bad is not None and block.bad.address not in self.bad_hooks:\n            bad = block.bad\n            if bad.address == address:",
     "        if block.bad is not None and block.bad.address not in self.bad_hooks:\n            bad = block.bad\n            if True:"),
    ("chip.py", "code memory writable", "        mu.mem_protect(0, CODE_SIZE, UC_PROT_READ | UC_PROT_EXEC)\n", ""),
    ("chip.py", "reset line held without resetting the peripherals",
     "            self.reset_held = True\n            self._reset_state()",
     "            self.reset_held = True\n            self.app_running = False"),
    ("periph.py", "timer period without the fixed term", "return round(counts * self.unit_ps / 32) + self.fixed_ps",
     "return round(counts * self.unit_ps / 32)"),
    ("periph.py", "timer status cleared by any write", "        if off == 2:\n            self.status &= ~value\n            return",
     "        if off == 2:\n            self.status = 0\n            return"),
    ("periph.py", "timer sets a second status bit", "        self.wdt += 1\n        self.status |= 1\n",
     "        self.wdt += 1\n        self.status |= 3\n"),
    ("periph.py", "deep sleep does not pause the timer", "        if deep and self.handle is not None:",
     "        if False and self.handle is not None:"),
    ("periph.py", "I2C deadline half a byte time", "due = ev[\"t\"] + (self.byte_ps // 9 if nxt == 0x20 else self.byte_ps)",
     "due = ev[\"t\"] + self.byte_ps // 2"),
    ("periph.py", "IRQ4 pended on any control write", "            if value & 0x80 and self.event is not None:",
     "            if self.event is not None:"),
    ("host.py", "probe ignores the check code", "    if chk & 0xFFFF0000 != CHECKCODE_HIGH:", "    if False:"),
    ("host.py", "no bus timeout", "            if not box.get(\"done\") and self.bus_timeout_ps:",
     "            if False:"),
]


def apply(root, fname, old, new):
    path = root / "tools" / "touchfw" / "sim" / fname
    text = path.read_text()
    if text.count(old) != 1:
        return False
    path.write_text(text.replace(old, new))
    return True


def run_one(index, mutant, base):
    fname, name, old, new = mutant
    with tempfile.TemporaryDirectory(dir=base) as tmp:
        root = Path(tmp)
        shutil.copytree(SIM, root / "tools" / "touchfw" / "sim",
                        ignore=shutil.ignore_patterns("__pycache__", "engine_mutants.py"))
        if not apply(root, fname, old, new):
            return index, name, "not applied", ""
        tests = root / "tools" / "touchfw" / "sim" / "tests"
        env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
        r = subprocess.run([sys.executable, "-B", "-m", "unittest", "discover", "-s", str(tests), "-t", str(tests),
                            "-p", "test_core.py"], capture_output=True, text=True, env=env, timeout=600)
        failed = [line.split()[1] for line in r.stderr.splitlines() if line.startswith(("FAIL:", "ERROR:"))]
        return index, name, "killed" if r.returncode else "SURVIVED", ", ".join(failed[:3])


def main():
    p = argparse.ArgumentParser(description="engine mutants against the core self-tests (V1)")
    p.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    args = p.parse_args()
    base = SIM.parents[2] / "out" / "touchfw-sim" / "engine-mutants"
    base.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = sorted(pool.map(lambda im: run_one(im[0], im[1], base), enumerate(MUTANTS)))
    killed = 0
    for index, name, verdict, tests in results:
        killed += verdict == "killed"
        print(f"{index:>2} {verdict:<11} {name:<52} {tests}")
    print(f"engine mutants: {killed} of {len(results)} killed by the core self-tests")
    return 0 if killed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
