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

CONTROL = ("chip.py", "no-op control (must survive)", "    def now(self):\n", "    def now(self) :\n")
FRESH = [
    ("chip.py", "fresh: realignment bit not stacked", "| (0x200 if realign else 0) | (xpsr & 0x3F)", "| (xpsr & 0x3F)"),
    ("chip.py", "fresh: r12 and lr swapped in the frame",
     "SAVED = (A.UC_ARM_REG_R0, A.UC_ARM_REG_R1, A.UC_ARM_REG_R2, A.UC_ARM_REG_R3, A.UC_ARM_REG_R12, A.UC_ARM_REG_LR)",
     "SAVED = (A.UC_ARM_REG_R0, A.UC_ARM_REG_R1, A.UC_ARM_REG_R2, A.UC_ARM_REG_R3, A.UC_ARM_REG_LR, A.UC_ARM_REG_R12)"),
    ("periph.py", "fresh: AFE result written to the channel register itself", "self.put(address + 2, 2, int(r) & 0xFFFF)",
     "self.put(address, 2, int(r) & 0xFFFF)"),
    ("periph.py", "fresh: INT driven from reset", "        self.driven = False\n", "        self.driven = True\n"),
    ("host.py", "fresh: no host delay after a transfer", "self.chip.event_now() + self.latency_ps // 5, tr)",
     "self.chip.event_now(), tr)"),
    ("chip.py", "fresh: wfi wakes on a disabled pending interrupt", "        cand = self.pending & self.enabled",
     "        cand = self.pending"),
    ("periph.py", "fresh: timer counts in 31 units", "round(counts * self.unit_ps / 32)", "round(counts * self.unit_ps / 31)"),
    ("chip.py", "fresh: SYSRESETREQ ignored", "                self.stop_req = (\"reset\", \"SYSRESETREQ\")",
     "                pass"),
    ("periph.py", "fresh: STOP event one byte time late", "self.byte_ps // 9 if nxt == 0x20 else self.byte_ps",
     "self.byte_ps if nxt == 0x20 else self.byte_ps"),
    ("periph.py", "fresh: H-a starts without enable", "if value & 2 and (enable or t == \"H-c\"):", "if value & 2:"),
    ("chip.py", "fresh: boot delay 20 ms", "    boot_delay_ps: int = 28 * MS", "    boot_delay_ps: int = 20 * MS"),
    ("host.py", "fresh: probe accepts version 0xa5a5a5a5", "    if int.from_bytes(bytes(tr[\"reads\"][0]), \"little\") == VERSION_INVALID:",
     "    if False:"),
    ("chip.py", "fresh: wfi costs 1 cycle", "    if m == \"wfi\":\n        return 2", "    if m == \"wfi\":\n        return 1"),
]
RESYNC = [("lockstep.py", f"re-sync omits {c}", f'    if "{c}" not in skip:', '    if False:')
          for c in ("chip", "events", "nvic", "exceptions", "registers", "ram", "mmio", "peripherals", "host")]
