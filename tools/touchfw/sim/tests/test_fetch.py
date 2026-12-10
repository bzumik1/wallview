import struct
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

from unicorn import arm_const

HERE = Path(__file__).resolve().parent
SIM = HERE.parent
sys.path.insert(0, str(SIM))
sys.path.insert(0, str(HERE))

import lockstep
import test_core
from chip import FLASH_SIZE, MS, RAM_BASE, ROM_BASE, ROM_SIZE, Chip, Config

STACK_TOP = 0x20000800
RAM = RAM_BASE + 0x100
HARDFAULT = -13
CORNERS = ((0, 0), (0, 1), (1, 0), (1, 1))
EQ, NE, CS, MI, VS = 0, 1, 2, 4, 6

ALU = 0x2400
SELF = 0xE7FE
UNDEFINED = 0xDE00
WFI = 0xBF30
CPSID_I = 0xB672
CMP_R0_0 = 0x2800
CMP_R0_1 = 0x2801
CMP_R0_R0 = 0x4280
CMP_R3_R5 = 0x42AB
CMP_R6_1 = 0x2E01
MOVS_R0_0 = 0x2000
SUBS_R0_1 = 0x3801
CMP_R5_R3 = 0x429D
CMN_R5_R3 = 0x42DD
SUBS_R5_1 = 0x3D01
ADD_R8_R3 = 0x4498
ADD_R9_R3, ADD_R10_R3, ADD_R11_R3, ADD_R12_R3 = 0x4499, 0x449A, 0x449B, 0x449C
ADD_LR_R3 = 0x449E
SUB_SP_4 = 0xB081
PUSH_LR = 0xB500
PUSH_R0 = 0xB401
POP_R0 = 0xBC01
POP_PC = 0xBD00
POP_R4_PC = 0xBD10
PUSH_R4_LR = 0xB510
BX_LR, BX_R2, BX_R3, BLX_R3, MOV_PC_R3, ADD_PC_R3 = 0x4770, 0x4710, 0x4718, 0x4798, 0x469F, 0x449F
LDR_R0_R1, LDR_R3_R1, LDR_R0_SP = 0x6808, 0x680B, 0x9800
LDRB_R0_R1, LDRH_R0_R1, LDRSB_R0_R1_R6, LDRSH_R0_R1_R6, LDM_R1_R3 = 0x7808, 0x8808, 0x5788, 0x5F88, 0xC908
STR_R0_R1, STRB_R0_R1, STRH_R0_R1, STM_R7_R0, STR_R0_SP = 0x6008, 0x7008, 0x8008, 0xC701, 0x9000
SUBS_R7_4 = 0x3F04


def b(at, target):
    return 0xE000 | (target - at - 4) >> 1 & 0x7FF


def b_cond(cond, at, target):
    return 0xD000 | cond << 8 | (target - at - 4) >> 1 & 0xFF


def bl(at, target):
    offset = target - at - 4
    return 0xF000 | offset >> 12 & 0x7FF, 0xF800 | offset >> 1 & 0x7FF


def ldr_literal(rd, at, literal):
    return 0x4800 | rd << 8 | (literal - ((at + 4) & ~3)) // 4


def make_chip(code, ws=1, model="word", refill=(0, 0), regs=(), ram=(), start=0xC0, vectors=(),
              priorities=(), take_point="instr", **config):
    flash, rom = bytearray(FLASH_SIZE), bytearray(ROM_SIZE)
    struct.pack_into("<II", flash, 0, STACK_TOP, start | 1)
    for irq, handler in vectors:
        struct.pack_into("<I", flash, 4 * (16 + irq), handler | 1)
    for at, halfwords in code.items():
        mem, offset = (rom, at - ROM_BASE) if at >= ROM_BASE else (flash, at)
        struct.pack_into(f"<{len(halfwords)}H", mem, offset, *halfwords)
    chip = Chip(bytes(flash), bytes(rom), Config(take_point=take_point, flash_fetch_ws=ws, flash_ws_model=model,
                                                 flash_refill_branch=refill[0], flash_refill_busy=refill[1], **config))
    for at, value in ram:
        chip.write_ram(at, struct.pack("<I", value))

    def started(event, t, data):
        if event == "app_start":
            for irq, priority in priorities:
                chip.irq_prio[irq] = priority
            for name, value in regs:
                chip.mu.reg_write(getattr(arm_const, f"UC_ARM_REG_{name.upper()}"), value)

    chip.listen(started)
    chip.enabled = sum(1 << irq for irq, _ in vectors if irq >= 0)
    return chip


def trace(code, n, pend=(), step=None, **options):
    chip = make_chip(code, **options)
    waiting = list(pend)
    steps = []

    def record(address):
        steps.append((address, chip.insn_t0, dict(chip.fetch_counts), chip.now()))
        for item in [item for item in waiting if item[0] == address]:
            waiting.remove(item)
            chip.pend_irq(item[1])
        if len(steps) > n:
            chip.stopped, chip.horizon = True, 0

    chip.insn_listeners.append(record)
    t0 = chip.halted_until
    end = t0 + 600 * chip.cycle_ps
    while chip.t < end and len(steps) <= n and not chip.stopped:
        chip.run(end if step is None else max(chip.t, t0) + step * chip.cycle_ps)
    if len(steps) <= n:
        raise AssertionError(f"only {len(steps)} instructions ran: {chip.findings}")
    return [(address, (t - t0) / chip.cycle_ps, counts, (mark - t0) / chip.cycle_ps)
            for address, t, counts, mark in steps[:n + 1]], chip


