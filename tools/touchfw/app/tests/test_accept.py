import struct
import unittest

import support
import accept

ZEROING = (0x2100, 0x4804, 0xC00E, 0xC006, 0x2702, 0xC006, 0x3F01, 0xD1FC, 0x4770, 0xBF00)
STRAIGHT_BASE = accept.FLAGS_RAM - 12


def disassemble(halfwords, literal):
    from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
    image = struct.pack(f"<{len(halfwords)}HI", *halfwords, literal)
    cs = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    cs.detail = True
    return image, {ins.address: ins for ins in cs.disasm(image[:2 * len(halfwords)], 0)}


class StaticScan(unittest.TestCase):
    def setUp(self):
        self.image, self.insns = disassemble(ZEROING, STRAIGHT_BASE)
        self.states = accept.propagate(self.insns, 0, self.image)

    def access(self, address):
        return accept.memory_access(self.insns[address], self.states[address])

    def test_stmia_is_a_store_of_every_listed_register(self):
        self.assertEqual(self.insns[4].mnemonic, "stm")
        self.assertEqual(self.access(4), ("store", STRAIGHT_BASE, 12))

    def test_stmia_writeback_moves_the_base(self):
        self.assertEqual(self.access(6), ("store", accept.FLAGS_RAM, 8))
        self.assertEqual(self.states[8]["r0"], accept.FLAGS_RAM + 8)

    def test_stmia_in_a_loop_is_an_unresolved_pointer_store(self):
        self.assertEqual(self.access(10), ("store", None, 0))

    def test_plain_load_and_store_unchanged(self):
        _, insns = disassemble((0x6801, 0x6001), 0)
        state = {"r0": accept.FLAGS_RAM}
        self.assertEqual(accept.memory_access(insns[0], state), ("load", accept.FLAGS_RAM, 4))
        self.assertEqual(accept.memory_access(insns[2], state), ("store", accept.FLAGS_RAM, 4))


if __name__ == "__main__":
    unittest.main()