EQUIVALENT = [
    ("periph.py", "fresh, equivalent: read byte taken from the data register instead of the byte written",
     "the data register holds the byte the handler wrote last, which is the byte recorded as sent; the two differ "
     "only if a write to another register changed the data register, which the model does not do"),
    ("chip.py", "review 2, equivalent: IPSR not stacked", "the stacked xPSR is rebuilt from the active list on return"),
]
REVIEW2 = [
    ("chip.py", "review 2: IPSR not restored after a nested return",
     "        ipsr = self.active[-1][0] if self.active else 0", "        ipsr = 0"),
    ("chip.py", "review 2: EXC_RETURN nesting not checked",
     "        if (value == 0xFFFFFFF9) != (len(self.active) == 1):", "        if False:"),
    ("chip.py", "review 2: ICPR ignored", "        elif address == ICPR:\n            self.pending &= ~value",
     "        elif address == ICPR:\n            self.pending &= ~0"),
    ("chip.py", "review 2: ldm and stm one cycle more", "        return 1 + n\n    if m == \"bl\":",
     "        return 2 + n\n    if m == \"bl\":"),
    ("chip.py", "review 2: a level line re-pends its own active handler",
     "            if n not in active and not self.pending >> n & 1 and level_fn():",
     "            if not self.pending >> n & 1 and level_fn():"),
    ("chip.py", "review 2: AIRCR reset without the key", "            if (value >> 16) == 0x05FA and value & 4:",
     "            if value & 4:"),
    ("periph.py", "review 2: watchdog feed ignored", "        if off == 4:\n            self.wdt = 0\n            return",
     "        if off == 4:\n            return"),
    ("periph.py", "review 2: reload always restarts the period", "            if self.reload_restarts or self.handle is None:",
     "            if True:"),
    ("chip.py", "review 2: tail-chaining ignores PRIMASK",
     "        if mu.reg_read(A.UC_ARM_REG_PRIMASK) & 1:\n            level = min(level, 0)\n        best = self._takeable(level)",
     "        best = self._takeable(level)"),
]
MUTANTS = [
    ("chip.py", "taken-branch penalty dropped when an instruction-mode stop hits the target",
     "        self._taken_branch(address)\n        if self.stop_req is not None or self.t >= self.horizon or self._takeable() is not None:\n            uc.emu_stop()\n            return\n",
     "        if self.stop_req is not None or self.t >= self.horizon or self._takeable() is not None:\n            uc.emu_stop()\n            return\n        self._taken_branch(address)\n"),
    ("chip.py", "taken-branch penalty dropped when a block-mode stop hits the target",
     ('        self._taken_branch(address)\n'
      '        if self.stop_req is not None or self.t >= self.horizon or (self.pending & self.enabled\n'
      '                                                                   and self._takeable() is not None):\n'
      '            uc.emu_stop()\n'
      '            return\n'
      '        if self.boundary_pending:\n'
      '            self.boundary_pending = False\n'
      '            self.boundary_hit = True\n'
      '            uc.emu_stop()\n'
      '            return\n'
      '        block = self._decode_block(address, size)\n'
      '        if block.bad is not None and block.bad.address not in self.bad_hooks:\n'
      '            bad = block.bad\n'
      '            if bad.address == address:\n'
      '                self.stop_req = ("fault", address, f"instruction outside ARMv6-M: {bad.mnemonic} at {address:#06x}")\n'
      '            else:\n'
      '                self.bad_hooks.add(bad.address)\n'
      '                uc.hook_add(UC_HOOK_CODE, self._on_bad, begin=bad.address, end=bad.address)\n'
      '                uc.ctl_remove_cache(address, address + size)\n'
      '            uc.emu_stop()\n'
      '            return\n'
      '        self.cur_t0 = self.t\n'),
     ('        if self.stop_req is not None or self.t >= self.horizon or (self.pending & self.enabled\n'
      '                                                                   and self._takeable() is not None):\n'
      '            uc.emu_stop()\n'
      '            return\n'
      '        if self.boundary_pending:\n'
      '            self.boundary_pending = False\n'
      '            self.boundary_hit = True\n'
      '            uc.emu_stop()\n'
      '            return\n'
      '        block = self._decode_block(address, size)\n'
      '        if block.bad is not None and block.bad.address not in self.bad_hooks:\n'
      '            bad = block.bad\n'
      '            if bad.address == address:\n'
      '                self.stop_req = ("fault", address, f"instruction outside ARMv6-M: {bad.mnemonic} at {address:#06x}")\n'
      '            else:\n'
      '                self.bad_hooks.add(bad.address)\n'
      '                uc.hook_add(UC_HOOK_CODE, self._on_bad, begin=bad.address, end=bad.address)\n'
      '                uc.ctl_remove_cache(address, address + size)\n'
      '            uc.emu_stop()\n'
      '            return\n'
      '        self._taken_branch(address)\n'
      '        self.cur_t0 = self.t\n')),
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
    ("chip.py", "no tail-chaining", "        best = self._takeable(level)\n        if best is not None and",
     "        best = None\n        if best is not None and"),
    ("chip.py", "flags not stacked", "frame_xpsr = (xpsr & 0xF0000000) | (1 << 24)", "frame_xpsr = (1 << 24)"),
    ("chip.py", "flags not restored", "mu.reg_write(A.UC_ARM_REG_XPSR, (frame_xpsr & 0xF0000000) | (1 << 24) | ipsr)",
     "mu.reg_write(A.UC_ARM_REG_XPSR, (1 << 24) | ipsr)"),
    ("chip.py", "no taken-branch penalty",
     "            if address == self.prev_cond:\n                self.t += 2 * self.cycle_ps\n",
     ""),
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
    ("chip.py", "level lines not sampled after a peripheral write",
     "            if self.lines:\n                self.sample_lines()\n                if self.in_emulation",
     "            if False:\n                self.sample_lines()\n                if self.in_emulation"),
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
    ("chip.py", "boot residue only at power-on", "        for ram_address, flash_address, length in self.config.boot_residue:",
     "        for ram_address, flash_address, length in (self.config.boot_residue if power_on else ()):"),
    ("chip.py", "boot residue one byte short",
     "bytes(self.flash[flash_address:flash_address + length])", "bytes(self.flash[flash_address:flash_address + length - 1])"),
    ("system.py", "boot residue option ignored", "                     boot_residue=boot_residue_spec(opts[\"boot_residue\"]))",
     "                     boot_residue=())"),
    ("system.py", "boot residue accepts any name", "    if name != \"checksum\":\n        raise ValueError(\"boot_residue is none or checksum\")",
     "    if name != \"checksum\":\n        return ()"),
    ("chip.py", "flash data reads free", "self.flash_read_ps = round(self.config.flash_fetch_ws * self.cycle_ps)",
     "self.flash_read_ps = 0"),
    ("chip.py", "flash fetch wait states rounded to whole cycles", "                cycles += self.uniform_fetch_ws",
     "                cycles += round(self.uniform_fetch_ws)"),
    ("chip.py", "flash data read wait states rounded to whole cycles",
     "self.flash_read_ps = round(self.config.flash_fetch_ws * self.cycle_ps)",
     "self.flash_read_ps = round(self.config.flash_fetch_ws) * self.cycle_ps"),
    ("chip.py", "flash data read does not move the CPU time",
     "        self.t += self.flash_read_ps\n        if self.flash_read_shifts_block:",
     "        if self.flash_read_shifts_block:"),
    ("chip.py", "flash data read does not move the CPU time in block mode",
     "        self.t += self.flash_read_ps\n        if self.flash_read_shifts_block:",
     "        if not self.flash_read_shifts_block:\n            self.t += self.flash_read_ps\n        if self.flash_read_shifts_block:"),
    ("chip.py", "flash data read does not shift the rest of the block",
     "            self.cur_t0 += self.flash_read_ps", "            pass"),
    ("chip.py", "flash data read hook starts at 4", "self._on_flash_read, begin=0, end=FLASH_SIZE - 1)",
     "self._on_flash_read, begin=4, end=FLASH_SIZE - 1)"),
    ("chip.py", "flash data read hook ends one byte early", "self._on_flash_read, begin=0, end=FLASH_SIZE - 1)",
     "self._on_flash_read, begin=0, end=FLASH_SIZE - 2)"),
    ("chip.py", "flash data read hook ends one word early", "self._on_flash_read, begin=0, end=FLASH_SIZE - 1)",
     "self._on_flash_read, begin=0, end=FLASH_SIZE - 5)"),
    ("chip.py", "flash data read hook runs up to the ROM", "self._on_flash_read, begin=0, end=FLASH_SIZE - 1)",
     "self._on_flash_read, begin=0, end=ROM_BASE - 1)"),
    ("chip.py", "trapping unaligned flash read pays the wait states",
     "        if self.config.alignment_check and address % size:\n            return\n        self.t += self.flash_read_ps",
     "        self.t += self.flash_read_ps"),
    ("chip.py", "flash byte and halfword reads free",
     "        if self.config.alignment_check and address % size:\n            return\n",
     "        if self.config.alignment_check and address % size or size < 4:\n            return\n"),
    ("chip.py", "flash reads by ROM code free",
     "        if self.config.alignment_check and address % size:\n            return\n",
     "        if self.config.alignment_check and address % size or uc.reg_read(A.UC_ARM_REG_PC) >= ROM_BASE:\n"
     "            return\n"),
    ("chip.py", "ROM fetches pay the flash wait states", "            if address < FLASH_SIZE and self.uniform_fetch_ws:",
     "            if self.uniform_fetch_ws:"),
    ("chip.py", "aligned halfword flash read treated as unaligned",
     "        if self.config.alignment_check and address % size:\n            return\n        self.t += self.flash_read_ps",
     "        if self.config.alignment_check and address % 4:\n            return\n        self.t += self.flash_read_ps"),
]

