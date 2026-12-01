import argparse
import random
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

from unicorn import UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE
from unicorn.arm_const import UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0

from emucommon import DEFAULT_FLASH, DEFAULT_ROM, REPO, call, load_images, new_cpu

IRQ4 = 0x014A
IRQ4_CALL = 0x0168
C_LOAD = 0x1980
C_LIMIT = 0x1D00
DOC = REPO / "docs" / "touch-firmware.md"
CLANG_FLAGS = ["--target=armv6m-none-eabi", "-mcpu=cortex-m0", "-mthumb", "-ffreestanding", "-fno-pic", "-Os", "-c"]
VENDOR_LAYOUT = ("#define report ((volatile uint8_t *)0x20000010)\n#define frame_counter R32(0x2000000c)\n"
                 "#define halt_flag R8(0x2000006c)\n")
D1XX_DISPATCH = 0x8A28
V_TIMER_LOAD = 0xDFD8
STACK = 0x20000F00
RAM = 0x20000000
RAM_CHECKED = 0xE00
FLASH_WINDOW = (0x1D00, 0x1E40)

I2C = 0x40002000
I2C_CTRL = 0x40002002
I2C_STAT = 0x40002004
I2C_DATA = 0x40002006
TIMER_CTRL = 0x40000200
WDT_COUNT = 0x40000204
TIMER_RELOAD = 0x4000020A
SYS_CTRL = 0x40000000
AIRCR = 0xE000ED0C

FRAME_COUNTER = 0x2000000C
REPORT = 0x20000010
HALT_FLAG = 0x2000006C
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

EDGES = (0xD000, 0xD050, 0xD051, 0xD03F, 0xD041, 0xD0FF, 0xD100, 0xD120, 0xD121, 0xD1EF, 0xD1F0, 0xD213, 0xD214,
         0xD21F, 0xD220, 0xD240, 0xD241, 0xCFFF)

ADDR_WRITE = 0x5A << 1
ADDR_READ = ADDR_WRITE | 1


class Memory:
    def __init__(self, flash, rom, ram, periph):
        self.flash = bytearray(flash) + bytearray(0x8000 - len(flash)) + bytearray(rom) + bytearray(0x2000)
        self.ram = bytearray(ram)
        self.periph = dict(periph)

    def _area(self, addr):
        if 0 <= addr < len(self.flash):
            return self.flash, addr
        if RAM <= addr < RAM + len(self.ram):
            return self.ram, addr - RAM
        raise ValueError(f"model access outside memory: {addr:#x}")

    def r8(self, addr):
        area, off = self._area(addr)
        return area[off]

    def w8(self, addr, value):
        area, off = self._area(addr)
        area[off] = value & 0xFF

    def r32(self, addr):
        area, off = self._area(addr)
        return struct.unpack_from("<I", area, off)[0]

    def w32(self, addr, value):
        area, off = self._area(addr)
        struct.pack_into("<I", area, off, value & M32)


class Bus:
    def __init__(self, status, data):
        self.status, self.data = status, data
        self.log = []

    def read16(self, mem, addr):
        self.log.append(("R", addr))
        if addr == I2C_STAT:
            return self.status
        if addr == I2C_DATA:
            return self.data
        return mem.periph.get(addr, 0)

    def write16(self, mem, addr, value):
        self.log.append(("W", addr, value & 0xFFFF))
        mem.periph[addr] = value & 0xFFFF

    def write32(self, mem, addr, value):
        self.log.append(("W", addr, value & M32))
        mem.periph[addr] = value & M32


def timer_load(mem, bus, n):
    ctrl = mem.periph.get(TIMER_CTRL, 0)
    bus.write16(mem, TIMER_CTRL, (ctrl & 0x20) + 0x88)
    bus.write16(mem, TIMER_RELOAD, ((n << 5) | 0x8000) & 0xFFFF)
    ctrl = mem.periph.get(TIMER_CTRL, 0)
    bus.write16(mem, TIMER_CTRL, ctrl & ~8)
    bus.write16(mem, WDT_COUNT, 0)


