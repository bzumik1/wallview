import random
import sys
from pathlib import Path

SIZE = 7680
TRAILER = 0x1DE4
CHECKSUM = 0x1DFC
IDENTITY = bytes.fromhex("0d000800e001e001dc5fcaca02030000014ba80000000003")
IMAGES = {
    "vendor": 0x99630E41,
    "candidate": 0x11111111,
    "second": 0x22222222,
    "patched": 0x42098F28,
}


def image(seed: int, checksum: int) -> bytes:
    body = bytearray(random.Random(seed).randbytes(TRAILER)) + IDENTITY
    body[:4] = bytes(4)
    total = 0x55 + sum(
        int.from_bytes(body[i : i + 4], "little") for i in range(0, CHECKSUM, 4)
    )
    body[:4] = ((checksum - total) & 0xFFFFFFFF).to_bytes(4, "little")
    return bytes(body) + checksum.to_bytes(4, "little")


target = Path(sys.argv[1])
for number, (name, checksum) in enumerate(IMAGES.items()):
    data = image(number, checksum)
    assert len(data) == SIZE
    (target / f"{name}.img").write_bytes(data)
