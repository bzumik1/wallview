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
from test_fetch import ALU, BX_LR, CORNERS, CPSID_I, POP_PC, PUSH_LR, SELF, STACK_TOP, b, make_chip

CYCLE = 41339
MAIN = [ALU] * 8 + [SELF]
FLASH_HANDLER = 0x10C
TAIL = 0x140
OUTER = 0x180
INNER = 19
FIRST, SECOND, THIRD = 16, 17, 18
BX = [ALU, ALU, BX_LR]
POP = [PUSH_LR, ALU, POP_PC]
HANDLERS = {("bx", "flash"): (BX, FLASH_HANDLER), ("pop", "flash"): (POP, FLASH_HANDLER),
            ("bx", "rom"): (BX, ROM_BASE), ("pop", "rom"): (POP, ROM_BASE)}
KINDS = tuple(HANDLERS)

PLAIN, NESTED = [], []
for take_point in ("instr", "block"):
    PLAIN += [(dict(model="uniform", take_point=take_point, ws=0), 0, ((18, 21), (19, 24), (18, 21), (19, 24))),
              (dict(model="uniform", take_point=take_point, ws=1), 0, ((20, 24), (21, 27), (18, 21), (19, 24)))]
    NESTED += [(dict(model="uniform", take_point=take_point, ws=0), 0, ((37, 40), (38, 43), (37, 40), (38, 43))),
               (dict(model="uniform", take_point=take_point, ws=1), 0, ((40, 44), (41, 47), (38, 41), (39, 44)))]
for model in ("word", "line"):
    for refill in CORNERS:
        options = dict(model=model, refill=refill, ws=2)
        branch, busy = 2 * refill[0], 2 * refill[1]
        PLAIN.append((options, 2, ((22, 27 + busy), (23, 30 + busy), (20, 23), (21, 26))))
        NESTED.append((options, 2, tuple((branch + start, branch + end) for start, end in (
            (45, 50 + busy), (46, 53 + busy), (43, 46), (44, 49)))))


def cases(table):
    return [(options, vector, kind, *span) for options, vector, spans in table for kind, span in zip(KINDS, spans)]


class Run:
    def __init__(self, code, vectors, pends=(), events=(), cycles=200, step=None, prepare=None, **options):
        chip = self.chip = make_chip(code, vectors=vectors, **options)
        self.t0 = chip.halted_until
        self.log, self.starts = [], []
        chip.listen(self.note)
        if prepare is not None:
            prepare(self)
        for irq, at in pends:
            self.at(at, chip.pend_irq, irq)
        for at, fn in events:
            self.at(at, fn, self)
        end = self.t0 + cycles * chip.cycle_ps
        while chip.t < end and not chip.stopped:
            chip.run(end if step is None else min(end, max(chip.t, self.t0) + step))

    def at(self, cycles, fn, *args):
        self.chip.schedule(self.t0 + round(cycles * self.chip.cycle_ps), fn, *args, owner="test")

    def cycles(self, t):
        return (t - self.t0) / self.chip.cycle_ps

    def note(self, event, t, data):
        if event == "app_start":
            self.starts.append(self.cycles(t))
        elif event in ("exception", "exception_return"):
            name = "tail" if data.get("tail_chain") else "entry" if event == "exception" else "return"
            self.log.append((name, data["exc"], self.cycles(t)))


def plain(kind, tail=(SELF,), **options):
    handler, at = HANDLERS[kind]
    return Run({0xC0: MAIN, at: handler, TAIL: tail}, ((0, at), (1, TAIL)), **options)


def nested(kind, tail=(SELF,), priorities=((0, 0x40),), **options):
    handler, at = HANDLERS[kind]
    return Run({0xC0: MAIN, OUTER: [b(OUTER, OUTER + 4), ALU, ALU, ALU, ALU, ALU, BX_LR], at: handler, TAIL: tail},
               ((0, OUTER), (1, at), (2, TAIL)), priorities=priorities, **options)


def up_to_the_end(start, end):
    return start, start + 1, end - 1, end


def in_the_unstacking(end):
    return end + 1 / CYCLE, end + 1, end + 15, end + 16


