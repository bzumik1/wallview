import math
import re
import sys

VENDOR_666 = {
    "RFSHTMG": 0x00510057, "INIT3": 0x0B600040, "INIT4": 0x00100000,
    "DRAMTMG0": 0x0A11160C, "DRAMTMG1": 0x00080212, "DRAMTMG2": 0x04050508,
    "DRAMTMG3": 0x00202006, "DRAMTMG4": 0x05020306, "DRAMTMG5": 0x04040302,
    "DRAMTMG8": 0x11031104, "DFITMG0": 0x07030002, "ODTCFG": 0x0600060C,
    "ODTMAP": 0x00000201, "PHYREG0A": 0x0A, "PHYREG0C": 0x07,
}
MAINLINE_333_KEPT = {
    "MSTR": 0x43041001, "INIT2": 0x00000100, "INIT5": 0x00090000,
    "RANKCTL": 0x000F012F, "ZQCTL0": 0x00800020, "ZQCTL1": 0x0, "DFILPCFG0": 0x07000101,
    "DFIUPD0": 0xC0400003, "SCHED": 0x00001F00, "PCTRL_0": 0x1, "PHYREG01": 0x0A, "PHYREG0B": 0x0,
}
NOC = [0x80120E12, 0x11020802, 0x2, 0x1111, 0x4C, 0x0, 0x7]

failures = 0


def check(what, ok):
    global failures
    if not ok:
        failures += 1
        print("FAIL", what)


def added_file(patch, name):
    m = re.search(r"\+\+\+ b/drivers/ram/rockchip/" + re.escape(name) + r"\n@@[^\n]*\n((?:\+[^\n]*\n)+)", patch)
    return "\n".join(line[1:] for line in m.group(1).splitlines())


patch = open(sys.argv[1]).read()
table = added_file(patch, "sdram-px30-ddr3-detect-666.inc")
regs = {name: int(val, 16) for val, name in re.findall(r"\{0x[0-9a-f]+, (0x[0-9a-f]+)\},\s*/\* (\w+) \*/", table)}
noc = [int(v, 16) for v in re.findall(r"\{(0x[0-9a-f]+)\},", table)] + [int(re.search(r"\},\n\s*(0x[0-9a-f]+)\n\s*\}", table).group(1), 16)]

check("ddr_freq 666", ".ddr_freq = 666," in table)
check("dramtype DDR3", ".dramtype = DDR3," in table)
for name, val in VENDOR_666.items():
    check("%s equals the vendor 666 read-out" % name, regs.get(name) == val)
for name, val in MAINLINE_333_KEPT.items():
    check("%s kept from the 333 table" % name, regs.get(name) == val)
check("NoC timings: the vendor's a0/b0/c0/devtodev/ddrmode/ddr4timing/agingx0", noc == NOC)
check("no unexpected registers", set(regs) == set(VENDOR_666) | set(MAINLINE_333_KEPT) | {"INIT0", "INIT1"})

dfi_mhz = 666 / 2
tck = 1000 / 666
init0 = regs["INIT0"]
pre_cke_us = (init0 & 0xFFF) * 1024 / dfi_mhz
post_cke_us = ((init0 >> 16) & 0x3FF) * 1024 / dfi_mhz
check("INIT0 pre_cke %.1f us >= 500 us" % pre_cke_us, pre_cke_us >= 500)
check("INIT0 pre_cke %.1f us <= 520 us" % pre_cke_us, pre_cke_us <= 520)
check("INIT0 post_cke %.2f us >= tXPR 270 ns" % post_cke_us, post_cke_us >= 0.27)
check("INIT0 skip_dram_init clear", init0 >> 30 == 0)
init1 = regs["INIT1"]
rstn_us = ((init1 >> 16) & 0x1FF) * 1024 / dfi_mhz
check("INIT1 dram_rstn %.1f us >= 200 us" % rstn_us, rstn_us >= 200)
check("INIT1 dram_rstn %.1f us <= 220 us" % rstn_us, rstn_us <= 220)
check("INIT1 sets only dram_rstn", init1 & ~0x01FF0000 == 0)
zqinit_nck = ((regs["INIT5"] >> 16) & 0xFF) * 32 * 2
check("INIT5 dev_zqinit %d nCK >= 512 nCK and 640 ns" % zqinit_nck, zqinit_nck >= max(512, math.ceil(640 / tck)))

