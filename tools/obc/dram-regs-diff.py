import sys

BLOCKS = ("pctl", "msch", "phy")
VOLATILE = {
    ("pctl", 0x004): "operating mode",
    ("pctl", 0x010): "last mode register command",
    ("pctl", 0x014): "last mode register value",
    ("pctl", 0x308): "queue state",
    ("pctl", 0x30C): "queue state",
    ("pctl", 0x310): "queue state",
    ("pctl", 0x3FC): "port state",
    ("phy", 0x3FC): "gate training status",
}
GATES = {("phy", 0x3EC + 4 * i) for i in range(4)}
GATE_TOLERANCE = 4
RANKCTL = ("pctl", 0x0F4)
EXPLAINED = {
    ("pctl", 0x0D0): (0x000200A6, 0x00020053, "INIT0: power-up delay recomputed for 666 MHz, used once before the first command"),
    ("pctl", 0x0D4): (0x00440000, 0x00020000, "INIT1: RESET# held 209 us for a power-up, used once before the first command"),
    ("pctl", 0x0F4): (0x000F012F, 0x0000012F, "RANKCTL: bits 19:16, written by mainline at every rate; the gaps in bits 11:0 are equal"),
}

DLL_STATUS = {
    ("phy", 0x3E4): (0x4, 0x5, 0x6),
    ("phy", 0x3E8): (0x60,),
}
STANDBY = ("grf", 0x534)
STANDBY_BITS = 0x3FFF

EXTRA_BLOCKS = ("cru", "ddrgrf", "grf")
EXTRA_BITS = {
    ("cru", 0x024): 0xFBFF,
    ("cru", 0x0A0): 0x0030,
    ("cru", 0x108): 0x0087,
}


def load(path, columns):
    table = {}
    for line in open(path):
        parts = line.split()
        if len(parts) != columns:
            sys.exit(f"{path}: bad line: {line.strip()}")
        key = (parts[0], int(parts[1], 16))
        if key in table:
            sys.exit(f"{path}: twice: {line.strip()}")
        table[key] = tuple(int(p, 16) for p in parts[2:])
    return table


def name(key):
    return f"{key[0]} 0x{key[1]:03x}"


def against_vendor(model, vendor):
    bad = 0
    equal = partial = explained = untouched = 0
    for key in sorted(set(model) | set(vendor)):
        if key[0] not in BLOCKS or key in VOLATILE or key in GATES:
            continue
        if key not in vendor:
            print(f"BAD  {name(key)}: programmed, not in the vendor dump")
            bad += 1
            continue
        theirs = vendor[key][0]
        if key not in model:
            untouched += 1
            continue
        ours, known = model[key]
        if not (ours ^ theirs) & known:
            equal += known == 0xFFFFFFFF
            partial += known != 0xFFFFFFFF
        elif key in EXPLAINED and (ours, theirs) == EXPLAINED[key][:2]:
            explained += 1
            print(f"explained  {name(key)}: 0x{ours:08X}, vendor 0x{theirs:08X}: {EXPLAINED[key][2]}")
        else:
            bad += 1
            print(f"BAD  {name(key)}: 0x{ours:08X} in bits 0x{known:08X}, vendor 0x{theirs:08X}")
    print(f"model against vendor: {equal} equal, {partial} equal in the bits the TPL sets, "
          f"{explained} explained, {untouched} not written by the TPL, {bad} bad")
    return bad


