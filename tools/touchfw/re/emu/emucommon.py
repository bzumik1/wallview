import argparse
import struct
from pathlib import Path

from unicorn import Uc, UC_ARCH_ARM, UC_MODE_THUMB
from unicorn.arm_const import (
    UC_ARM_REG_LR,
    UC_ARM_REG_R0,
    UC_ARM_REG_R1,
    UC_ARM_REG_R2,
    UC_ARM_REG_R3,
    UC_ARM_REG_SP,
)

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[3]
FW_DIR = REPO / "local" / "firmware" / "hynitron"
DEFAULT_FLASH = FW_DIR / "cst226se-vendor-0x03000001.bin"
DEFAULT_ROM = FW_DIR / "rom" / "rom.bin"

FLASH_SIZE = 0x1E00
ROM_BASE = 0x8000
ROM_SIZE = 0x6000
CFG_BASE = 0x1604
CFG_PTR = 0x20000AE8
CB_DIV = 0x20000AB4
CB_MOD = 0x20000AB8
CB_EDGE = 0x20000ABC
RETURN_ADDR = 0xF000
ARG_REGS = (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3)


def parse_args(description, default_cases):
    p = argparse.ArgumentParser(description=description)
    p.add_argument("--flash", default=str(DEFAULT_FLASH), help="flash image (7680 bytes)")
    p.add_argument("--rom", default=str(DEFAULT_ROM), help="ROM dump of 0x8000-0xdfff (24576 bytes)")
    p.add_argument("cases", nargs="?", type=int, default=default_cases, help="number of random cases")
    p.add_argument("seed", nargs="?", type=int, default=1, help="random seed")
    return p.parse_args()


def load_images(args):
    for path in (args.flash, args.rom):
        if not Path(path).is_file():
            raise SystemExit(f"{path}: not found (vendor images live in the git-ignored local/; see --flash/--rom)")
    flash = Path(args.flash).read_bytes()
    rom = Path(args.rom).read_bytes()
    if len(flash) != FLASH_SIZE:
        raise SystemExit(f"{args.flash}: expected {FLASH_SIZE} bytes, got {len(flash)}")
    if len(rom) != ROM_SIZE:
        raise SystemExit(f"{args.rom}: expected {ROM_SIZE} bytes, got {len(rom)}")
    return bytearray(flash), rom


def new_cpu(flash, rom, peripherals=False):
    mu = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
    mu.mem_map(0, 0x10000)
    mu.mem_map(0x20000000, 0x1000)
    if peripherals:
        mu.mem_map(0x40000000, 0x10000)
    mu.mem_write(0, bytes(flash))
    mu.mem_write(ROM_BASE, rom)
    mu.mem_write(RETURN_ADDR, b"\x00\xbf" * 8)
    write32(mu, CFG_PTR, CFG_BASE)
    return mu


def write32(mu, addr, value):
    mu.mem_write(addr, struct.pack("<I", value & 0xFFFFFFFF))


def write8(mu, addr, value):
    mu.mem_write(addr, bytes([value & 0xFF]))


def call(mu, entry, args, stack_top, count):
    for reg, value in zip(ARG_REGS, args):
        mu.reg_write(reg, value)
    mu.reg_write(UC_ARM_REG_SP, stack_top)
    mu.reg_write(UC_ARM_REG_LR, RETURN_ADDR | 1)
    mu.emu_start(entry | 1, RETURN_ADDR, count=count)
    return mu.reg_read(UC_ARM_REG_R0)
