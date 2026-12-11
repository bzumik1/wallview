import struct
import unittest

import support
import isa
import rom
import stack

CALLBACKS = (rom.SLOT_DIV, rom.SLOT_MOD, rom.SLOT_EDGE, rom.SLOT_ROW, rom.SLOT_AFE, rom.DETECT_HOOK)
PUSH_R4_LR, POP_R4_PC, BX_LR, SUB_SP_8, ADD_SP_8, BEQ_NEXT_BUT_ONE, MOV_SP_R0, NOP = (
    0xB510, 0xBD10, 0x4770, 0xB082, 0xB002, 0xD000, 0x4685, 0xBF00)
BL_FORWARD_0X100 = (0xF000, 0xF880)
PUSH_ALL, ADD_SP_36, PUSH_R1_R2, POP_R1_R2, PUSH_R0_R2, LDM_R7_R0 = (0xB5FF, 0xB009, 0xB406, 0xBC06, 0xB407, 0xCF01)
B_BACK_ONE = 0xE7FD
FUNCS = {name: (0x100 + 4 * k, 4) for k, name in enumerate(
    ("reset", "loop", "leaf", "tick", "i2c", "spin", "fault", "div", "mode_loop") + CALLBACKS)}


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


def thumb(*halfwords):
    return struct.pack(f"<{len(halfwords)}H", *halfwords)


def decode(*halfwords, code_end=None):
    image = thumb(*halfwords) + bytes(8)
    size = 2 * len(halfwords)
    return stack.decode_frame(image, "f", 0, size, [(0, size if code_end is None else code_end)])


