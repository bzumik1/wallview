import argparse
import random
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

from unicorn import UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UcError
from unicorn.arm_const import (
    UC_ARM_REG_LR,
    UC_ARM_REG_PC,
    UC_ARM_REG_R0,
    UC_ARM_REG_R4,
    UC_ARM_REG_R5,
    UC_ARM_REG_R6,
    UC_ARM_REG_R7,
    UC_ARM_REG_R8,
    UC_ARM_REG_R9,
    UC_ARM_REG_R10,
    UC_ARM_REG_R11,
    UC_ARM_REG_SP,
)

from emucommon import DEFAULT_FLASH, DEFAULT_ROM, REPO, RETURN_ADDR, call, load_images, new_cpu

IRQ4 = 0x014A
IRQ4_VECTOR = 0x50
IRQ4_CALL = 0x0168
C_LOAD = 0x1980
C_LIMIT = 0x1D00
DOC = REPO / "docs" / "touch-firmware.md"
CLANG_FLAGS = ["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb", "-ffreestanding", "-fno-pic", "-Os", "-c"]
D1XX_DISPATCH = 0x8A28
V_TIMER_LOAD = 0xDFD8
STACK_BASE = 0x30000000
STACK = 0x30000F00
STEP_BUDGET = 200_000
STOP_AFTER = 200
SAVED_REGS = (UC_ARM_REG_R4, UC_ARM_REG_R5, UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9,
              UC_ARM_REG_R10, UC_ARM_REG_R11)
RAM = 0x20000000
RAM_SIZE = 0x1000
CODE_SIZE = 0x10000
ROM_BASE = 0x8000
WINDOW_READS = (0x1D00, 0x1E40)

MMIO = (0x40000000, 0x4000FFFF)
CORE = (0xE000E000, 0xE000EFFF)
I2C_CTRL = 0x40002002
I2C_STAT = 0x40002004
I2C_DATA = 0x40002006
TIMER_CTRL = 0x40000200
TIMER_STATUS = 0x40000202
WDT_COUNT = 0x40000204
TIMER_RELOAD = 0x4000020A
SYS_CTRL = 0x40000000
AIRCR = 0xE000ED0C

M6_MARKER = 0x20000A70
I2C_COUNT = 0x20000A25
I2C_INDEX = 0x20000A28
TICK = 0x20000AA0
FLAGS = 0x20000AB0
MODE = 0x20000AB2
I2C_BASE = 0x20000AEC

SENTINEL = 0xFFFF
CAP = 0x51
M32 = 0xFFFFFFFF

FAULTS = {
    "cap": "index cap 0x52 instead of 0x51",
    "count_wrap": "byte count saturates at 255 instead of wrapping",
    "d10e_order": "tick = 24 before the timer_load(1) call",
    "d1f0_bound": "0xD1F0 window ends at 0xD212",
    "seed": "0xD040 check sum seed 0xa4",
    "status_mask": "status masked with 0xff (bits 4-5 not ignored)",
    "tail_order": "0x10 written before the byte count is incremented",
    "no_truncation": "register = (index << 8) | data without the 16-bit truncation",
}

EDGES = (0xD000, 0xD050, 0xD051, 0xD03F, 0xD041, 0xD0FF, 0xD100, 0xD120, 0xD121, 0xD1EF, 0xD1F0, 0xD213, 0xD214,
         0xD21F, 0xD220, 0xD240, 0xD241, 0xCFFF)

ADDR_WRITE = 0x5A << 1
ADDR_READ = ADDR_WRITE | 1


class Layout:
    def __init__(self, report, frame_counter, halt_flag):
        self.report, self.frame_counter, self.halt_flag = report, frame_counter, halt_flag