FETCH = [
    ("chip.py", "fetch: every instruction pays a fetch", "n = (first != self.fetch_word) + (last != first)",
     "n = 1 + (last != first)"),
    ("chip.py", "fetch: the second word of a spanning instruction is free",
     "n = (first != self.fetch_word) + (last != first)", "n = int(first != self.fetch_word)"),
    ("chip.py", "fetch: a spanning instruction pays the second word only",
     "n = (first != self.fetch_word) + (last != first)", "n = int(last != self.fetch_word)"),
    ("chip.py", "fetch: the last word is its first after a span", "        self.fetch_word = last\n",
     "        self.fetch_word = first\n"),
    ("chip.py", "fetch: a spanning instruction ends one byte late",
     "last = (ins.address + ins.size - 1) & self.fetch_mask", "last = (ins.address + ins.size) & self.fetch_mask"),
    ("chip.py", "fetch: fetch pairing on halfwords", "self.fetch_mask = ~3 if self.fetch_forgets",
     "self.fetch_mask = ~1 if self.fetch_forgets"),
    ("chip.py", "fetch: word model fetches 8 bytes", "self.fetch_mask = ~3 if self.fetch_forgets",
     "self.fetch_mask = ~7 if self.fetch_forgets"),
    ("chip.py", "fetch: a branch keeps the last word",
     "        self.fetch_from = prev.address if prev.flow in (None, \"jump\") else None\n"
     "        if self.fetch_forgets:\n            self.fetch_word = None",
     "        self.fetch_from = prev.address if prev.flow in (None, \"jump\") else None"),
    ("chip.py", "fetch: the line model forgets its line at a branch",
     "        self.fetch_from = prev.address if prev.flow in (None, \"jump\") else None\n"
     "        if self.fetch_forgets:",
     "        self.fetch_from = prev.address if prev.flow in (None, \"jump\") else None\n        if True:"),
    ("chip.py", "fetch: an exception keeps the last word",
     "        self.fetch_from = None\n        if self.fetch_forgets:\n            self.fetch_word = None",
     "        self.fetch_from = None"),
    ("chip.py", "fetch: the line model forgets its line at an exception",
     "        self.fetch_from = None\n        if self.fetch_forgets:",
     "        self.fetch_from = None\n        if True:"),
    ("chip.py", "fetch: ROM code replaces the line",
     "        if ins.address >= FLASH_SIZE:\n            return 0\n        first",
     "        if ins.address >= FLASH_SIZE:\n            self.fetch_word = None\n            return 0\n        first"),
    ("chip.py", "fetch: ROM fetches pay in the word model",
     "        if ins.address >= FLASH_SIZE:\n            return 0\n        first", "        first"),
    ("chip.py", "fetch: refill on every instruction",
     "        if prev.flow is None and prev.cond_target != address and address == prev.address + prev.size:",
     "        if False:"),
    ("chip.py", "fetch: a taken conditional to the next instruction is sequential",
     "        if prev.flow is None and prev.cond_target != address and address == prev.address + prev.size:",
     "        if prev.flow is None and address == prev.address + prev.size:"),
    ("chip.py", "fetch: a taken conditional is sequential",
     "        if prev.flow is None and prev.cond_target != address and address == prev.address + prev.size:",
     "        if prev.flow is None:"),
    ("chip.py", "fetch: refill of a branch charged again after a stop",
     "            return\n        self.fetch_prev = None\n        self.fetch_from = prev.address",
     "            return\n        self.fetch_from = prev.address"),
    ("chip.py", "fetch: refill of a branch charged after the stop at its target",
     "        if self.fetch_model:\n            self._fetch_flow(address)\n        self._taken_branch(address)\n"
     "        if self.stop_req is not None or self.t >= self.horizon or self._takeable() is not None:\n"
     "            uc.emu_stop()\n            return\n",
     "        self._taken_branch(address)\n"
     "        if self.stop_req is not None or self.t >= self.horizon or self._takeable() is not None:\n"
     "            uc.emu_stop()\n            return\n"
     "        if self.fetch_model:\n            self._fetch_flow(address)\n"),
    ("chip.py", "fetch: refill of branches out of ROM",
     "        if prev.address < FLASH_SIZE:\n            self._refill(", "        if True:\n            self._refill("),
    ("chip.py", "fetch: refill of exception returns out of ROM",
     "        refilled = self.fetch_model and ins.address < FLASH_SIZE", "        refilled = self.fetch_model"),
    ("chip.py", "fetch: no refill at an exception return", "            self._refill(True)\n",
     "            pass\n"),
    ("chip.py", "fetch: exception return pays the branch refill", "            self._refill(True)\n",
     "            self._refill(False)\n"),
    ("chip.py", "fetch: refill ignored", "        self.t += words * self.flash_read_ps\n", "        pass\n"),
    ("chip.py", "fetch: refill classes swapped",
     "words = self.config.flash_refill_busy if busy else self.config.flash_refill_branch",
     "words = self.config.flash_refill_branch if busy else self.config.flash_refill_busy"),
    ("chip.py", "fetch: refill classes merged into the branch class",
     "words = self.config.flash_refill_busy if busy else self.config.flash_refill_branch",
     "words = self.config.flash_refill_branch"),
    ("chip.py", "fetch: refill classes counted as one",
     "self.fetch_counts[\"busy_branches\" if busy else \"branches\"] += 1", "self.fetch_counts[\"branches\"] += 1"),
    ("chip.py", "fetch: pop {pc} pays the branch refill", "self._refill(prev.flow == \"pop_pc\" or (",
     "self._refill(False or ("),
    ("chip.py", "fetch: an indirect branch after a load pays the branch refill",
     "(prev.flow == \"indirect\" and self.fetch_prev_after_load)", "False"),
    ("chip.py", "fetch: every indirect branch pays the busy refill",
     "(prev.flow == \"indirect\" and self.fetch_prev_after_load)", "prev.flow == \"indirect\""),
    ("chip.py", "fetch: b and bl after a load pay the busy refill",
     "(prev.flow == \"indirect\" and self.fetch_prev_after_load)", "self.fetch_prev_after_load"),
    ("chip.py", "fetch: a store before an indirect branch counts as a load",
     "self._decode_insn(self.fetch_prev).data == \"load\"", "self._decode_insn(self.fetch_prev).data is not None"),
    ("chip.py", "fetch: a load before a branch is remembered across the branch",
     "        self.fetch_prev_after_load = after_load\n",
     "        self.fetch_prev_after_load = after_load or self.fetch_prev_after_load\n"),
    ("chip.py", "fetch: pop {pc} not recognised",
     "    if m == \"pop\" and \"pc\" in ins.op_str:\n        return \"pop_pc\"",
     "    if m == \"pop\" and ins.op_str == \"{pc}\":\n        return \"pop_pc\""),
    ("chip.py", "fetch: blx is no branch", "    if m in (\"bx\", \"blx\") or (", "    if m == \"bx\" or ("),
    ("chip.py", "fetch: mov pc is no branch", "(m in (\"mov\", \"add\") and ins.op_str.startswith(\"pc\"))",
     "(m == \"add\" and ins.op_str.startswith(\"pc\"))"),
    ("chip.py", "fetch: add pc is no branch", "(m in (\"mov\", \"add\") and ins.op_str.startswith(\"pc\"))",
     "(m == \"mov\" and ins.op_str.startswith(\"pc\"))"),
    ("chip.py", "fetch: b is no branch", "    if m == \"b\":\n        return \"jump\"\n", ""),
    ("chip.py", "fetch: every mov and add is a branch", "(m in (\"mov\", \"add\") and ins.op_str.startswith(\"pc\"))",
     "m in (\"mov\", \"add\", \"movs\")"),
    ("chip.py", "fetch: no vector fetch",
     "            self.fetch_counts[\"vectors\"] += 1\n            self.t += self.flash_read_ps",
     "            self.fetch_counts[\"vectors\"] += 1"),
    ("chip.py", "fetch: vector fetches not counted", "            self.fetch_counts[\"vectors\"] += 1\n", ""),
    ("chip.py", "fetch: vector fetch before the state is forgotten",
     "            self._forget_fetch()\n            self.fetch_counts[\"vectors\"] += 1",
     "            self.fetch_counts[\"vectors\"] += 1"),
    ("chip.py", "fetch: beats not counted", "            self.fetch_counts[\"beats\"] += 1", "            pass"),
    ("chip.py", "fetch: beats not counted at 0 wait states",
     "        if self.config.flash_fetch_ws or self.fetch_model:", "        if self.config.flash_fetch_ws:"),
    ("chip.py", "fetch: a data read replaces the line", "            self.fetch_counts[\"beats\"] += 1\n",
     "            self.fetch_counts[\"beats\"] += 1\n            if not self.fetch_forgets:\n"
     "                self.fetch_word = address & self.fetch_mask\n"),
    ("chip.py", "fetch: a vector replaces the line", "            self.fetch_counts[\"vectors\"] += 1\n",
     "            self.fetch_counts[\"vectors\"] += 1\n            if not self.fetch_forgets:\n"
     "                self.fetch_word = 4 * exc & self.fetch_mask\n"),
    ("chip.py", "fetch: the uniform model counts beats",
     "        if self.fetch_model:\n            self.fetch_counts[\"beats\"] += 1",
     "        self.fetch_counts[\"beats\"] += 1"),
    ("chip.py", "fetch: the word model also pays the uniform fetch",
     "self.uniform_fetch_ws = 0 if self.fetch_model else self.config.flash_fetch_ws",
     "self.uniform_fetch_ws = self.config.flash_fetch_ws"),
    ("chip.py", "fetch: wfi fetches for free",
     "        if self.fetch_model:\n            self.t += self._fetch(ins)\n",
     "        if self.fetch_model:\n            stall_ps = self._fetch(ins)\n"
     "            self.t += 0 if ins.mnemonic == \"wfi\" else stall_ps\n"),
    ("chip.py", "fetch: an instruction starts after its own fetch",
     "        self.insn_t0 = self.t\n        self.insn_address = address\n        if self.fetch_model:\n"
     "            self.t += self._fetch(ins)\n",
     "        if self.fetch_model:\n            self.t += self._fetch(ins)\n        self.insn_t0 = self.t\n"
     "        self.insn_address = address\n"),
    ("chip.py", "fetch: a wfi has no start",
     "        self.insn_t0 = self.t\n        self.insn_address = address\n"
     "        if self.fetch_model:",
     "        if ins.mnemonic != \"wfi\":\n            self.insn_t0 = self.t\n        self.insn_address = address\n"
     "        if self.fetch_model:"),
    ("chip.py", "fetch: an instruction is stamped before its own fetch",
     "        if self.fetch_model:\n            self.t += self._fetch(ins)\n"
     "        if ins.mnemonic == \"wfi\":\n            self.t += round(ins.cycles * self.cycle_ps)\n"
     "            self.coverage.add(address)\n            self.stop_req = (\"wfi\", address)\n"
     "            uc.emu_stop()\n            return\n        self.cur_t0 = self.t\n",
     "        if self.fetch_model:\n            self.t += self._fetch(ins)\n"
     "        if ins.mnemonic == \"wfi\":\n            self.t += round(ins.cycles * self.cycle_ps)\n"
     "            self.coverage.add(address)\n            self.stop_req = (\"wfi\", address)\n"
     "            uc.emu_stop()\n            return\n        self.cur_t0 = self.insn_t0\n"),
    ("chip.py", "fetch: the word survives a reset",
     "        self.fetch_word = None\n        self.fetch_prev = None\n        self.fetch_prev_after_load = False\n",
     "        self.fetch_word = getattr(self, \"fetch_word\", None)\n        self.fetch_prev = None\n"
     "        self.fetch_prev_after_load = False\n"),
    ("chip.py", "fetch: the last instruction survives a reset",
     "        self.fetch_word = None\n        self.fetch_prev = None\n        self.fetch_prev_after_load = False\n",
     "        self.fetch_word = None\n        self.fetch_prev = getattr(self, \"fetch_prev\", None)\n"
     "        self.fetch_prev_after_load = False\n"),
    ("chip.py", "fetch: line length fixed at 16", "~(self.config.flash_line_bytes - 1)", "~15"),
    ("chip.py", "fetch: line length fixed at 8", "~(self.config.flash_line_bytes - 1)", "~7"),
    ("chip.py", "fetch: word model accepted in block mode", "    if config.take_point != \"instr\":\n        raise",
     "    if False:\n        raise"),
    ("chip.py", "fetch: fractional wait states accepted in the word model",
     "    if config.flash_fetch_ws < 0 or config.flash_fetch_ws != int(config.flash_fetch_ws):",
     "    if config.flash_fetch_ws < 0:"),
    ("chip.py", "fetch: negative wait states accepted in the word model",
     "    if config.flash_fetch_ws < 0 or config.flash_fetch_ws != int(config.flash_fetch_ws):",
     "    if config.flash_fetch_ws != int(config.flash_fetch_ws):"),
    ("chip.py", "fetch: any branch refill accepted",
     "    if config.flash_refill_branch not in (0, 1) or config.flash_refill_busy not in (0, 1):",
     "    if config.flash_refill_busy not in (0, 1):"),
    ("chip.py", "fetch: any busy refill accepted",
     "    if config.flash_refill_branch not in (0, 1) or config.flash_refill_busy not in (0, 1):",
     "    if config.flash_refill_branch not in (0, 1):"),
    ("chip.py", "fetch: boolean wait states accepted", "for v in (config.flash_fetch_ws, config.flash_refill_branch,",
     "for v in (config.flash_refill_branch,"),
    ("chip.py", "fetch: boolean branch refill accepted",
     "(config.flash_fetch_ws, config.flash_refill_branch, config.flash_refill_busy)):\n        raise",
     "(config.flash_fetch_ws, config.flash_refill_busy)):\n        raise"),
    ("chip.py", "fetch: boolean busy refill accepted",
     "(config.flash_fetch_ws, config.flash_refill_branch, config.flash_refill_busy)):\n        raise",
     "(config.flash_fetch_ws, config.flash_refill_branch)):\n        raise"),
    ("chip.py", "fetch: any line length accepted",
     "    if model == \"line\" and config.flash_line_bytes not in (8, 16):", "    if False:"),
    ("chip.py", "fetch: any model name accepted", "    if model not in FETCH_MODELS:", "    if False:"),
    ("system.py", "fetch: fetch model option ignored", "flash_ws_model=opts[\"flash_ws_model\"], ", ""),
    ("system.py", "fetch: branch refill option ignored", "flash_refill_branch=opts[\"flash_refill_branch\"],", ""),
    ("system.py", "fetch: busy refill option ignored", "flash_refill_busy=opts[\"flash_refill_busy\"], ", ""),
    ("system.py", "fetch: line length option ignored", "flash_line_bytes=opts[\"flash_line_bytes\"],", ""),
    ("lockstep.py", "fetch: re-sync omits the fetch state",
     ", \"fetch_word\", \"fetch_prev\", \"fetch_prev_after_load\", \"fetch_from\", \"unstacked_at\")", ")"),
    ("lockstep.py", "fetch: re-sync keeps the polled loop", "        b.poll_loop = None\n", ""),
    ("lockstep.py", "fetch: re-sync keeps the store of the polled loop", "        b.poll_stored = False\n", ""),
    ("chip.py", "fetch: polling: register changes ignored", "and loop[2] == state\n",
     "and loop[2][13:] == state[13:]\n"),
    ("chip.py", "fetch: polling: high registers ignored", "for n in range(13)) + (", "for n in range(8)) + ("),
    ("chip.py", "fetch: polling: sp ignored", "(A.UC_ARM_REG_SP, A.UC_ARM_REG_LR)\nSAVED", "(A.UC_ARM_REG_LR,)\nSAVED"),
    ("chip.py", "fetch: polling: lr ignored", "(A.UC_ARM_REG_SP, A.UC_ARM_REG_LR)\nSAVED", "(A.UC_ARM_REG_SP,)\nSAVED"),
    ("chip.py", "fetch: polling: flags ignored", "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28,", "(0,"),
    ("chip.py", "fetch: polling: stores ignored", "                and not self.poll_stored):",
     "                and True):"),
    ("chip.py", "fetch: polling: stack stores count as stores",
     "ins.mnemonic in STORES and \"[sp\" not in ins.op_str:", "ins.mnemonic in STORES:"),
    ("chip.py", "fetch: polling: a store ends polling for good",
     "dict(self.fetch_counts))\n        self.poll_stored = False\n", "dict(self.fetch_counts))\n"),
    ("chip.py", "fetch: polling: stm is no store",
     "STORES = SINGLE_STORES | frozenset([\"stm\", \"stmia\", \"stmea\"])", "STORES = SINGLE_STORES"),
    ("chip.py", "fetch: polling: interrupts ignored", "loop[1] == self.exc_entries and ", ""),
    ("chip.py", "fetch: polling: the loop head ignored", "loop[0] == address and ", ""),
    ("chip.py", "fetch: polling: forward branches close a loop", "        if not address <= source < FLASH_SIZE:",
     "        if not source < FLASH_SIZE:"),
    ("chip.py", "fetch: polling: a branch to itself is no loop", "        if not address <= source < FLASH_SIZE:",
     "        if not address < source < FLASH_SIZE:"),
    ("chip.py", "fetch: polling: ROM loops count", "        if not address <= source < FLASH_SIZE:",
     "        if not address <= source:"),
    ("chip.py", "fetch: polling: counts stay in the main counts", "                self.fetch_counts[key] -= delta\n",
     ""),
    ("chip.py", "fetch: polling: counts not recorded", "                self.poll_counts[key] += delta\n", ""),
    ("chip.py", "fetch: polling: iterations not counted", "            self.poll_counts[\"iterations\"] += 1\n", ""),
    ("chip.py", "fetch: only word reads counted as beats",
     "        if self.fetch_model:\n            self.fetch_counts[\"beats\"] += 1",
     "        if self.fetch_model and size == 4:\n            self.fetch_counts[\"beats\"] += 1"),
    ("chip.py", "fetch: no refill at a nested exception return",
     "        refilled = self.fetch_model and ins.address < FLASH_SIZE",
     "        refilled = self.fetch_model and ins.address < FLASH_SIZE and len(self.active) == 1"),
    ("chip.py", "fetch: no vector fetch of a nested exception",
     "            self.fetch_counts[\"vectors\"] += 1\n            self.t += self.flash_read_ps",
     "            self.fetch_counts[\"vectors\"] += 1\n            self.t += 0 if self.active else self.flash_read_ps"),
    ("chip.py", "fetch: a taken conditional after a load pays the busy refill",
     "(prev.flow == \"indirect\" and self.fetch_prev_after_load)",
     "(prev.flow in (None, \"indirect\") and self.fetch_prev_after_load)"),
    ("chip.py", "fetch: no refill at an exception return in the line model",
     "        refilled = self.fetch_model and ins.address < FLASH_SIZE",
     "        refilled = self.fetch_model and ins.address < FLASH_SIZE and self.fetch_forgets"),
    ("chip.py", "fetch: wfi not counted",
     "            self.fetch_counts[\"wfi\"] += 1",
     "            pass"),
    ("chip.py", "fetch: polling: the stack contents ignored",
     "self.read_ram(RAM_BASE, RAM_SIZE))",
     "0)"),
    ("chip.py", "fetch: polling: a call closes a pass",
     "    if m == \"bl\":\n        return \"call\"\n",
     "    if m == \"bl\":\n        return \"jump\"\n"),
    ("chip.py", "fetch: polling: a return closes a pass",
     "prev.address if prev.flow in (None, \"jump\") else None",
     "prev.address if prev.flow != \"call\" else None"),
    ("chip.py", "fetch: polling: b closes no pass",
     "prev.address if prev.flow in (None, \"jump\") else None",
     "prev.address if prev.flow is None else None"),
    ("chip.py", "fetch: polling: a taken conditional closes no pass",
     "prev.address if prev.flow in (None, \"jump\") else None",
     "prev.address if prev.flow == \"jump\" else None"),
    ("chip.py", "fetch: polling: stores in ROM code ignored",
     "        if ins.data == \"store\":",
     "        if ins.data == \"store\" and ins.address < FLASH_SIZE:"),
    ("chip.py", "fetch: polling: r12 ignored",
     "for n in range(13)) + (",
     "for n in range(12)) + ("),
    ("chip.py", "fetch: polling: r9 ignored",
     "for n in range(13)) + (",
     "for n in range(13) if n != 9) + ("),
    ("chip.py", "fetch: polling: flag N ignored",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28,",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28 & ~8,"),
    ("chip.py", "fetch: polling: flag Z ignored",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28,",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28 & ~4,"),
    ("chip.py", "fetch: polling: flag C ignored",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28,",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28 & ~2,"),
    ("chip.py", "fetch: polling: flag V ignored",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28,",
     "(self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28 & ~1,"),
    ("chip.py", "fetch: poll_loop survives a reset",
     "        self.poll_loop = None\n        self.poll_stored = False\n\n",
     "        self.poll_loop = getattr(self, \"poll_loop\", None)\n        self.poll_stored = False\n\n"),
    ("chip.py", "fetch: poll_stored survives a reset",
     "        self.poll_stored = False\n\n    def attach",
     "        self.poll_stored = getattr(self, \"poll_stored\", False)\n\n    def attach"),
    ("chip.py", "fetch: fetch_from survives a reset",
     "        self.fetch_from = None\n        self.poll_loop = None\n",
     "        self.fetch_from = getattr(self, \"fetch_from\", None)\n        self.poll_loop = None\n"),
    ("chip.py", "fetch: line model accepted in block mode",
     "    if config.take_point != \"instr\":\n        raise",
     "    if config.take_point != \"instr\" and model == \"word\":\n        raise"),
    ("chip.py", "fetch: fractional wait states accepted in the line model",
     "    if config.flash_fetch_ws < 0 or config.flash_fetch_ws != int(config.flash_fetch_ws):",
     "    if model == \"word\" and (config.flash_fetch_ws < 0 or "
     "config.flash_fetch_ws != int(config.flash_fetch_ws)):"),
    ("chip.py", "fetch: any refill accepted in the line model",
     "    if config.flash_refill_branch not in (0, 1) or config.flash_refill_busy not in (0, 1):",
     "    if model == \"word\" and (config.flash_refill_branch not in (0, 1) or "
     "config.flash_refill_busy not in (0, 1)):"),
    ("chip.py", "fetch: branch refill 0 by default",
     "    flash_refill_branch: int = 1",
     "    flash_refill_branch: int = 0"),
    ("chip.py", "fetch: busy refill 0 by default",
     "    flash_refill_busy: int = 1",
     "    flash_refill_busy: int = 0"),
    ("chip.py", "fetch: wfi in ROM code not counted", "        if ins.mnemonic == \"wfi\":\n            self.fetch_counts",
     "        if ins.mnemonic == \"wfi\" and ins.address < FLASH_SIZE:\n            self.fetch_counts"),
    ("chip.py", "fetch: the word is forgotten at a wfi", "            self.fetch_counts[\"wfi\"] += 1\n",
     "            self.fetch_counts[\"wfi\"] += 1\n            self.fetch_forget_next = True\n"
     "        elif getattr(self, \"fetch_forget_next\", False):\n"
     "            self.fetch_word, self.fetch_forget_next = None, False\n"),
    ("chip.py", "fetch: polling: wfi stays in the main counts", "            for key in FETCH_KEYS:",
     "            for key in FETCH_KEYS[:-1]:"),
    ("chip.py", "fetch: an exception return keeps the word",
     "        self._forget_fetch()\n        if refilled:",
     "        word = self.fetch_word\n        self._forget_fetch()\n        self.fetch_word = word\n"
     "        if refilled:"),
]