def stall_cycles(counts, ws, refill):
    return ws * (counts["fetches"] + counts["beats"] + counts["vectors"] + refill[0] * counts["branches"]
                 + refill[1] * counts["busy_branches"])


def stalls(code, n, ws=1, **options):
    waited, _ = trace(code, n, ws=ws, **options)
    free, _ = trace(code, n, ws=0, **options)
    if [s[0] for s in waited] != [s[0] for s in free]:
        raise AssertionError("the wait states changed the path")
    late = [w[1] - f[1] for w, f in zip(waited, free)]
    return [after - before for before, after in zip(late, late[1:])], [s[0] for s in waited[:n]]


class Snippet(unittest.TestCase):
    model = "word"

    def check(self, code, expected, path=None, **options):
        options.setdefault("model", self.model)
        for ws in (1, 2):
            cost, addresses = stalls(code, len(expected), ws=ws, **options)
            self.assertEqual(cost, [ws * c for c in expected], (ws, options))
            if path is not None:
                self.assertEqual([hex(a) for a in addresses], [hex(a) for a in path])


class WordFetch(Snippet):
    def test_an_aligned_pair_shares_one_word(self):
        self.check({0xC0: [ALU, ALU, SELF]}, [1, 0])
        self.check({0xC0: [ALU, ALU, ALU, ALU, SELF]}, [1, 0, 1, 0])

    def test_an_unaligned_start_pays_its_word_and_the_next(self):
        self.check({0xC2: [ALU, ALU, ALU, SELF]}, [1, 1, 0], start=0xC2)

    def test_a_literal_load_pays_its_word_and_one_beat(self):
        self.check({0xC0: [ldr_literal(0, 0xC0, 0xD0), ALU, ALU, ALU, SELF]}, [2, 0, 1, 0])
        self.check({0xC0: [ALU, ldr_literal(0, 0xC2, 0xD0), ALU, ALU, SELF]}, [1, 1, 1, 0])

    def test_bl_aligned_and_across_two_words(self):
        target = [ALU, ALU, ALU, SELF]
        self.check({0xC0: bl(0xC0, 0x100), 0x100: target}, [1, 1, 0, 1])
        self.check({0xC0: (ALU, *bl(0xC2, 0x100)), 0x100: target}, [1, 1, 1, 0, 1])
        self.check({0xC2: bl(0xC2, 0x100), 0x100: target}, [2, 1, 0, 1], start=0xC2)
        self.check({0xC0: (ALU, *bl(0xC2, 0x102)), 0x102: target}, [1, 1, 1, 1, 0])

    def test_the_word_after_a_spanning_instruction_is_already_fetched(self):
        self.check({0xC0: (ALU, 0xF3BF, 0x8F5F, ALU, ALU, SELF)}, [1, 1, 0, 1], path=[0xC0, 0xC2, 0xC6, 0xC8])

    def test_a_branch_to_an_unaligned_target_pays_two_words_for_two_instructions(self):
        self.check({0xC0: [b(0xC0, 0xCA)], 0xCA: [ALU, ALU, ALU, SELF]}, [1, 1, 1, 0], path=[0xC0, 0xCA, 0xCC, 0xCE])

    def test_a_branch_forgets_the_word_it_lands_in(self):
        self.check({0xC0: [b(0xC0, 0xC2), ALU, ALU, SELF]}, [1, 1, 1], path=[0xC0, 0xC2, 0xC4])
        self.check({0xC0: [ALU, b(0xC2, 0xC0)]}, [1, 0, 1, 0, 1], path=[0xC0, 0xC2, 0xC0, 0xC2, 0xC0])


