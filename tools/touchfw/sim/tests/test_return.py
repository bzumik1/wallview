import math
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
SIM = HERE.parent
sys.path.insert(0, str(SIM))
sys.path.insert(0, str(HERE))

from chip import MS, ROM_BASE, Config
from periph import TIMER_BASE, Timer
from test_fetch import ALU, BX_LR, CORNERS, CPSID_I, POP_PC, PUSH_LR, SELF, STACK_TOP, b, make_chip

CYCLE = 41339
MAIN = [ALU] * 8 + [SELF]
FLASH_HANDLER = 0x10C
TAIL = 0x140
OUTER = 0x180
INNER = 19
PUSH_R5_LR, POP_R5_PC = 0xB520, 0xBD20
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

    def test_two_arrivals_at_the_end_are_taken_by_priority_and_then_by_number(self):
        for priorities, order in (((), (1, 2)), (((1, 0x80), (2, 0x40)), (2, 1)), (((1, 0x40), (2, 0x40)), (1, 2))):
            for pends in (((0, 0), (1, 21), (2, 21)), ((0, 0), (2, 21), (1, 21))):
                run = Run({0xC0: MAIN, FLASH_HANDLER: BX, TAIL: BX, OUTER: BX},
                          ((0, FLASH_HANDLER), (1, TAIL), (2, OUTER)), priorities=((0, 0x40), *priorities), pends=pends,
                          return_arrival="tail_chain", **self.OPTIONS)
                self.assertEqual(run.log, [("entry", FIRST, 16), ("tail", FIRST + order[0], 27),
                                           ("tail", FIRST + order[1], 38), ("return", FIRST + order[1], 59)],
                                 priorities)

    def test_an_event_at_the_end_may_raise_another_one_at_the_end(self):
        def first(run):
            run.chip.schedule(run.chip.event_now(), run.chip.pend_irq, 1)

        run = plain(("bx", "flash"), pends=((0, 0),), events=((21, first),), **self.OPTIONS)
        self.assertEqual(run.log, [("entry", FIRST, 16), ("tail", SECOND, 27)])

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

    def test_a_run_ended_in_the_returning_instruction_does_not_tail_chain(self):
        stop = ((20, lambda run: setattr(run.chip, "stopped", True)),)
        for pends in (((0, 0), (1, 19)), ((0, 0), (1, 21))):
            run = plain(("bx", "flash"), pends=pends, events=stop, **self.OPTIONS[0])
            self.assertEqual(run.log, [("entry", FIRST, 16), ("return", FIRST, 37)])
            self.assertEqual((run.chip.active, run.chip.reg("pc"), run.chip.pending), ([], 0xC0, 2))

    def test_a_pend_after_the_reset_in_the_returning_instruction_stays_pending(self):
        run = plain(("bx", "flash"), pends=((0, 0), (1, 20)), boot_delay_ps=self.BOOT, cycles=self.BOOT / CYCLE + 200,
                    events=((19, lambda run: run.chip.request_reset("watchdog")),), **self.OPTIONS[0])
        self.assertEqual((len(run.chip.resets), run.log, run.chip.pending), (1, [("entry", FIRST, 16)], 2))

    def test_a_reset_drops_the_call_watches(self):
        for build, depth in ((plain, 1), (nested, 2)):
            for handler in (FLASH_HANDLER, OUTER)[:depth]:
                calls = []

                def watch(run):
                    run.chip.add_call_watch(handler, SimpleNamespace(on_entry=lambda chip: calls.append("entry") or 1,
                                                                     on_return=lambda chip, token: calls.append(token)))

                at = 19 if depth == 1 else 39
                run = self.run_reset(lambda kind, **options: build(kind, prepare=watch, **options), ("bx", "flash"), at,
                                     ((0, 0), (1, INNER))[:depth], **self.OPTIONS[0])
                self.assertEqual((calls, len(run.chip.resets)), (["entry"], 1), (depth, handler))
                self.assertEqual((run.chip.watch_exc, run.chip.watch_return), ([], {}))

        def watch_main(run):
            run.chip.add_call_watch(0xC0, SimpleNamespace(on_entry=lambda chip: 1, on_return=None))

        run = self.run_reset(lambda kind, **options: plain(kind, prepare=watch_main, **options), ("bx", "flash"), 20,
                             ((0, 1),), regs=(("lr", 0x101),), **self.OPTIONS[0])
        self.assertEqual((len(run.starts), [len(calls) for calls in run.chip.watch_return.values()]), (2, [1]))