RETURN_EVENTS = "        if self._preempt_return():\n            return\n        self._fire_due()\n"
RETURN_NEXT = "            if arrival is None or arrival > self.t:\n"
RETURN_REST = "            return\n        self._fire_due()\n        if not self.app_running:\n            return\n"
RETURN_POP = "        arrived = self.pending & ~self.waiting\n        returning = self.active.pop()\n"
RETURN_WATCH = ("        depth = len(self.active)\n        while self.watch_exc and self.watch_exc[-1][0] >= depth:\n"
                "            d, watcher, token = self.watch_exc.pop()\n            if d == depth:\n"
                "                watcher.on_return(self, token)\n")
RETURN_TAKEN = "            taken = execute - (execute - arrival) // self.cycle_ps * self.cycle_ps if popped else None\n"


def unpreempted(condition):
    return RETURN_NEXT.replace("arrival is None", f"arrival is None or ({condition})")


def missed(condition):
    return (f"        held = self.events if {condition} else []\n        self.events = [] if held else self.events\n"
            "        preempted = self._preempt_return()\n        self._fire_due()\n        self.events += held\n"
            "        heapq.heapify(self.events)\n        if preempted:\n            return\n")


RETURN = [("chip.py", f"return: {name}", old, new) for name, old, new in (
    ("events of the returning instruction applied after the tail-chain decision", RETURN_EVENTS, missed("True")),
    ("a reset in the returning instruction does not end the return", RETURN_REST + RETURN_WATCH + RETURN_POP,
     "            return\n        self._fire_due()\n        if not self.active:\n            self.active = [(16, 0)]\n"
     + RETURN_WATCH + RETURN_POP),
    ("a reset in a nested return does not end the return",
     "        if self._preempt_return():\n" + RETURN_REST + RETURN_WATCH + RETURN_POP,
     "        nested = len(self.active) > 1\n        if self._preempt_return():\n            return\n"
     "        if not self.app_running and not nested:\n            return\n"
     "        if not self.active:\n            self.active = [(16, 0)]\n" + RETURN_WATCH + RETURN_POP),
    ("the end of the run ends the return", RETURN_REST,
     RETURN_REST.replace("if not self.app_running:", "if self.stopped or not self.app_running:")),
    ("a stopped run tail-chains",
     "        if best is not None and not self.stopped:\n", "        if best is not None:\n"),
    ("only the reset line ends the return", RETURN_REST + RETURN_WATCH + RETURN_POP,
     "            return\n        self._fire_due()\n        if self.reset_held:\n            return\n"
     "        if not self.active:\n            self.active = [(16, 0)]\n" + RETURN_WATCH + RETURN_POP),
    ("lines sampled before and after the events", "        if self._preempt_return():\n",
     "        own = self.active.pop()\n        self.sample_lines()\n        self.active.append(own)\n"
     "        if self._preempt_return():\n"),
    ("lines not sampled", RETURN_POP + "        self.sample_lines()\n", RETURN_POP),
    ("events of a nested returning instruction missed", RETURN_EVENTS,
     missed("len(self.active) > 1")),
    ("no preemption of a nested returning instruction", RETURN_NEXT,
     unpreempted("len(self.active) > 1")),
    ("events of a plain returning instruction missed", RETURN_EVENTS,
     missed("len(self.active) == 1")),
    ("no preemption of a plain returning instruction", RETURN_NEXT,
     unpreempted("len(self.active) == 1")),
    ("events of the returning instruction in block mode missed", RETURN_EVENTS,
     missed("self.config.take_point == \"block\"")),
    ("no preemption of the returning instruction in block mode", RETURN_NEXT,
     unpreempted("self.config.take_point == \"block\"")),
    ("events of the returning instruction in instr mode missed", RETURN_EVENTS,
     missed("self.config.take_point == \"instr\" and not self.fetch_model")),
    ("no preemption of the returning instruction in instr mode", RETURN_NEXT,
     unpreempted("self.config.take_point == \"instr\" and not self.fetch_model")),
    ("events of the returning instruction in the fetch models missed", RETURN_EVENTS,
     missed("self.fetch_model")),
    ("no preemption of the returning instruction in the fetch models", RETURN_NEXT,
     unpreempted("self.fetch_model")),
    ("events of the returning instruction in the line model missed", RETURN_EVENTS,
     missed("self.fetch_model and not self.fetch_forgets")),
    ("no preemption of the returning instruction in the line model", RETURN_NEXT,
     unpreempted("self.fetch_model and not self.fetch_forgets")),
    ("events of a returning instruction in ROM missed", RETURN_EVENTS,
     missed("self._vector(self.active[-1][0]) >= ROM_BASE")),
    ("no preemption of a returning instruction in ROM", RETURN_NEXT,
     unpreempted("self._vector(self.active[-1][0]) >= ROM_BASE")),
    ("events of a returning instruction in flash missed", RETURN_EVENTS,
     missed("self._vector(self.active[-1][0]) < ROM_BASE")),
    ("no preemption of a returning instruction in flash", RETURN_NEXT,
     unpreempted("self._vector(self.active[-1][0]) < ROM_BASE")),
    ("the events of the refill come too late for the decision", RETURN_EVENTS,
     "        refill = (self.config.flash_refill_busy * self.flash_read_ps\n"
     "                  if self.fetch_model and self._vector(self.active[-1][0]) < ROM_BASE else 0)\n"
     "        held = [e for e in self.events if self.t < e[0] <= self.t + refill]\n"
     "        self.events = [e for e in self.events if e not in held]\n        heapq.heapify(self.events)\n"
     "        preempted = self._preempt_return()\n        self._fire_due()\n        self.events += held\n"
     "        heapq.heapify(self.events)\n        if preempted:\n            return\n"),
    ("an arrival in the first cycle of the unstacking tail-chains", RETURN_NEXT,
     RETURN_NEXT.replace("> self.t", "> self.t + self.cycle_ps")),
    ("the unstacking is abandoned for an arrival", RETURN_NEXT,
     RETURN_NEXT.replace("> self.t", "> self.t + 16 * self.cycle_ps")),
    ("an arrival in the last cycle of the returning instruction misses the tail-chain", RETURN_NEXT,
     RETURN_NEXT.replace("> self.t", "> self.t - self.cycle_ps")),
    ("an arrival at the end misses the tail-chain", RETURN_NEXT, RETURN_NEXT.replace("> self.t", ">= self.t")),
    ("an event is stamped with the end of the returning instruction", "        arrival = start\n        while",
     "        arrival = start\n        self.events = [(max(e[0], self.t) if e[0] <= self.t else e[0], *e[1:])\n"
     "                       for e in self.events]\n        heapq.heapify(self.events)\n        while"),
    ("events after a tail-chaining arrival left for later", RETURN_REST,
     "            return\n        if not self.app_running:\n            return\n"),
    ("the call watch closes before the events", "        if self._preempt_return():\n",
     RETURN_WATCH.replace("depth", "level_") + "        if self._preempt_return():\n"),
    ("a reset keeps the call watches of a handler", "        self.watch_exc = []\n",
     "        self.watch_exc = getattr(self, \"watch_exc\", [])\n"),
    ("a reset keeps the call watches of a function", "        self.watch_return = {}\n",
     "        self.watch_return = getattr(self, \"watch_return\", {})\n"),
    ("the other default", "    return_arrival: str = \"preempt\"\n", "    return_arrival: str = \"tail_chain\"\n"),
    ("the option ignored", "self.config.return_arrival == \"tail_chain\"", "False"),
    ("a higher priority always tail-chains", "        if taken is None or (", "        if True or ("),
    ("block mode tail-chains an arrival before the returning instruction", "(taken > start and self.config",
     "(self.config"),
    ("block mode takes an arrival before the returning instruction when it arrives",
     "        if arrival <= start:\n            taken = start\n",
     "        if arrival <= start:\n            taken = arrival\n"),
    ("an arrival in the stall taken at the start", "            taken = execute\n", "            taken = start\n"),
    ("an arrival in the stall tail-chains", "            taken = execute\n", "            taken = None\n"),
    ("the end of the stall belongs to the execution", "        elif arrival <= execute:\n",
     "        elif arrival < execute:\n"),
    ("the end of the execution is abandoned",
     "        elif arrival < executed:\n", "        elif arrival <= executed:\n"),
    ("bx lr is abandoned", RETURN_TAKEN, RETURN_TAKEN.replace(" if popped else None", "")),
    ("pop is not abandoned", RETURN_TAKEN, "            taken = None\n"),
    ("an abandoned pop completes first", RETURN_TAKEN, "            taken = executed if popped else None\n"),
    ("an abandoned pop is left inside a cycle", RETURN_TAKEN, "            taken = arrival if popped else None\n"),
    ("the stack pointer of an abandoned pop not restored",
     "        self.mu.reg_write(A.UC_ARM_REG_SP, self.mu.reg_read(A.UC_ARM_REG_SP) - 4 * popped)\n", ""),
    ("an abandoned pop counts one register", "bin(self.image[ins.address] << 1 | 1).count(\"1\")", "1"),
    ("the abandoned pop is not restarted", "        self.mu.reg_write(A.UC_ARM_REG_PC, ins.address)\n",
     "        self.mu.reg_write(A.UC_ARM_REG_PC, ins.address + ins.size)\n"),
    ("the refill of an abandoned return is counted", "            self.fetch_counts[\"busy_branches\"] -= 1\n",
     "            pass\n"),
    ("the uniform charge is not a stall", "            execute += round(self.uniform_fetch_ws * self.cycle_ps)\n",
     "            pass\n"),
    ("arrivals in the stall not counted", "            self.return_counts[\"stall\"] += 1\n", ""),
    ("arrivals in a pop counted as a branch", "self.return_counts[\"pop\" if popped else \"branch\"]",
     "self.return_counts[\"branch\"]"),
    ("arrivals at the end not counted", "            self.return_counts[\"end\"] += 1\n", ""),
    ("arrivals in the unstacking not counted", "        self.unstacked_at = self.t\n", ""),
    ("every exception counts as one in the unstacking",
     "        if self.t == self.unstacked_at:\n", "        if True:\n"),
    ("arrivals of equal or lower priority not counted", "                self.return_counts[\"tail\"] += 1\n",
     "                pass\n"),
    ("a tail-chain into an earlier arrival counted", "            if arrived >> best[0] & 1 and best", "            if best"),
    ("a higher priority counted again at the tail-chain", " and best[1] >= returning[1]:", ":"),
    ("only a lower priority counted at the tail-chain", "best[1] >= returning[1]", "best[1] > returning[1]"),
    ("interrupts pending before the returning instruction counted", "        self.waiting = self.pending\n        arrival",
     "        self.waiting = 0\n        arrival"),
    ("block mode counts an arrival before the returning instruction",
     "            if arrival <= start:\n                self.waiting = self.pending\n", ""),
    ("arrivals are never after the start", "            if arrival <= start:\n                self", "            if True:\n                self"),
    ("a line that stays high counted as an arrival", RETURN_POP + "        self.sample_lines()\n",
     "        returning = self.active.pop()\n        self.sample_lines()\n        arrived = self.pending & ~self.waiting\n"),
    ("arrivals in the stacking not counted",
     "        self.t += self.config.exc_entry_cycles * self.cycle_ps\n        self.entered_at = self.t\n",
     "        self.t += self.config.exc_entry_cycles * self.cycle_ps\n"),
    ("arrivals in the tail-chain not counted",
     "            self.t += self.config.tail_chain_cycles * self.cycle_ps\n            self.entered_at = self.t\n",
     "            self.t += self.config.tail_chain_cycles * self.cycle_ps\n"),
    ("every exception counts as one in the stacking", "        elif self.t == self.entered_at:\n", "        else:\n"),
)] + [("system.py", "return: the system ignores the option",
       "                     return_arrival=opts[\"return_arrival\"],\n", "")]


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
                        ignore=shutil.ignore_patterns("__pycache__"))
        (root / "tools" / "touchfw" / "app").mkdir()
        shutil.copy2(SIM.parent / "app" / "link.py", root / "tools" / "touchfw" / "app" / "link.py")
        if old is not None and not apply(root, fname, old, new):
            return index, name, "not applied", ""
        tests = root / "tools" / "touchfw" / "sim" / "tests"
        env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
        failed, code = [], 0
        for pattern in ("test_core.py", "test_fetch.py", "test_return.py", "test_lockstep.py"):
            r = subprocess.run([sys.executable, "-B", "-m", "unittest", "discover", "-s", str(tests), "-t", str(tests),
                                "-p", pattern], capture_output=True, text=True, env=env, timeout=600)
            failed += [line.split()[1] for line in r.stderr.splitlines() if line.startswith(("FAIL:", "ERROR:"))]
            code |= r.returncode
            if code:
                break
        return index, name, "killed" if code else "SURVIVED", ", ".join(failed[:3])