def against_open(model, vendor, opened, same_rate):
    bad = 0
    if set(opened) != set(vendor):
        print("BAD  the two dumps do not cover the same registers")
        return 1
    for key in sorted(opened):
        value, theirs = opened[key][0], vendor[key][0]
        if key in VOLATILE:
            continue
        if key in DLL_STATUS:
            if same_rate:
                expected = " or ".join(f"0x{v:X}" for v in DLL_STATUS[key])
                good = value in DLL_STATUS[key]
                bad += not good
                print(f"{'allowed' if good else 'BAD'}  {name(key)}: 0x{value:08X}, vendor 0x{theirs:08X}: "
                      f"DLL status, {expected} at 666 MHz")
            elif value != theirs:
                print(f"reported  {name(key)}: 0x{value:08X}, vendor 0x{theirs:08X}: DLL status, not counted at 333 MHz")
            continue
        if key in GATES:
            if same_rate and abs(value - theirs) > GATE_TOLERANCE:
                bad += 1
                print(f"BAD  {name(key)}: gate 0x{value:02X}, vendor 0x{theirs:02X}")
            continue
        if key in model:
            ours, known = model[key]
            if (ours ^ value) & known and not (key == RANKCTL and value == EXPLAINED[key][1]):
                bad += 1
                print(f"BAD  {name(key)}: 0x{value:08X} on the panel, the TPL writes 0x{ours:08X} in bits 0x{known:08X}")
            untouched = known ^ 0xFFFFFFFF
        else:
            untouched = 0xFFFFFFFF
        if (value ^ theirs) & untouched:
            bad += 1
            print(f"BAD  {name(key)}: 0x{value:08X} in bits 0x{untouched:08X} the TPL leaves alone, vendor 0x{theirs:08X}")
    print(f"open dump: {len(opened)} registers, {bad} bad")
    return bad


def against_open_extra(model, vendor, opened):
    if STANDBY not in opened or set(opened) != set(vendor) or any(k[0] not in EXTRA_BLOCKS for k in opened):
        print("BAD  the two extra read-outs do not cover the same registers")
        return 1
    bad = 0
    for key in sorted(opened):
        value, theirs = opened[key][0], vendor[key][0]
        ours, known = model.get(key, (0, 0))
        written = ours >> 16 & known & 0xFFFF
        bits = EXTRA_BITS.get(key, 0xFFFF)
        if key == STANDBY:
            bits &= ~STANDBY_BITS
            standby = value & STANDBY_BITS
            verdict = "the vendor's BL31 sets them for DDR standby, 0 is allowed"
            if standby:
                bad += 1
                verdict = "only 0 is allowed"
            print(f"{'BAD' if standby else 'allowed'}  {name(key)}: 0x{standby:04X} in bits 0x{STANDBY_BITS:04X}, "
                  f"vendor 0x{theirs & STANDBY_BITS:04X}: {verdict}")
        if (ours ^ value) & written & bits:
            bad += 1
            print(f"BAD  {name(key)}: 0x{value & 0xFFFF:04X} on the panel, the TPL writes 0x{ours & 0xFFFF:04X} in bits 0x{written:04X}")
        if (value ^ theirs) & ~written & bits:
            bad += 1
            print(f"BAD  {name(key)}: 0x{value & 0xFFFF:04X} in bits 0x{~written & bits:04X} the TPL leaves alone, vendor 0x{theirs & 0xFFFF:04X}")
    print(f"extra read-out: {len(opened)} registers, {bad} bad")
    return bad


def main():
    if len(sys.argv) == 5 and sys.argv[3] == "extra":
        sys.exit(1 if against_open_extra(load(sys.argv[1], 4), load(sys.argv[2], 3), load(sys.argv[4], 3)) else 0)
    if len(sys.argv) not in (3, 5) or (len(sys.argv) == 5 and sys.argv[3] not in ("333", "666")):
        sys.exit(f"usage: {sys.argv[0]} MODEL VENDOR_DUMP [333|666 OPEN_DUMP]\n"
                 f"       {sys.argv[0]} MODEL VENDOR_EXTRA extra OPEN_EXTRA")
    model = load(sys.argv[1], 4)
    vendor = load(sys.argv[2], 3)
    if len(sys.argv) == 3:
        sys.exit(1 if against_vendor(model, vendor) else 0)
    sys.exit(1 if against_open(model, vendor, load(sys.argv[4], 3), sys.argv[3] == "666") else 0)


main()
