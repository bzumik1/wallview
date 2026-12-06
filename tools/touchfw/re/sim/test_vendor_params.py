import struct
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "sim"))

from system import IMAGES, boot_residue_spec, load_vendor_params

CFG = 0x1604
TX_POINTERS = 0x16CC
RX_POINTERS = 0x172C
CHANNEL_POINTERS = 0x1754


def derive(flash):
    cfg = flash[CFG:CFG + 0xC8]
    rows, columns = cfg[0x06], cfg[0x04]
    word = lambda base, i: struct.unpack_from("<I", flash, base + 4 * i)[0]
    return {
        "tx": [[word(TX_POINTERS, i), cfg[0x32 + i]] for i in range(rows)],
        "rx": [[word(RX_POINTERS, i), cfg[0x4A + i]] for i in range(columns)],
        "channels": [word(CHANNEL_POINTERS, i) for i in range(columns)],
        "int_bit": cfg[0x26],
        "i2c_address": cfg[0x96],
    }


class VendorParams(unittest.TestCase):
    def test_parameters_match_the_local_images(self):
        wiring = load_vendor_params()["wiring"]
        for name, path in IMAGES.items():
            with self.subTest(image=name):
                if not Path(path).is_file():
                    self.skipTest(f"{path} missing (local images only)")
                self.assertEqual(derive(Path(path).read_bytes()), wiring)

    def test_boot_residue_is_the_trailer_checksum_word(self):
        residue = load_vendor_params()["boot_residue"]
        flash_at, length = int(residue["flash"], 16), residue["length"]
        self.assertEqual((int(residue["ram"], 16), flash_at, length), (0x20000010, 0x1DFC, 4))
        self.assertEqual(boot_residue_spec("checksum"), ((0x20000010, 0x1DFC, 4),))
        for name, checksum in (("vendor", 0x99630E41), ("S", 0x42098F28)):
            with self.subTest(image=name):
                path = Path(IMAGES[name])
                if not path.is_file():
                    self.skipTest(f"{path} missing (local images only)")
                self.assertEqual(struct.unpack_from("<I", path.read_bytes(), flash_at)[0], checksum)


if __name__ == "__main__":
    unittest.main()
