import heapq
import random
import struct
from dataclasses import dataclass

from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
from unicorn import (UC_ARCH_ARM, UC_HOOK_BLOCK, UC_HOOK_CODE, UC_HOOK_INTR, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE,
                     UC_HOOK_MEM_WRITE_PROT, UC_MODE_MCLASS, UC_MODE_THUMB, UC_PROT_EXEC, UC_PROT_READ, Uc, UcError)
from unicorn import arm_const as A


PS = 10 ** 12
MS = 10 ** 9
US = 10 ** 6

FLASH_SIZE = 0x1E00
ROM_BASE = 0x8000
ROM_SIZE = 0x6000
CODE_SIZE = 0x10000
RAM_BASE = 0x20000000
RAM_USED_END = 0x20000AF0
RAM_SIZE = 0x1000
MMIO_BASE = 0x40000000
MMIO_SIZE = 0x3000
SCS_BASE = 0xE000E000
SCS_SIZE = 0x1000

HARDFAULT = 3
SVCALL = 11
IRQ_BASE = 16
THREAD_PRIORITY = 256

ISER = 0xE000E100
ICER = 0xE000E180
ISPR = 0xE000E200
ICPR = 0xE000E280
IPR = 0xE000E400
SHPR2 = 0xE000ED1C
SHPR3 = 0xE000ED20
AIRCR = 0xE000ED0C
SCR = 0xE000ED10

LOADS_STORES = frozenset(["ldr", "ldrb", "ldrh", "ldrsb", "ldrsh", "str", "strb", "strh"])
SINGLE_STORES = frozenset(["str", "strb", "strh"])
MULTI = frozenset(["push", "pop", "ldm", "stm", "ldmia", "stmia", "ldmfd", "stmea"])
CONDITIONAL = frozenset(["beq", "bne", "bhs", "bcs", "blo", "bcc", "bmi", "bpl", "bvs", "bvc", "bhi", "bls", "bge",
                         "blt", "bgt", "ble"])
ALLOWED_WIDE = frozenset(["bl", "mrs", "msr", "dmb", "dsb", "isb", "udf", "udf.w"])
LOADS = frozenset(["ldr", "ldrb", "ldrh", "ldrsb", "ldrsh", "ldm", "ldmia", "ldmfd", "pop"])
STORES = SINGLE_STORES | frozenset(["stm", "stmia", "stmea"])
FETCH_MODELS = ("uniform", "word", "line")
FETCH_KEYS = ("fetches", "beats", "vectors", "branches", "busy_branches", "wfi")
RETURN_ARRIVALS = ("preempt", "tail_chain")
RETURN_KEYS = ("stall", "pop", "branch", "end", "tail", "unstacking", "stacking")
POLL_REGS = tuple(getattr(A, f"UC_ARM_REG_R{n}") for n in range(13)) + (A.UC_ARM_REG_SP, A.UC_ARM_REG_LR)
SAVED = (A.UC_ARM_REG_R0, A.UC_ARM_REG_R1, A.UC_ARM_REG_R2, A.UC_ARM_REG_R3, A.UC_ARM_REG_R12, A.UC_ARM_REG_LR)


@dataclass
class Config:
    f_cpu_hz: int = 24_190_000
    take_point: str = "block"
    alignment_check: bool = False
    isa_guard: bool = True
    ram_policy: str = "zero"
    ram_seed: int = 1
    boot_residue: tuple = ()
    boot_delay_ps: int = 28 * MS
    exc_entry_cycles: int = 16
    exc_return_cycles: int = 16
    tail_chain_cycles: int = 6
    flash_fetch_ws: float = 0.0
    flash_ws_model: str = "uniform"
    flash_refill_branch: int = 1
    flash_refill_busy: int = 1
    flash_line_bytes: int = 16
    return_arrival: str = "preempt"


class Insn:
    __slots__ = ("address", "size", "cycles", "mnemonic", "cond_target", "bad", "flow", "data")

    def __init__(self, address, size, cycles, mnemonic, cond_target, bad, flow=None, data=None):
        self.address, self.size, self.cycles, self.mnemonic = address, size, cycles, mnemonic
        self.cond_target, self.bad, self.flow, self.data = cond_target, bad, flow, data


class Block:
    __slots__ = ("cycles", "offsets", "cond_target", "bad", "wfi", "insns")

    def __init__(self, insns):
        self.insns = insns
        self.offsets = {}
        total = 0
        for ins in insns:
            self.offsets[ins.address] = total
            total += ins.cycles
        self.cycles = total
        last = insns[-1] if insns else None
        self.cond_target = last.cond_target if last else None
        self.bad = next((ins for ins in insns if ins.bad), None)
        self.wfi = {ins.address for ins in insns if ins.mnemonic == "wfi"}


def insn_cycles(ins):
    m = ins.mnemonic
    if m in LOADS_STORES:
        return 2
    if m in MULTI:
        regs = ins.op_str.replace("{", "").replace("}", "").split(",")
        n = len(regs) - (1 if m not in ("push", "pop") else 0)
        if m == "pop" and "pc" in ins.op_str:
            return 4 + n
        return 1 + n
    if m == "bl":
        return 4
    if m in ("b", "bx", "blx"):
        return 3
    if m in CONDITIONAL:
        return 1
    if m in ("mrs", "msr", "dmb", "dsb", "isb"):
        return 4
    if m in ("mov", "add") and ins.op_str.startswith("pc"):
        return 3
    if m == "wfi":
        return 2
    return 1


