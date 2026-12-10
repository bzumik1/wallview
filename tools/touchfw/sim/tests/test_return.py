import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
SIM = HERE.parent
sys.path.insert(0, str(SIM))
sys.path.insert(0, str(HERE))

from chip import MS, ROM_BASE
from periph import TIMER_BASE, Timer
from test_fetch import ALU, BX_LR, CORNERS, CPSID_I, POP_PC, PUSH_LR, SELF, b, make_chip

FLASH_HANDLER = 0x10C
OUTER = 0x180
TAIL = 0x140
FIRST, SECOND, THIRD = 16, 17, 18
BX = (ALU, ALU, BX_LR)
POP = (PUSH_LR, ALU, POP_PC)
KINDS = {("bx", "flash"): (BX, FLASH_HANDLER), ("pop", "flash"): (POP, FLASH_HANDLER),
         ("bx", "rom"): (BX, ROM_BASE), ("pop", "rom"): (POP, ROM_BASE)}

PLAIN = []
for take_point in ("instr", "block"):
    PLAIN += [(dict(ws=0, model="uniform", take_point=take_point), 0, {
        ("bx", "flash"): (18, 21), ("pop", "flash"): (19, 24), ("bx", "rom"): (18, 21), ("pop", "rom"): (19, 24)}),
              (dict(ws=1, model="uniform", take_point=take_point), 0, {
        ("bx", "flash"): (20, 24), ("pop", "flash"): (21, 27), ("bx", "rom"): (18, 21), ("pop", "rom"): (19, 24)})]
for model in ("word", "line"):
    for refill in CORNERS:
        busy = 2 * refill[1]
        PLAIN += [(dict(ws=2, model=model, refill=refill), 2, {
            ("bx", "flash"): (22, 27 + busy), ("pop", "flash"): (23, 30 + busy),
            ("bx", "rom"): (20, 23), ("pop", "rom"): (21, 26)})]

NESTED = []
for take_point in ("instr", "block"):
    NESTED += [(dict(ws=0, model="uniform", take_point=take_point), 0, 19, {
        ("bx", "flash"): (37, 40), ("pop", "flash"): (38, 43), ("bx", "rom"): (37, 40), ("pop", "rom"): (38, 43)}),
               (dict(ws=1, model="uniform", take_point=take_point), 0, 20, {
        ("bx", "flash"): (40, 44), ("pop", "flash"): (41, 47), ("bx", "rom"): (38, 41), ("pop", "rom"): (39, 44)})]
for model in ("word", "line"):
    for refill in CORNERS:
        branch, busy = 2 * refill[0], 2 * refill[1]
        NESTED += [(dict(ws=2, model=model, refill=refill), 2, 23 + branch, {
            ("bx", "flash"): (45 + branch, 50 + branch + busy), ("pop", "flash"): (46 + branch, 53 + branch + busy),
            ("bx", "rom"): (43 + branch, 46 + branch), ("pop", "rom"): (44 + branch, 49 + branch)})]


def arrivals(start, end, cycle_ps):
    before = [(at, 0) for at in (start, start + 1, end - 1, end)]
    after = [(end, 1), (end + 1, 0), (end + 15, 0), (end + 16, 0)]
    return [at * cycle_ps + ps for at, ps in before], [at * cycle_ps + ps for at, ps in after]


class Run:
    def __init__(self, code, pends, until, events=(), step=None, priorities=(), **options):
        irqs = [(0, OUTER if OUTER in code else next(a for a in code if a in (FLASH_HANDLER, ROM_BASE)))]
        if OUTER in code:
            irqs += [(1, next(a for a in code if a in (FLASH_HANDLER, ROM_BASE))), (2, TAIL)]
        else:
            irqs += [(1, TAIL)]
        chip = self.chip = make_chip(code, vectors=irqs, priorities=priorities, **options)
        self.t0 = t0 = chip.halted_until
        self.log = []
        chip.listen(self.note)
        for irq, ps in pends:
            chip.schedule(t0 + ps, chip.pend_irq, irq)
        for ps, fn in events:
            chip.schedule(t0 + ps, fn, chip)
        end = t0 + until * chip.cycle_ps
        while chip.t < end and not chip.stopped:
            chip.run(end if step is None else min(end, max(chip.t, t0) + step))

    def note(self, event, t, data):
        if event in ("exception", "exception_return"):
            name = "tail" if data.get("tail_chain") else "entry" if event == "exception" else "return"
            self.log.append((name, data["exc"], self.cycles(t)))

    def cycles(self, t):
        return (t - self.t0) / self.chip.cycle_ps


def plain(kind, **options):
    handler, at = KINDS[kind]
    return Run({0xC0: [ALU] * 60 + [SELF], at: handler, TAIL: [SELF]}, **options)


def nested(kind, **options):
    handler, at = KINDS[kind]
    options.setdefault("priorities", ((0, 0x40),))
    return Run({0xC0: [ALU] * 8 + [SELF], OUTER: [b(OUTER, OUTER + 4), ALU, *[ALU] * 60, BX_LR], at: handler,
                TAIL: [SELF]}, **options)


class PlainReturn(unittest.TestCase):
    def test_an_arrival_up_to_the_end_of_the_returning_instruction_tail_chains(self):
        for options, vector, ends in PLAIN:
            for kind, (start, end) in ends.items():
                for at in arrivals(start, end, 41339)[0]:
                    run = plain(kind, pends=((0, 0), (1, at)), until=end + 60, **options)
                    self.assertEqual(run.log, [("entry", FIRST, 16 + vector), ("tail", SECOND, end + vector + 6)],
                                     (options, kind, at))

    def test_an_arrival_during_the_unstacking_waits_for_it_and_pays_a_full_entry(self):
        for options, vector, ends in PLAIN:
            for kind, (start, end) in ends.items():
                for at in arrivals(start, end, 41339)[1]:
                    run = plain(kind, pends=((0, 0), (1, at)), until=end + 60, **options)
                    self.assertEqual(run.log, [("entry", FIRST, 16 + vector), ("return", FIRST, end + 16),
                                               ("entry", SECOND, end + 16 + vector + 16)], (options, kind, at))

    def test_the_cycle_length_of_the_arrivals_is_the_one_of_the_chip(self):
        self.assertEqual(plain(("bx", "flash"), pends=(), until=1).chip.cycle_ps, 41339)


if __name__ == "__main__":
    unittest.main()
