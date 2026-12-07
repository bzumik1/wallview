import struct
import unittest

from support import compile_snippet, needs_clang
import link

VECTORS = """
void reset_handler(void);
__attribute__((section(".vectors"), used)) void (*const vectors[21])(void) = {
    (void (*)(void))0x20000370, reset_handler,
};
"""


def section(name, size, align=4, flags=link.SHF_ALLOC, kind=link.SHT_PROGBITS):
    return {"name": name, "type": kind, "flags": flags, "offset": 0, "size": size, "link": 0, "info": 0,
            "align": align}


class ThumbCall(unittest.TestCase):
    def test_round_trip(self):
        for offset in (0, 2, -2, 0x7FE, -0x800, 0x400000, -0x400000, link.BL_MAX, link.BL_MIN):
            image = bytearray(struct.pack("<HH", *link.encode_thumb_call(offset)))
            self.assertEqual(link.thumb_call_addend(image, 0), offset)

    def test_known_encoding(self):
        self.assertEqual(link.encode_thumb_call(-4), (0xF7FF, 0xFFFE))
        self.assertEqual(link.encode_thumb_call(0), (0xF000, 0xF800))

    def test_range_and_alignment(self):
        for offset in (link.BL_MAX + 2, link.BL_MIN - 2, 3):
            with self.assertRaises(link.LinkError):
                link.encode_thumb_call(offset)

    def test_relocate_call_and_abs32(self):
        image = bytearray(16)
        struct.pack_into("<HH", image, 4, *link.encode_thumb_call(-4))
        link.relocate(image, 4, link.R_ARM_THM_CALL, 0x101, "f")
        self.assertEqual(4 + 4 + link.thumb_call_addend(image, 4), 0x100)
        link.relocate(image, 8, link.R_ARM_ABS32, 0x55, "g")
        self.assertEqual(struct.unpack_from("<I", image, 8)[0], 0x55)

    def test_refusals(self):
        image = bytearray(8)
        with self.assertRaises(link.LinkError):
            link.relocate(image, 0, link.R_ARM_THM_JUMP24, 0x100, "f")
        with self.assertRaises(link.LinkError):
            link.relocate(image, 0, 99, 0x100, "f")
        with self.assertRaises(link.LinkError):
            link.relocate(image, 6, link.R_ARM_ABS32, 0, "f")


class Placement(unittest.TestCase):
    def test_largest_first_with_alignment(self):
        sections = [section("", 0, flags=0), section(".text.a", 6), section(".text.b", 10), section(".text.c", 2)]
        placements, _, free = link.place(sections, ((0x100, 0x120),), ())
        at = {p.name: p.address for p in placements}
        self.assertEqual(at, {".text.b": 0x100, ".text.a": 0x10C, ".text.c": 0x114})
        self.assertEqual(free, [(0x10A, 0x10C), (0x112, 0x114), (0x116, 0x120)])

    def test_second_region_and_overflow(self):
        sections = [section(".text.a", 0x18), section(".text.b", 0x18)]
        placements, _, _ = link.place(sections, ((0x100, 0x120), (0x200, 0x220)), ())
        self.assertEqual(sorted(p.address for p in placements), [0x100, 0x200])
        with self.assertRaises(link.LinkError):
            link.place(sections + [section(".text.c", 0x18)], ((0x100, 0x120), (0x200, 0x220)), ())

    def test_fixed_sections(self):
        placements, _, _ = link.place([section(".cfg", 0x34C)], required=())
        self.assertEqual(placements[0].address, 0x1604)
        with self.assertRaises(link.LinkError):
            link.place([section(".cfg", 0x34B)], required=())

    def test_fixed_sections_exactly_once(self):
        layout = [section(".vectors", 0x54), section(".cfg", 0x34C), section(".trailer", 0x28)]
        placements, _, _ = link.place(layout)
        self.assertEqual(sorted(p.name for p in placements), [".cfg", ".trailer", ".vectors"])
        for k, (name, _, _) in enumerate(link.FIXED):
            with self.assertRaisesRegex(link.LinkError, f"{name} placed 0 times"):
                link.place(layout[:k] + layout[k + 1:])
            with self.assertRaisesRegex(link.LinkError, f"{name} placed 2 times"):
                link.place(layout + [layout[k]])
            with self.assertRaisesRegex(link.LinkError, f"{name} placed 2 times"):
                link.place([layout[k], layout[k]], required=())

    def test_refused_and_dropped(self):
        for bad in (section(".data.x", 4), section(".bss.x", 4, kind=link.SHT_NOBITS), section(".weird", 4)):
            with self.assertRaises(link.LinkError, msg=bad["name"]):
                link.place([bad], required=())
        _, dropped, _ = link.place([section(".ARM.exidx.text.f", 8)], required=())
        self.assertEqual(dropped, [".ARM.exidx.text.f"])