class Memory:
    def __init__(self, code, ram, periph, status=0, data=0):
        self.code = bytearray(code)
        self.ram = bytearray(ram)
        self.periph = dict(periph)
        self.log = []
        self.trace = True
        self.status, self.data = status, data

    def _area(self, addr):
        if 0 <= addr < CODE_SIZE:
            return self.code, addr
        if RAM <= addr < RAM + RAM_SIZE:
            return self.ram, addr - RAM
        raise ValueError(f"model access outside memory: {addr:#x}")

    def _traced(self, kind, addr):
        if not self.trace:
            return False
        if RAM <= addr < RAM + RAM_SIZE:
            return True
        return kind == "W" or WINDOW_READS[0] <= addr < WINDOW_READS[1]

    def read(self, addr, size):
        area, off = self._area(addr)
        value = int.from_bytes(area[off:off + size], "little")
        if self._traced("R", addr):
            self.log.append(("R", addr, size))
        return value

    def write(self, addr, size, value):
        area, off = self._area(addr)
        value &= (1 << (8 * size)) - 1
        area[off:off + size] = value.to_bytes(size, "little")
        if self._traced("W", addr):
            self.log.append(("W", addr, size, value))

    def r8(self, addr):
        return self.read(addr, 1)

    def w8(self, addr, value):
        self.write(addr, 1, value)

    def r32(self, addr):
        return self.read(addr, 4)

    def w32(self, addr, value):
        self.write(addr, 4, value)

    def io_read(self, addr, size):
        self.log.append(("R", addr, size))
        if addr == I2C_STAT:
            return self.status
        if addr == I2C_DATA:
            return self.data
        return self.periph.get(addr, 0) & ((1 << (8 * size)) - 1)

    def io_write(self, addr, size, value):
        value &= (1 << (8 * size)) - 1
        self.log.append(("W", addr, size, value))
        self.periph[addr] = value

    def call(self, name, arg):
        self.log.append(("CALL", name, arg))


def timer_load(mem, n):
    mem.call("timer_load", n)
    ctrl = mem.io_read(TIMER_CTRL, 2)
    mem.io_write(TIMER_CTRL, 2, (ctrl & 0x20) + 0x88)
    mem.io_write(TIMER_RELOAD, 2, ((n << 5) | 0x8000) & 0xFFFF)
    mem.io_read(TIMER_STATUS, 2)
    ctrl = mem.io_read(TIMER_CTRL, 2)
    mem.io_write(TIMER_CTRL, 2, ctrl & ~8)
    mem.io_write(WDT_COUNT, 2, 0)


D1XX_MODES = {0x01: (7, 0), 0x08: (2, 1), 0x09: (0, 0), 0x0A: (1, 1), 0x0B: (3, 1), 0x0C: (4, 1), 0x0D: (5, 1),
              0x10: (0xC, 0), 0x11: (0xB, 0), 0x12: (0xA, 0), 0x19: (6, 1), 0x1A: (6, 1), 0x20: (6, 1)}
D1XX_FLAGS = {0x04: 0x20, 0x05: 0x08, 0x06: 0x10}
D1XX_MARKERS = {0x19: 0xCD, 0x1A: 0xEF, 0x20: 0xAB}


def d1xx_dispatch(mem, cmd):
    mem.trace = False
    try:
        if cmd == 0x02:
            mem.io_write(AIRCR, 4, 0x05FA0004)
            return "reset"
        stop_wd = 0
        if cmd in D1XX_FLAGS:
            mem.w8(FLAGS, mem.r8(FLAGS) | D1XX_FLAGS[cmd])
        if cmd in D1XX_MODES:
            mode, stop_wd = D1XX_MODES[cmd]
            mem.w8(MODE, mode)
            if cmd in D1XX_MARKERS:
                mem.w8(M6_MARKER, D1XX_MARKERS[cmd])
            if cmd == 0x09:
                mem.io_write(TIMER_CTRL, 2, mem.io_read(TIMER_CTRL, 2) | 0x20)
        if stop_wd:
            mem.io_write(TIMER_CTRL, 2, mem.io_read(TIMER_CTRL, 2) & ~0x20)
            if mem.io_read(SYS_CTRL, 4) & 0x80:
                for value in (0xD0, 0x50, 0x10):
                    mem.io_write(SYS_CTRL, 4, value)
        return None
    finally:
        mem.trace = True