def flow_class(ins):
    m = ins.mnemonic
    if m == "pop" and "pc" in ins.op_str:
        return "pop_pc"
    if m in ("bx", "blx") or (m in ("mov", "add") and ins.op_str.startswith("pc")):
        return "indirect"
    if m == "bl":
        return "call"
    if m == "b":
        return "jump"
    return None


def data_class(ins):
    if ins.mnemonic in LOADS:
        return "load"
    if ins.mnemonic in STORES and "[sp" not in ins.op_str:
        return "store"
    return None


def check_fetch_config(config):
    model = config.flash_ws_model
    if model not in FETCH_MODELS:
        raise ValueError(f"flash_ws_model is one of {', '.join(FETCH_MODELS)}")
    if model == "uniform":
        return
    if config.take_point != "instr":
        raise ValueError(f"flash_ws_model {model} needs take_point instr")
    if any(isinstance(v, bool) for v in (config.flash_fetch_ws, config.flash_refill_branch, config.flash_refill_busy)):
        raise ValueError(f"flash_ws_model {model} needs numbers, not booleans")
    if config.flash_fetch_ws < 0 or config.flash_fetch_ws != int(config.flash_fetch_ws):
        raise ValueError(f"flash_ws_model {model} needs an integer flash_fetch_ws")
    if config.flash_refill_branch not in (0, 1) or config.flash_refill_busy not in (0, 1):
        raise ValueError("flash_refill_branch and flash_refill_busy are 0 or 1")
    if model == "line" and config.flash_line_bytes not in (8, 16):
        raise ValueError("flash_line_bytes is 8 or 16")