D1XX_MODES = {0x01: (7, 0), 0x08: (2, 1), 0x09: (0, 0), 0x0A: (1, 1), 0x0B: (3, 1), 0x0C: (4, 1), 0x0D: (5, 1),
              0x10: (0xC, 0), 0x11: (0xB, 0), 0x12: (0xA, 0), 0x19: (6, 1), 0x1A: (6, 1), 0x20: (6, 1)}
D1XX_FLAGS = {0x04: 0x20, 0x05: 0x08, 0x06: 0x10}
D1XX_MARKERS = {0x19: 0xCD, 0x1A: 0xEF, 0x20: 0xAB}


def d1xx_dispatch(mem, bus, cmd):
    if cmd == 0x02:
        bus.write32(mem, AIRCR, 0x05FA0004)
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
            bus.write16(mem, TIMER_CTRL, mem.periph.get(TIMER_CTRL, 0) | 0x20)
    if stop_wd:
        bus.write16(mem, TIMER_CTRL, mem.periph.get(TIMER_CTRL, 0) & ~0x20)
        if mem.periph.get(SYS_CTRL, 0) & 0x80:
            for value in (0xD0, 0x50, 0x10):
                bus.write32(mem, SYS_CTRL, value)
    return None


def i2c_slave(mem, bus, calls, rom_dispatch, fault, path):
    cap = CAP + 1 if fault else CAP
    status = bus.read16(mem, I2C_STAT) & 0xCF
    base = mem.r32(I2C_BASE)
    index = mem.r32(I2C_INDEX)
    if status == 9:
        mem.w8(I2C_COUNT, 0)
        if not bus.read16(mem, I2C_DATA) & 1:
            bus.write16(mem, I2C_STAT, 0x10)
            path.append("address_write")
            return None
        path.append("address_read")
        status = 5
    if status == 5:
        if index == SENTINEL:
            bus.write16(mem, I2C_DATA, 0xA5)
            path.append("send_filler")
        else:
            path.append("send_byte")
            bus.write16(mem, I2C_DATA, mem.r8((base + index) & M32))
            index = (index + 1) & M32
            mem.w32(I2C_INDEX, index)
            if index >= cap:
                mem.w32(I2C_INDEX, SENTINEL)
        bus.write16(mem, I2C_STAT, 0x14)
        return None
    if status != 1:
        bus.write16(mem, I2C_STAT, 0)
        path.append("other_event")
        return None
    count = mem.r8(I2C_COUNT)
    if count >= 2:
        path.append("data_dropped" if index == SENTINEL else "data_stored")
        if index != SENTINEL:
            mem.w8((base + index) & M32, bus.read16(mem, I2C_DATA))
            index = (mem.r32(I2C_INDEX) + 1) & M32
            mem.w32(I2C_INDEX, index)
            if index >= cap:
                mem.w32(I2C_INDEX, SENTINEL)
    elif count == 0:
        path.append("register_high")
        mem.w32(I2C_BASE, REPORT)
        mem.w32(I2C_INDEX, bus.read16(mem, I2C_DATA))
    else:
        reg = ((index << 8) + bus.read16(mem, I2C_DATA)) & 0xFFFF
        if (reg - 0xD100) & M32 <= 0x20:
            path.append("command_d10e" if reg == 0xD10E else "command")
            calls.append(("d1xx_dispatch", reg & 0xFF))
            if rom_dispatch and d1xx_dispatch(mem, bus, reg & 0xFF) == "reset":
                return "reset"
            if reg == 0xD10E:
                calls.append(("timer_load", 1))
                if rom_dispatch:
                    timer_load(mem, bus, 1)
                mem.w8(TICK, 24)
                mem.w8(HALT_FLAG, 1)
        elif reg == 0xD040:
            path.append("d040_snapshot")
            mem.w32(I2C_INDEX, 0x40)
            counter = mem.r32(FRAME_COUNTER)
            for k in range(4):
                mem.w8(REPORT + 0x40 + k, counter >> (24 - 8 * k))
            total = sum(mem.r8(REPORT + 0x40 + k) for k in range(4)) + 0xA5
            mem.w8(REPORT + 0x44, total >> 8)
            mem.w8(REPORT + 0x45, total)
        elif (reg - 0xD1F0) & M32 <= 0x23:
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
    mem.w8(I2C_COUNT, mem.r8(I2C_COUNT) + 1)
    bus.write16(mem, I2C_STAT, 0x10)
    return None