def i2c_slave(mem, lay, rom_dispatch, fault, path):
    cap = CAP + 1 if fault == "cap" else CAP
    status = mem.io_read(I2C_STAT, 2) & (0xFF if fault == "status_mask" else 0xCF)
    base = mem.r32(I2C_BASE)
    index = mem.r32(I2C_INDEX)
    if status == 9:
        mem.w8(I2C_COUNT, 0)
        if not mem.io_read(I2C_DATA, 2) & 1:
            mem.io_write(I2C_STAT, 2, 0x10)
            path.append("address_write")
            return None
        path.append("address_read")
        status = 5
    if status == 5:
        if index == SENTINEL:
            mem.io_write(I2C_DATA, 2, 0xA5)
            path.append("send_filler")
        else:
            path.append("send_byte")
            mem.io_write(I2C_DATA, 2, mem.r8((base + index) & M32))
            index = (index + 1) & M32
            mem.w32(I2C_INDEX, index)
            if index >= cap:
                mem.w32(I2C_INDEX, SENTINEL)
        mem.io_write(I2C_STAT, 2, 0x14)
        return None
    if status != 1:
        mem.io_write(I2C_STAT, 2, 0)
        path.append("other_event")
        return None
    count = mem.r8(I2C_COUNT)
    if count >= 2:
        path.append("data_dropped" if index == SENTINEL else "data_stored")
        if index != SENTINEL:
            mem.w8((base + index) & M32, mem.io_read(I2C_DATA, 2))
            index = (mem.r32(I2C_INDEX) + 1) & M32
            mem.w32(I2C_INDEX, index)
            if index >= cap:
                mem.w32(I2C_INDEX, SENTINEL)
    elif count == 0:
        path.append("register_high")
        mem.w32(I2C_BASE, lay.report)
        mem.w32(I2C_INDEX, mem.io_read(I2C_DATA, 2))
    else:
        data = mem.io_read(I2C_DATA, 2)
        if fault == "no_truncation":
            reg = (index << 8) | data
        else:
            reg = ((index << 8) + data) & 0xFFFF
        if (reg - 0xD100) & M32 <= 0x20:
            path.append("command_d10e" if reg == 0xD10E else "command")
            if rom_dispatch:
                mem.call("d1xx_dispatch", reg & 0xFF)
                if d1xx_dispatch(mem, reg & 0xFF) == "reset":
                    return "reset"
            else:
                mem.call("d1xx_dispatch", reg & 0xFF)
            if reg == 0xD10E:
                if fault == "d10e_order":
                    mem.w8(TICK, 24)
                if rom_dispatch:
                    timer_load(mem, 1)
                else:
                    mem.call("timer_load", 1)
                if fault != "d10e_order":
                    mem.w8(TICK, 24)
                mem.w8(lay.halt_flag, 1)
        elif reg == 0xD040:
            path.append("d040_snapshot")
            mem.w32(I2C_INDEX, 0x40)
            counter = mem.r32(lay.frame_counter)
            for k in range(4):
                mem.w8(lay.report + 0x40 + k, counter >> (24 - 8 * k))
            total = sum(mem.r8(lay.report + 0x40 + k) for k in range(4)) + (0xA4 if fault == "seed" else 0xA5)
            mem.w8(lay.report + 0x44, total >> 8)
            mem.w8(lay.report + 0x45, total)
        elif (reg - 0xD1F0) & M32 <= (0x22 if fault == "d1f0_bound" else 0x23):
            path.append("window_d1f0")
            mem.w32(I2C_INDEX, reg - 0xD1F0)
            mem.w32(I2C_BASE, 0x1DE0)
        elif (reg - 0xD220) & M32 <= 0x20:
            path.append("window_d220")
            mem.w32(I2C_INDEX, reg - 0xD220)
            mem.w32(I2C_BASE, 0x1DC0)
        elif (reg - 0xD000) & M32 <= 0x50:
            path.append("window_d000")
            mem.w32(I2C_INDEX, reg - 0xD000)
        else:
            path.append("out_of_window")
            mem.w32(I2C_INDEX, SENTINEL)
    if fault == "tail_order":
        mem.io_write(I2C_STAT, 2, 0x10)
    count = mem.r8(I2C_COUNT)
    if fault == "count_wrap" and count == 0xFF:
        mem.w8(I2C_COUNT, count)
    else:
        mem.w8(I2C_COUNT, count + 1)
    if fault != "tail_order":
        mem.io_write(I2C_STAT, 2, 0x10)
    return None


def irq4_i2c(mem, lay, rom_dispatch, fault, path):
    if mem.r8(FLAGS) & 0x40:
        mem.w8(FLAGS, mem.r8(FLAGS) | 0x80)
        mem.io_write(I2C_CTRL, 2, mem.io_read(I2C_CTRL, 2) & ~0x80)
        path.append("polled_mode")
        return None
    return i2c_slave(mem, lay, rom_dispatch, fault, path)


