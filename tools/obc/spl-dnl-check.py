#!/usr/bin/env python3
import re
import sys

WDT_CRR = 0xFF1E000C
WDT_RESTART = 0x76
BROM_BOOT_NEXTSTAGE = 1
BROM_BOOT_ENTER_DNL = 2
NO_REG_WRITE = {"cmp", "cmn", "tst", "b", "bl", "br", "blr", "ret", "cbz", "cbnz", "tbz", "tbnz",
                "dmb", "dsb", "isb", "nop", "msr", "hint", "eret"}
BRANCHES = {"b", "bl", "br", "blr", "ret", "cbz", "cbnz", "tbz", "tbnz", "eret"}
ENDS = {"b", "br", "ret", "eret"}
CALLS_LONGJMP = {"back_to_bootrom", "save_boot_params"}
SPECIAL = {"back_to_bootrom", "save_boot_params", "board_return_to_bootrom", "board_init_f", "board_init_r",
           "wv_guard_failed", "board_spl_boot_failed", "spl_board_prepare_for_boot", "cleanup_before_linux",
           "enable_caches", "icache_disable", "dcache_disable", "longjmp"}

FUNC_RE = re.compile(r"^([0-9a-f]+) <([^>]+)>:$")
INSN_RE = re.compile(r"^\s*([0-9a-f]+):\s+(\S+)\s*(.*)$")
TARGET_RE = re.compile(r"(?:0x)?([0-9a-f]+) <([^>]+)>")
SYMREF_RE = re.compile(r"<([^>+]+)(?:\+0x[0-9a-f]+)?>")
WRITEBACK_RE = re.compile(r"\[x(\d+)(?:, #-?(?:0x[0-9a-f]+|\d+))?\](?:!|, )")
IMM_RE = re.compile(r"#(-?(?:0x[0-9a-f]+|\d+))")


class Insn:
    def __init__(self, addr, mnem, ops):
        self.addr = addr
        self.mnem = mnem
        self.ops = ops
        m = TARGET_RE.search(ops) if self.is_branch() else None
        self.target = int(m.group(1), 16) if m else None
        self.target_sym = m.group(2).split("+")[0] if m else None

    def is_branch(self):
        return self.mnem in BRANCHES or self.mnem.startswith("b.")

    def calls(self, sym):
        return self.mnem in ("b", "bl") and self.target_sym == sym

    def refers(self, sym):
        return sym in SYMREF_RE.findall(self.ops)


def parse(path):
    funcs = {}
    dupes = set()
    current = None
    with open(path) as f:
        for line in f:
            line = line.rstrip("\n")
            m = FUNC_RE.match(line)
            if m:
                current = m.group(2)
                if current in funcs:
                    dupes.add(current)
                    current = f"{current}@{m.group(1)}"
                funcs[current] = []
                continue
            m = INSN_RE.match(line)
            if m and current is not None:
                ops = m.group(3).split("//")[0].strip()
                funcs[current].append(Insn(int(m.group(1), 16), m.group(2), ops))
    return funcs, dupes


def reg_num(op):
    m = re.fullmatch(r"[wx](\d+)", op.strip())
    return int(m.group(1)) if m else None


def operands(ops):
    return [o.strip() for o in re.split(r",(?![^\[]*\])", ops)]


def track(insns, targets):
    regs = {}
    states = []
    prev = None
    for insn in insns:
        if insn.addr in targets or (prev is not None and prev.mnem in ENDS):
            regs = {}
        prev = insn
        states.append(dict(regs))
        ops = operands(insn.ops)
        dst = reg_num(ops[0]) if ops else None
        wb = WRITEBACK_RE.search(insn.ops)
        if wb:
            regs.pop(int(wb.group(1)), None)
        if insn.mnem == "mov" and dst is not None and len(ops) == 2 and ops[1].startswith("#"):
            regs[dst] = int(IMM_RE.match(ops[1]).group(1), 0) & 0xFFFFFFFFFFFFFFFF
        elif insn.mnem == "movk" and dst is not None and len(ops) == 3 and ops[2] == "lsl #16":
            if dst in regs:
                imm = int(IMM_RE.match(ops[1]).group(1), 0)
                regs[dst] = (regs[dst] & ~0xFFFF0000) | (imm << 16)
            else:
                regs.pop(dst, None)
        elif insn.mnem in ("bl", "blr", "smc", "hvc", "svc"):
            for r in list(regs):
                if r <= 18 or r == 30:
                    del regs[r]
        elif insn.mnem.startswith("st") and ("xr" in insn.mnem or "xp" in insn.mnem):
            regs.pop(dst, None)
        elif insn.mnem in NO_REG_WRITE or insn.mnem.startswith("b.") or insn.mnem.startswith("st"):
            pass
        else:
            for op in ops[:2] if insn.mnem.startswith("ld") and insn.mnem.endswith("p") else ops[:1]:
                r = reg_num(op)
                if r is not None:
                    regs.pop(r, None)
    return states