class TailChainWindow(unittest.TestCase):
    def test_an_arrival_up_to_the_end_of_the_returning_instruction_tail_chains(self):
        for options, vector, kind, start, end in cases(PLAIN):
            for at in up_to_the_end(start, end):
                run = plain(kind, pends=((0, 0), (1, at)), **options)
                self.assertEqual(run.log, [("entry", FIRST, 16 + vector), ("tail", SECOND, end + vector + 6)],
                                 (options, kind, at))

    def test_an_arrival_in_the_unstacking_waits_for_it_and_pays_a_full_entry(self):
        for options, vector, kind, start, end in cases(PLAIN):
            for at in in_the_unstacking(end):
                run = plain(kind, pends=((0, 0), (1, at)), **options)
                self.assertEqual(run.log, [("entry", FIRST, 16 + vector), ("return", FIRST, end + 16),
                                           ("entry", SECOND, end + 16 + vector + 16)], (options, kind, at))

    def test_a_nested_return_tail_chains_up_to_the_end_of_the_returning_instruction(self):
        for options, vector, kind, start, end in cases(NESTED):
            for at in up_to_the_end(start, end):
                run = nested(kind, pends=((0, 0), (1, INNER), (2, at)), **options)
                self.assertEqual([entry[:2] for entry in run.log], [("entry", FIRST), ("entry", SECOND), ("tail", THIRD)])
                self.assertEqual(run.log[2][2], end + vector + 6, (options, kind, at))
                self.assertEqual(run.chip.reg("lr"), 0xFFFFFFF1)

    def test_an_arrival_in_the_unstacking_of_a_nested_return_pays_a_full_entry(self):
        for options, vector, kind, start, end in cases(NESTED):
            for at in in_the_unstacking(end):
                run = nested(kind, pends=((0, 0), (1, INNER), (2, at)), **options)
                self.assertEqual(run.log[2:], [("return", SECOND, end + 16), ("entry", THIRD, end + 16 + vector + 16)],
                                 (options, kind, at))

    def test_block_mode_tail_chains_every_arrival_in_the_last_block(self):
        for kind, start, end in (("bx", 16, 21), ("pop", 16, 24)):
            for at in range(start, end + 1):
                run = plain((kind, "flash"), pends=((0, 0), (1, at)), ws=0, model="uniform", take_point="block")
                self.assertEqual(run.log[1:], [("tail", SECOND, end + 6)], (kind, at))

    def test_stops_of_the_run_inside_the_return_change_nothing(self):
        for options in (dict(ws=0, model="uniform"), dict(ws=2, model="word", refill=(1, 1))):
            for kind in KINDS:
                for at in range(16, 50):
                    whole = plain(kind, pends=((0, 0), (1, at)), tail=BX, cycles=110, **options)
                    cut = plain(kind, pends=((0, 0), (1, at)), tail=BX, cycles=110, step=CYCLE, **options)
                    self.assertEqual(whole.log, cut.log, (options, kind, at))

    def test_the_interrupted_code_continues_with_its_own_frame_after_the_chain(self):
        for take_point in ("instr", "block"):
            run = nested(("pop", "flash"), tail=BX, pends=((0, 0), (1, INNER), (2, 40)), ws=0, model="uniform",
                         take_point=take_point)
            self.assertEqual(run.log, [("entry", FIRST, 16), ("entry", SECOND, 35), ("tail", THIRD, 49),
                                       ("return", THIRD, 70), ("return", FIRST, 93)])
            self.assertEqual((run.chip.active, run.chip.reg("sp"), run.chip.reg("pc")), ([], STACK_TOP, 0xD0))


