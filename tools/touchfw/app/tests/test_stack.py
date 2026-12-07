import unittest

import support
import isa
import rom
import stack

CALLBACKS = (rom.SLOT_DIV, rom.SLOT_MOD, rom.SLOT_EDGE, rom.SLOT_ROW, rom.SLOT_AFE, rom.DETECT_HOOK)
FUNCS = {name: (0x100 + 4 * k, 4) for k, name in enumerate(
    ("reset", "loop", "leaf", "tick", "i2c", "spin", "fault", "div") + CALLBACKS)}


def analyse(calls, frames=None, handlers=None):
    sizes = {"reset": 8, "loop": 16, "leaf": 40, "tick": 8, "i2c": 24, "spin": 0, "fault": 0, "div": 12,
             **{name: 0 for name in CALLBACKS}}
    sizes.update(frames or {})
    return stack.analyse(sizes, FUNCS, calls, handlers or {"reset": "reset", "IRQ1": "tick", "IRQ4": "i2c",
                                                           "IRQ3": "spin", "HardFault": "fault"})


class Stack(unittest.TestCase):
    def test_peak_nests_priority_levels(self):
        result = analyse([("reset", "loop"), ("loop", "leaf"), ("i2c", "rom_d1xx_dispatch")])
        scan, outside = result.phases
        exception = stack.EXCEPTION_FRAME + stack.REALIGN
        irq4 = exception + 24 + rom.IRQ4_DISPATCH
        self.assertEqual(outside.main, (64, ("reset", "loop", "leaf")))
        self.assertEqual([p for p, _ in scan.levels], [0x80, 0x40, 0x00])
        self.assertEqual([p for p, _ in outside.levels], [0x40, 0x00])
        self.assertEqual(scan.total, 64 + exception + irq4 + exception + 8)
        self.assertEqual(outside.total, 64 + irq4 + exception + 8)
        self.assertEqual(result.peak, scan.total)
        self.assertEqual(result.hardfault[0], exception)
        self.assertTrue(result.ok)

    def test_irq3_counts_only_over_scan_entries(self):
        calls = [("reset", "loop"), ("loop", "rom_detect"), ("loop", "rom_noise_listen"), ("spin", "leaf")]
        result = analyse(calls)
        scan, outside = result.phases
        detect = rom.BY_SYMBOL["rom_detect"].stack
        listen = rom.BY_SYMBOL["rom_noise_listen"]
        self.assertTrue(listen.scan)
        self.assertFalse(rom.BY_SYMBOL["rom_detect"].scan)
        exception = stack.EXCEPTION_FRAME + stack.REALIGN
        self.assertEqual(outside.main[0], 8 + 16 + detect)
        self.assertEqual(scan.main[0], 8 + 16 + listen.stack)
        self.assertEqual(scan.levels[0][1][0], exception + 40)
        self.assertEqual(result.peak, max(scan.total, outside.total))

    def test_detect_hook_edge(self):
        sizes = {"reset": 8, **{name: 0 for name in CALLBACKS}, rom.DETECT_HOOK: 50}
        result = stack.analyse(sizes, FUNCS, [("reset", "rom_detect")], {"reset": "reset"})
        self.assertEqual(result.phases[1].main[0], 8 + rom.BY_SYMBOL["rom_detect"].stack + 50)

    def test_rom_callbacks_count(self):
        entry = rom.BY_SYMBOL["rom_main_scan"]
        self.assertIn(rom.SLOT_ROW, entry.callbacks)
        result = analyse([("reset", "rom_main_scan")], handlers={"reset": "reset"})
        self.assertEqual(result.peak, 8 + entry.stack)
        sizes = {"reset": 8, **{name: 0 for name in CALLBACKS}, "cb_row": 100}
        with_callback = stack.analyse(sizes, FUNCS, [("reset", "rom_main_scan")], {"reset": "reset"})
        self.assertEqual(with_callback.peak, 8 + entry.stack + 100)
        self.assertEqual(with_callback.rom_used, ["rom_main_scan"])

    def test_unresolved_callback_is_an_error(self):
        for missing in (rom.DETECT_HOOK, rom.SLOT_EDGE):
            functions = {k: v for k, v in FUNCS.items() if k != missing}
            with self.assertRaisesRegex(stack.StackError, f"rom_detect: callback or hook {missing} "):
                stack.analyse({"reset": 8}, functions, [("reset", "rom_detect")], {"reset": "reset"})
        functions = {k: v for k, v in FUNCS.items() if k != rom.SLOT_EDGE}
        result = stack.analyse({"reset": 8}, functions, [("reset", "rom_noise_listen")], {"reset": "reset"})
        self.assertEqual(result.peak, 8 + rom.BY_SYMBOL["rom_noise_listen"].stack)

    def test_budget(self):
        result = analyse([("reset", "leaf")], frames={"leaf": 1000})
        self.assertFalse(result.ok)

    def test_errors(self):
        with self.assertRaisesRegex(stack.StackError, "recursion"):
            analyse([("reset", "loop"), ("loop", "reset")])
        with self.assertRaisesRegex(stack.StackError, "neither our code"):
            analyse([("reset", "memcpy")])
        with self.assertRaisesRegex(stack.StackError, "attributed"):
            analyse([(None, "leaf")])
        with self.assertRaisesRegex(stack.StackError, "only static"):
            stack.parse_su("app.c:3:6:f\t16\tdynamic\n")

    def test_parse_su(self):
        self.assertEqual(stack.parse_su("src/app.c:12:6:frame_loop\t24\tstatic\n\n"), {"frame_loop": 24})


class Isa(unittest.TestCase):
    def test_judge(self):
        self.assertIsNone(isa.judge(2, "adds", "r0, #1"))
        self.assertIsNone(isa.judge(4, "bl", "#0x100"))
        self.assertIn("IT", isa.judge(2, "ite", "eq"))
        for block in ("it", "itt", "ittte", "iteee", "itete"):
            self.assertIn("IT", isa.judge(2, block, "eq"), block)
        self.assertIsNone(isa.judge(2, "bx", "lr"))
        self.assertIsNotNone(isa.judge(2, "bx", "r3"))
        self.assertIsNotNone(isa.judge(2, "cbz", "r0, #4"))
        self.assertIsNotNone(isa.judge(2, "cpsid", "i"))
        self.assertIn("PRIMASK", isa.judge(4, "msr", "primask, r0"))
        for target in ("msp", "psp", "control", "basepri"):
            self.assertIn("special register", isa.judge(4, "msr", f"{target}, r0"), target)
        self.assertIsNone(isa.judge(4, "mrs", "r0, primask"))
        for mnemonic, size in (("udf", 2), ("udf.w", 4)):
            self.assertIn("trap", isa.judge(size, mnemonic, "#0"), mnemonic)
        for mnemonic, op_str in (("pop", "{r4, r5, pc}"), ("pop", "{r7, pc}"), ("ldr", "r0, [pc, #0x1c]"),
                                 ("add", "r0, pc"), ("adr", "r0, #8"), ("mov", "r0, lr")):
            self.assertIsNone(isa.judge(2, mnemonic, op_str), (mnemonic, op_str))
        for mnemonic, op_str in (("mov", "pc, r0"), ("add", "pc, r3"), ("ldr", "pc, [sp, #4]"),
                                 ("ldm", "r0!, {r1, pc}"), ("sub", "pc, #4")):
            self.assertIn("write to pc", isa.judge(2, mnemonic, op_str), (mnemonic, op_str))
        self.assertIn("32-bit", isa.judge(4, "add.w", "r0, r1, r2"))


if __name__ == "__main__":
    unittest.main()