mr0 = regs["INIT3"] >> 16
mr1 = regs["INIT3"] & 0xFFFF
mr2 = regs["INIT4"] >> 16
cl = {0b0010: 5, 0b0100: 6, 0b0110: 7, 0b1000: 8, 0b1010: 9, 0b1100: 10, 0b1110: 11}[((mr0 >> 3) & 0xE) | ((mr0 >> 2) & 1)]
wr = {1: 5, 2: 6, 3: 7, 4: 8, 5: 10, 6: 12}[(mr0 >> 9) & 7]
cwl = ((mr2 >> 3) & 7) + 5
check("MR0 CL %d == PHY CL %d" % (cl, regs["PHYREG0A"]), cl == regs["PHYREG0A"])
check("MR2 CWL %d == PHY CWL %d" % (cwl, regs["PHYREG0C"]), cwl == regs["PHYREG0C"])
check("CL 10 meets tAA 13.125 ns", cl * tck >= 13.125)
check("WR %d meets tWR 15 ns" % wr, wr * tck >= 15 - 1e-9)
check("CWL 7 for DDR3-1333", cwl == 7)
check("MR1 RTT_NOM 120 ohm, 40 ohm drive", mr1 == 0x0040)
check("ODTCFG rd_odt_delay == CL - CWL", ((regs["ODTCFG"] >> 2) & 0x1F) == cl - cwl)

rfsh = regs["RFSHTMG"]
trefi_us = ((rfsh >> 16) & 0xFFF) * 32 * 2 * tck / 1000
trfc_ns = (rfsh & 0x3FF) * 2 * tck
check("tREFI %.3f us <= 7.8 us" % trefi_us, trefi_us <= 7.8)
check("tRFC %.1f ns >= 260 ns (4 Gb die)" % trfc_ns, trfc_ns >= 260)


def ge(name, field, ns, nck=0):
    need = max(math.ceil(ns / tck - 1e-9), nck)
    check("%s %d nCK >= %d nCK (2 x field, 1 nCK rounding allowed)" % (name, 2 * field, need), 2 * field >= need - 1)


t0, t1, t4 = regs["DRAMTMG0"], regs["DRAMTMG1"], regs["DRAMTMG4"]
ge("tRAS", t0 & 0x3F, 36)
ge("tFAW", (t0 >> 16) & 0x3F, 45)
ge("tRC", t1 & 0x7F, 49.5)
ge("tRP", t4 & 0x1F, 13.125)
ge("tRRD", (t4 >> 8) & 0xF, 6, 4)
ge("tRCD", (t4 >> 24) & 0x1F, 13.125)

kernel = open(sys.argv[2]).read()
vals = [int(v, 16) for v in re.findall(r"0x[0-9a-f]+", kernel[kernel.index("px30_timing[] = {"):kernel.index("};", kernel.index("px30_timing[] = {"))])]
check("kernel 0005 timing table has 165 entries", len(vals) == 165)
check("kernel 0005 table ends with available = 1", vals[-1] == 1)
skew = [int(v, 16) for v in re.findall(r"0x[0-9a-f]+", added_file(patch, "sdram-px30-ddr3-666-skew.inc"))]
check("de-skew has 103 values", len(skew) == 103)
check("de-skew equals the vendor table of kernel patch 0005", skew == vals[61:164])

print("check-dram-666: %d failures" % failures)
sys.exit(failures != 0)
