#!/usr/bin/env python3
import struct
import sys

USAGE = "usage: mkpatch-snap.py <P image> <new output image> <directory of cstimg.py> [cfg01=<12..127>]"
P_CHECKSUM = 0xA7071E41
HOOK = 0x126A
HOOK_OLD = bytes.fromhex("0e27 0e88")
TRAMPOLINE = 0x1980
PADDING = (0x1970, 0x1DD4)
CODE = struct.pack(
    "<18H",
    0x880E, 0x884F, 0x433E, 0x0976, 0xD109, 0x89C6, 0x8A07, 0x19F7, 0x42A7,
    0xD304, 0x0BFF, 0xD102, 0x800E, 0x8A06, 0x804E, 0x270E, 0x880E, 0x4770,
)


def bl(source, target):
    offset = target - (source + 4)
    assert offset % 2 == 0 and -(1 << 22) <= offset < (1 << 22)
    return struct.pack("<HH", 0xF000 | ((offset >> 12) & 0x7FF), 0xF800 | ((offset >> 1) & 0x7FF))


def main():
    if len(sys.argv) < 4:
        sys.exit(USAGE)
    source, output, library = sys.argv[1:4]
    sys.path.insert(0, library)
    import cstimg

    image = bytearray(cstimg.load(source))
    if struct.unpack_from("<I", image, 0x1DFC)[0] != P_CHECKSUM:
        sys.exit(f"{source}: not the P image (checksum 0x{P_CHECKSUM:08x})")
    assert bytes(image[HOOK:HOOK + 4]) == HOOK_OLD, image[HOOK:HOOK + 4].hex()
    assert not any(image[PADDING[0]:PADDING[1]]), "padding is not empty"
    image[HOOK:HOOK + 4] = bl(HOOK, TRAMPOLINE)
    image[TRAMPOLINE:TRAMPOLINE + len(CODE)] = CODE
    for argument in sys.argv[4:]:
        name, _, value = argument.partition("=")
        if name != "cfg01" or not value.isdigit() or not 12 <= int(value) <= 127:
            sys.exit(USAGE)
        image[0x1605] = int(value)
    struct.pack_into("<I", image, 0x1DFC, cstimg.checksum(image))
    with open(output, "xb") as file:
        file.write(image)
    print("checksum 0x%08x" % cstimg.checksum(image))


if __name__ == "__main__":
    main()