class Refill(Snippet):
    def test_an_untaken_conditional_is_sequential_in_every_corner(self):
        for refill in CORNERS:
            self.check({0xC0: [CMP_R0_0, b_cond(NE, 0xC2, 0xD0), ALU, ALU, SELF]}, [1, 0, 1, 0], refill=refill)
            self.check({0xC2: [CMP_R0_0, b_cond(NE, 0xC4, 0xD0), ALU, ALU, SELF]}, [1, 1, 0, 1], refill=refill,
                       start=0xC2)

    def test_a_taken_conditional_pays_the_branch_refill(self):
        for branch, busy in CORNERS:
            self.check({0xC0: [CMP_R0_0, b_cond(EQ, 0xC2, 0xCA)], 0xCA: [ALU, ALU, SELF]}, [1, branch, 1, 1],
                       refill=(branch, busy), path=[0xC0, 0xC2, 0xCA, 0xCC])

    def test_a_taken_conditional_to_the_next_instruction_forgets_and_refills(self):
        for branch, busy in CORNERS:
            self.check({0xC2: [CMP_R0_0, b_cond(EQ, 0xC4, 0xC6), ALU, ALU, SELF]}, [1, 1 + branch, 1, 1],
                       refill=(branch, busy), start=0xC2, path=[0xC2, 0xC4, 0xC6, 0xC8])

    def test_each_plain_branch_pays_the_branch_refill(self):
        bodies = [[b(0xC0, 0x100)], bl(0xC0, 0x100), [BX_LR], [BX_R3], [BLX_R3], [MOV_PC_R3], [ADD_PC_R3]]
        for branch, busy in CORNERS:
            for body in bodies:
                r3 = 0x100 - 0xC4 if body == [ADD_PC_R3] else 0x101
                self.check({0xC0: body, 0x100: [ALU, SELF]}, [1 + branch, 1], refill=(branch, busy),
                           regs=(("r3", r3), ("lr", 0x101)), path=[0xC0, 0x100])

    def test_an_indirect_branch_right_after_a_load_pays_the_busy_refill(self):
        loads = (LDR_R3_R1, LDR_R0_R1, LDRB_R0_R1, LDRH_R0_R1, LDRSB_R0_R1_R6, LDRSH_R0_R1_R6, LDM_R1_R3, POP_R0)
        options = dict(regs=(("r1", RAM), ("r3", 0x101), ("r6", 0), ("lr", 0x101)), ram=((RAM, 0x101),),
                       path=[0xC0, 0xC2, 0x100])
        for branch, busy in CORNERS:
            for load in loads:
                self.check({0xC0: [load, BX_LR], 0x100: [ALU, SELF]}, [1, busy, 1], refill=(branch, busy), **options)
            for jump in (BX_LR, BX_R3, BLX_R3, MOV_PC_R3):
                for step in (None, 1):
                    self.check({0xC0: [LDR_R3_R1, jump], 0x100: [ALU, SELF]}, [1, busy, 1], refill=(branch, busy),
                               step=step, **options)
            self.check({0xC0: [LDR_R3_R1, ADD_PC_R3], 0x100: [ALU, SELF]}, [1, busy, 1], refill=(branch, busy),
                       regs=(("r1", RAM),), ram=((RAM, 0x100 - 0xC6),), path=[0xC0, 0xC2, 0x100])

    def test_other_branches_near_a_load_pay_the_branch_refill(self):
        options = dict(regs=(("r1", RAM), ("r3", 0x101)), ram=((RAM, 0x101),))
        for branch, busy in CORNERS:
            options["refill"] = (branch, busy)
            self.check({0xC0: [LDR_R0_R1, ALU, BX_R3], 0x100: [ALU, SELF]}, [1, 0, 1 + branch, 1], **options)
            self.check({0xC0: [STR_R0_R1, BX_R3], 0x100: [ALU, SELF]}, [1, branch, 1], **options)
            self.check({0xC0: [LDR_R0_R1, b(0xC2, 0x100)], 0x100: [ALU, SELF]}, [1, branch, 1], **options)
            self.check({0xC0: (LDR_R0_R1, ALU, *bl(0xC4, 0x100)), 0x100: [BX_R3]}, [1, 0, 1 + branch, 1 + branch],
                       **options)
            self.check({0xC0: [LDR_R0_R1, b(0xC2, 0x100)], 0x100: [BX_R3]}, [1, branch, 1 + branch], **options)
            self.check({0xC0: [CMP_R0_0, LDR_R0_R1, b_cond(EQ, 0xC4, 0x100)], 0x100: [ALU, SELF]},
                       [1, 0, 1 + branch, 1], **options)

    def test_pop_pc_pays_the_busy_refill_also_to_an_unaligned_return(self):
        for branch, busy in CORNERS:
            for push, pop in ((PUSH_LR, POP_PC), (PUSH_R4_LR, POP_R4_PC)):
                handler = {0x100: [push, pop]}
                self.check({0xC0: (*bl(0xC0, 0x100), ALU, ALU, SELF), **handler}, [1 + branch, 1, busy, 1, 0],
                           refill=(branch, busy), path=[0xC0, 0x100, 0x102, 0xC4, 0xC6])
                self.check({0xC0: (ALU, *bl(0xC2, 0x100), ALU, ALU, SELF), **handler}, [1, 1 + branch, 1, busy, 1, 1],
                           refill=(branch, busy), path=[0xC0, 0xC2, 0x100, 0x102, 0xC6, 0xC8])

    def test_rom_code_pays_only_its_flash_beats(self):
        regs = (("r1", 0x200), ("r2", ROM_BASE | 1), ("r3", 0xCA | 1))
        rom = [ALU, LDR_R0_R1, ALU, b(ROM_BASE + 6, ROM_BASE + 10), ALU, LDR_R0_R1, BX_R3]
        for branch, busy in CORNERS:
            self.check({0xC0: [BX_R2], ROM_BASE: rom, 0xCA: [ALU, ALU, SELF]}, [1 + branch, 0, 1, 0, 0, 1, 0, 1, 1],
                       refill=(branch, busy), regs=regs)
            self.check({0xC0: [BX_R2], ROM_BASE: [ALU, BX_R3], 0xCA: [ALU, ALU, SELF]}, [1 + branch, 0, 0, 1, 1],
                       refill=(branch, busy), regs=regs)


