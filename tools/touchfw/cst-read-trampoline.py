import struct, sys

VENDOR = sys.argv[1]
OUT = sys.argv[2]

HOOK = 0x0e6c          # I2C handler "else" branch: str r7,[r0,#0x38]; b 0xe84
TRAMP = 0x1980         # free zero padding in the vendor image
POOL = TRAMP + 0x1c    # 0x199c

d = bytearray(open(VENDOR, "rb").read())
assert len(d) == 7680

# sanity: hook site is the expected 4 bytes (str r7,[r0,#0x38]; b 0xe84)
assert d[HOOK:HOOK + 4] == bytes.fromhex("876309e0"), d[HOOK:HOOK + 4].hex()
# sanity: trampoline area is zero
assert all(b == 0 for b in d[TRAMP:TRAMP + 0x24]), "tramp area not zero"

def h16(v):
    return struct.pack("<H", v)

# --- trampoline (stateless window): reg in [0xC000,0xC3FF] -> base=(reg-0xC000)<<6, index=0
# r6=reg, r2=0x20000ab0 ([+0x3c]=base var), r0=0x200009f0 ([+0x38]=index var), r7=0xffff
tramp = b"".join(h16(x) for x in [
    0x2303,  # movs r3,#3
    0x039b,  # lsls r3,r3,#14        ; r3 = 0xC000
    0x1af3,  # subs r3,r6,r3         ; r3 = reg - 0xC000 (page)
    0x0a99,  # lsrs r1,r3,#10        ; r1 = page>>10 (0 iff page<0x400)
    0xd105,  # bne  .default (0x1996)
    0x019b,  # lsls r3,r3,#6         ; base = page<<6
    0x63d3,  # str  r3,[r2,#0x3c]    ; base var = base
    0x2300,  # movs r3,#0
    0x6383,  # str  r3,[r0,#0x38]    ; index = 0
    0x4b02,  # ldr  r3,[pc,#8]       ; r3 = 0xe85
    0x4718,  # bx   r3               ; -> 0xe84
    0x6387,  # .default: str r7,[r0,#0x38]  ; index = sentinel (original else)
    0x4b00,  # ldr  r3,[pc,#0]       ; r3 = 0xe85
    0x4718,  # bx   r3               ; -> 0xe84
]) + struct.pack("<I", 0x00000e85)   # .pool @ 0x199c : return addr 0xe84 | thumb
assert len(tramp) == 0x20, len(tramp)
assert POOL - TRAMP == len(tramp) - 4

d[TRAMP:TRAMP + len(tramp)] = tramp

# --- BL hook at 0xe6c -> TRAMP
def bl(pc, target):
    off = target - (pc + 4)
    S = (off >> 24) & 1
    i1 = (off >> 23) & 1
    i2 = (off >> 22) & 1
    imm10 = (off >> 12) & 0x3ff
    imm11 = (off >> 1) & 0x7ff
    j1 = (~(i1 ^ S)) & 1
    j2 = (~(i2 ^ S)) & 1
    hw1 = 0xf000 | (S << 10) | imm10
    hw2 = 0xd000 | (j1 << 13) | (j2 << 11) | imm11
    return h16(hw1) + h16(hw2)

d[HOOK:HOOK + 4] = bl(HOOK, TRAMP)

# --- recompute checksum
sum_ = (0x55 + sum(struct.unpack("<1919I", bytes(d[:0x1dfc])))) & 0xffffffff
d[0x1dfc:0x1e00] = struct.pack("<I", sum_)

open(OUT, "wb").write(d)

vendor = open(VENDOR, "rb").read()
print("new checksum: 0x%08x" % sum_)
print("changed byte ranges vs vendor:")
i = 0
while i < len(d):
    if d[i] != vendor[i]:
        j = i
        while j < len(d) and d[j] != vendor[j]:
            j += 1
        print("  0x%04x..0x%04x  new=%s old=%s" % (i, j, bytes(d[i:j]).hex(), vendor[i:j].hex()))
        i = j
    else:
        i += 1