def main():
    p = argparse.ArgumentParser(description="engine mutants against the core self-tests (V1)")
    p.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    p.add_argument("--set", default="all", choices=["listed", "fresh", "review2", "resync", "fetch", "return", "all"])
    args = p.parse_args()
    base = SIM.parents[2] / "out" / "touchfw-sim" / "engine-mutants"
    base.mkdir(parents=True, exist_ok=True)
    baseline = run_one(-2, ("chip.py", "baseline (unmutated copy)", None, None), base)
    control = run_one(-1, CONTROL, base)
    print(f"baseline: {baseline[2]} {baseline[3]}; control: {control[2]} {control[3]}")
    if baseline[2] != "SURVIVED" or control[2] != "SURVIVED":
        print("engine mutants: the unmutated copy or the no-op control fails the tests; no verdict")
        return 1
    chosen = {"listed": MUTANTS, "fresh": FRESH, "review2": REVIEW2, "resync": RESYNC, "fetch": FETCH,
              "return": RETURN, "all": MUTANTS + FRESH + REVIEW2 + RESYNC + FETCH + RETURN}[args.set]
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = sorted(pool.map(lambda im: run_one(im[0], im[1], base), enumerate(chosen)))
    killed = 0
    for index, name, verdict, tests in results:
        killed += verdict == "killed"
        print(f"{index:>2} {verdict:<11} {name:<56} {tests}")
    print(f"engine mutants: {killed} of {len(results)} killed by the core self-tests ({args.set})")
    return 0 if killed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
