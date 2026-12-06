import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from cstimg import checksum

IMAGE_SIZE = 0x1E00
CHECKSUM_AT = 0x1DFC
TRAILER_AT = 0x1DD4
TRAILER = bytes.fromhex(
    "5b5a3535a5a5caca8877665544332211"
    "0d000800e001e001dc5fcaca02030000014ba800"
    "01000003")
BUILD_ID_AT = 0x1DC0
BUILD_ID_SIZE = 0x14
VECTOR_WORDS = 21
INITIAL_SP = 0x20000370
HANDLER_SLOTS = {1: "reset", 3: "HardFault", 16: "IRQ0", 17: "IRQ1", 18: "IRQ2", 19: "IRQ3", 20: "IRQ4"}


class PackError(Exception):
    pass


def pack(image):
    if len(image) != IMAGE_SIZE:
        raise PackError(f"image is {len(image)} bytes, the application area is exactly {IMAGE_SIZE}")
    out = bytearray(image)
    if any(out[CHECKSUM_AT:]):
        raise PackError("the checksum word must be zero before packing")
    struct.pack_into("<I", out, CHECKSUM_AT, checksum(out))
    return bytes(out)


def check_image(image, code_ranges, build_id=None):
    problems = []
    if len(image) != IMAGE_SIZE:
        return [f"size {len(image)} instead of {IMAGE_SIZE}"]
    if struct.unpack_from("<I", image, CHECKSUM_AT)[0] != checksum(image):
        problems.append("checksum word does not match")
    if image[TRAILER_AT:CHECKSUM_AT] != TRAILER:
        problems.append("0x1dd4-0x1dfb differs from the documented markers, identity rows and version")
    build_id_bytes = image[BUILD_ID_AT:BUILD_ID_AT + BUILD_ID_SIZE]
    if any(build_id_bytes) and build_id_bytes != build_id:
        problems.append("0x1dc0-0x1dd3 holds neither zeros nor the build id")
    problems += check_vectors(image, code_ranges)
    return problems


def check_vectors(image, code_ranges):
    words = struct.unpack_from(f"<{VECTOR_WORDS}I", image, 0)
    problems = []
    if words[0] != INITIAL_SP:
        problems.append(f"initial SP {words[0]:#x} instead of {INITIAL_SP:#x}")
    for slot, word in enumerate(words[1:], start=1):
        if slot not in HANDLER_SLOTS:
            if word:
                problems.append(f"vector word {slot} must be zero, is {word:#x}")
            continue
        if slot == 1 and not word:
            problems.append("reset vector is zero")
            continue
        if not word:
            continue
        if not word & 1:
            problems.append(f"{HANDLER_SLOTS[slot]} vector {word:#x} lacks the Thumb bit")
        if not any(start <= (word & ~1) < end for start, end in code_ranges):
            problems.append(f"{HANDLER_SLOTS[slot]} vector {word:#x} does not point into placed code")
    return problems