class Emulator:
    def __init__(self, code, rom, ram, periph, rom_dispatch, entry, rng):
        self.mu = new_cpu(code[:0x1E00], rom, peripherals=True)
        self.mu.mem_write(0, bytes(code))
        self.mu.mem_map(CORE[0], 0x1000)
        self.mu.mem_map(STACK_BASE, 0x1000)
        self.mu.mem_write(RAM, bytes(ram))
        for addr, value in periph.items():
            self.mu.mem_write(addr, value.to_bytes(4 if addr == SYS_CTRL else 2, "little"))
        self.rom_dispatch, self.entry, self.rng = rom_dispatch, entry, rng
        self.status = self.data = 0
        self.log = []
        self.reset = False
        mu = self.mu
        mu.hook_add(UC_HOOK_MEM_READ, self.on_io_read, begin=MMIO[0], end=MMIO[1])
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_io_write, begin=MMIO[0], end=MMIO[1])
        mu.hook_add(UC_HOOK_MEM_READ, self.on_io_read, begin=CORE[0], end=CORE[1])
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_io_write, begin=CORE[0], end=CORE[1])
        mu.hook_add(UC_HOOK_MEM_READ, self.on_mem_read, begin=RAM, end=RAM + RAM_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_mem_write, begin=RAM, end=RAM + RAM_SIZE - 1)
        mu.hook_add(UC_HOOK_MEM_READ, self.on_mem_read, begin=WINDOW_READS[0], end=WINDOW_READS[1] - 1)
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_mem_write, begin=0, end=CODE_SIZE - 1)
        mu.hook_add(UC_HOOK_CODE, self.on_call, begin=D1XX_DISPATCH, end=D1XX_DISPATCH)
        mu.hook_add(UC_HOOK_CODE, self.on_call, begin=V_TIMER_LOAD, end=V_TIMER_LOAD)

    def handler_code(self, uc):
        return uc.reg_read(UC_ARM_REG_PC) < ROM_BASE

    def on_io_read(self, uc, access, addr, size, value, user):
        if addr == I2C_STAT:
            uc.mem_write(addr, struct.pack("<H", self.status))
        elif addr == I2C_DATA:
            uc.mem_write(addr, struct.pack("<H", self.data))
        self.log.append(("R", addr, size))

    def on_io_write(self, uc, access, addr, size, value, user):
        self.log.append(("W", addr, size, value & ((1 << (8 * size)) - 1)))
        if addr == AIRCR:
            self.reset = True
            uc.emu_stop()

    def on_mem_read(self, uc, access, addr, size, value, user):
        if self.handler_code(uc):
            self.log.append(("R", addr, size))

    def on_mem_write(self, uc, access, addr, size, value, user):
        if self.handler_code(uc):
            self.log.append(("W", addr, size, value & ((1 << (8 * size)) - 1)))

    def on_call(self, uc, addr, size, user):
        name = "d1xx_dispatch" if addr == D1XX_DISPATCH else "timer_load"
        self.log.append(("CALL", name, uc.reg_read(UC_ARM_REG_R0)))
        if not self.rom_dispatch:
            uc.reg_write(UC_ARM_REG_PC, uc.reg_read(UC_ARM_REG_LR) | 1)

    def run(self, entry, args=()):
        saved = [self.rng.randint(0, M32) for _ in SAVED_REGS]
        for reg, value in zip(SAVED_REGS, saved):
            self.mu.reg_write(reg, value)
        self.log, self.reset = [], False
        problems = []
        try:
            call(self.mu, entry, args, STACK, STEP_BUDGET)
        except UcError as err:
            problems.append(f"emulator fault {err} at pc {self.mu.reg_read(UC_ARM_REG_PC):#x}")
        if self.reset:
            return "reset", []
        pc = self.mu.reg_read(UC_ARM_REG_PC)
        if pc != RETURN_ADDR:
            problems.append(f"did not return (pc {pc:#x} after {STEP_BUDGET} instructions)")
        if self.mu.reg_read(UC_ARM_REG_SP) != STACK:
            problems.append("stack pointer not restored")
        if [self.mu.reg_read(r) for r in SAVED_REGS] != saved:
            problems.append("r4-r11 not preserved")
        return None, problems

    def event(self, status, data):
        self.status, self.data = status, data
        return self.run(self.entry)

    def ram(self):
        return bytes(self.mu.mem_read(RAM, RAM_SIZE))

    def code(self):
        return bytes(self.mu.mem_read(0, CODE_SIZE))

    def poke(self, addr, data):
        self.mu.mem_write(addr, bytes(data))