class Chip:
    def __init__(self, flash, rom, config=None):
        self.config = config or Config()
        if len(flash) != FLASH_SIZE or len(rom) != ROM_SIZE:
            raise ValueError("flash must be 7680 bytes and rom 24576 bytes")
        self.flash = bytes(flash)
        self.rom = bytes(rom)
        self.cycle_ps = round(PS / self.config.f_cpu_hz)
        check_fetch_config(self.config)
        if self.config.return_arrival not in RETURN_ARRIVALS:
            raise ValueError(f"return_arrival is one of {', '.join(RETURN_ARRIVALS)}")
        self.flash_read_ps = round(self.config.flash_fetch_ws * self.cycle_ps)
        self.flash_read_shifts_block = self.config.take_point == "block"
        self.fetch_model = self.config.flash_ws_model != "uniform"
        self.fetch_forgets = self.config.flash_ws_model == "word"
        self.fetch_mask = ~3 if self.fetch_forgets else ~(self.config.flash_line_bytes - 1)
        self.uniform_fetch_ws = 0 if self.fetch_model else self.config.flash_fetch_ws
        self.fetch_counts = dict.fromkeys(FETCH_KEYS, 0)
        self.poll_counts = dict.fromkeys(FETCH_KEYS + ("iterations",), 0)
        self.return_counts = dict.fromkeys(RETURN_KEYS, 0)
        self.t = 0
        self.event_t = 0
        self.lines = {}
        self.bad_hooks = set()
        self.boundary_listeners = []
        self.mmio_listeners = []
        self.insn_listeners = []
        self.stop_at_boundaries = False
        self.boundary_pending = False
        self.boundary_hit = False
        self.events = []
        self.seq = 0
        self.cancelled = set()
        self.peripherals = []
        self.regions = []
        self.io_store = {}
        self.mmio_log = {}
        self.findings = []
        self.listeners = []
        self.coverage = set()
        self.blocks = {}
        self.insns = {}
        self.watch_entry = {}
        self.io_trace = None
        self.exc_entries = 0
        self.guard_seen = set()
        self.ram_rng = random.Random(self.config.ram_seed)
        self.cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
        self.stopped = False
        self.reset_held = False
        self.reset_count = 0
        self.resets = []
        self._new_uc()
        self._clear_core()
        self._apply_ram_policy(power_on=True)
        self.halted_until = self.config.boot_delay_ps
        self.app_running = False

    def _new_uc(self):
        mu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        mu.ctl_set_cpu_model(A.UC_CPU_ARM_CORTEX_M0)
        mu.mem_map(0, CODE_SIZE)
        mu.mem_map(RAM_BASE, RAM_SIZE)
        mu.mem_map(MMIO_BASE, MMIO_SIZE)
        mu.mem_map(SCS_BASE, SCS_SIZE)
        image = bytearray(CODE_SIZE)
        image[:FLASH_SIZE] = self.flash
        image[ROM_BASE:ROM_BASE + ROM_SIZE] = self.rom
        self.image = bytes(image)
        mu.mem_write(0, self.image)
        mu.mem_protect(0, CODE_SIZE, UC_PROT_READ | UC_PROT_EXEC)
        mu.hook_add(UC_HOOK_MEM_READ, self._on_io_read, begin=MMIO_BASE, end=MMIO_BASE + MMIO_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_WRITE, self._on_io_write, begin=MMIO_BASE, end=MMIO_BASE + MMIO_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_READ, self._on_scs_read, begin=SCS_BASE, end=SCS_BASE + SCS_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_WRITE, self._on_scs_write, begin=SCS_BASE, end=SCS_BASE + SCS_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_WRITE_PROT, self._on_code_write, begin=0, end=CODE_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, self._on_ram_guard, begin=RAM_USED_END,
                    end=RAM_BASE + RAM_SIZE - 1)
        mu.hook_add(UC_HOOK_INTR, self._on_intr)
        if self.config.flash_fetch_ws or self.fetch_model:
            mu.hook_add(UC_HOOK_MEM_READ, self._on_flash_read, begin=0, end=FLASH_SIZE - 1)
        if self.config.alignment_check:
            mu.hook_add(UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE, self._on_align, begin=0, end=RAM_BASE + RAM_SIZE - 1)
        if self.config.take_point == "instr":
            mu.hook_add(UC_HOOK_CODE, self._on_insn, begin=0, end=CODE_SIZE - 1)
        else:
            mu.hook_add(UC_HOOK_BLOCK, self._on_block)
        self.mu = mu

    def _clear_core(self):
        self.enabled = 0
        self.pending = 0
        self.irq_prio = [0] * 32
        self.svc_prio = 0
        self.scr = 0
        self.active = []
        self.sleeping = False
        self.deep = False
        self.stop_req = None
        self.prev_cond = None
        self.horizon = 0
        self.in_emulation = False
        self.cur_t0 = 0
        self.insn_t0 = 0
        self.insn_address = None
        self.unstacked_at = None
        self.entered_at = None
        self.waiting = 0
        self.watch_return = {}
        self.watch_exc = []
        self.cur_block = None
        self.cur_block_last = None
        self.fetch_word = None
        self.fetch_prev = None
        self.fetch_prev_after_load = False
        self.fetch_from = None
        self.poll_loop = None
        self.poll_stored = False

    def attach(self, peripheral):
        self.peripherals.append(peripheral)
        for lo, hi in peripheral.regions:
            self.regions.append((lo, hi, peripheral))
        peripheral.chip = self
        peripheral.reset()
        return peripheral

    def listen(self, fn):
        self.listeners.append(fn)

    def notify(self, event, **data):
        t = self.now()
        for fn in self.listeners:
            fn(event, t, data)

    def finding(self, kind, detail):
        entry = {"t_ps": self.now(), "kind": kind, "detail": detail}
        self.findings.append(entry)
        self.notify("finding", **entry)

    def now(self):
        if not self.in_emulation:
            return self.t
        if self.config.take_point == "instr":
            return self.cur_t0
        pc = self.mu.reg_read(A.UC_ARM_REG_PC)
        block = self.cur_block
        if block is not None and pc in block.offsets:
            return self.cur_t0 + round(block.offsets[pc] * self.cycle_ps)
        return self.cur_t0

    def event_now(self):
        return self.now() if self.in_emulation else self.event_t

    def schedule(self, t_ps, fn, *args, owner="chip"):
        self.seq += 1
        t_ps = max(int(t_ps), self.event_now())
        heapq.heappush(self.events, (t_ps, self.seq, owner, fn, args))
        if self.in_emulation and t_ps < self.horizon:
            self.horizon = int(t_ps)
        return self.seq

    def cancel(self, handle):
        if handle is not None:
            self.cancelled.add(handle)

    def next_event_time(self):
        while self.events and self.events[0][1] in self.cancelled:
            self.cancelled.discard(heapq.heappop(self.events)[1])
        return self.events[0][0] if self.events else None

    def _fire_due(self, until=None):
        until = self.t if until is None else until
        while True:
            nxt = self.next_event_time()
            if nxt is None or nxt > until:
                return
            t, seq, owner, fn, args = heapq.heappop(self.events)
            self.event_t = t
            fn(*args)

    def frame_boundary(self):
        for fn in self.boundary_listeners:
            fn()
        if self.stop_at_boundaries:
            self.boundary_pending = True

    def irq_line(self, n, level_fn):
        self.lines[n] = level_fn

    def sample_lines(self):
        active = {exc - IRQ_BASE for exc, p in self.active}
        for n, level_fn in self.lines.items():
            if n not in active and not self.pending >> n & 1 and level_fn():
                self.pending |= 1 << n

    def pend_irq(self, n):
        self.pending |= 1 << n
        if self.in_emulation and self._takeable() is not None:
            self._stop_after_current()

    def _stop_after_current(self):
        self.horizon = self.now()
        if self.config.take_point != "block" or self.cur_block is None or self.stop_req is not None:
            return
        pc = self.mu.reg_read(A.UC_ARM_REG_PC)
        if pc not in self.cur_block.offsets:
            return
        ins = self._decode_insn(pc)
        if ins.mnemonic not in SINGLE_STORES:
            return
        self.stop_req = ("resume_at", pc + ins.size)
        self.mu.emu_stop()

    def clear_irq(self, n):
        self.pending &= ~(1 << n)

    def request_reset(self, cause):
        if self.in_emulation:
            self.stop_req = ("reset", cause)
            self.horizon = self.now()
        else:
            self._reset(cause)

    def set_reset_line(self, asserted):
        if asserted and not self.reset_held:
            self.reset_held = True
            self._reset_state()
            self.notify("reset_asserted")
        elif not asserted and self.reset_held:
            self.reset_held = False
            self._reset("reset line")

    def _apply_ram_policy(self, power_on=False):
        policy = self.config.ram_policy
        if policy == "zero" or (policy == "kept" and power_on):
            self.mu.mem_write(RAM_BASE, bytes(RAM_SIZE))
        elif policy == "random":
            self.mu.mem_write(RAM_BASE, bytes(self.ram_rng.getrandbits(8) for _ in range(RAM_SIZE)))
        for ram_address, flash_address, length in self.config.boot_residue:
            self.mu.mem_write(ram_address, bytes(self.flash[flash_address:flash_address + length]))

    def _reset_state(self):
        self._clear_core()
        self.events = [e for e in self.events if e[2] != "chip"]
        heapq.heapify(self.events)
        self.mu.mem_write(MMIO_BASE, bytes(MMIO_SIZE))
        self.io_store = {}
        for p in self.peripherals:
            p.reset()
        self.app_running = False

    def _reset(self, cause):
        self.reset_count += 1
        self.resets.append((self.t, cause))
        self._apply_ram_policy()
        self._reset_state()
        self.halted_until = self.t + self.config.boot_delay_ps
        self.notify("reset", cause=cause)

    def _start_app(self):
        sp, pc = struct.unpack_from("<II", self.flash, 0)
        mu = self.mu
        mu.reg_write(A.UC_ARM_REG_MSP, sp)
        mu.reg_write(A.UC_ARM_REG_SP, sp)
        mu.reg_write(A.UC_ARM_REG_IPSR, 0)
        mu.reg_write(A.UC_ARM_REG_PRIMASK, 0)
        mu.reg_write(A.UC_ARM_REG_CONTROL, 0)
        mu.reg_write(A.UC_ARM_REG_PC, pc & ~1)
        self.app_running = True
        self.notify("app_start")
        if not pc & 1:
            self._fault(pc & ~1, "reset vector without the Thumb bit")

    def run(self, until_ps):
        until_ps = int(until_ps)
        while self.t < until_ps and not self.stopped and not self.boundary_hit:
            self._fire_due()
            if self.stopped:
                break
            nxt = self.next_event_time()
            if not self.app_running:
                if self.reset_held:
                    self.t = max(self.t, until_ps if nxt is None else min(nxt, until_ps))
                    continue
                if self.t >= self.halted_until:
                    self._start_app()
                    continue
                target = min(x for x in (self.halted_until, nxt, until_ps) if x is not None)
                self.t = max(self.t, target)
                continue
            if self._take_exception():
                continue
            if self.sleeping:
                if self._wake_condition():
                    self.sleeping = False
                    self._sleep_changed(False)
                    continue
                if nxt is None:
                    self.finding("deadlock", "sleeping with no pending event and no wake source")
                    self.stopped = True
                    break
                self.t = max(self.t, min(nxt, until_ps))
                continue
            self.horizon = min(nxt, until_ps) if nxt is not None else until_ps
            self._emulate()
        return self.t

    def _emulate(self):
        mu = self.mu
        self.stop_req = None
        pc = mu.reg_read(A.UC_ARM_REG_PC)
        self.in_emulation = True
        self.cur_t0 = self.t
        error = None
        try:
            mu.emu_start(pc | 1, 0xFFFFFFFF)
        except UcError as err:
            error = err
        self.in_emulation = False
        self.cur_block = None
        req = self.stop_req
        self.stop_req = None
        if error is not None and req is None:
            self._fault(mu.reg_read(A.UC_ARM_REG_PC), f"emulator error: {error}")
            return
        if req is None:
            pc = mu.reg_read(A.UC_ARM_REG_PC)
            if not self.boundary_hit and self._is_wfi_stop(pc):
                self._enter_sleep()
            return
        kind = req[0]
        if kind == "exc_return":
            self._exception_return(req[1])
        elif kind == "fault":
            self._fault(req[1], req[2])
        elif kind == "reset":
            self._reset(req[1])
        elif kind == "wfi":
            mu.reg_write(A.UC_ARM_REG_PC, req[1] + 2)
            self._enter_sleep()
        elif kind == "resume_at":
            block = self.cur_block_last
            if block is not None and req[1] in block.offsets:
                self.t = self.cur_t0 + round(block.offsets[req[1]] * self.cycle_ps)
            self.prev_cond = None
            mu.reg_write(A.UC_ARM_REG_PC, req[1])
        elif kind == "halt":
            self.finding("halt", req[1])
            self.stopped = True

    def _is_wfi_stop(self, pc):
        if self.config.take_point == "instr":
            return False
        block = self.cur_block_last
        if block is None or (pc - 2) not in block.wfi:
            return False
        after = [ins for ins in block.insns if ins.address >= pc]
        self.t -= sum(ins.cycles for ins in after) * self.cycle_ps
        return True

    def _enter_sleep(self):
        self.sleeping = True
        self.deep = bool(self.scr & 4)
        self._sleep_changed(self.deep)
        self.notify("sleep", deep=self.deep)

    def _sleep_changed(self, deep):
        for p in self.peripherals:
            if hasattr(p, "sleep_changed"):
                p.sleep_changed(deep and self.sleeping)
        if not self.sleeping:
            self.deep = False

    def _decode_insn(self, address):
        ins = self.insns.get(address)
        if ins is not None:
            return ins
        code = self.image[address:address + 4]
        decoded = next(self.cs.disasm(code, address, 1), None)
        if decoded is None:
            ins = Insn(address, 2, 1, "undefined", None, True)
        else:
            m = decoded.mnemonic
            bad = False
            if self.config.isa_guard:
                if decoded.size == 4 and m not in ALLOWED_WIDE:
                    bad = True
                if m in ("cbz", "cbnz") or (decoded.size == 2 and m.startswith("it")):
                    bad = True
            target = None
            if m in CONDITIONAL:
                target = int(decoded.op_str.lstrip("#"), 0)
            cycles = insn_cycles(decoded)
            if address < FLASH_SIZE and self.uniform_fetch_ws:
                cycles += self.uniform_fetch_ws
            ins = Insn(address, decoded.size, cycles, m, target, bad, flow_class(decoded), data_class(decoded))
        self.insns[address] = ins
        return ins

    def _decode_block(self, address, size):
        key = (address, size)
        block = self.blocks.get(key)
        if block is None:
            insns = []
            a = address
            while a < address + size:
                ins = self._decode_insn(a)
                insns.append(ins)
                a += ins.size
            block = Block(insns)
            self.blocks[key] = block
        return block

    def _taken_branch(self, address):
        if self.stop_req is None and self.prev_cond is not None:
            if address == self.prev_cond:
                self.t += 2 * self.cycle_ps
            self.prev_cond = None

    def _on_block(self, uc, address, size, user):
        self._taken_branch(address)
        if self.stop_req is not None or self.t >= self.horizon or (self.pending & self.enabled
                                                                   and self._takeable() is not None):
            uc.emu_stop()
            return
        if self.boundary_pending:
            self.boundary_pending = False
            self.boundary_hit = True
            uc.emu_stop()
            return
        block = self._decode_block(address, size)
        if block.bad is not None and block.bad.address not in self.bad_hooks:
            bad = block.bad
            if bad.address == address:
                self.stop_req = ("fault", address, f"instruction outside ARMv6-M: {bad.mnemonic} at {address:#06x}")
            else:
                self.bad_hooks.add(bad.address)
                uc.hook_add(UC_HOOK_CODE, self._on_bad, begin=bad.address, end=bad.address)
                uc.ctl_remove_cache(address, address + size)
            uc.emu_stop()
            return
        self.cur_t0 = self.t
        self.cur_block = block
        self.cur_block_last = block
        self.t += round(block.cycles * self.cycle_ps)
        self.prev_cond = block.cond_target
        self.coverage.add(address)
        if address in self.watch_entry or address in self.watch_return:
            self._watch(address)

    def _on_bad(self, uc, address, size, user):
        if self.stop_req is not None:
            return
        block = self.cur_block
        if block is not None and address in block.offsets:
            self.t = self.cur_t0 + round(block.offsets[address] * self.cycle_ps)
        ins = self._decode_insn(address)
        self.stop_req = ("fault", address, f"instruction outside ARMv6-M: {ins.mnemonic} at {address:#06x}")
        uc.emu_stop()

    def _on_insn(self, uc, address, size, user):
        if self.fetch_model:
            self._fetch_flow(address)
        self._taken_branch(address)
        if self.stop_req is not None or self.t >= self.horizon or self._takeable() is not None:
            uc.emu_stop()
            return
        if self.boundary_pending:
            self.boundary_pending = False
            self.boundary_hit = True
            uc.emu_stop()
            return
        ins = self._decode_insn(address)
        if ins.bad:
            self.stop_req = ("fault", address, f"instruction outside ARMv6-M: {ins.mnemonic} at {address:#06x}")
            uc.emu_stop()
            return
        self.insn_t0 = self.t
        self.insn_address = address
        if self.fetch_model:
            self.t += self._fetch(ins)
        if ins.mnemonic == "wfi":
            self.t += round(ins.cycles * self.cycle_ps)
            self.coverage.add(address)
            self.stop_req = ("wfi", address)
            uc.emu_stop()
            return
        self.cur_t0 = self.t
        self.t += round(ins.cycles * self.cycle_ps)
        self.prev_cond = ins.cond_target
        self.coverage.add(address)
        if address in self.watch_entry or address in self.watch_return:
            self._watch(address)
        for fn in self.insn_listeners:
            fn(address)

    def _fetch_flow(self, address):
        if self.fetch_prev is None:
            return
        prev = self._decode_insn(self.fetch_prev)
        if prev.flow is None and prev.cond_target != address and address == prev.address + prev.size:
            return
        self.fetch_prev = None
        self.fetch_from = prev.address if prev.flow in (None, "jump") else None
        if self.fetch_forgets:
            self.fetch_word = None
        if prev.address < FLASH_SIZE:
            self._refill(prev.flow == "pop_pc" or (prev.flow == "indirect" and self.fetch_prev_after_load))

    def _refill(self, busy):
        self.fetch_counts["busy_branches" if busy else "branches"] += 1
        words = self.config.flash_refill_busy if busy else self.config.flash_refill_branch
        self.t += words * self.flash_read_ps

    def _fetch(self, ins):
        after_load = self.fetch_prev is not None and self._decode_insn(self.fetch_prev).data == "load"
        if self.fetch_from is not None:
            self._poll_head(ins.address, self.fetch_from)
            self.fetch_from = None
        if ins.data == "store":
            self.poll_stored = True
        if ins.mnemonic == "wfi":
            self.fetch_counts["wfi"] += 1
        self.fetch_prev = ins.address
        self.fetch_prev_after_load = after_load
        if ins.address >= FLASH_SIZE:
            return 0
        first = ins.address & self.fetch_mask
        last = (ins.address + ins.size - 1) & self.fetch_mask
        n = (first != self.fetch_word) + (last != first)
        self.fetch_word = last
        self.fetch_counts["fetches"] += n
        return n * self.flash_read_ps

    def _poll_head(self, address, source):
        if not address <= source < FLASH_SIZE:
            return
        state = tuple(self.mu.reg_read(r) for r in POLL_REGS) + (self.mu.reg_read(A.UC_ARM_REG_XPSR) >> 28,
                                                                 self.read_ram(RAM_BASE, RAM_SIZE))
        loop = self.poll_loop
        if (loop is not None and loop[0] == address and loop[1] == self.exc_entries and loop[2] == state
                and not self.poll_stored):
            for key in FETCH_KEYS:
                delta = self.fetch_counts[key] - loop[3][key]
                self.fetch_counts[key] -= delta
                self.poll_counts[key] += delta
            self.poll_counts["iterations"] += 1
        self.poll_loop = (address, self.exc_entries, state, dict(self.fetch_counts))
        self.poll_stored = False

    def _forget_fetch(self):
        self.fetch_prev = None
        self.fetch_from = None
        if self.fetch_forgets:
            self.fetch_word = None

    def add_call_watch(self, entry, watcher):
        self.watch_entry.setdefault(entry, []).append(watcher)

    def _watch(self, address):
        mu = self.mu
        sp = mu.reg_read(A.UC_ARM_REG_SP)
        pending = self.watch_return.get(address)
        if pending:
            keep = []
            for item in pending:
                if item[0] == sp:
                    item[1].on_return(self, item[2])
                else:
                    keep.append(item)
            if keep:
                self.watch_return[address] = keep
            else:
                del self.watch_return[address]
        for watcher in self.watch_entry.get(address, ()):
            token = watcher.on_entry(self)
            if token is not None:
                lr = mu.reg_read(A.UC_ARM_REG_LR)
                if lr >= 0xFFFFFFF0:
                    self.watch_exc.append((len(self.active), watcher, token))
                else:
                    self.watch_return.setdefault(lr & ~1, []).append((sp, watcher, token))

    def _on_intr(self, uc, intno, user):
        if intno == 8:
            self.stop_req = ("exc_return", uc.reg_read(A.UC_ARM_REG_PC))
        elif intno == 2:
            self.stop_req = ("halt", f"svc at {uc.reg_read(A.UC_ARM_REG_PC):#06x}: SVCall is not modelled")
        elif intno == 7:
            self.stop_req = ("halt", f"bkpt at {uc.reg_read(A.UC_ARM_REG_PC):#06x}")
        else:
            self.stop_req = ("fault", uc.reg_read(A.UC_ARM_REG_PC), f"cpu exception {intno}")
        uc.emu_stop()

    def _on_flash_read(self, uc, access, address, size, value, user):
        if self.config.alignment_check and address % size:
            return
        self.t += self.flash_read_ps
        if self.flash_read_shifts_block:
            self.cur_t0 += self.flash_read_ps
        if self.fetch_model:
            self.fetch_counts["beats"] += 1

    def _on_align(self, uc, access, address, size, value, user):
        if size > 1 and address % size:
            pc = uc.reg_read(A.UC_ARM_REG_PC)
            self.stop_req = ("fault", pc, f"unaligned {size}-byte access to {address:#010x}")
            uc.emu_stop()

    def _on_code_write(self, uc, access, address, size, value, user):
        pc = uc.reg_read(A.UC_ARM_REG_PC)
        self.finding("code_write", f"store of {value:#x} ({size} bytes) to {address:#06x} at pc {pc:#06x}")
        if self.stop_req is None:
            self.stop_req = ("fault", pc, f"store to code memory at {address:#06x}")
        return False

    def _on_ram_guard(self, uc, access, address, size, value, user):
        if address not in self.guard_seen:
            self.guard_seen.add(address)
            self.finding("ram_guard", f"{address:#010x} accessed at pc {uc.reg_read(A.UC_ARM_REG_PC):#06x}")

    def _log_io(self, kind, address, size, value):
        key = (address, kind, size)
        entry = self.mmio_log.get(key)
        if entry is None:
            entry = self.mmio_log[key] = [0, set(), self.mu.reg_read(A.UC_ARM_REG_PC)]
        entry[0] += 1
        if len(entry[1]) < 16:
            entry[1].add(value)

    def _find_region(self, address):
        for lo, hi, p in self.regions:
            if lo <= address < hi:
                return p
        return None

    def _on_io_read(self, uc, access, address, size, value, user):
        p = self._find_region(address)
        if p is not None:
            v = p.read(address, size) & ((1 << (8 * size)) - 1)
        else:
            v = 0
            for i in range(size):
                v |= self.io_store.get(address + i, 0) << (8 * i)
        uc.mem_write(address, v.to_bytes(size, "little"))
        self._log_io("R", address, size, v)

    def _on_io_write(self, uc, access, address, size, value, user):
        value &= (1 << (8 * size)) - 1
        self._log_io("W", address, size, value)
        if self.io_trace is not None:
            self.io_trace.append((address, size, value))
        for fn in self.mmio_listeners:
            fn(address, size, value)
        p = self._find_region(address)
        if p is not None:
            p.write(address, size, value)
            if self.lines:
                self.sample_lines()
                if self.in_emulation and self._takeable() is not None:
                    self._stop_after_current()
        else:
            for i in range(size):
                self.io_store[address + i] = (value >> (8 * i)) & 0xFF

    def _on_scs_read(self, uc, access, address, size, value, user):
        v = self._scs_value(address, size)
        uc.mem_write(address, (v & ((1 << (8 * size)) - 1)).to_bytes(size, "little"))
        self._log_io("R", address, size, v)

    def _scs_value(self, address, size):
        if address in (ISER, ICER):
            return self.enabled
        if address in (ISPR, ICPR):
            return self.pending
        if IPR <= address < IPR + 32:
            v = 0
            for i in range(size):
                if address - IPR + i < 32:
                    v |= self.irq_prio[address - IPR + i] << (8 * i)
            return v
        if address == SHPR2:
            return self.svc_prio << 24
        if address == SCR:
            return self.scr
        if address == AIRCR:
            return 0xFA050000
        self.finding("scs_unmodelled", f"read of {address:#010x}")
        return 0

    def _on_scs_write(self, uc, access, address, size, value, user):
        value &= (1 << (8 * size)) - 1
        self._log_io("W", address, size, value)
        if self.io_trace is not None:
            self.io_trace.append((address, size, value))
        if address == ISER:
            self.enabled |= value
            self.sample_lines()
        elif address == ICER:
            self.enabled &= ~value
        elif address == ISPR:
            self.pending |= value
        elif address == ICPR:
            self.pending &= ~value
            self.sample_lines()
        elif IPR <= address < IPR + 32:
            for i in range(size):
                if address - IPR + i < 32:
                    self.irq_prio[address - IPR + i] = (value >> (8 * i)) & 0xC0
        elif address == SHPR2:
            self.svc_prio = (value >> 24) & 0xC0
        elif address == SHPR3:
            pass
        elif address == SCR:
            self.scr = value
        elif address == AIRCR:
            if (value >> 16) == 0x05FA and value & 4:
                self.stop_req = ("reset", "SYSRESETREQ")
                self.horizon = self.now()
        else:
            self.finding("scs_unmodelled", f"write of {value:#x} to {address:#010x}")
        if self.in_emulation and self._takeable() is not None:
            self._stop_after_current()

    def execution_priority(self):
        prio = THREAD_PRIORITY
        for exc, p in self.active:
            prio = min(prio, p)
        if self.mu.reg_read(A.UC_ARM_REG_PRIMASK) & 1:
            prio = min(prio, 0)
        return prio

    def _best_pending(self):
        cand = self.pending & self.enabled
        best = None
        n = 0
        while cand:
            if cand & 1:
                p = self.irq_prio[n]
                if best is None or p < best[1]:
                    best = (n, p)
            cand >>= 1
            n += 1
        return best

    def _takeable(self, level=None):
        best = self._best_pending()
        if best is None:
            return None
        if level is None:
            level = self.execution_priority()
        return best if best[1] < level else None

    def _wake_condition(self):
        best = self._best_pending()
        if best is None:
            return False
        level = THREAD_PRIORITY
        for exc, p in self.active:
            level = min(level, p)
        return best[1] < level

    def _take_exception(self):
        best = self._takeable()
        if best is None:
            return False
        if self.t == self.unstacked_at:
            self.return_counts["unstacking"] += 1
        elif self.t == self.entered_at:
            self.return_counts["stacking"] += 1
        if self.sleeping:
            self.sleeping = False
            self._sleep_changed(False)
        self._enter_exception(IRQ_BASE + best[0], best[1], self.mu.reg_read(A.UC_ARM_REG_PC))
        self.pending &= ~(1 << best[0])
        return True

    def _vector(self, exc):
        return struct.unpack_from("<I", self.flash, 4 * exc)[0]

    def _enter_exception(self, exc, prio, return_pc):
        mu = self.mu
        sp = mu.reg_read(A.UC_ARM_REG_SP)
        xpsr = mu.reg_read(A.UC_ARM_REG_XPSR)
        realign = sp & 4
        frame_sp = (sp - 32 - realign) & 0xFFFFFFFF
        if not (RAM_BASE <= frame_sp and frame_sp + 32 <= RAM_BASE + RAM_SIZE):
            self.finding("lockup", f"stacking to {frame_sp:#010x} outside RAM for exception {exc}")
            self.stopped = True
            return
        regs = [mu.reg_read(r) for r in SAVED]
        frame_xpsr = (xpsr & 0xF0000000) | (1 << 24) | (0x200 if realign else 0) | (xpsr & 0x3F)
        mu.mem_write(frame_sp, struct.pack("<8I", *regs, return_pc & ~1, frame_xpsr))
        mu.reg_write(A.UC_ARM_REG_SP, frame_sp)
        mu.reg_write(A.UC_ARM_REG_LR, 0xFFFFFFF1 if self.active else 0xFFFFFFF9)
        self._activate(exc, prio)
        self.t += self.config.exc_entry_cycles * self.cycle_ps
        self.entered_at = self.t
        self.exc_entries += 1
        self.notify("exception", exc=exc)

    def _activate(self, exc, prio):
        vector = self._vector(exc)
        if self.fetch_model:
            self._forget_fetch()
            self.fetch_counts["vectors"] += 1
            self.t += self.flash_read_ps
        self.active.append((exc, prio))
        self.mu.reg_write(A.UC_ARM_REG_IPSR, exc)
        self.prev_cond = None
        if not vector & 1:
            if exc == HARDFAULT:
                self.finding("lockup", f"HardFault vector {vector:#010x} without the Thumb bit")
                self.stopped = True
                return
            self.active.pop()
            self._fault(vector, f"vector of exception {exc} without the Thumb bit")
            return
        self.mu.reg_write(A.UC_ARM_REG_PC, vector & ~1)

    def _returning_instruction(self):
        if self.config.take_point == "instr":
            ins = self._decode_insn(self.insn_address)
            start, execute = self.insn_t0, self.cur_t0
        else:
            ins = self.cur_block_last.insns[-1]
            start = execute = self.cur_t0 + round(self.cur_block_last.offsets[ins.address] * self.cycle_ps)
        if ins.address < FLASH_SIZE:
            execute += round(self.uniform_fetch_ws * self.cycle_ps)
        return ins, start, execute

    def _preempt_return(self):
        ins, start, execute = self._returning_instruction()
        executed = self.t
        refilled = self.fetch_model and ins.address < FLASH_SIZE
        self._forget_fetch()
        if refilled:
            self._refill(True)
        self.waiting = self.pending
        arrival = start
        while self._takeable() is None:
            arrival = self.next_event_time()
            if arrival is None or arrival > self.t:
                return False
            self._fire_due(arrival)
            if arrival <= start:
                self.waiting = self.pending
        popped = bin(self.image[ins.address] << 1 | 1).count("1") if ins.flow == "pop_pc" else 0
        if arrival <= start:
            taken = start
        elif arrival <= execute:
            self.return_counts["stall"] += 1
            taken = execute
        elif arrival < executed:
            self.return_counts["pop" if popped else "branch"] += 1
            taken = execute - (execute - arrival) // self.cycle_ps * self.cycle_ps if popped else None
        else:
            self.return_counts["end"] += 1
            taken = None
        if taken is None or (taken > start and self.config.return_arrival == "tail_chain"):
            return False
        if refilled:
            self.fetch_counts["busy_branches"] -= 1
        self.mu.reg_write(A.UC_ARM_REG_SP, self.mu.reg_read(A.UC_ARM_REG_SP) - 4 * popped)
        self.mu.reg_write(A.UC_ARM_REG_PC, ins.address)
        self.t = taken
        return True

    def _exception_return(self, pc_value):
        mu = self.mu
        value = (pc_value | 1) & 0xFFFFFFFF
        if not self.active:
            self._fault(pc_value, f"exception return {value:#010x} in thread mode")
            return
        if value not in (0xFFFFFFF1, 0xFFFFFFF9):
            self.finding("exc_return", f"unsupported EXC_RETURN {value:#010x}")
            self._fault(pc_value, f"invalid EXC_RETURN {value:#010x}")
            return
        if (value == 0xFFFFFFF9) != (len(self.active) == 1):
            self._fault(pc_value, f"EXC_RETURN {value:#010x} does not match the active exception stack")
            return
        if self._preempt_return():
            return
        self._fire_due()
        if not self.app_running:
            return
        depth = len(self.active)
        while self.watch_exc and self.watch_exc[-1][0] >= depth:
            d, watcher, token = self.watch_exc.pop()
            if d == depth:
                watcher.on_return(self, token)
        arrived = self.pending & ~self.waiting
        returning = self.active.pop()
        self.sample_lines()
        level = THREAD_PRIORITY
        for exc, p in self.active:
            level = min(level, p)
        if mu.reg_read(A.UC_ARM_REG_PRIMASK) & 1:
            level = min(level, 0)
        best = self._takeable(level)
        if best is not None and not self.stopped:
            if arrived >> best[0] & 1 and best[1] >= returning[1]:
                self.return_counts["tail"] += 1
            mu.reg_write(A.UC_ARM_REG_LR, value)
            self.pending &= ~(1 << best[0])
            self._activate(IRQ_BASE + best[0], best[1])
            self.t += self.config.tail_chain_cycles * self.cycle_ps
            self.entered_at = self.t
            self.exc_entries += 1
            self.notify("exception", exc=IRQ_BASE + best[0], tail_chain=True)
            return
        sp = mu.reg_read(A.UC_ARM_REG_SP)
        vals = struct.unpack("<8I", bytes(mu.mem_read(sp, 32)))
        for r, v in zip(SAVED, vals[:6]):
            mu.reg_write(r, v)
        frame_xpsr = vals[7]
        mu.reg_write(A.UC_ARM_REG_SP, (sp + 32 + (4 if frame_xpsr & 0x200 else 0)) & 0xFFFFFFFF)
        ipsr = self.active[-1][0] if self.active else 0
        mu.reg_write(A.UC_ARM_REG_XPSR, (frame_xpsr & 0xF0000000) | (1 << 24) | ipsr)
        mu.reg_write(A.UC_ARM_REG_IPSR, ipsr)
        mu.reg_write(A.UC_ARM_REG_PC, vals[6] & ~1)
        self.t += self.config.exc_return_cycles * self.cycle_ps
        self.unstacked_at = self.t
        self.prev_cond = None
        self.notify("exception_return", exc=returning[0])

    def _fault(self, pc, reason):
        self.finding("fault", f"{reason} (pc {pc:#010x})")
        if any(exc == HARDFAULT for exc, p in self.active):
            self.finding("lockup", f"fault inside HardFault: {reason}")
            self.stopped = True
            return
        self._enter_exception(HARDFAULT, -1, pc)

    def read_ram(self, address, size):
        return bytes(self.mu.mem_read(address, size))

    def write_ram(self, address, data):
        self.mu.mem_write(address, bytes(data))

    def reg(self, name):
        return self.mu.reg_read(getattr(A, f"UC_ARM_REG_{name.upper()}"))