class CallTargets(unittest.TestCase):
    SECTIONS = [section("", 0, flags=0), section(".text.f", 8), section(".rodata.t", 8)]

    def sym(self, kind, shndx, name="s"):
        return {"name": name, "type": kind, "shndx": shndx, "value": 0, "size": 0, "bind": 1}

    def check(self, kind, target, sym):
        return link.check_target(kind, target, sym, self.SECTIONS, {}, link.IMAGE_SIZE)

    def test_accepted(self):
        self.assertIsNone(self.check(link.R_ARM_THM_CALL, 0x101, self.sym(link.STT_FUNC, 1)))
        self.assertIsNone(self.check(link.R_ARM_THM_CALL, 0x8001, self.sym(0, link.SHN_UNDEF)))
        self.assertIsNone(self.check(link.R_ARM_ABS32, 0x100, self.sym(link.STT_OBJECT, 2)))

    def test_refusals(self):
        cases = {
            "not Thumb code": (0x100, self.sym(link.STT_FUNC, 1)),
            "not code in the image": (0x101, self.sym(link.STT_OBJECT, 2)),
            "not code in the image ": (link.IMAGE_SIZE + 1, self.sym(link.STT_FUNC, 1)),
        }
        for text, (target, sym) in cases.items():
            with self.assertRaisesRegex(link.LinkError, text.strip()):
                self.check(link.R_ARM_THM_CALL, target, sym)


@needs_clang
class LinkObject(unittest.TestCase):
    def link(self, source, absolute=None, extra=()):
        return link.link_object(compile_snippet(source, extra), absolute or {}, required=())

    def test_calls_vectors_and_absolute(self):
        linked = self.link(VECTORS + """
void rom_thing(void);
__attribute__((noinline)) void helper(void) { rom_thing(); }
void reset_handler(void) { for (;;) helper(); }
""", {"rom_thing": 0x8001})
        image = linked.image
        reset, _ = linked.functions["reset_handler"]
        helper, _ = linked.functions["helper"]
        self.assertEqual(struct.unpack_from("<2I", image, 0), (0x20000370, reset | 1))
        self.assertIn(("reset_handler", "helper"), linked.calls)
        self.assertIn(("helper", "rom_thing"), linked.calls)
        for caller, target in ((reset, helper), (helper, 0x8000)):
            sites = [a for a in range(caller, caller + 32, 2) if image[a + 1] & 0xF8 == 0xF0]
            self.assertTrue(any(a + 4 + link.thumb_call_addend(image, a) == target for a in sites))
        for start, end in link.CODE_REGIONS:
            self.assertTrue(any(start <= p.address < end for p in linked.placements) or start == 0x1950)

    def test_undefined_symbol(self):
        with self.assertRaisesRegex(link.LinkError, "undefined symbols: missing"):
            self.link("void missing(void); void f(void) { missing(); }")

    def test_data_bss_common(self):
        for source, extra in (("int x = 1; int f(void) { return x; }", ()),
                              ("int y; int f(void) { return y; }", ()),
                              ("int z; int f(void) { return z; }", ("-fcommon",))):
            with self.assertRaises(link.LinkError, msg=source):
                self.link(source, extra=extra)

    def test_call_into_rodata_is_refused(self):
        with self.assertRaisesRegex(link.LinkError, "not code in the image"):
            self.link("""
__asm__(".section .rodata.blob,\\"a\\"\\n.globl blob\\nblob: .word 0\\n.text\\n");
__attribute__((naked)) void f(void) { __asm__ volatile("bl blob\\n"); }
""")

    def test_rodata_is_placed(self):
        linked = self.link("""
const unsigned char table[5] = {1, 2, 3, 4, 5};
unsigned char f(unsigned i) { return table[i]; }
""")
        address = linked.symbols["table"]
        self.assertEqual(bytes(linked.image[address:address + 5]), bytes([1, 2, 3, 4, 5]))


if __name__ == "__main__":
    unittest.main()