def irq4_i2c(mem, bus, calls, rom_dispatch, fault, path):
    flags = mem.r8(FLAGS)
    if flags & 0x40:
        mem.w8(FLAGS, flags | 0x80)
        bus.write16(mem, I2C_CTRL, bus.read16(mem, I2C_CTRL) & ~0x80)
        path.append("polled_mode")
        return None
    return i2c_slave(mem, bus, calls, rom_dispatch, fault, path)


class Emulator:
    def __init__(self, flash, rom, ram, periph, rom_dispatch):
        self.mu = new_cpu(flash, rom, peripherals=True)
        self.mu.mem_write(RAM, bytes(ram))
        for addr, value in periph.items():
            self.mu.mem_write(addr, struct.pack("<I" if addr == SYS_CTRL else "<H", value))
        self.rom_dispatch = rom_dispatch
        self.status = self.data = 0
        self.log, self.calls = [], []
        self.reset = False
        mu = self.mu
        mu.hook_add(UC_HOOK_MEM_READ, self.on_read, begin=I2C, end=I2C + 0x4F)
        mu.hook_add(UC_HOOK_MEM_WRITE, self.on_write, begin=I2C, end=I2C + 0x4F)
        if rom_dispatch:
            mu.mem_map(0xE000E000, 0x1000)
            mu.hook_add(UC_HOOK_MEM_WRITE, self.on_write, begin=SYS_CTRL, end=SYS_CTRL + 3)
            mu.hook_add(UC_HOOK_MEM_WRITE, self.on_write, begin=TIMER_CTRL, end=TIMER_CTRL + 0xF)
            mu.hook_add(UC_HOOK_MEM_WRITE, self.on_reset, begin=AIRCR, end=AIRCR + 3)
            mu.hook_add(UC_HOOK_CODE, self.on_dispatch, begin=D1XX_DISPATCH, end=D1XX_DISPATCH)
            mu.hook_add(UC_HOOK_CODE, self.on_timer_load, begin=V_TIMER_LOAD, end=V_TIMER_LOAD)
        else:
            mu.hook_add(UC_HOOK_CODE, self.on_stub, begin=D1XX_DISPATCH, end=D1XX_DISPATCH)
            mu.hook_add(UC_HOOK_CODE, self.on_stub, begin=V_TIMER_LOAD, end=V_TIMER_LOAD)

    def on_read(self, uc, access, addr, size, value, user):
        if addr == I2C_STAT:
            uc.mem_write(addr, struct.pack("<H", self.status))
        elif addr == I2C_DATA:
            uc.mem_write(addr, struct.pack("<H", self.data))
        self.log.append(("R", addr))

    def on_write(self, uc, access, addr, size, value, user):
        self.log.append(("W", addr, value & (0xFFFF if size == 2 else M32)))

    def on_reset(self, uc, access, addr, size, value, user):
        self.log.append(("W", addr, value & M32))
        self.reset = True
        uc.emu_stop()

    def on_dispatch(self, uc, addr, size, user):
        self.calls.append(("d1xx_dispatch", uc.reg_read(UC_ARM_REG_R0)))

    def on_timer_load(self, uc, addr, size, user):
        self.calls.append(("timer_load", uc.reg_read(UC_ARM_REG_R0)))

    def on_stub(self, uc, addr, size, user):
        name = "d1xx_dispatch" if addr == D1XX_DISPATCH else "timer_load"
        self.calls.append((name, uc.reg_read(UC_ARM_REG_R0)))
        uc.reg_write(UC_ARM_REG_PC, uc.reg_read(UC_ARM_REG_LR) | 1)

    def event(self, status, data):
        self.status, self.data = status, data
        self.log, self.calls, self.reset = [], [], False
        call(self.mu, IRQ4, (), STACK, 200_000)
        return "reset" if self.reset else None

    def ram(self):
        return bytes(self.mu.mem_read(RAM, RAM_CHECKED))

    def window(self):
        return bytes(self.mu.mem_read(FLASH_WINDOW[0], FLASH_WINDOW[1] - FLASH_WINDOW[0]))

    def set_frame_counter(self, value):
        self.mu.mem_write(FRAME_COUNTER, struct.pack("<I", value))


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

    def status(self, code):
        r = self.rng
        return code | (r.choice([0, 0, 0, 0x10, 0x20, 0x30]) if r.random() < 0.2 else 0)

    def address(self, read):
        r = self.rng
        if r.random() < 0.1:
            return (r.randint(0, 0x7F) << 1) | read
        return ADDR_READ if read else ADDR_WRITE

    def other(self):
        r = self.rng
        code = r.choice([0x00, 0x02, 0x03, 0x04, 0x06, 0x08, 0x0A, 0x0C, 0x0D, 0x40, 0x80, 0xC0, 0x41, 0x89])
        return (self.status(code), r.randint(0, 0xFF))

    def read(self, n):
        events = [(self.status(9), self.address(1))]
        events += [(self.status(5), self.rng.randint(0, 0xFF)) for _ in range(n - 1)]
        return events

    def write(self, reg, data):
        events = [(self.status(9), self.address(0)), (self.status(1), reg >> 8), (self.status(1), reg & 0xFF)]
        events += [(self.status(1), b) for b in data]
        return events

    def transaction(self):
        r = self.rng
        kind = r.random()
        reg = self.register()
        if 0xD100 <= reg <= 0xD120 and not self.rom_dispatch and r.random() < 0.5:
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
            events = [(self.status(9), self.address(0))] + [(self.status(1), r.randint(0, 0xFF))
                                                             for _ in range(r.choice([1, 2, 3]))]
        else:
            data = [r.randint(0, 0xFF) for _ in range(r.randint(250, 300))]
            events = self.write(0xD000 + r.randint(0, 0x50), data)
        if r.random() < 0.6:
            events.append(self.other())
        return events