class Frames(unittest.TestCase):
    def test_balanced_paths(self):
        self.assertEqual(decode(BX_LR), 0)
        self.assertEqual(decode(PUSH_R4_LR, SUB_SP_8, ADD_SP_8, POP_R4_PC), 16)
        self.assertEqual(decode(PUSH_R4_LR, BEQ_NEXT_BUT_ONE, NOP, POP_R4_PC), 8)

    def test_unbalanced_return(self):
        with self.assertRaisesRegex(stack.StackError, "8 bytes left"):
            decode(PUSH_R4_LR, SUB_SP_8, POP_R4_PC)
        with self.assertRaisesRegex(stack.StackError, "bytes left"):
            decode(PUSH_R4_LR, BX_LR)

    def test_paths_that_meet_with_different_depths(self):
        with self.assertRaisesRegex(stack.StackError, "reached with"):
            decode(PUSH_R4_LR, BEQ_NEXT_BUT_ONE, SUB_SP_8, NOP, B_BACK_ONE)

    def test_unknown_sp_write(self):
        with self.assertRaisesRegex(stack.StackError, "writes sp"):
            decode(MOV_SP_R0, BX_LR)

    def test_call_that_does_not_return(self):
        self.assertEqual(decode(PUSH_R4_LR, *BL_FORWARD_0X100), 8)
        self.assertEqual(decode(PUSH_R4_LR, *BL_FORWARD_0X100, NOP, 0xFFFF, 0xFFFF, code_end=8), 8)
        with self.assertRaisesRegex(stack.StackError, "outside the function"):
            decode(PUSH_R4_LR, BEQ_NEXT_BUT_ONE)

    def test_straight_push_excursion_is_transient(self):
        image = thumb(PUSH_R4_LR, PUSH_ALL, ADD_SP_36, *BL_FORWARD_0X100, POP_R4_PC) + bytes(8)
        self.assertEqual(stack.decode_depths(image, "f", 0, 10, [(0, 10)]), (8, 44))
        image = thumb(PUSH_R1_R2, NOP, POP_R1_R2, BX_LR) + bytes(8)
        self.assertEqual(stack.decode_depths(image, "f", 0, 8, [(0, 8)]), (0, 8))

    def test_push_excursion_with_a_branch_or_call_is_a_frame(self):
        image = thumb(PUSH_R1_R2, BEQ_NEXT_BUT_ONE, NOP, POP_R1_R2, BX_LR) + bytes(8)
        self.assertEqual(stack.decode_depths(image, "f", 0, 10, [(0, 10)]), (8, 8))
        image = thumb(PUSH_R4_LR, PUSH_R1_R2, *BL_FORWARD_0X100, POP_R1_R2, POP_R4_PC) + bytes(8)
        self.assertEqual(stack.decode_depths(image, "f", 0, 12, [(0, 12)]), (16, 16))

    def test_reset_handler_sets_sp_from_a_literal_or_an_ldm_table(self):
        image_pushes = (PUSH_ALL,) * 53 + (PUSH_R0_R2,)
        cs = stack.Cs(stack.CS_ARCH_ARM, stack.CS_MODE_THUMB | stack.CS_MODE_MCLASS)

        def start(first, top):
            code = thumb(*first, *image_pushes, *BL_FORWARD_0X100)
            literal = 4 * ((len(code) + 3) // 4)
            words = (literal + 4, top) if len(first) == 3 else (top,)
            image = code + bytes(literal - len(code)) + struct.pack(f"<{len(words)}I", *words)
            offset = (literal - 4) // 4
            image = struct.pack("<H", (0x4F if len(first) == 3 else 0x48) << 8 | offset) + image[2:]
            return stack.relocated_start(image, stack.RELOCATING, 0, len(code), cs), len(code) - 4

        self.assertEqual(*start((0, MOV_SP_R0), stack.RAM_TOP))
        self.assertEqual(*start((0, LDM_R7_R0, MOV_SP_R0), stack.RAM_TOP))
        with self.assertRaisesRegex(stack.StackError, "does not start with sp"):
            start((0, LDM_R7_R0, MOV_SP_R0), stack.RAM_TOP - 4)

    def test_excursion_must_be_declared(self):
        image = thumb(PUSH_R4_LR, PUSH_ALL, ADD_SP_36, POP_R4_PC)
        functions = {"f": (0, 8), "mode_loop": (0, 8)}
        self.assertEqual(stack.frame_problems(image, functions, {"f": 8}, [(0, 8)]),
                         ["f: straight-line push excursion to 44 bytes, 8 declared in TRANSIENT_FRAMES"])
        image = thumb(PUSH_ALL, ADD_SP_36, BX_LR)
        self.assertEqual(stack.frame_problems(image, {"mode_loop": (0, 6)}, {"mode_loop": 0}, [(0, 6)]), [])
        image = thumb(PUSH_R4_LR, PUSH_ALL, ADD_SP_36, POP_R4_PC)
        self.assertEqual(stack.frame_problems(image, {"mode_loop": (0, 8)}, {"mode_loop": 8}, [(0, 8)]), [])

    def test_declared_transient_is_the_depth_without_deeper_calls(self):
        with_transient = analyse([("reset", "mode_loop")], {"mode_loop": 8})
        self.assertEqual(with_transient.phases[1].main[0], 8 + 8 + stack.TRANSIENT_FRAMES["mode_loop"])
        deep = analyse([("reset", "mode_loop"), ("mode_loop", "leaf")], {"mode_loop": 8})
        self.assertEqual(deep.phases[1].main[0], 8 + 8 + 40)

    def test_table_against_the_code(self):
        image = thumb(PUSH_R4_LR, POP_R4_PC)
        functions = {"f": (0, 4), "g": (8, 2)}
        self.assertEqual(stack.frame_problems(image, functions, {"f": 8}, [(0, 4)]), [])
        self.assertEqual(stack.frame_problems(image, functions, {"f": 4}, [(0, 4)]),
                         ["f: frame 4 bytes in the stack table, 8 decoded from the code"])

    def test_naked_declarations_found(self):
        sources = ["__attribute__((naked)) void a(void)",
                   "__attribute__((naked, noinline)) static uint8_t *b(int x)",
                   "__attribute__ ((noinline, naked))\nstatic\nuint64_t\nc (void)",
                   "__attribute__((noinline)) void d(void)"]
        self.assertEqual([stack.NAKED.findall(s) for s in sources], [["a"], ["b"], ["c"], []])
        with self.assertRaisesRegex(stack.StackError, "without a declared frame: b"):
            stack.naked_frames({"b": 0}, sources[1:2])

    def test_a_function_written_in_its_own_asm_section_takes_its_frame_from_the_table(self):
        source = '__asm(".pushsection .text.irq3_afe, \\"ax\\", %progbits\\n");'
        self.assertEqual(stack.naked_frames({"a": 4}, [source]), {"a": 4, "irq3_afe": 0})
        with self.assertRaisesRegex(stack.StackError, "without a declared frame: unknown"):
            stack.naked_frames({}, [source.replace("irq3_afe", "unknown")])
        with self.assertRaisesRegex(stack.StackError, "written in asm"):
            stack.naked_frames({"irq3_afe": 8}, [source])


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