def is_wdt_restart(insn, state):
    if insn.mnem != "str":
        return False
    ops = operands(insn.ops)
    if len(ops) != 2 or not ops[0].startswith("w"):
        return False
    m = re.fullmatch(r"\[x(\d+)(?:,\s*#(0x[0-9a-f]+|\d+))?\]", ops[1])
    if not m:
        return False
    base = state.get(int(m.group(1)))
    off = int(m.group(2), 0) if m.group(2) else 0
    return base is not None and base + off == WDT_CRR and state.get(reg_num(ops[0])) == WDT_RESTART


class Checker:
    def __init__(self, funcs, dupes):
        self.funcs = funcs
        self.errors = [f"{name} is defined more than once" for name in sorted(dupes) if name in SPECIAL]
        self.targets = {i.target for insns in funcs.values() for i in insns if i.target is not None}
        self.states = {name: track(insns, self.targets) for name, insns in funcs.items()}

    def fail(self, msg):
        self.errors.append(msg)

    def straight(self, insns, lo, hi):
        return (all(not insns[k].is_branch() for k in range(lo + 1, hi)) and
                all(insns[k].addr not in self.targets for k in range(lo + 1, hi + 1)))

    def w0(self, name, k):
        return self.states[name][k].get(0)

    def boot_failed_ends_with_restart(self):
        name = "board_spl_boot_failed"
        insns = self.funcs.get(name)
        if not insns:
            self.fail(f"{name} not found")
            return False
        calls = [k for k, i in enumerate(insns) if i.mnem in ("bl", "blr")]
        rets = [k for k, i in enumerate(insns) if i.mnem == "ret"]
        if len(rets) != 1 or rets[0] != len(insns) - 1:
            self.fail(f"{name}: expected one ret, as its last instruction")
            return False
        lo, hi = insns[0].addr, insns[-1].addr
        if any(i.is_branch() and i.mnem not in ("bl", "blr", "ret") and (i.target is None or not lo <= i.target <= hi)
               for i in insns):
            self.fail(f"{name}: leaves by a branch, not only by its ret")
            return False
        start = calls[-1] if calls else 0
        for k in range(start + 1, rets[0]):
            if is_wdt_restart(insns[k], self.states[name][k]) and self.straight(insns, k, rets[0]):
                return True
        self.fail(f"{name}: no watchdog restart after its last call")
        return False

    def check_guarded(self, name, k):
        insns = self.funcs[name]
        states = self.states[name]
        where = f"{name}+0x{insns[k].addr - insns[0].addr:x}"
        if self.w0(name, k) != BROM_BOOT_ENTER_DNL:
            self.fail(f"{where}: back_to_bootrom without w0 = {BROM_BOOT_ENTER_DNL}")
            return
        p = k - 1
        while p >= 0 and not insns[p].is_branch():
            p -= 1
        if p < 0 or not insns[p].calls("spl_board_prepare_for_boot") or insns[p].mnem != "bl":
            self.fail(f"{where}: back_to_bootrom not directly after spl_board_prepare_for_boot")
            return
        if not self.straight(insns, p, k):
            self.fail(f"{where}: a branch target between spl_board_prepare_for_boot and back_to_bootrom")
            return
        q = p - 1
        while q >= 0 and not insns[q].is_branch() and not is_wdt_restart(insns[q], states[q]):
            q -= 1
        if q < 0:
            self.fail(f"{where}: no watchdog restart before spl_board_prepare_for_boot")
            return
        if not self.straight(insns, q, p):
            self.fail(f"{where}: a branch target between the watchdog restart and spl_board_prepare_for_boot")
            return
        if is_wdt_restart(insns[q], states[q]):
            return
        if insns[q].mnem == "bl" and insns[q].calls("board_spl_boot_failed") and self.boot_failed_ends_with_restart():
            return
        self.fail(f"{where}: no watchdog restart before spl_board_prepare_for_boot")

    def calls_before_leaving(self, name, required):
        insns = self.funcs.get(name, [])
        missing = [sym for sym in required if not any(i.calls(sym) for i in insns)]
        if missing:
            self.fail(f"{name} does not call {', '.join(missing)}")
            return
        left = list(required)
        for insn in insns:
            if not left:
                return
            if insn.mnem == "bl" and insn.target_sym in left:
                left.remove(insn.target_sym)
            elif insn.mnem == "b" and left == [insn.target_sym]:
                return
            elif insn.is_branch() and insn.mnem not in ("bl", "blr"):
                self.fail(f"{name}: a branch or return before it calls {', '.join(left)}")
                return
        if left:
            self.fail(f"{name} does not call {', '.join(left)}")

    def check_prepare(self):
        self.calls_before_leaving("spl_board_prepare_for_boot", ["cleanup_before_linux"])
        self.calls_before_leaving("cleanup_before_linux", ["icache_disable", "dcache_disable"])

    def reachable(self, insns, starts):
        index = {i.addr: k for k, i in enumerate(insns)}
        seen = set()
        todo = list(starts)
        while todo:
            k = todo.pop()
            if k in seen or k >= len(insns):
                continue
            seen.add(k)
            insn = insns[k]
            if insn.mnem in ("br", "ret", "eret"):
                continue
            if insn.is_branch() and insn.mnem not in ("bl", "blr") and insn.target in index:
                todo.append(index[insn.target])
            if insn.mnem != "b":
                todo.append(k + 1)
        return seen

    def check_board_init_f(self):
        insns = self.funcs.get("board_init_f", [])
        caches = [k for k, i in enumerate(insns) if i.calls("enable_caches")]
        if not caches:
            self.fail("board_init_f does not call enable_caches")
            return
        after = self.reachable(insns, caches)
        for k in after:
            if insns[k].calls("back_to_bootrom"):
                self.fail("board_init_f: back_to_bootrom reachable after enable_caches")
            if insns[k].mnem == "br":
                self.fail("board_init_f: an indirect branch after enable_caches")

    def run(self):
        self.check_prepare()
        self.check_board_init_f()
        guarded = set()
        for name, insns in self.funcs.items():
            for k, insn in enumerate(insns):
                if insn.refers("longjmp") and name not in CALLS_LONGJMP and name != "longjmp":
                    self.fail(f"{name}: refers to longjmp")
                if not insn.refers("back_to_bootrom"):
                    continue
                if not insn.calls("back_to_bootrom"):
                    if name != "back_to_bootrom":
                        self.fail(f"{name}+0x{insn.addr - insns[0].addr:x}: refers to back_to_bootrom other than by b or bl")
                    continue
                if name == "board_return_to_bootrom":
                    if self.w0(name, k) != BROM_BOOT_NEXTSTAGE:
                        self.fail(f"{name}: back_to_bootrom without w0 = {BROM_BOOT_NEXTSTAGE}")
                elif name == "board_init_f":
                    if self.w0(name, k) != BROM_BOOT_ENTER_DNL:
                        self.fail(f"board_init_f: back_to_bootrom without w0 = {BROM_BOOT_ENTER_DNL}")
                else:
                    self.check_guarded(name, k)
                    guarded.add(name)
        for name in ("board_init_r", "wv_guard_failed"):
            if name not in guarded:
                self.fail(f"{name}: no download mode call")
        return self.errors


def main():
    if len(sys.argv) != 2:
        print("usage: spl-dnl-check.py DISASSEMBLY (objdump -d --no-show-raw-insn of u-boot-spl)", file=sys.stderr)
        return 2
    funcs, dupes = parse(sys.argv[1])
    errors = Checker(funcs, dupes).run()
    for e in errors:
        print("FAIL " + e)
    if errors:
        return 1
    print("SPL download mode: board_init_r and wv_guard_failed restart the watchdog, turn the MMU and caches off "
          "and pass 2; board_init_f passes 2 before enable_caches; board_return_to_bootrom passes 1; "
          "no other caller without the same restart and cache sequence")
    return 0


if __name__ == "__main__":
    sys.exit(main())