class HigherPriority(unittest.TestCase):
    VARIANTS = ("preempt", "tail_chain")
    MODELS = (("word", 16), ("line", 16), ("line", 8))
    POP_TWO = [PUSH_R5_LR, ALU, POP_R5_PC]
    SPANS = [(BX, 0x10C, 22, 24, 27), (POP, 0x10C, 23, 25, 30), (POP_TWO, 0x10C, 24, 26, 32),
             (BX, 0x10E, 24, 24, 27), (POP, 0x10E, 25, 25, 30), (POP_TWO, 0x10E, 26, 26, 32),
             (BX, ROM_BASE, 20, 20, 23), (POP, ROM_BASE, 21, 21, 26), (POP_TWO, ROM_BASE, 22, 22, 28)]

    def run_one(self, handler, at, arrivals, tail=BX, priorities=((0, 0x80), (1, 0x40)), **options):
        return Run({0xC0: MAIN, at: handler, TAIL: tail}, ((0, at), (1, TAIL)), priorities=priorities,
                   pends=((0, 0), *((1, arrival) for arrival in arrivals)), regs=(("r5", 0x55),), **options)

    def counts(self, run):
        return {name: n for name, n in run.chip.return_counts.items() if n}

    def spans(self):
        for model, line in self.MODELS:
            for handler, at, start, execute, executed in self.SPANS:
                for busy in (0, 1):
                    options = dict(model=model, flash_line_bytes=line, refill=(1, busy), ws=2)
                    yield options, handler, at, start, execute, executed, executed + (2 * busy if at < ROM_BASE else 0)

    def test_where_a_higher_priority_is_taken_around_the_returning_instruction(self):
        found = 0
        for options, handler, address, start, execute, executed, end in self.spans():
            for variant in self.VARIANTS:
                for at in (*range(start, end + 18), execute + 0.5, executed - 0.5):
                    if at <= start:
                        then, counted = ("entry", SECOND, start + 18), {}
                    elif at <= execute:
                        then, counted = ("entry", SECOND, execute + 18), {"stall": 1}
                    elif at < executed and handler is not BX:
                        then, counted = ("entry", SECOND, math.ceil(at) + 18), {"pop": 1}
                    elif at <= end:
                        then, counted = None, {"branch" if at < executed else "end": 1}
                    else:
                        then, counted = ("return", FIRST, end + 16), {"unstacking": 1} if at <= end + 16 else {}
                    if then is None or (variant == "tail_chain" and start < at <= end):
                        then = ("tail", SECOND, end + 8)
                    run = self.run_one(handler, address, (at,), return_arrival=variant, **options)
                    case = (options, hex(address), handler, variant, at)
                    self.assertEqual(run.log[:2], [("entry", FIRST, 18), then], case)
                    self.assertEqual(self.counts(run), counted, case)
                    returned = [entry[1] for entry in run.log if entry[0] == "return"]
                    self.assertEqual(sorted(returned), [SECOND] if then[0] == "tail" else [FIRST, SECOND], case)
                    chip = run.chip
                    self.assertEqual((chip.active, chip.reg("sp"), chip.reg("pc"), chip.reg("r5"), chip.findings),
                                     ([], STACK_TOP, 0xD0, 0x55, []), case)
                    found += counted.get("pop", 0)
        self.assertEqual(found, 2 * 3 * 2 * 3 * (6 + 7))

    def test_the_thread_resumes_later_when_the_return_is_preempted(self):
        thread = {"preempt": {24: 92, 25: 94, 26: 94, 27: 95, 28: 96, 31: 99, 32: 66, 34: 66},
                  "tail_chain": {24: 92, 25: 66, 26: 66, 27: 66, 28: 66, 31: 66, 32: 66, 34: 66}}
        for variant, times in thread.items():
            for at, resumed in times.items():
                run = self.run_one(self.POP_TWO, 0x10C, (at,), tail=[ALU, BX_LR], ws=2, model="word", refill=(1, 1),
                                   return_arrival=variant)
                self.assertEqual(run.log[-1][2], resumed, (variant, at))
                self.assertEqual(run.chip.fetch_counts["busy_branches"], 2, (variant, at))

    def test_an_equal_or_lower_priority_always_tail_chains_and_is_counted_on_its_own(self):
        for options, handler, address, start, execute, executed, end in self.spans():
            for variant in self.VARIANTS:
                for priority in (0x80, 0xC0):
                    for at in (start, start + 1, executed - 1, executed, end):
                        run = self.run_one(handler, address, (at,), priorities=((0, 0x80), (1, priority)), tail=[SELF],
                                           return_arrival=variant, cycles=70, **options)
                        self.assertEqual(run.log[1:], [("tail", SECOND, end + 8)], (options, variant, priority, at))
                        self.assertEqual(self.counts(run), {"tail": 1} if at > start else {})

    def test_only_the_arrival_that_tail_chains_is_counted(self):
        body = {0xC0: MAIN, 0x10C: BX, TAIL: BX, OUTER: BX}
        vectors = ((0, 0x10C), (1, TAIL), (2, OUTER))
        options = dict(ws=0, model="uniform", cycles=80)
        for pends, counted in ((((0, 0), (1, 18), (2, 20)), {}), (((0, 0), (2, 18), (1, 20)), {"tail": 1}),
                               (((0, 0), (1, 20), (2, 20)), {"tail": 1}), (((0, 0), (0, 20)), {"tail": 1}),
                               (((0, 0), (1, 18), (1, 20)), {}), (((0, 0), (1, 20), (1, 30), (2, 30)), {"tail": 2})):
            run = Run(body, vectors, pends=pends, **options)
            self.assertEqual(self.counts(run), counted, pends)
        level = [1]
        run = self.run_one(BX, 0x10C, (), events=((30, lambda run: level.clear()),), **options,
                           prepare=lambda run: run.chip.irq_line(0, lambda: bool(level)))
        self.assertEqual((run.log[1], self.counts(run)), (("tail", FIRST, 27), {}))

    def test_block_mode_counts_an_arrival_after_the_start_of_the_returning_instruction(self):
        for at in range(17, 28):
            run = self.run_one([ALU] * 8 + [BX_LR], 0x10C, (at,), priorities=(), ws=0, model="uniform",
                               take_point="block")
            self.assertEqual((run.log[1], self.counts(run)), (("tail", SECOND, 33), {"tail": 1} if at > 24 else {}), at)

    def test_arrivals_in_a_stacking_or_a_tail_chain_are_counted(self):
        body = {0xC0: MAIN, 0x10C: BX, TAIL: BX, OUTER: BX}
        vectors = ((0, 0x10C), (1, TAIL), (2, OUTER))
        options = dict(ws=2, model="word", refill=(1, 1), cycles=160)
        for at, entered, n in ((0, None, 0), (1, 36, 1), (18, 36, 1), (19, 39, 0)):
            for priority in (0x40, 0x80):
                run = Run(body, vectors, priorities=((0, 0x80), (2, priority)), pends=((0, 0), (2, at)), **options)
                if priority == 0x40 and at:
                    self.assertEqual(run.log[1], ("entry", THIRD, entered), at)
                self.assertEqual(run.chip.return_counts["stacking"], n if priority == 0x40 else 0, (at, priority))
        for at, entered, n in ((30, 55, 1), (37, 55, 1), (38, 58, 0)):
            run = Run(body, vectors, priorities=((0, 0x80), (1, 0x80), (2, 0x40)), pends=((0, 0), (1, 23), (2, at)),
                      **options)
            self.assertEqual((run.log[:3], run.chip.return_counts["stacking"]),
                             ([("entry", FIRST, 18), ("tail", SECOND, 37), ("entry", THIRD, entered)], n), at)

    def test_a_restarted_return_can_be_preempted_again(self):
        run = self.run_one(POP, 0x10C, (20, 49), tail=[ALU, BX_LR], ws=0, model="uniform")
        self.assertEqual(run.log, [("entry", FIRST, 16), ("entry", SECOND, 36), ("return", SECOND, 56),
                                   ("entry", SECOND, 72), ("return", SECOND, 92), ("return", FIRST, 113)])
        self.assertEqual(self.counts(run), {"pop": 1, "unstacking": 1})
        run = self.run_one(POP, 0x10C, (20, 58), tail=[ALU, BX_LR], ws=0, model="uniform")
        self.assertEqual(run.log, [("entry", FIRST, 16), ("entry", SECOND, 36), ("return", SECOND, 56),
                                   ("entry", SECOND, 74), ("return", SECOND, 94), ("return", FIRST, 115)])
        self.assertEqual((self.counts(run), run.chip.reg("sp")), ({"pop": 2}, STACK_TOP))

    def test_the_charge_of_the_uniform_model_counts_as_the_stall(self):
        for take_point in ("instr", "block"):
            for ws, stall in ((2, 2), (0.5, 0.5)):
                start = 16 + 2 * (1 + ws)
                for at, counted, taken in ((start + stall / 2, {"stall": 1}, start + stall),
                                           (start + stall, {"stall": 1}, start + stall),
                                           (start + stall + 1, {"branch": 1}, None)):
                    run = self.run_one(BX, 0x10C, (at,), tail=[SELF], ws=ws, model="uniform", take_point=take_point)
                    self.assertEqual(self.counts(run), counted, (take_point, ws, at))
                    self.assertEqual(run.log[1][0], "tail" if taken is None else "entry")
                    self.assertAlmostEqual(run.log[1][2], (start + stall + 9) if taken is None else taken + 16, 3)

    def test_block_mode_takes_an_arrival_before_the_returning_instruction_at_its_start(self):
        for variant in self.VARIANTS:
            for handler, start, executed in (([ALU] * 8 + [BX_LR], 24, 27), ([PUSH_R5_LR, ALU, POP_R5_PC], 20, 26)):
                for at in range(17, executed + 1):
                    run = self.run_one(handler, 0x10C, (at,), ws=0, model="uniform", take_point="block",
                                       return_arrival=variant)
                    if at <= start:
                        then = ("entry", SECOND, start + 16)
                    elif variant == "preempt" and start == 20 and at < executed:
                        then = ("entry", SECOND, at + 16)
                    else:
                        then = ("tail", SECOND, executed + 6)
                    self.assertEqual(run.log[1], then, (variant, at))
                    self.assertEqual(sum(run.chip.return_counts.values()), int(at > start))
                    self.assertEqual((run.chip.reg("sp"), run.chip.reg("pc"), run.chip.reg("r5")),
                                     (STACK_TOP, 0xD0, 0x55))

    def test_primask_set_by_the_handler_prevents_the_preemption(self):
        for take_point in ("instr", "block"):
            run = self.run_one([CPSID_I, ALU, BX_LR], 0x10C, (21,), ws=1, model="uniform", take_point=take_point)
            self.assertEqual((run.log[1:], self.counts(run), run.chip.pending), ([("return", FIRST, 40)], {}, 2))

    def test_stops_of_the_run_inside_the_preempted_return_change_nothing(self):
        for variant in self.VARIANTS:
            for at in range(20, 52):
                for options in (dict(ws=2, model="word", refill=(1, 1)),
                                dict(ws=0, model="uniform", take_point="block")):
                    whole, cut = (self.run_one(self.POP_TWO, 0x10C, (at,), return_arrival=variant, cycles=120,
                                               step=step, **options) for step in (None, CYCLE))
                    if options["model"] == "word":
                        self.assertEqual(whole.log, cut.log, (variant, at))
                        self.assertEqual(whole.chip.return_counts, cut.chip.return_counts)
                    self.assertEqual((cut.chip.reg("sp"), cut.chip.reg("pc")), (STACK_TOP, 0xD0))

    def test_a_call_watch_of_the_handler_closes_once_at_the_completed_return(self):
        for variant, closed in (("preempt", 79), ("tail_chain", 34)):
            calls = []

            def watch(run):
                run.chip.add_call_watch(0x10C, SimpleNamespace(
                    on_entry=lambda chip: calls.append("entry") or 1,
                    on_return=lambda chip, token: calls.append(run.cycles(chip.now()))))

            self.run_one(self.POP_TWO, 0x10C, (27,), tail=[ALU, BX_LR], ws=2, model="word", refill=(1, 1),
                         prepare=watch, return_arrival=variant)
            self.assertEqual(calls, ["entry", closed], variant)

    def test_a_reset_after_a_higher_priority_arrival_in_the_return(self):
        for variant, at in (("preempt", 44), ("tail_chain", 42)):
            run = self.run_one(self.POP_TWO, 0x10C, (25,), ws=2, model="word", refill=(1, 1), return_arrival=variant,
                               events=((40, lambda run: run.chip.request_reset("watchdog")),), boot_delay_ps=MS,
                               cycles=MS / CYCLE + 200)
            self.assertEqual([run.cycles(t) for t, _ in run.chip.resets], [at])
            self.assertEqual((run.chip.active, run.chip.pending, run.chip.reg("sp")), ([], 0, STACK_TOP))

    def test_an_event_in_the_tail_chain_is_applied_after_it(self):
        body = {0xC0: MAIN, 0x10C: BX, TAIL: BX, OUTER: BX}
        vectors = ((0, 0x10C), (1, TAIL), (2, OUTER))
        for busy in (0, 1):
            end = 27 + 2 * busy
            options = dict(ws=2, model="word", refill=(1, busy))
            for at in (end + 1 / CYCLE, end + 1, end + 7, end + 8):
                run = Run(body, vectors, priorities=((0, 0x80), (1, 0x80), (2, 0x40)), pends=((0, 0), (1, 23), (2, at)),
                          **options)
                self.assertEqual(run.log[:3], [("entry", FIRST, 18), ("tail", SECOND, end + 8),
                                               ("entry", THIRD, end + 8 + 18)], (busy, at))
                run = Run(body, vectors, pends=((0, 0), (1, 23), (2, at)), **options)
                self.assertEqual([entry[:2] for entry in run.log],
                                 [("entry", FIRST), ("tail", SECOND), ("tail", THIRD), ("return", THIRD)], (busy, at))
                run = Run(body, vectors, pends=((0, 0), (1, 23)), boot_delay_ps=MS, cycles=MS / CYCLE + 50,
                          events=((at, lambda run: run.chip.request_reset("x")),), **options)
                self.assertEqual((run.log, [run.cycles(t) for t, _ in run.chip.resets]),
                                 ([("entry", FIRST, 18), ("tail", SECOND, end + 8)], [end + 8]), (busy, at))

    def test_arrivals_in_the_unstacking_are_counted_when_they_are_taken_after_it(self):
        for options, _, kind, start, end in cases(NESTED):
            for at, n in ((end, 0), (end + 1, 1), (end + 16, 1), (end + 17, 0)):
                run = nested(kind, pends=((0, 0), (1, INNER), (2, at)), priorities=((0, 0x40),), **options)
                self.assertEqual(run.chip.return_counts["unstacking"], n, (options, kind, at))
            run = nested(kind, pends=((0, 0), (1, INNER), (2, end + 1)), priorities=((0, 0x40), (2, 0x40)), **options)
            self.assertEqual(self.counts(run), {}, (options, kind))

    def test_a_nested_return_is_preempted_like_a_plain_one(self):
        for options, vector, kind, start, end in cases(NESTED):
            stall = 2 if vector and kind[1] == "flash" else 1 if options["ws"] == 1 and kind[1] == "flash" else 0
            execute = start + stall
            busy = 2 * options["refill"][1] if vector and kind[1] == "flash" else 0
            for variant in self.VARIANTS:
                for at in (execute, execute + 1, end - busy - 1, end - busy):
                    if options.get("take_point") == "block" and at <= start:
                        continue
                    if at <= start:
                        then = ("entry", THIRD, start + 16 + vector)
                    elif variant == "tail_chain" or at == end - busy or (at > execute and kind[0] == "bx"):
                        then = ("tail", THIRD, end + 6 + vector)
                    else:
                        then = ("entry", THIRD, at + 16 + vector)
                    run = nested(kind, pends=((0, 0), (1, INNER), (2, at)), priorities=((0, 0x80), (1, 0x40)), tail=BX,
                                 cycles=300, return_arrival=variant, **options)
                    self.assertEqual(run.log[2], then, (options, kind, variant, at))
                    self.assertEqual((run.chip.active, run.chip.reg("sp"), run.chip.reg("pc")), ([], STACK_TOP, 0xD0))
                    self.assertEqual(len(run.log), 6 if then[0] == "entry" else 5)

    def test_a_later_arrival_in_the_returning_instruction_still_decides_the_tail_chain(self):
        for take_point in ("instr", "block"):
            for variant in self.VARIANTS:
                run = Run({0xC0: MAIN, 0x10C: BX, TAIL: BX, OUTER: BX}, ((0, 0x10C), (1, TAIL), (2, OUTER)), ws=0,
                          model="uniform", priorities=((0, 0x80), (1, 0x40)), pends=((0, 0), (1, 19), (2, 20)),
                          take_point=take_point, return_arrival=variant)
                self.assertEqual(run.log, [("entry", FIRST, 16), ("tail", THIRD, 27), ("tail", SECOND, 38),
                                           ("return", SECOND, 59)])

    def test_the_option_has_two_values_and_the_default_preempts(self):
        self.assertEqual(Config().return_arrival, "preempt")
        for value in ("late", "", None, True):
            with self.assertRaises(ValueError):
                make_chip({}, return_arrival=value)


if __name__ == "__main__":
    unittest.main()