class Transactions:
    def __init__(self, rng, rom_dispatch):
        self.rng, self.rom_dispatch = rng, rom_dispatch

    def register(self):
        r = self.rng
        kind = r.random()
        if kind < 0.30:
            return 0xD000 + r.randint(0, 0x50)
        if kind < 0.40:
            return 0xD040
        if kind < 0.50:
            return 0xD000
        if kind < 0.62:
            return 0xD1F0 + r.randint(0, 0x23)
        if kind < 0.72:
            return 0xD220 + r.randint(0, 0x20)
        if kind < 0.84:
            return 0xD100 + r.randint(0, 0x20)
        if kind < 0.92:
            return r.choice(EDGES)
        return r.choice([0xA003, 0xA000, 0xC000, 0x0000, 0xFFFF, r.randint(0, 0xFFFF)])

    def high(self, allowed=True):
        r = self.rng
        return (r.randint(1, 0xFF) << 8) if allowed and r.random() < 0.15 else 0

    def status(self, code):
        r = self.rng
        return code | (r.choice([0, 0, 0, 0x10, 0x20, 0x30]) if r.random() < 0.2 else 0) | self.high()

    def address(self, read):
        r = self.rng
        byte = (r.randint(0, 0x7F) << 1) | read if r.random() < 0.1 else (ADDR_READ if read else ADDR_WRITE)
        return byte | self.high()

    def other(self):
        r = self.rng
        code = r.choice([0x00, 0x02, 0x03, 0x04, 0x06, 0x08, 0x0A, 0x0C, 0x0D, 0x40, 0x80, 0xC0, 0x41, 0x89])
        return (self.status(code), r.randint(0, 0xFF))

    def read(self, n):
        events = [(self.status(9), self.address(1))]
        events += [(self.status(5), self.rng.randint(0, 0xFF)) for _ in range(n - 1)]
        return events

    def write(self, reg, data, high=True):
        events = [(self.status(9), self.address(0)), (self.status(1), reg >> 8),
                  (self.status(1), (reg & 0xFF) | self.high(high))]
        events += [(self.status(1), b | self.high(high)) for b in data]
        return events

    def transaction(self):
        r = self.rng
        kind = r.random()
        reg = self.register()
        if 0xD100 <= reg <= 0xD120 and r.random() < 0.5:
            reg = 0xD100 + r.choice([0x01, 0x04, 0x05, 0x06, 0x09, 0x0E])
        if kind < 0.35:
            data = [r.randint(0, 0xFF) for _ in range(r.choice([0, 0, 1, 2, 3, r.randint(0, 0x60)]))]
            if reg == 0xD000 and r.random() < 0.5:
                data = [0xAB]
            events = self.write(reg, data)
        elif kind < 0.75:
            events = self.write(reg, []) + self.read(r.choice([1, 2, 4, 6, 7, 11, 0x40, 0x51, 0x52, r.randint(1, 0x60)]))
        elif kind < 0.90:
            events = self.read(r.randint(1, 0x58))
        elif kind < 0.96:
            n = r.choice([1, 2, 3])
            events = [(self.status(9), self.address(0)), (self.status(1), r.randint(0, 0xFF))]
            events += [(self.status(1), r.randint(0, 0xFF) | self.high()) for _ in range(n - 1)]
        else:
            data = [r.randint(0, 0xFF) for _ in range(r.randint(250, 300))]
            events = self.write(0xD000 + r.randint(0, 0x50), data, high=False)
        if r.random() < 0.6:
            events.append(self.other())
        return events


def doc_c_source(lay=None):
    lay = lay or Layout(0x20000010, 0x2000000C, 0x2000006C)
    text = DOC.read_text()
    start = text.index("```c", text.index("### 14.5"))
    code = text[start + 4:text.index("```", start + 4)]
    head = [line for line in code.splitlines() if line.startswith(("#include", "#define", "typedef"))]
    slave = code[code.index("void i2c_slave(void)"):code.index("int main(void)")]
    wrapper = code[code.index("void irq4_i2c(void)"):code.index("void hardfault(void)")]
    layout = (f"#define report ((volatile uint8_t *){lay.report:#x})\n#define frame_counter R32({lay.frame_counter:#x})\n"
              f"#define halt_flag R8({lay.halt_flag:#x})\n")
    return "\n".join(head) + "\n" + layout + slave + "\n" + wrapper