class WhichInterrupt(unittest.TestCase):
    OPTIONS = dict(ws=0, model="uniform")

    def test_the_returning_interrupt_itself_tail_chains(self):
        run = plain(("bx", "flash"), pends=((0, 0), (0, 19)), **self.OPTIONS)
        self.assertEqual(run.log, [("entry", FIRST, 16), ("tail", FIRST, 27), ("return", FIRST, 48)])

    def test_a_level_line_that_rises_in_the_returning_instruction_tail_chains(self):
        level = []

        def line(run):
            run.chip.irq_line(1, lambda: bool(level))

        run = plain(("bx", "flash"), pends=((0, 0),), events=((19, lambda run: level.append(1)),), prepare=line,
                    **self.OPTIONS)
        self.assertEqual(run.log, [("entry", FIRST, 16), ("tail", SECOND, 27)])

    def test_a_level_line_that_falls_in_the_returning_instruction_does_not_re_enter(self):
        entered, returned = ("entry", FIRST, 16), ("return", FIRST, 37)
        again = [entered, ("tail", FIRST, 27), ("return", FIRST, 48)]
        for at, log in ((19, [entered, returned]), (21, [entered, returned]), (22, again)):
            level = [1]
            run = plain(("bx", "flash"), events=((at, lambda run: level.clear()),), cycles=40, **self.OPTIONS,
                        prepare=lambda run: run.chip.irq_line(0, lambda: bool(level)), pends=((0, 0),))
            self.assertEqual(run.log, log, at)

    def test_a_priority_not_above_the_interrupted_handler_does_not_tail_chain_into_the_nested_return(self):
        for priority in (0x40, 0x80):
            run = nested(("bx", "flash"), priorities=((0, 0x40), (2, priority)), pends=((0, 0), (1, INNER), (2, 38)),
                         **self.OPTIONS)
            self.assertEqual(run.log, [("entry", FIRST, 16), ("entry", SECOND, 35), ("return", SECOND, 56),
                                       ("tail", THIRD, 56 + 4 + 3 + 6)])

    def test_primask_set_by_the_handler_keeps_the_arrival_pending(self):
        run = Run({0xC0: MAIN, FLASH_HANDLER: [CPSID_I, ALU, BX_LR], TAIL: [SELF]}, ((0, FLASH_HANDLER), (1, TAIL)),
                  pends=((0, 0), (1, 19)), **self.OPTIONS)
        self.assertEqual(run.log, [("entry", FIRST, 16), ("return", FIRST, 37)])
        self.assertEqual(run.chip.pending, 2)

    def test_a_higher_priority_preempts_before_the_returning_instruction_and_tail_chains_inside_it(self):
        for at, then in ((18, ("entry", SECOND, 34)), (19, ("tail", SECOND, 27)), (21, ("tail", SECOND, 27))):
            run = plain(("bx", "flash"), priorities=((0, 0x40),), pends=((0, 0), (1, at)), **self.OPTIONS)
            self.assertEqual(run.log[:2], [("entry", FIRST, 16), then], at)

    def test_block_mode_preempts_only_up_to_the_start_of_the_last_block(self):
        for at, then in ((16, ("entry", SECOND, 32)), (17, ("tail", SECOND, 27)), (18, ("tail", SECOND, 27))):
            run = plain(("bx", "flash"), priorities=((0, 0x40),), pends=((0, 0), (1, at)), take_point="block",
                        **self.OPTIONS)
            self.assertEqual(run.log[:2], [("entry", FIRST, 16), then], at)

    def test_a_higher_priority_in_the_fetch_stall_waits_for_the_returning_instruction(self):
        for at, then in ((22, ("entry", SECOND, 40)), (23, ("tail", SECOND, 35)), (24, ("tail", SECOND, 35))):
            run = plain(("bx", "flash"), priorities=((0, 0x40),), pends=((0, 0), (1, at)), ws=2, model="word")
            self.assertEqual(run.log[:2], [("entry", FIRST, 18), then], at)

    def test_an_event_works_on_its_own_time_and_may_raise_the_next_one(self):
        seen = []

        def first(run):
            seen.append(run.cycles(run.chip.event_now()))
            run.chip.schedule(run.chip.event_now() + run.chip.cycle_ps, second, run)

        def second(run):
            seen.append(run.cycles(run.chip.event_now()))
            run.chip.pend_irq(1)

        run = plain(("bx", "flash"), pends=((0, 0),), events=((19, first),), **self.OPTIONS)
        self.assertEqual((seen, run.log[1:]), ([19, 20], [("tail", SECOND, 27)]))