def doc_c_source():
    text = DOC.read_text()
    start = text.index("```c", text.index("### 14.5"))
    code = text[start + 4:text.index("```", start + 4)]
    head = [line for line in code.splitlines() if line.startswith(("#include", "#define", "typedef"))]
    body = code[code.index("void i2c_slave(void)"):code.index("int main(void)")]
    return "\n".join(head) + "\n" + VENDOR_LAYOUT + body


def elf_text(obj):
    data = Path(obj).read_bytes()
    if data[:4] != b"\x7fELF" or data[4] != 1:
        raise SystemExit(f"{obj}: not a 32-bit ELF object")
    shoff, = struct.unpack_from("<I", data, 0x20)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
    sections = [struct.unpack_from("<IIIIIIIIII", data, shoff + i * shentsize) for i in range(shnum)]
    names = sections[shstrndx]
    name = lambda sec: data[names[4] + sec[0]:data.index(b"\0", names[4] + sec[0])].decode()
    text = [(i, sec) for i, sec in enumerate(sections) if name(sec).startswith(".text") and sec[5]]
    if len(text) != 1:
        raise SystemExit(f"{obj}: expected one non-empty .text section, found {[name(t[1]) for t in text]}")
    index, sec = text[0]
    if any(r[1] in (4, 9) and r[7] == index for r in sections):
        raise SystemExit(f"{obj}: .text has relocations; the transcription must use absolute addresses only")
    return data[sec[4]:sec[4] + sec[5]]