class ExceptionFetch(Snippet):
    HANDLER = ((0, 0x100),)

    def test_entry_fetches_the_vector_and_the_return_fetches_its_word_again(self):
        code = {0xC0: [ALU, ALU, ALU, ALU, SELF], 0x100: [ALU, BX_LR]}
        for branch, busy in CORNERS:
            options = dict(vectors=self.HANDLER, refill=(branch, busy))
            self.check(code, [2, 1, busy, 1, 1], pend=((0xC0, 0),), path=[0xC0, 0x100, 0x102, 0xC2, 0xC4], **options)
            self.check(code, [1, 1, 1, busy, 1, 0], pend=((0xC2, 0),), path=[0xC0, 0xC2, 0x100, 0x102, 0xC4, 0xC6],
                       **options)

    def test_the_handler_does_not_reuse_the_interrupted_word(self):
        self.check({0xC0: [ALU, SELF, ALU, SELF]}, [2, 1], pend=((0xC0, 0),), vectors=((0, 0xC2),), path=[0xC0, 0xC2])

    def test_the_return_does_not_reuse_the_word_of_the_handler(self):
        for branch, busy in CORNERS:
            self.check({0xD0: [b(0xD0, 0xC6)], 0xC4: [BX_LR, ALU, ALU, SELF]}, [2 + branch, 1 + busy, 1, 1], start=0xD0,
                       pend=((0xD0, 0),), vectors=((0, 0xC4),), refill=(branch, busy), path=[0xD0, 0xC4, 0xC6, 0xC8])

    def test_a_wake_without_an_exception_keeps_the_word(self):
        self.check({0xC0: [CPSID_I, ALU, WFI, ALU, ALU, SELF]}, [1, 1, 0, 1], pend=((0xC2, 0),),
                   vectors=((0, 0x100),), path=[0xC0, 0xC2, 0xC6, 0xC8])

    def test_return_by_pop_and_by_bx_after_a_load_is_one_busy_refill(self):
        for handler in ([PUSH_LR, POP_PC], [LDR_R0_SP, BX_LR]):
            for branch, busy in CORNERS:
                self.check({0xC0: [ALU, ALU, ALU, SELF], 0x100: handler}, [2, 1, busy, 1], pend=((0xC0, 0),),
                           vectors=self.HANDLER, refill=(branch, busy))

    def test_a_nested_exception_pays_its_vector_and_its_return(self):
        code = {0xC0: [ALU, ALU, SELF], 0x100: [ALU, ALU, BX_LR], 0x110: [ALU, BX_LR]}
        for branch, busy in CORNERS:
            self.check(code, [2, 2, 1, busy, 1, 1 + busy, 1], pend=((0xC0, 0), (0x100, 1)), refill=(branch, busy),
                       vectors=((0, 0x100), (1, 0x110)), priorities=((0, 0x40),),
                       path=[0xC0, 0x100, 0x110, 0x112, 0x102, 0x104, 0xC2])

    def test_a_rom_handler_pays_its_vector_and_no_refill(self):
        for refill in CORNERS:
            self.check({0xC0: [ALU, ALU, ALU, SELF], ROM_BASE: [ALU, BX_LR]}, [2, 0, 0, 1], pend=((0xC0, 0),),
                       vectors=((0, ROM_BASE),), refill=refill)

    def test_a_tail_chain_pays_the_refill_and_the_second_vector(self):
        code = {0xC0: [ALU, ALU, SELF], 0x100: [ALU, BX_LR], 0x110: [ALU, BX_LR]}
        for branch, busy in CORNERS:
            self.check(code, [2, 1, busy + 1, 1, busy, 1], pend=((0xC0, 0), (0xC0, 1)), refill=(branch, busy),
                       vectors=((0, 0x100), (1, 0x110)), path=[0xC0, 0x100, 0x102, 0x110, 0x112, 0xC2])

    def test_a_fault_fetches_its_vector(self):
        self.check({0xC0: [ALU, UNDEFINED], 0x100: [ALU, SELF]}, [1, 1, 1], vectors=((HARDFAULT, 0x100),),
                   path=[0xC0, 0xC2, 0x100])

    def test_an_exception_at_a_branch_target_follows_the_whole_refill(self):
        for model, cost in (("word", 2), ("line", 2)):
            for pend in (4, 5, 6, 7):
                chip = make_chip({0xC0: [ALU, b(0xC2, 0xC8)], 0xC8: [SELF], 0x100: [SELF]}, ws=2, model=model,
                                 refill=(1, 0), vectors=self.HANDLER)
                t0, entries = chip.halted_until, []
                chip.listen(lambda event, t, data: entries.append(t) if event == "exception" else None)
                chip.schedule(t0 + pend * chip.cycle_ps, chip.pend_irq, 0)
                chip.run(t0 + 60 * chip.cycle_ps)
                frame = struct.unpack("<8I", chip.read_ram(STACK_TOP - 32, 32))
                self.assertEqual((entries[0] - t0) / chip.cycle_ps, 3 + 3 + cost + 2 + 16, (model, pend))
                self.assertEqual(frame[6], 0xC8)

    def test_wfi_pays_its_fetch_before_the_sleep(self):
        for ws in (0, 1, 2):
            chip = make_chip({0xC0: [ALU, ALU, WFI, SELF]}, ws=ws)
            t0, sleeps = chip.halted_until, []
            chip.listen(lambda event, t, data: sleeps.extend((chip.insn_t0, t)) if event == "sleep" else None)
            chip.run(t0 + 50 * chip.cycle_ps)
            self.assertEqual([(t - t0) / chip.cycle_ps for t in sleeps], [2 + ws, 4 + 2 * ws])


