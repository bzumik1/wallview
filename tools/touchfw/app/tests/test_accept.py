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


def frames(events, irq4, thread_max=5, handler_max=4, cycle_ps=1, end=10 ** 6):
    regions = {r: {"max": m} for r, m in (("flash thread", thread_max), ("flash handler", handler_max), ("cb_row", 3))}
    return {"events": {kind: [t for t in times if t <= end] for kind, times in events.items()}, "events_all": events,
            "irq4": irq4, "regions": regions, "cycle_ps": cycle_ps, "end_ps": end}


class FramesGate(unittest.TestCase):
    def irq4_row(self, ours, vendor, ws=0.0):
        return accept.frames_rows(ours, vendor, ws)[f"exception {accept.IRQ4_EXCEPTION}"]

    def test_exc20_in_rom_or_wfi_on_both_sides_is_pointwise(self):
        vendor = frames({"exception 20": [100, 200]}, ["rom", "wfi"])
        ours = frames({"exception 20": [101, 200]}, ["rom", "wfi"])
        row = self.irq4_row(ours, vendor)
        self.assertEqual((row["late"], row["first_late"], row["flash"]["n"]), (1, 0, 0))

    def test_exc20_in_flash_code_on_either_side_is_held_to_the_cap(self):
        vendor = frames({"exception 20": [100, 200, 300]}, ["rom", "flash thread", "flash handler"])
        ours = frames({"exception 20": [104, 205, 303]}, ["flash thread", "rom", "flash handler"])
        row = self.irq4_row(ours, vendor)
        self.assertEqual(row["late"], 0)
        self.assertEqual(row["flash"], {"n": 3, "late": 3, "max_late": 5, "over_cap": 1})

    def test_exc20_cap_grows_by_the_flash_wait_states(self):
        vendor = frames({"exception 20": [100]}, ["flash thread"])
        ours = frames({"exception 20": [105]}, ["flash thread"])
        self.assertEqual(self.irq4_row(ours, vendor, 1.0)["flash"]["over_cap"], 0)
        self.assertEqual(self.irq4_row(ours, vendor, 0.0)["flash"]["over_cap"], 1)

    def test_events_before_the_first_vendor_frame_start_are_exempt_only_with_wait_states(self):
        vendor = frames({"frame_start": [50, 150], "exception 17": [10, 120]}, [])
        ours = frames({"frame_start": [50, 150], "exception 17": [12, 120]}, [])
        self.assertEqual(accept.frames_rows(ours, vendor, 0.5)["exception 17"]["late"], 0)
        self.assertEqual(accept.frames_rows(ours, vendor, 0.5)["exception 17"]["exempt"], 1)
        self.assertEqual(accept.frames_rows(ours, vendor, 0.0)["exception 17"]["late"], 1)

    def test_an_earlier_run_may_fit_events_the_vendor_has_only_after_the_end(self):
        vendor = frames({"exception 19": [100, 200, 300]}, [], end=250)
        ours = frames({"exception 19": [90, 190, 240, 290]}, [], end=250)
        row = accept.frames_rows(ours, vendor, 0.0)["exception 19"]
        self.assertEqual((row["count"], row["count_ok"], row["late"]), ([3, 2], True, 0))

    def test_an_event_beyond_the_vendor_extension_fails_the_count(self):
        vendor = frames({"exception 19": [100, 200]}, [], end=250)
        ours = frames({"exception 19": [90, 150, 190]}, [], end=250)
        self.assertFalse(accept.frames_rows(ours, vendor, 0.0)["exception 19"]["count_ok"])

    def test_fewer_events_than_the_vendor_inside_the_run_fails_the_count(self):
        vendor = frames({"exception 19": [100, 200]}, [], end=250)
        ours = frames({"exception 19": [100]}, [], end=250)
        self.assertFalse(accept.frames_rows(ours, vendor, 0.0)["exception 19"]["count_ok"])


if __name__ == "__main__":
    unittest.main()