def build_c(obj):
    if obj:
        return elf_text(obj)
    clang = shutil.which("clang")
    if not clang:
        raise SystemExit("--c needs clang with the armv6m-none-eabi target (or pass --c-object)")
    with tempfile.TemporaryDirectory() as tmp:
        src, out = Path(tmp) / "i2c_slave.c", Path(tmp) / "i2c_slave.o"
        src.write_text(doc_c_source())
        subprocess.run([clang, *CLANG_FLAGS, str(src), "-o", str(out)], check=True)
        return elf_text(out)


def thumb_bl(at, target):
    off = (target - (at + 4)) >> 1
    hi = 0xF000 | ((off >> 11) & 0x7FF)
    lo = 0xF800 | (off & 0x7FF)
    return struct.pack("<HH", hi, lo)


def with_c_handler(flash, code):
    if C_LOAD + len(code) > C_LIMIT or any(flash[C_LOAD:C_LOAD + len(code)]):
        raise SystemExit(f"compiled i2c_slave ({len(code)} bytes) does not fit the zero padding at {C_LOAD:#x}")
    image = bytearray(flash)
    image[C_LOAD:C_LOAD + len(code)] = code
    image[IRQ4_CALL:IRQ4_CALL + 4] = thumb_bl(IRQ4_CALL, C_LOAD)
    return image


def random_state(rng, flash):
    ram = bytearray(rng.randint(0, 0xFF) for _ in range(0x1000))
    struct.pack_into("<I", ram, I2C_BASE - RAM, rng.choice([REPORT, REPORT, 0x1DE0, 0x1DC0]))
    struct.pack_into("<I", ram, I2C_INDEX - RAM, rng.choice([0, rng.randint(0, 0x50), SENTINEL, 0xD1]))
    ram[FLAGS - RAM] = rng.choice([0, 0, 0, 0x01, 0x08, 0x80, 0x88])
    ram[I2C_COUNT - RAM] = rng.randint(0, 0xFF)
    periph = {I2C_CTRL: rng.choice([0xC1, 0x41, 0xC1]), TIMER_CTRL: rng.choice([0x00A8, 0x0088, 0x0020, 0x00A0]),
              SYS_CTRL: rng.choice([0x00, 0x80, 0x90, 0x10])}
    return ram, periph