class ElfObject:
    def __init__(self, path):
        data = Path(path).read_bytes()
        if data[:4] != b"\x7fELF" or data[4] != 1 or data[5] != 1:
            raise SystemExit(f"{path}: not a 32-bit little-endian ELF object")
        shoff, = struct.unpack_from("<I", data, 0x20)
        shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
        secs = [struct.unpack_from("<IIIIIIIIII", data, shoff + i * shentsize) for i in range(shnum)]
        strtab = secs[shstrndx][4]

        def name(off, table):
            return data[table + off:data.index(b"\0", table + off)].decode()

        texts = [i for i, s in enumerate(secs) if name(s[0], strtab).startswith(".text") and s[5]]
        if len(texts) != 1:
            raise SystemExit(f"{path}: expected one non-empty .text section, found {len(texts)} (no -ffunction-sections)")
        self.text_index = texts[0]
        sec = secs[self.text_index]
        self.text = bytearray(data[sec[4]:sec[4] + sec[5]])
        symtab = next(s for s in secs if s[1] == 2)
        symstr = secs[symtab[6]][4]
        self.symbols = []
        for k in range(symtab[5] // 16):
            st_name, st_value, st_size, st_info, st_other, st_shndx = struct.unpack_from("<IIIBBH", data,
                                                                                       symtab[4] + 16 * k)
            self.symbols.append((name(st_name, symstr) if st_name else "", st_value, st_shndx))
        self.relocs = []
        for s in secs:
            if s[7] == self.text_index and s[1] in (4, 9):
                step = 12 if s[1] == 4 else 8
                for k in range(s[5] // step):
                    r_offset, r_info = struct.unpack_from("<II", data, s[4] + step * k)
                    self.relocs.append((r_offset, r_info >> 8, r_info & 0xFF))

    def address(self, symbol, load):
        for name, value, shndx in self.symbols:
            if name == symbol and shndx == self.text_index:
                return load + (value & ~1)
        return None

    def linked(self, load):
        text = bytearray(self.text)
        for offset, sym, kind in self.relocs:
            name, value, shndx = self.symbols[sym]
            if kind not in (10, 30) or shndx != self.text_index:
                raise SystemExit(f"unsupported relocation {kind} against {name or sym}: the object must be self-contained")
            delta = ((value & ~1) - (offset + 4)) >> 1
            hi = 0xF000 | ((delta >> 11) & 0x7FF)
            lo = (0xF800 if kind == 10 else 0xB800) | (delta & 0x7FF)
            text[offset:offset + 4] = struct.pack("<HH", hi, lo)
        return bytes(text)


def build_object(obj, lay):
    if obj:
        return ElfObject(obj)
    clang = shutil.which("clang")
    if not clang:
        raise SystemExit("--c needs clang with the armv6m-none-eabi target (or pass --c-object)")
    with tempfile.TemporaryDirectory() as tmp:
        src, out = Path(tmp) / "i2c_slave.c", Path(tmp) / "i2c_slave.o"
        src.write_text(doc_c_source(lay))
        subprocess.run([clang, *CLANG_FLAGS, str(src), "-o", str(out)], check=True)
        return ElfObject(out)


def thumb_bl(at, target):
    off = (target - (at + 4)) >> 1
    return struct.pack("<HH", 0xF000 | ((off >> 11) & 0x7FF), 0xF800 | (off & 0x7FF))


def with_object(flash, obj):
    code = obj.linked(C_LOAD)
    if C_LOAD + len(code) > C_LIMIT or any(flash[C_LOAD:C_LOAD + len(code)]):
        raise SystemExit(f"compiled code ({len(code)} bytes) does not fit the zero padding at {C_LOAD:#x}")
    image = bytearray(flash)
    image[C_LOAD:C_LOAD + len(code)] = code
    wrapper = obj.address("irq4_i2c", C_LOAD)
    slave = obj.address("i2c_slave", C_LOAD)
    if wrapper is not None:
        return image, wrapper, f"C irq4_i2c + i2c_slave ({len(code)} bytes at {C_LOAD:#x})"
    if slave is None:
        raise SystemExit("object defines neither irq4_i2c nor i2c_slave")
    image[IRQ4_CALL:IRQ4_CALL + 4] = thumb_bl(IRQ4_CALL, slave)
    return image, IRQ4, f"C i2c_slave ({len(code)} bytes at {C_LOAD:#x}) via 0x014a"


def random_state(rng, lay):
    ram = bytearray(rng.randint(0, 0xFF) for _ in range(RAM_SIZE))
    struct.pack_into("<I", ram, I2C_BASE - RAM, rng.choice([lay.report, lay.report, 0x1DE0, 0x1DC0]))
    struct.pack_into("<I", ram, I2C_INDEX - RAM, rng.choice([0, rng.randint(0, 0x50), SENTINEL, 0xD1]))
    ram[FLAGS - RAM] = rng.choice([0, 0, 0, 0x01, 0x08, 0x80, 0x88])
    ram[I2C_COUNT - RAM] = rng.randint(0, 0xFF)
    periph = {I2C_CTRL: rng.choice([0xC1, 0x41]), TIMER_CTRL: rng.choice([0x00A8, 0x0088, 0x0020, 0x00A0]),
              SYS_CTRL: rng.choice([0x00, 0x80, 0x90, 0x10])}
    return ram, periph


def compare(emu, mem, problems, got, want, ram_too):
    diffs = [("control", p) for p in problems]
    if emu.log != mem.log:
        at = next(i for i, (a, b) in enumerate(zip(emu.log + [None], mem.log + [None])) if a != b)
        diffs.append(("ordered accesses", at, emu.log[at:at + 3], mem.log[at:at + 3]))
    if got != want:
        diffs.append(("reset", got, want))
    if ram_too and not got:
        eram = emu.ram()
        if eram != bytes(mem.ram):
            at = [hex(RAM + i) for i in range(RAM_SIZE) if eram[i] != mem.ram[i]][:8]
            diffs.append(("ram", at))
    return diffs


def timer_load_direct(code, rom, rng, count):
    bad = 0
    for _ in range(count):
        ram, periph = random_state(rng, Layout(0x20000010, 0x2000000C, 0x2000006C))
        emu = Emulator(code, rom, ram, periph, True, V_TIMER_LOAD, rng)
        mem = Memory(code, ram, periph)
        n = rng.choice([rng.randint(0, 0x7FF), rng.randint(0, M32), 1, 9, 12, 60, 0x3FF, 0x400])
        got, problems = emu.run(V_TIMER_LOAD, (n,))
        timer_load(mem, n)
        if compare(emu, mem, problems, got, None, True):
            bad += 1
            if bad <= 3:
                print(f"MISMATCH timer_load({n:#x}): {compare(emu, mem, problems, got, None, True)}")
    return bad


def run(code, rom, lay, entry, cases, seed, rom_dispatch, fault):
    rng = random.Random(seed)
    gen = Transactions(rng, rom_dispatch)
    events_total = bad = returned = 0
    stats = {"transactions": 0, "count_wrap": 0, "reset": 0, "high_byte": 0}
    commands = set()
    for case in range(cases):
        if bad >= STOP_AFTER:
            print(f"stopped after {bad} mismatches in case {case}")
            break
        ram, periph = random_state(rng, lay)
        emu = Emulator(code, rom, ram, periph, rom_dispatch, entry, rng)
        mem = Memory(code, ram, periph)
        done = False
        for _ in range(rng.randint(1, 12)):
            if done:
                break
            stats["transactions"] += 1
            counter = rng.choice([rng.randint(0, M32), rng.randint(0, 300), M32, 0])
            emu.poke(lay.frame_counter, counter.to_bytes(4, "little"))
            mem.ram[lay.frame_counter - RAM:lay.frame_counter - RAM + 4] = counter.to_bytes(4, "little")
            polled = rng.random() < 0.03
            for status, data in gen.transaction():
                if polled != bool(mem.ram[FLAGS - RAM] & 0x40):
                    mem.ram[FLAGS - RAM] ^= 0x40
                    emu.poke(FLAGS, [mem.ram[FLAGS - RAM]])
                path = []
                before = mem.ram[I2C_COUNT - RAM]
                mem.log, mem.status, mem.data = [], status, data
                try:
                    want = irq4_i2c(mem, lay, rom_dispatch, fault, path)
                except ValueError as err:
                    want = f"model error: {err}"
                got, problems = emu.event(status, data)
                for name in path:
                    stats[name] = stats.get(name, 0) + 1
                commands.update(e[2] for e in mem.log if e[0] == "CALL" and e[1] == "d1xx_dispatch")
                stats["count_wrap"] += before == 0xFF and status & 0xCF == 1 and mem.ram[I2C_COUNT - RAM] == 0
                stats["high_byte"] += (status | data) > 0xFF
                events_total += 1
                returned += sum(1 for w in emu.log if w[0] == "W" and w[1] == I2C_DATA)
                diffs = compare(emu, mem, problems, got, want, True)
                if diffs:
                    bad += 1
                    if bad <= 3:
                        print(f"MISMATCH case {case} event status {status:#06x} data {data:#06x}: {diffs}")
                    emu = Emulator(bytes(mem.code), rom, bytes(mem.ram), mem.periph, rom_dispatch, entry, rng)
                    if bad >= STOP_AFTER:
                        done = True
                        break
                if want == "reset":
                    stats["reset"] += 1
                    done = True
                    break
        if not done and bad < STOP_AFTER and emu.code() != bytes(mem.code):
            bad += 1
            if bad <= 3:
                at = [hex(i) for i, (a, b) in enumerate(zip(emu.code(), mem.code)) if a != b][:8]
                print(f"MISMATCH case {case}: flash or ROM bytes differ at {at}")
    stats["command_values"] = len(commands & set(range(0x21)))
    return events_total, bad, returned, stats


def number(text):
    return int(text, 0)


def main():
    p = argparse.ArgumentParser(description="compare the flash I2C slave handler i2c_slave 0x0d58 (entered through "
                                            "irq4_i2c 0x014a) with its transcription in docs/touch-firmware.md 8.2 "
                                            "and 14.5")
    p.add_argument("--flash", default=str(DEFAULT_FLASH), help="flash image (7680 bytes)")
    p.add_argument("--rom", default=str(DEFAULT_ROM), help="ROM dump of 0x8000-0xdfff (24576 bytes)")
    p.add_argument("--fault", nargs="?", const="cap", choices=sorted(FAULTS),
                   help="plant one error in the model (default cap); the check must fail")
    p.add_argument("--rom-dispatch", action="store_true",
                   help="run the real ROM d1xx_dispatch 0x8a28 and timer_load 0xb4b4 instead of stubs, against a "
                        "model of them (D102 ends a case with the AIRCR reset write), and call timer_load directly "
                        "with random arguments")
    p.add_argument("--c", action="store_true",
                   help="build irq4_i2c and i2c_slave from the C in docs/touch-firmware.md 14.5 with clang and run "
                        "them instead of 0x014a/0x0d58")
    p.add_argument("--c-object", help="like --c, but load .text of this ELF object (irq4_i2c and/or i2c_slave, "
                                      "calls between them are resolved, no other relocation)")
    p.add_argument("--entry", choices=["vendor", "vector"], default="vendor",
                   help="vector: enter through the IRQ4 vector of the --flash image (a built route-A image)")
    p.add_argument("--report", type=number, default=0x20000010, help="address of report[] (default 0x20000010)")
    p.add_argument("--frame-counter", type=number, default=0x2000000C, help="address of frame_counter")
    p.add_argument("--halt-flag", type=number, default=0x2000006C, help="address of halt_flag")
    p.add_argument("cases", nargs="?", type=int, default=1000, help="number of random cases (1-12 transactions each)")
    p.add_argument("seed", nargs="?", type=int, default=1, help="random seed")
    args = p.parse_args()
    flash, rom = load_images(args)
    lay = Layout(args.report, args.frame_counter, args.halt_flag)
    code = bytearray(flash) + bytearray(ROM_BASE - len(flash)) + bytearray(rom) + bytearray(CODE_SIZE - ROM_BASE - len(rom))
    entry, what = IRQ4, "0x0d58 via 0x014a"
    if args.entry == "vector":
        entry = struct.unpack_from("<I", flash, IRQ4_VECTOR)[0] & ~1
        what = f"image IRQ4 vector {entry:#06x}"
    if args.c or args.c_object:
        image, entry, what = with_object(flash, build_object(args.c_object, lay))
        code[:len(image)] = image
    bad_timer = timer_load_direct(bytes(code), rom, random.Random(args.seed), 2000) if args.rom_dispatch else 0
    events, bad, returned, stats = run(bytes(code), rom, lay, entry, args.cases, args.seed, args.rom_dispatch,
                                       args.fault)
    mode = "ROM dispatcher" if args.rom_dispatch else "stubbed dispatcher"
    extra = f" timer_load direct 2000 mismatches {bad_timer}" if args.rom_dispatch else ""
    print(f"i2c_slave: {what}, {mode}: cases {args.cases} events {events} bytes returned {returned} "
          f"mismatches {bad}{extra} {stats}" + (f" (with --fault {args.fault})" if args.fault else ""))
    return 1 if bad or bad_timer else 0


if __name__ == "__main__":
    sys.exit(main())