class ResetInTheReturn(unittest.TestCase):
    BOOT = MS
    OPTIONS = (dict(ws=0, model="uniform"), dict(ws=0, model="uniform", take_point="block"),
               dict(ws=2, model="word", refill=(1, 1)), dict(ws=2, model="line", refill=(0, 0)))

    def spans(self, table):
        return [case for case in cases(table) if case[0] in self.options_with_defaults()]

    def options_with_defaults(self):
        return [dict(take_point="instr", **o) if o["model"] == "uniform" and "take_point" not in o else o
                for o in self.OPTIONS]

    def check(self, run, end, entries, cause="watchdog"):
        chip = run.chip
        self.assertEqual([(run.cycles(t), c) for t, c in chip.resets], [(end, cause)])
        self.assertEqual([entry[:2] for entry in run.log], entries)
        self.assertEqual((chip.active, chip.pending, chip.app_running, chip.findings), ([], 0, True, []))
        self.assertEqual(run.starts, [0, end + self.BOOT / CYCLE])

    def run_reset(self, build, kind, at, pends, **options):
        return build(kind, pends=pends, events=((at, lambda run: run.chip.request_reset("watchdog")),),
                     boot_delay_ps=self.BOOT, cycles=self.BOOT / CYCLE + 200, **options)

    def test_a_reset_in_the_returning_instruction_ends_the_return(self):
        found = self.spans(PLAIN)
        self.assertEqual(len(found), 16)
        for options, _, kind, start, end in found:
            for at in (start + 1, end):
                run = self.run_reset(plain, kind, at, ((0, 0), (1, start + 1)), **options)
                self.check(run, end, [("entry", FIRST)])

    def test_a_reset_in_a_nested_return_ends_the_return(self):
        found = self.spans(NESTED)
        self.assertEqual(len(found), 16)
        for options, _, kind, start, end in found:
            for at in (start + 1, end):
                run = self.run_reset(nested, kind, at, ((0, 0), (1, INNER), (2, start + 1)), **options)
                self.check(run, end, [("entry", FIRST), ("entry", SECOND)])

    def test_a_reset_in_the_unstacking_comes_after_the_return(self):
        run = self.run_reset(plain, ("bx", "flash"), 22, ((0, 0),), **self.OPTIONS[0])
        self.check(run, 37, [("entry", FIRST), ("return", FIRST)])

    def test_the_watchdog_expiry_in_the_returning_instruction_resets(self):
        def arm(run):
            timer = run.chip.attach(Timer(watchdog_k=1))
            timer.put(TIMER_BASE, 2, 0x20)
            timer.wdt = 1
            timer._arm(run.t0 + 19 * CYCLE)

        run = plain(("bx", "flash"), pends=((0, 0),), prepare=arm, boot_delay_ps=self.BOOT,
                    cycles=self.BOOT / CYCLE + 200, **self.OPTIONS[0])
        self.check(run, 21, [("entry", FIRST)])

    def test_the_reset_line_in_the_returning_instruction_holds_the_chip(self):
        run = plain(("bx", "flash"), pends=((0, 0),), boot_delay_ps=self.BOOT, cycles=self.BOOT / CYCLE + 300,
                    events=((19, lambda run: run.chip.set_reset_line(True)),
                            (100, lambda run: run.chip.set_reset_line(False))), **self.OPTIONS[0])
        self.check(run, 100, [("entry", FIRST)], cause="reset line")

    def test_a_run_ended_in_the_returning_instruction_completes_the_return_and_can_go_on(self):
        stop = ((20, lambda run: setattr(run.chip, "stopped", True)),)
        run = plain(("bx", "flash"), pends=((0, 0),), events=stop, **self.OPTIONS[0])
        self.assertEqual(run.log, [("entry", FIRST, 16), ("return", FIRST, 37)])
        self.assertEqual((run.cycles(run.chip.t), run.chip.active, run.chip.reg("pc")), (37, [], 0xC0))
        run.chip.stopped = False
        run.chip.run(run.t0 + 60 * CYCLE)
        self.assertEqual((run.chip.reg("pc"), run.chip.findings), (0xD0, []))

    def test_a_call_watch_of_the_handler_closes_before_the_reset(self):
        calls = []

        def watch(run):
            run.chip.add_call_watch(FLASH_HANDLER, SimpleNamespace(
                on_entry=lambda chip: calls.append("entry") or len(calls),
                on_return=lambda chip, token: calls.append((token, run.cycles(chip.now()), len(chip.resets)))))

        self.run_reset(lambda kind, **options: plain(kind, prepare=watch, **options), ("bx", "flash"), 19, ((0, 0),),
                       **self.OPTIONS[0])
        self.assertEqual(calls, ["entry", (1, 21, 0)])


if __name__ == "__main__":
    unittest.main()