def run(flash, model_flash, rom, cases, seed, rom_dispatch, fault):
    rng = random.Random(seed)
    gen = Transactions(rng, rom_dispatch)
    events_total = bad = 0
    returned = 0
    stats = {"transactions": 0, "count_wrap": 0, "reset": 0}
    for case in range(cases):
        ram, periph = random_state(rng, flash)
        emu = Emulator(flash, rom, ram, periph, rom_dispatch)
        mem = Memory(model_flash, rom, ram, periph)
        done = False
        for _ in range(rng.randint(1, 12)):
            if done:
                break
            stats["transactions"] += 1
            counter = rng.choice([rng.randint(0, M32), rng.randint(0, 300), 0xFFFFFFFF, 0])
            emu.set_frame_counter(counter)
            mem.w32(FRAME_COUNTER, counter)
            for status, data in gen.transaction():
                polled = rng.random() < 0.03
                if polled != bool(mem.r8(FLAGS) & 0x40):
                    flags = mem.r8(FLAGS) ^ 0x40
                    mem.w8(FLAGS, flags)
                    emu.mu.mem_write(FLAGS, bytes([flags]))
                bus = Bus(status, data)
                calls = []
                path = []
                before = mem.r8(I2C_COUNT)
                try:
                    want = irq4_i2c(mem, bus, calls, rom_dispatch, fault, path)
                except ValueError as err:
                    want = f"model error: {err}"

                for name in path:
                    stats[name] = stats.get(name, 0) + 1
                stats["count_wrap"] += before == 0xFF and status & 0xCF == 1 and mem.r8(I2C_COUNT) == 0
                got = emu.event(status, data)
                events_total += 1
                sent = [w[2] for w in emu.log if w[0] == "W" and w[1] == I2C_DATA]
                returned += len(sent)
                diffs = []
                if emu.log != bus.log:
                    diffs.append(("bus", emu.log, bus.log))
                if emu.calls != calls:
                    diffs.append(("calls", emu.calls, calls))
                if got != want:
                    diffs.append(("reset", got, want))
                if not got:
                    eram, mram = emu.ram(), bytes(mem.ram[:RAM_CHECKED])
                    if eram != mram:
                        at = [hex(RAM + i) for i in range(RAM_CHECKED) if eram[i] != mram[i]][:8]
                        diffs.append(("ram", at))
                    ewin = emu.window()
                    mwin = bytes(mem.flash[FLASH_WINDOW[0]:FLASH_WINDOW[1]])
                    if ewin != mwin:
                        at = [hex(FLASH_WINDOW[0] + i) for i in range(len(ewin)) if ewin[i] != mwin[i]][:8]
                        diffs.append(("flash", at))
                if diffs:
                    bad += 1
                    if bad <= 3:
                        print(f"MISMATCH case {case} event status {status:#04x} data {data:#04x}: {diffs}")
                    emu = Emulator(flash, rom, bytes(mem.ram), mem.periph, rom_dispatch)
                    emu.mu.mem_write(FLASH_WINDOW[0], bytes(mem.flash[FLASH_WINDOW[0]:FLASH_WINDOW[1]]))
                if want == "reset":
                    stats["reset"] += 1
                    done = True
                    break
    return events_total, bad, returned, stats


def main():
    p = argparse.ArgumentParser(description="compare the flash I2C slave handler i2c_slave 0x0d58 (entered through "
                                            "irq4_i2c 0x014a) with its transcription in docs/touch-firmware.md 8.2 "
                                            "and 14.5")
    p.add_argument("--flash", default=str(DEFAULT_FLASH), help="flash image (7680 bytes)")
    p.add_argument("--rom", default=str(DEFAULT_ROM), help="ROM dump of 0x8000-0xdfff (24576 bytes)")
    p.add_argument("--fault", action="store_true", help="plant an error in the model (cap 0x52); it must fail")
    p.add_argument("--rom-dispatch", action="store_true",
                   help="run the real ROM d1xx_dispatch 0x8a28 and timer_load 0xb4b4 instead of stubs, "
                        "against a model of them (D102 ends a case with the AIRCR reset write)")
    p.add_argument("--c", action="store_true",
                   help="build i2c_slave from the C in docs/touch-firmware.md 14.5 with clang and run it in place "
                        "of 0x0d58 (IRQ4 calls it at 0x1980)")
    p.add_argument("--c-object", help="like --c, but take .text of this ELF object (no relocations)")
    p.add_argument("cases", nargs="?", type=int, default=1500, help="number of random cases (1-12 transactions each)")
    p.add_argument("seed", nargs="?", type=int, default=1, help="random seed")
    args = p.parse_args()
    flash, rom = load_images(args)
    model_flash = bytes(flash)
    code = "0x0d58"
    if args.c or args.c_object:
        compiled = build_c(args.c_object)
        flash = with_c_handler(flash, compiled)
        code = f"C i2c_slave ({len(compiled)} bytes at {C_LOAD:#x})"
    events, bad, returned, stats = run(flash, model_flash, rom, args.cases, args.seed, args.rom_dispatch, args.fault)
    mode = "ROM dispatcher" if args.rom_dispatch else "stubbed dispatcher"
    print(f"i2c_slave: {code} via 0x014a, {mode}: cases {args.cases} events {events} bytes returned {returned} "
          f"mismatches {bad} {stats}" + (" (with --fault)" if args.fault else ""))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