class LineFetch(Snippet):
    model = "line"

    def test_a_line_is_paid_once_and_its_words_are_free(self):
        code = {0xC0: [ALU] * 10 + [SELF]}
        self.check(code, [1, 0, 0, 0, 0, 0, 0, 0, 1, 0], flash_line_bytes=16)
        self.check(code, [1, 0, 0, 0, 1, 0, 0, 0, 1, 0], flash_line_bytes=8)
        self.check({0xC6: [ALU] * 6 + [SELF]}, [1, 1, 0, 0, 0, 1], start=0xC6, flash_line_bytes=8)

    def test_an_instruction_across_two_lines_pays_the_second(self):
        code = {0xC6: bl(0xC6, 0xCA), 0xCA: [ALU, SELF]}
        self.check(code, [2, 0], start=0xC6, flash_line_bytes=8)
        self.check(code, [1, 0], start=0xC6, flash_line_bytes=16)

    def test_the_line_is_kept_across_a_branch_and_the_refill_still_applies(self):
        for branch, busy in CORNERS:
            options = dict(refill=(branch, busy), path=[0xC0, 0xC8, 0xCA])
            code = {0xC0: [b(0xC0, 0xC8)], 0xC8: [ALU, ALU, SELF]}
            self.check(code, [1 + branch, 0, 0], flash_line_bytes=16, **options)
            self.check(code, [1 + branch, 1, 0], flash_line_bytes=8, **options)

    def test_the_line_is_kept_across_rom_code_and_a_rom_handler(self):
        self.check({0xC0: [BX_R2], ROM_BASE: [ALU, BX_R3], 0xC8: [ALU, SELF]}, [1, 0, 0, 0],
                   regs=(("r2", ROM_BASE | 1), ("r3", 0xC9)), path=[0xC0, ROM_BASE, ROM_BASE + 2, 0xC8])
        self.check({0xC0: [ALU, ALU, SELF], ROM_BASE: [ALU, BX_LR]}, [2, 0, 0, 0], pend=((0xC0, 0),),
                   vectors=((0, ROM_BASE),))

    def test_a_flash_handler_replaces_the_line(self):
        for branch, busy in CORNERS:
            self.check({0xC0: [ALU, ALU, SELF], 0x100: [ALU, BX_LR]}, [2, 1, busy, 1], pend=((0xC0, 0),),
                       vectors=((0, 0x100),), refill=(branch, busy))

    def test_a_data_beat_is_paid_inside_the_line(self):
        self.check({0xC0: [ldr_literal(0, 0xC0, 0xC8), ALU, SELF]}, [2, 0])

    def test_data_reads_and_vectors_of_another_line_keep_the_line(self):
        for size in (8, 16):
            self.check({0xC0: [ldr_literal(0, 0xC0, 0xE0), ALU, ldr_literal(0, 0xC4, 0xE8), ALU, SELF]}, [2, 0, 1, 0],
                       flash_line_bytes=size)
            self.check({0xC0: [BX_R2], ROM_BASE: [LDR_R0_R1, BX_R3], 0xC4: [ALU, SELF]}, [1, 1, 0, 0],
                       regs=(("r1", 0x200), ("r2", ROM_BASE | 1), ("r3", 0xC5)), flash_line_bytes=size)
            self.check({0xC0: [CMP_R0_0, ALU, ALU, SELF], ROM_BASE: [BX_LR]}, [2, 0, 0, 0], pend=((0xC0, 0),),
                       vectors=((0, ROM_BASE),), path=[0xC0, ROM_BASE, 0xC2, 0xC4], flash_line_bytes=size)


LOOP = {0xC0: (SUBS_R5_1, *bl(0xC2, 0x102), ldr_literal(0, 0xC6, 0xE0), b_cond(NE, 0xC8, 0xCC), ALU, LDR_R0_SP,
               b(0xCE, 0xC0)), 0x102: [PUSH_LR, LDR_R0_SP, POP_PC], 0x110: [ALU, BX_LR]}
LOOP_OPTIONS = dict(regs=(("r5", 100),), pend=((0x104, 0),), vectors=((0, 0x110),))


class State(unittest.TestCase):
    def test_stopping_at_every_cycle_changes_no_charge(self):
        for model in ("word", "line"):
            for refill in CORNERS:
                whole, _ = trace(LOOP, 40, ws=2, refill=refill, model=model, **LOOP_OPTIONS)
                for step in (1, 3):
                    parts, _ = trace(LOOP, 40, ws=2, refill=refill, model=model, step=step, **LOOP_OPTIONS)
                    self.assertEqual(parts, whole, (model, refill, step))

    def test_every_mark_is_the_zero_wait_state_mark_plus_the_counts(self):
        for model in ("word", "line"):
            free, _ = trace(LOOP, 40, ws=0, model=model, **LOOP_OPTIONS)
            for ws in (1, 2, 3):
                for refill in CORNERS:
                    waited, chip = trace(LOOP, 40, ws=ws, refill=refill, model=model, **LOOP_OPTIONS)
                    self.assertEqual(chip.poll_counts["iterations"], 0)
                    self.assertEqual([k for k, v in waited[-1][2].items() if not v], ["wfi"])
                    self.assertEqual([w[3] - f[3] for w, f in zip(waited, free)],
                                     [stall_cycles(w[2], ws, refill) for w in waited], (model, ws, refill))

    def marks(self, code, ws, model, refill=(0, 0), **options):
        chip = make_chip(code, ws=ws, model=model, refill=refill, regs=(("r1", 0x40002800),), **options)
        marks = []

        def mark(*_):
            marks.append(((chip.now() - chip.halted_until) / chip.cycle_ps, dict(chip.fetch_counts)))

        chip.mmio_listeners.append(mark)
        chip.listen(lambda event, t, data: mark() if event.startswith("exception") else None)
        if options.get("vectors"):
            chip.mmio_listeners.append(lambda *_: chip.pend_irq(0) if not chip.exc_entries else None)
        chip.add_call_watch(0x100, SimpleNamespace(on_entry=lambda c: mark() or "token",
                                                   on_return=lambda c, token: mark()))
        chip.run(chip.halted_until + 120 * chip.cycle_ps)
        return marks

    def test_a_store_to_a_peripheral_is_stamped_after_its_own_fetch(self):
        for model in ("word", "line"):
            for ws in (0, 1, 2):
                for code, at in (([STR_R0_R1, SELF], 0), ([ALU, STR_R0_R1, SELF], 1)):
                    marks = self.marks({0xC0: code}, ws, model)
                    self.assertEqual([t for t, _ in marks], [at + ws], (model, ws))
                    self.assertEqual(marks[0][1]["fetches"], 1)
                self.assertEqual([t for t, _ in self.marks({0xC2: [ALU, STR_R0_R1, SELF]}, ws, model, start=0xC2)],
                                 [1 + ws * (2 if model == "word" else 1)], (model, ws))

    def test_an_event_inside_the_fetch_stall_is_applied_after_the_access(self):
        for code, start, applied in (([STR_R0_R1, SELF], 0xC0, 0), ([ALU, STR_R0_R1, SELF], 0xC0, 1)):
            chip = make_chip({start: code}, ws=2, regs=(("r1", 0x40002800),))
            t0, events, seen = chip.halted_until, [], []
            chip.schedule(t0 + chip.cycle_ps, lambda: events.append(chip.event_now()))
            chip.mmio_listeners.append(lambda *_: seen.append((chip.now(), len(events))))
            chip.run(t0 + 30 * chip.cycle_ps)
            self.assertEqual(seen, [(t0 + (2 + applied) * chip.cycle_ps, applied)])
            self.assertEqual(events, [t0 + chip.cycle_ps])

    def test_peripheral_call_and_exception_marks_are_the_zero_wait_state_marks_plus_the_counts(self):
        code = {0xC0: (STR_R0_R1, *bl(0xC2, 0x100), STR_R0_R1, STR_R0_R1, SELF),
                0x100: [STR_R0_R1, STR_R0_R1, ldr_literal(0, 0x104, 0x120), STR_R0_R1, BX_LR], 0x130: [ALU, BX_LR]}
        vectors = ((0, 0x130),)
        for model in ("word", "line"):
            free = self.marks(code, 0, model, vectors=vectors)
            self.assertEqual(len(free), 10)
            for ws in (1, 2):
                for refill in CORNERS:
                    marks = self.marks(code, ws, model, refill, vectors=vectors)
                    self.assertEqual([w[0] - f[0] for w, f in zip(marks, free)],
                                     [stall_cycles(counts, ws, refill) for _, counts in marks], (model, ws, refill))
                    self.assertEqual([counts for _, counts in marks], [counts for _, counts in free])

    def test_the_counts_do_not_depend_on_the_wait_states(self):
        counts = [trace(LOOP, 40, ws=ws, refill=refill, **LOOP_OPTIONS)[0][-1][2]
                  for ws, refill in ((0, (0, 0)), (1, (0, 1)), (2, (1, 0)))]
        self.assertEqual(counts[0], counts[1])
        self.assertEqual(counts[0], counts[2])

    def test_reset_clears_the_fetch_state(self):
        for model in ("word", "line"):
            chip = make_chip({0xC0: [STR_R0_R1, ALU, SELF]}, model=model, boot_delay_ps=MS,
                             regs=(("r0", 0x05FA0004), ("r1", 0xE000ED0C)))
            chip.run(4 * MS + MS // 2)
            self.assertEqual(chip.reset_count, 4, model)
            self.assertEqual((chip.fetch_counts["fetches"], chip.fetch_counts["branches"]), (4, 0), model)

    def test_every_read_width_is_one_beat(self):
        for load in (LDR_R0_R1, LDRB_R0_R1, LDRH_R0_R1, LDM_R1_R3):
            steps, _ = trace({0xC0: [load, SELF]}, 1, regs=(("r1", 0x200),))
            self.assertEqual(steps[-1][2]["beats"], 1, hex(load))

    def test_each_wfi_is_counted(self):
        for wakes in (2, 6):
            chip = make_chip({0xC0: [WFI, b(0xC2, 0xC0)], 0x100: [BX_LR]}, vectors=((0, 0x100),))
            for k in range(wakes):
                chip.schedule(chip.halted_until + (k + 1) * 100 * chip.cycle_ps, chip.pend_irq, 0)
            chip.run(chip.halted_until + 1000 * chip.cycle_ps)
            self.assertEqual((chip.fetch_counts["wfi"], chip.fetch_counts["vectors"]), (wakes + 1, wakes))
            self.assertEqual(chip.poll_counts["iterations"], 0)

    def test_a_wfi_in_rom_code_is_counted(self):
        chip = make_chip({0xC0: [BX_R2], ROM_BASE: [WFI, SELF]}, regs=(("r2", ROM_BASE | 1),))
        chip.run(chip.halted_until + 100 * chip.cycle_ps)
        self.assertEqual(chip.fetch_counts["wfi"], 1)

    def test_a_wfi_in_an_idle_pass_is_counted_as_polling(self):
        chip = make_chip({0xC0: [CPSID_I, WFI, b(0xC4, 0xC2)]}, vectors=((0, 0x100),))
        chip.schedule(chip.halted_until + chip.cycle_ps, chip.pend_irq, 0)
        chip.run(chip.halted_until + 100 * chip.cycle_ps)
        self.assertGreater(chip.poll_counts["iterations"], 5)
        self.assertEqual(chip.poll_counts["wfi"], chip.poll_counts["iterations"])

    def test_reset_clears_the_polled_loop(self):
        chip = make_chip({0xC0: [STR_R0_R1, SELF]}, regs=(("r0", 0), ("r1", RAM)))
        chip.run(chip.halted_until + 100 * chip.cycle_ps)
        self.assertIsNotNone(chip.poll_loop)
        chip.poll_stored, chip.fetch_from = True, 0xC2
        chip.set_reset_line(True)
        self.assertEqual((chip.poll_loop, chip.poll_stored, chip.fetch_from), (None, False, None))

    def test_a_trapped_unaligned_read_is_no_beat(self):
        chip = make_chip({0xC0: [LDR_R0_R1, SELF], 0x100: [SELF]}, regs=(("r1", 0x201),), alignment_check=True,
                         vectors=((HARDFAULT, 0x100),))
        chip.run(chip.halted_until + 60 * chip.cycle_ps)
        self.assertEqual((chip.fetch_counts["beats"], chip.fetch_counts["vectors"]), (0, 1))

    def test_resync_transfers_the_fetch_state(self):
        a, b_ = (test_core.system(8, take_point="instr", flash_ws_model="word", flash_fetch_ws=1) for _ in range(2))
        for s in (a, b_):
            s.run_ms(35)
        a.chip.fetch_word, a.chip.fetch_prev, a.chip.fetch_prev_after_load, a.chip.fetch_from = 0xC4, 0xC6, True, 0xC8
        b_.chip.poll_loop, b_.chip.poll_stored = (0, 0, (), {}), True
        lockstep.transfer_state(a, b_)
        c = b_.chip
        self.assertEqual((c.fetch_word, c.fetch_prev, c.fetch_prev_after_load, c.fetch_from), (0xC4, 0xC6, True, 0xC8))
        self.assertEqual((c.poll_loop, c.poll_stored), (None, False))
        self.assertEqual(lockstep.state_digest(a), lockstep.state_digest(b_))


class IdlePolling(unittest.TestCase):
    def run_loop(self, body, cycles=200, at=0xC0, regs=(), **options):
        regs = (("r1", RAM), ("r2", ROM_BASE | 1), ("r3", 4), ("r5", 0x1000), ("r7", RAM + 0x40), *regs)
        chip = make_chip({0xC0: [BX_R2], at: body}, regs=regs, **options)
        chip.run(chip.halted_until + cycles * chip.cycle_ps)
        return chip

    def test_an_unchanged_backward_loop_counts_as_polling_from_its_second_pass(self):
        chip = self.run_loop([LDR_R0_R1, CMP_R0_1, b_cond(NE, 0xC4, 0xC0)], cycles=11 * 8 + 1)
        self.assertEqual(chip.poll_counts, {"fetches": 20, "beats": 0, "vectors": 0, "branches": 10,
                                            "busy_branches": 0, "wfi": 0, "iterations": 10})
        self.assertEqual(chip.fetch_counts, {"fetches": 3, "beats": 0, "vectors": 0, "branches": 1,
                                             "busy_branches": 0, "wfi": 0})

    def test_beats_and_a_stack_store_inside_the_loop_are_polling(self):
        body = [PUSH_R0, STR_R0_SP, POP_R0, ldr_literal(3, 0xC6, 0xD0), b(0xC8, 0xC0)]
        chip = self.run_loop(body)
        self.assertGreater(chip.poll_counts["iterations"], 3)
        self.assertEqual(chip.poll_counts["beats"], chip.poll_counts["iterations"])

    def test_a_branch_to_itself_is_polling(self):
        self.assertGreater(self.run_loop([SELF]).poll_counts["iterations"], 10)

    def test_a_loop_that_changes_a_register_or_a_flag_is_not_polling(self):
        for body in ([SUBS_R5_1], [ADD_R8_R3], [ADD_R9_R3], [ADD_R10_R3], [ADD_R11_R3], [ADD_R12_R3], [ADD_LR_R3],
                     [SUB_SP_4]):
            chip = self.run_loop(body + [b(0xC2, 0xC0)])
            self.assertEqual(chip.poll_counts["iterations"], 0, hex(body[0]))

    def test_a_loop_that_changes_one_flag_is_not_polling(self):
        regs = (("r5", 5), ("r3", 4), ("r6", 0x80000000))
        for cond, flag_set, flag_clear in ((EQ, CMP_R0_R0, CMP_R5_R3), (CS, CMP_R5_R3, CMN_R5_R3),
                                           (MI, CMP_R3_R5, CMN_R5_R3), (VS, CMP_R6_1, CMP_R5_R3)):
            body = [b_cond(cond, 0xC0, 0xC6), flag_set, b(0xC4, 0xC0), flag_clear, b(0xC8, 0xC0)]
            chip = self.run_loop(body, regs=regs)
            self.assertEqual(chip.poll_counts["iterations"], 0, cond)
            self.assertLessEqual({0xC2, 0xC6}, chip.coverage, cond)

    def test_a_countdown_in_a_stack_slot_is_not_polling(self):
        in_place = [LDR_R0_SP, SUBS_R0_1, STR_R0_SP, b_cond(EQ, 0xC6, 0xCE), MOVS_R0_0, CMP_R0_1, b(0xCC, 0xC0), WFI]
        popped = [POP_R0, SUBS_R0_1, PUSH_R0, *in_place[3:]]
        for body in (in_place, popped):
            chip = self.run_loop(body, cycles=1000, ram=((STACK_TOP, 50),))
            self.assertEqual((chip.poll_counts["iterations"], chip.fetch_counts["branches"]), (0, 50))

    def test_a_loop_that_polls_through_a_call_is_polling(self):
        for at in (0x100, 0x20):
            loop = (*bl(0xC0, at), CMP_R0_1, b_cond(NE, 0xC6, 0xC0))
            chip = make_chip({0xC0: loop, at: [LDR_R0_R1, BX_LR]}, regs=(("r1", RAM),))
            chip.run(chip.halted_until + 400 * chip.cycle_ps)
            self.assertGreater(chip.poll_counts["iterations"], 10, hex(at))
            self.assertLessEqual(chip.fetch_counts["branches"] + chip.fetch_counts["busy_branches"], 6, hex(at))

    def test_a_loop_that_stores_is_not_polling(self):
        for body in ([STR_R0_R1], [STRB_R0_R1], [STRH_R0_R1], [STM_R7_R0, SUBS_R7_4]):
            chip = self.run_loop(body + [b(0xC0 + 2 * len(body), 0xC0)])
            self.assertEqual(chip.poll_counts["iterations"], 0, hex(body[0]))

    def test_a_pass_with_an_interrupt_is_not_polling(self):
        loop = [LDR_R0_R1, CMP_R0_1, b_cond(NE, 0xC4, 0xC0)]
        quiet = self.run_loop(loop, cycles=160)
        chip = make_chip({0xC0: loop, 0x100: [BX_LR]}, regs=(("r1", RAM),), vectors=((0, 0x100),))
        chip.schedule(chip.halted_until + 60 * chip.cycle_ps, chip.pend_irq, 0)
        chip.run(chip.halted_until + 160 * chip.cycle_ps)
        self.assertGreater(chip.poll_counts["iterations"], 5)
        self.assertEqual((chip.poll_counts["vectors"], chip.poll_counts["busy_branches"]), (0, 0))
        self.assertEqual((chip.fetch_counts["vectors"], chip.fetch_counts["busy_branches"]), (1, 1))
        self.assertLess(chip.poll_counts["iterations"], quiet.poll_counts["iterations"])

    def test_only_the_same_backward_head_closes_a_pass(self):
        two_heads = [b(0xC0, 0xC6), b(0xC2, 0xC8), ALU, b(0xC6, 0xC2), b(0xC8, 0xC0)]
        self.assertEqual(self.run_loop(two_heads).poll_counts["iterations"], 0)
        forward_inside = [b(0xC0, 0xC4), ALU, b(0xC4, 0xC0)]
        self.assertGreater(self.run_loop(forward_inside).poll_counts["iterations"], 5)

    def test_polling_is_seen_again_after_a_store(self):
        chip = self.run_loop([STR_R0_R1, LDR_R0_R1, b(0xC4, 0xC2)])
        self.assertGreater(chip.poll_counts["iterations"], 5)

    def test_a_rom_loop_is_not_flash_polling(self):
        chip = self.run_loop([SELF], at=ROM_BASE)
        self.assertEqual(chip.poll_counts["iterations"], 0)

    def test_a_store_in_rom_code_called_by_the_loop_ends_the_polling(self):
        for rom, polled in (([LDR_R0_R1, BX_R3], True), ([STR_R0_R1, BX_R3], False)):
            chip = make_chip({0xC0: [BX_R2, ALU, b(0xC4, 0xC0)], ROM_BASE: rom},
                             regs=(("r1", RAM), ("r2", ROM_BASE | 1), ("r3", 0xC2 | 1)))
            chip.run(chip.halted_until + 300 * chip.cycle_ps)
            self.assertEqual(chip.poll_counts["iterations"] > 5, polled)


class Equivalence(unittest.TestCase):
    def test_zero_wait_states_equal_the_uniform_model(self):
        uniform = test_core.golden_observables(("instr",))
        for model, refill in (("word", 0), ("word", 1), ("line", 1)):
            self.assertEqual(test_core.golden_observables(("instr",), flash_ws_model=model, flash_refill_branch=refill,
                                                          flash_refill_busy=refill), uniform, (model, refill))

    def test_aligned_straight_line_code_costs_half_the_uniform_charge(self):
        code = {0xC0: [ALU] * 12 + [SELF]}
        for ws in (2, 4):
            word, _ = trace(code, 12, ws=ws)
            uniform, _ = trace(code, 12, ws=ws / 2, model="uniform")
            self.assertEqual([s[1] for s in word[::2]], [s[1] for s in uniform[::2]])
            self.assertEqual(word[12][1], 12 + 6 * ws)

    def test_the_uniform_model_counts_nothing_and_ignores_the_refill_options(self):
        runs = [trace(LOOP, 40, ws=0.5, model="uniform", refill=refill, **LOOP_OPTIONS) for refill in CORNERS]
        for steps, chip in runs:
            self.assertEqual(steps, runs[0][0])
            self.assertEqual(set(chip.fetch_counts.values()) | set(chip.poll_counts.values()), {0})


class Options(unittest.TestCase):
    def test_wrong_configurations_are_refused(self):
        for options in ({"flash_ws_model": "words"}, {"take_point": "block"}, {"flash_fetch_ws": 0.5},
                        {"flash_fetch_ws": -1}, {"flash_refill_branch": 2}, {"flash_refill_busy": 2},
                        {"flash_refill_branch": 0.5}, {"flash_ws_model": "line", "flash_line_bytes": 4},
                        {"flash_fetch_ws": True}, {"flash_refill_branch": True}, {"flash_refill_busy": False}):
            for model in ("word", "line"):
                merged = {"flash_ws_model": model, "take_point": "instr", "flash_fetch_ws": 1, **options}
                with self.assertRaises(ValueError, msg=merged):
                    Chip(bytes(FLASH_SIZE), bytes(ROM_SIZE), Config(**merged))

    def test_the_line_length_matters_only_to_the_line_model(self):
        Chip(bytes(FLASH_SIZE), bytes(ROM_SIZE), Config(take_point="instr", flash_ws_model="word", flash_line_bytes=4))

    def test_the_uniform_model_keeps_block_mode_and_fractions(self):
        Chip(bytes(FLASH_SIZE), bytes(ROM_SIZE), Config(take_point="block", flash_fetch_ws=0.74))

    def test_the_system_passes_every_option(self):
        values = {"flash_ws_model": "line", "flash_fetch_ws": 2, "flash_refill_branch": 0, "flash_refill_busy": 0,
                  "flash_line_bytes": 8, "return_arrival": "tail_chain"}
        config = test_core.system(8, take_point="instr", **values).chip.config
        self.assertEqual({k: getattr(config, k) for k in values}, values)
        for defaults in (test_core.system(8).chip.config, Config()):
            self.assertEqual((defaults.flash_ws_model, defaults.flash_refill_branch, defaults.flash_refill_busy,
                              defaults.flash_line_bytes, defaults.return_arrival), ("uniform", 1, 1, 16, "preempt"))


if __name__ == "__main__":
    unittest.main()
