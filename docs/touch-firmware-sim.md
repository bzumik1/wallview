# Touch firmware simulator (CST226SE)

Status: milestone 2 of the implementation (issue #67, phase 1 of #66): engine and Cortex-M0 system model, the
vendor image and image S running from reset with the peripheral and host models, the per-function models of
`tools/touchfw/re/emu/` checked inside whole runs, the open test firmware with its self-tests and engine mutants,
the fault-injection matrix, the twin of the recording tool, the lockstep runner with both output profiles and
re-synchronisation, the mutation framework, the interrupt sweep and the QEMU cross-check. The time-model fit waits
for recorded data (plan steps S6-S8). Tags as in the other touch documents: **[C]** confirmed, **[I]** inferred,
**[U]** unknown; "[C, sim]" marks an observation of the simulator, not of the chip.

## Purpose

A "virtual chip" for the Hynitron CST226SE touch controller:

- runs a complete flash image (the vendor image, image S of the development panel, or our own build) together with the ROM dump, from the reset vector, with models of the peripherals on the live code path;
- drives it the way the host does (the kernel driver's I²C transactions, the recording tool, the INT pin);
- feeds the analog front end from synthetic touch scenarios or from raw frames recorded read-only on the panel;
- runs two images in lockstep on the same input and reports every difference the host can see.

Most firmware development and tuning then happens offline, and the single development panel is used only for final validation. Vendor images and the ROM are read from the git-ignored `local/` at run time. No vendor binary, dump or listing is committed, and no data table except one: `tools/touchfw/re/sim/vendor_params.json` describes the vendor configuration the simulator needs (panel wiring and I²C bus address, the values documented in [touch-firmware-config.md](touch-firmware-config.md) §2-3), and `tools/touchfw/re/sim/test_vendor_params.py` compares it with the local vendor and S images. Models written from the disassembly of vendor code live under `tools/touchfw/re/sim/` and are marked as such. The simulator engine in `tools/touchfw/sim/` runs without them on the open test firmware; runs of vendor images need the wiring parameters from `tools/touchfw/re/sim/`.

The ROM dump has no public source. It was read from the chip with the project's trampoline procedure ([touch-controller.md](touch-controller.md), ROM read of 2026-11-30), which writes the touch controller's flash and carries its risk, so every user needs their own dump in `local/firmware/hynitron/rom/rom.bin`.

## Files

| Path | Content | Provenance |
|---|---|---|
| `tools/touchfw/sim/chip.py` | CPU (unicorn 2.1.4, Cortex-M0 model), memory map with read-only code, ARMv6-M instruction guard, optional alignment check, NVIC with level and pulse lines, exception entry and return with tail-chaining, `wfi` and deep sleep, faults and lockup, reset line and boot window, cycle and time accounting, event queue, call watches, frame-boundary stops, instruction and MMIO listeners | our own |
| `tools/touchfw/sim/periph.py` | timer and watchdog, GPIO and INT, system block, analog front end (digital part, trigger and busy variants), I²C slave event model (STOP, timing and wake variants, abort) | our own, from the register use documented in [touch-firmware.md](touch-firmware.md) §6-8 and the reference |
| `tools/touchfw/sim/host.py` | I²C master with a bus timeout and host programs: mainline driver (probe with its abort paths, per-edge report read and acknowledge), frame counter reads, scripted commands | bus sequences of the GPL-2.0 mainline driver; no code |
| `tools/touchfw/sim/recording.py` | twin of the recording tool `cstfw-rec` (`record`, `restore`, `reset`), batches, trace output | follows the tool's C source (`tools/touchfw/cstfw.c`) and [touch-raw-recording.md](touch-raw-recording.md) |
| `tools/touchfw/sim/lockstep.py` | host-visible event streams, comparison, lockstep of two systems, complete state transfer (re-synchronisation), deep recorder | our own |
| `tools/touchfw/sim/mutate.py` | Thumb-1 and data mutation operators, stratified sampling, single-arm runs against a cached reference, verdict classes, the V4 gate | our own |
| `tools/touchfw/sim/sweep.py` | an interrupt forced at every instruction boundary of an address range (`instr` mode) | our own |
| `tools/touchfw/sim/attest.py`, `tools/touchfw/sim/attestation/` | source hash of `tools/touchfw/sim/` and `tools/touchfw/re/`, the attestation files written by `verify-all` and the CI check | our own |
| `tools/touchfw/sim/frontend.py` | `PanelModel` interface, a constant model and an affine fallback with test fingers | our own |
| `tools/touchfw/sim/system.py`, `core_scenarios.py`, `matrix.py`, `cstsim.py` | system assembly, the engine's scenarios, the fault-injection matrix, the command line | our own |
| `tools/touchfw/sim/tests/` | self-tests (`test_core.py`, `test_fetch.py` for the flash fetch models, `test_return.py` for arrivals around an exception return, `test_lockstep.py`), the engine mutant list (`engine_mutants.py`), the QEMU cross-check (`qemu_cross.py`), the open test firmware `fw/testfw.c` and its builder `fwbuild.py` (clang, output in `out/touchfw-sim/tests/`) | our own; the test program was written by a session listed in the exposure register and is not a starting point for the firmware |
| `tools/touchfw/sim/requirements.txt` | `unicorn==2.1.4`, `capstone==5.0.7` with all wheel hashes | |
| `tools/touchfw/sim/stimulus.py`, `scenarios.py`, `replay.py`, `simmetrics.py`, `params-default.json` | frame source, scenario catalogue, replay, metrics (signal-processing expert, section below) | our own |
| `tools/touchfw/re/sim/vendor_params.json` | panel wiring and interface constants (TX/RX pin tables, channel registers, INT bit, I²C address; addresses as hex strings) | describes the vendor firmware ([touch-firmware-config.md](touch-firmware-config.md) §2-3) |
| `tools/touchfw/re/sim/test_vendor_params.py` | local check: `vendor_params.json` against the vendor and S images (skips without them) | describes the vendor firmware |
| `tools/touchfw/re/sim/insitu.py` | adapters that run the `re/emu` models inside a whole run (V2), with one planted fault per adapter | describes the vendor firmware |
| `tools/touchfw/re/sim/mutants.py` | V4 population of the vendor image: live functions, the stratified sample, the calibration images Δ1-Δ4 from `diff(vendor, S)` and the one-byte sweep images | describes the vendor firmware |
| `tools/touchfw/re/sim/study_hold.py`, `simdeep.py` | hold study and deep metrics (signal-processing expert) | describes the vendor firmware |

## Usage

Run from the repository root with `out/venv/bin/python -B` (`pip install --require-hashes -r
tools/touchfw/sim/requirements.txt`). Vendor images are looked up in `local/firmware/hynitron/` or in the directory
named by `TOUCHFW_LOCAL`. All outputs go to `out/touchfw-sim/` (git-ignored).

| Command | What it does |
|---|---|
| `tools/touchfw/sim/cstsim.py selftest` | V1: core tests on the open test firmware (no vendor files; needs clang with the ARM target) |
| `tools/touchfw/sim/tests/engine_mutants.py [--set listed\|fresh\|review2\|resync\|fetch\|return\|all]` | V1: engine mutants; the unmutated copy must pass, a no-op control must survive, each mutant must fail a core or lockstep test |
| `tools/touchfw/sim/tests/qemu_cross.py` | V1: the open test programs on `qemu-system-arm -M microbit` against the simulator, with a negative control (development tool) |
| `tools/touchfw/sim/cstsim.py run --image S --scenario standard [--opt key=value ...]` | one run; writes `capture.txt` (touchprobe format plus the 28 report bytes), `mmio.txt` and `summary.json` |
| `tools/touchfw/sim/cstsim.py check --images vendor S [--scenarios standard targeted] [--fault]` | V2: the per-function models inside whole runs; `--fault` plants each adapter's error and exits 0 only if all are caught |
| `tools/touchfw/sim/cstsim.py record --image S --batch short\|U [--runs 'reset;1,10,300,early'] [--opt ...]` | twin of the recording tool: `record.txt` (the tool's output), `trace.json` (format 2, below), `summary.json` |
| `tools/touchfw/sim/cstsim.py twin [--out out/touchfw-sim/twin/]` | the twin trace set the fake-bus test of `tests/touchfw/` replays (12 variant files on S and the vendor image, 57 runs) and `manifest.json` with the simulator source hash, image sha256 and the sha256 of each trace |
| `tools/touchfw/sim/cstsim.py lockstep --a vendor --b S [--profile host\|deep] [--resync] [--b-opt ...]` | two images on the same host script and panel; `divergence.json`, the candidate's `mmio.txt` and `coverage.txt`, in `deep` also the reference's and `frames.jsonl` |
| `tools/touchfw/sim/cstsim.py mutate --population calibration\|sample [--functions ...] [--scenarios ...] [--jobs N]` | V4 on the vendor image (default scenarios `standard`, `targeted`, `edges`, `palm`, `recal`, `i2c`); `--triage FILE` classifies the mutants a previous run did not kill at host level |
| `tools/touchfw/sim/cstsim.py matrix --image S [--quick] [--json FILE]` | V8: the fault-injection matrix; exits 1 on any unexpected outcome |
| `tools/touchfw/sim/cstsim.py verify-all --tier quick\|full` | runs the tier and writes `tools/touchfw/sim/attestation/<tier>.json` |
| `python -B -m unittest discover -s tools/touchfw/re/sim` | local check of `vendor_params.json` against the vendor and S images |

Model options (`--opt`): `trigger` (`H-a`, `H-b`, `H-c`, `H-d`), `busy` (`restart`, `ignore`, `queue`), `watchdog_k`,
`reload_restarts`, `stop_event`, `i2c_timing` (`stretch`, `deadline`), `ram_policy` (`zero`, `kept`, `random`),
`ram_seed`, `boot_residue` (`none`, `checksum`), `take_point` (`block`, `instr`), `alignment_check`, `f_cpu_hz`,
`flash_fetch_ws`, `flash_ws_model` (`uniform`, `word`, `line`), `flash_refill_branch` and `flash_refill_busy` (0, 1),
`flash_line_bytes` (8, 16), `return_arrival` (`preempt`, `tail_chain`), `q_listen_us`, `timer_unit_us`, `timer_fixed_us`, `host_latency_us`, `bus_timeout_ms` (1000),
`irq_lines` (`level`, `pulse`), `wake_nack`, `d81_us` (duration of the `0x40001086` = `0x81` conversion; 0 = unknown,
0.771 ms with a finding), `timer_after_wake` (`reload`, `resume`).

Engine scenarios (`--scenario`): `idle`; `standard` (fingers, palm blob, corner, negative image, `D1 05`/`D1 06`,
proximity, counter reads); `watchdog` (`D1 0E`); `targeted` (strong and weak fingers, clamped palm node, fast
swipes, hover ramp); `edges` (corners including (0, 0), fingers along all four edges, a diagonal across the panel);
`palm` (non-uniform large blobs that trigger the palm hold-off, proximity on, off and on with hover ramps);
`recal` (a 6 s hold and a long negative image); `i2c` (the recording twin's `reset`, `record 4`, `15`, `5` and `0`,
then odd transfers: address only, read without register, one-byte write, long reads, unknown registers, the
`0xD04B` register, `D1 05` with reads during the sleep, `D1 06`, `D1 0E`); `sleepreads` (`D1 05`, 20 counter
reads, `D1 06`); `probe72` (twin of probe runs 72/73); `mode6stay` (E8b).

## Design

### CPU and system model

unicorn runs the instructions; everything around them is written in Python [C, sim E1-E3, E9 of the plan]:

- **Instruction set.** Each new instruction is decoded once with capstone; anything outside ARMv6-M (32-bit
  encodings other than `bl`, `mrs`, `msr`, barriers and `udf.w`; `cbz`, `cbnz`, `it`) is a HardFault and a finding
  at the instruction's own address, because unicorn's Cortex-M0 model executes Thumb-2. In `block` mode the first
  encounter installs a code hook on that address and re-translates the block, so the instructions before it run.
- **Exceptions.** Stacking of r0-r3, r12, lr, pc, xPSR with 8-byte realignment, EXC_RETURN `0xFFFFFFF9`/`F1`,
  IPSR, 2-bit priorities, PRIMASK, nesting and tail-chaining; HardFault on invalid EXC_RETURN, unmapped access,
  instruction guard or (optional) alignment violations; a fault inside HardFault is a lockup and ends the run. SVCall
  and `bkpt` end the run with a finding; `msr control` is not flagged at the instruction, only by the later
  `0xFFFFFFFD` return.
- **Interrupt lines.** IRQ1, IRQ3 and IRQ4 are level lines by default (`irq_lines=level`, G-SIM-25): timer status
  bit 0; AFE status bit 7 while bit 8 of `0x40001080` is set; an I²C event outstanding while bit 7 of `0x40002002`
  is set. As on ARMv6-M the NVIC latches: a line pends when its source asserts, and is sampled again at exception
  return, at ISER and at ICPR writes and after every write to a peripheral register (so enabling bit 8 of
  `0x40001080` while status bit 7 is set pends IRQ3 at once), so a handler that does not acknowledge is entered
  again; a pending bit stays
  set when the source goes away before the handler runs. `irq_lines=pulse` pends once per event. IRQ2 (deep-sleep
  wake) is a pulse.
- **Take point.** `block` (default, fast): an interrupt raised by a timed event is taken at the next
  translation-block boundary; one made pending by a single store (NVIC, I²C, AFE register) is taken after that
  store, any other instruction (loads, `stm`, `push`) falls back to the next block boundary. `instr`: a
  per-instruction hook takes every interrupt at the first instruction boundary at which it is takeable, also after
  `cpsie`. Two arms of any comparison must use the same take point (V8).
- **Arrivals around an exception return.** The decision between a tail-chain and the unstacking falls at the end of
  the returning instruction (`bx lr`, `pop {..., pc}`), with its fetch stall and its refill; in `block` mode at the
  end of the block that it closes. Let E be that moment:
  - Every event due up to and including E is applied first, at its own time, unless one of them preempts the returning
    instruction (`return_arrival`, below). A pending interrupt above the target
    priority then tail-chains: its handler starts at E + 6 (+ N for the vector in the `word` and `line` models). A
    level line that such an event releases is not entered again. Before 2026-12-10 these events were applied after
    the unstacking: the interrupt started at E + 32, 26 cycles later, and a released line was entered once too often.
  - An event in the unstacking, after E and up to E + 16, is applied at E + 16. The unstacking is never abandoned, and
    the interrupt then pays a full entry, so its handler starts at E + 32 (+ N) [I]. In the same way an event in the
    6 cycles of a tail-chain is applied after them, and an interrupt of higher priority then pays a full entry; a late
    arrival into a tail-chain or a stacking is not modelled [I].
  - When one of the events due up to E resets the chip (watchdog, reset line), the return ends there: nothing is
    unstacked and there is no `exception_return` notification. The reset has the time E. A reset drops all open call
    watches, so a handler or function that it ends never reports a return. An interrupt that an event of another owner
    than `chip` pends after the reset but not later than E stays pending after the boot; the peripherals do not do this.
  - When one of these events sets `chip.stopped`, nothing tail-chains: the return is completed, or in `preempt` the run
    stops before the repeated returning instruction when a higher-priority interrupt arrived as well. Both states can
    go on.
  - `chip.t` in a callback of these events, and so the time of a `notify` there, is E; `event_now()` is the time of the
    event. A level line that rises there without `pend_irq` is sampled only at E, so it tail-chains in both variants
    and no counter below sees it.
  - The events up to E are applied also when the limit of `run()` lies inside the returning instruction, so `run()` can
    return with an event applied that lies up to E, after its limit. An event scheduled afterwards is not applied
    before that one.
  - Source: the ARMv6-M ARM (DDI 0419E, B1.5.12) makes it IMPLEMENTATION DEFINED how far into an exception return
    sequence tail-chaining can be performed, allows it even after some loads of the unstacking without requiring it,
    and does not specify the point at which an arriving asynchronous exception is recognised. The Cortex-M0 TRM
    (DDI 0432C, 3.6.1) says that the processor implements tail-chaining and late arrival, but gives no point. E as
    the last moment is therefore inference [I] (G-SIM-33).
    The model can be wrong in both directions, and in a comparison both directions can hide that our image is late:
    - The chip still tail-chains after E: the model is late for an arrival in the unstacking, by up to about 26
      cycles. On our image that is safe. On the vendor image it makes the vendor look late and gives ours a margin
      that does not exist.
    - The chip decides before E: the model is up to 26 cycles early for an arrival between that point and E. Here the
      two images change places.
  - **Higher priority: option `return_arrival`.** An interrupt above the priority of the running handler that arrives
    up to the start of the returning instruction is taken before it. After that the option decides. An interrupt of
    equal or lower priority cannot preempt and always tail-chains.

    | Arrival | `preempt` (default) | `tail_chain` |
    |---|---|---|
    | in the fetch stall, its end included | taken at the end of the stall, before the instruction | tail-chain at E |
    | in the execution of `pop {..., pc}`, before its last moment | taken at the next full cycle; SP is restored and the whole `pop` runs again after the nested return | tail-chain at E |
    | in the execution of `bx lr` (or another branch) | tail-chain at E | tail-chain at E |
    | at the end of the execution or in the refill | tail-chain at E | tail-chain at E |

    - Why `preempt` is the default: the manuals support it best. The TRM (DDI 0432C, 3.6.1) says that the processor
      abandons any load-multiple or store-multiple to take any pending interrupt and restarts it from the beginning;
      the ARMv6-M ARM (B1.5.10) counts `pop` among these instructions and describes how the base register and a PC that
      is already loaded are restored. An instruction in its fetch stall has not started. No manual names a returning
      `pop` in this rule, so this is inference [I].
    - `bx lr` is no load-multiple, so it completes. From the end of the execution nothing is left to abandon. Both rows
      are inference [I] and equal in both variants.
    - No other `ldm`, `stm`, `push` or `pop` is abandoned in the model, in either variant.
    - The error for each arrival when the chip preempts and the run uses `tail_chain`: the handler starts up to 10
      cycles too early, and everything after the return comes far earlier, because the nested return, the second run of
      the returning instruction and the own unstacking are missing. In `word` N = 2 b1 p1 with `push {r4, lr}; alu;
      pop {r4, pc}` and an interrupting handler of 24 cycles, the thread continues 28 cycles too early for an arrival
      in the stall and 29 to 34 cycles too early for one in the `pop`. The same holds for all that the thread does next
      (`cb_row`, `publish`, the INT edge), and the errors of several arrivals add up. When the chip tail-chains and the
      run uses `preempt`, the model is late by the same amounts. These figures are an example, not a bound: the thread
      error is 26 cycles plus the time from the start of the returning instruction to the preemption, so a wider `pop`
      gives more.
    - In the `uniform` model the charge N at the start of the instruction counts as the stall.
    - In `block` mode a higher-priority arrival in the last block, but not after the start of the returning
      instruction, is taken at that start, in both variants. It can so be late by the length of the block, as everywhere
      in this mode; `block` stays out of the gate.
  - **Counters.** `chip.return_counts` counts over a run, across resets, in both variants and take points:
    - `stall`, `pop`, `branch` (execution of `bx lr`) and `end` (end of the execution and refill): returns in which a
      higher-priority interrupt became takeable in the returning instruction, by the place of the first such arrival.
      A restarted return counts again. The counters need no fetch stall, so they also see a returning instruction
      whose word was already fetched, and one in ROM.
    - `tail`: tail-chains into an interrupt of equal or lower priority than the returning handler that arrived after the
      start of the returning instruction, up to E.
    - `unstacking`: exceptions taken right after an unstacking because they arrived in it.
    - `stacking`: exceptions of higher priority taken right after a stacking or a tail-chain because they arrived in it.
  - **Gate rule.** Every comparison reads these counters for both images. An error for each arrival adds up over a run
    (a saved or lost cycle also moves everything after it), so a count times the error is a bound only within one frame.

    | Counter | Error of the model | Our image | Vendor image |
    |---|---|---|---|
    | `stall`, `pop` | the two variants, above | the corner has to pass in both variants | the same |
    | `branch`, `end` | equal in both variants. If the chip preempts there, the model is early: the handler up to 10 cycles, the thread 26 cycles plus the time from the start of the returning instruction to the arrival | no pass by the variants alone: the margin has to cover that error at each such arrival, or the arrival is judged by hand | safe, no action |
    | `tail` | none if the chip decides at E. If it decides earlier, the model is 26 cycles early (handler and thread) | reported, no second variant: equal and lower priority always tail-chain (coordinator's decision, 2026-12-10). The remaining risk is G-SIM-33 | safe, no action |
    | `unstacking` | if the chip abandons the unstacking, the model is up to about 26 cycles late | safe, no action | up to 26 cycles for each arrival are no margin for ours |
    | `stacking` | if the chip takes a late arrival, the model is late: the handler up to 16 + N cycles, the thread 26 | safe, no action | that amount for each arrival is no margin for ours |
- **Time.** Integer picoseconds; Cortex-M0 cycle counts per instruction class (loads and stores 2, `push`/`pop` 1 + N,
  `pop {pc}` 4 + N, taken branch 3, `bl` 4, `mrs`/`msr`/barriers 4, `mov pc` 3, exception entry and return 16,
  tail-chain 6 [I]); the time of an MMIO access inside a block is the block start plus the cost of the instructions
  before it. A conditional branch costs 1 cycle and its 2 refill cycles are added when its target is the next
  instruction; they are added before the take-point check, so a branch completes before an exception is taken at
  its target and a horizon inside the refill stops there instead of running the target (in both take points; before
  2026-12-08 the refill was lost at an exception and the target ran past such a horizon). Peripheral events and host
  programs work on the scheduled time of their event (`chip.event_now()`), not on the CPU time of the block in which
  it fired, so the timer re-arms without drift and conversion end times are exact.
- **Flash wait states, `uniform` model** (default). `flash_fetch_ws` (cycles, may be fractional, default 0) is the
  cost of one flash access in
  `0x0000-0x1DFF` [I]; the option keeps its name, but since 2026-12-08 it applies to every flash access, not only
  fetches. It is added to every instruction fetched from flash and to every data read from flash (literal loads,
  `ldr`/`ldrh`/`ldrb` and `ldm`/`pop` from flash tables), because the Cortex-M0 has one AHB-Lite master and a data
  read is a flash access like a fetch. One access is one word or narrower read, so an `ldm` of n registers pays n
  times. A fetch adds `flash_fetch_ws` to the instruction's cycles, rounded once per block in `block` mode and once
  per instruction in `instr` mode; a data read adds `round(flash_fetch_ws × cycle)` ps at once. In both modes the
  stall moves the CPU time, so a horizon stop comes that much earlier and a fault's time stamp later; in `block`
  mode it also moves the time of every later instruction of the block (MMIO time stamps, `now()`), in `instr` mode
  it ends the instruction later. Reads of ROM
  and RAM addresses, and the vector fetch at exception entry and at a tail-chain (part of the 16 entry and 6
  tail-chain cycles), pay nothing. With `alignment_check` an unaligned read that traps pays nothing either, since it
  does not complete. With 0 no read hook is installed. This model is kept for continuity; it charges twice for a
  pair of 16-bit instructions and nothing for a branch refill or a vector, so it bounds nothing (G-SIM-32).
- **Flash wait states, `word` model** (#290). `flash_ws_model` `word` follows the bus of a Cortex-M0, which fetches
  32 bits at a time over one AHB-Lite master. `flash_fetch_ws` is then an integer N, the wait states of one flash
  transfer, and the model needs `take_point` `instr`. No ARM document gives the fetch timing with wait states, so
  the rules below are inference [I]; the cycle counts at N = 0 are those of the `uniform` model at 0.

  | Transfer | Charge |
  |---|---|
  | instruction in a flash word other than the last one fetched | N |
  | 32-bit instruction (`bl`, `msr`, barriers) that runs into the next word | N more |
  | data read from flash | N per word or narrower read |
  | vector of an exception entry or a tail-chain | N |
  | refill after a taken branch out of flash: `b`, `bl`, a taken conditional, `bx`/`blx`/`mov pc`/`add pc` | N × `flash_refill_branch` |
  | refill after a change out of flash that had the bus busy: `pop {pc}`, `bx`/`blx`/`mov pc`/`add pc` right after a load, exception return | N × `flash_refill_busy` |
  | ROM and RAM | 0 |

  The last word is forgotten at every non-sequential change of the program counter, also when the target lies in the
  same word, at exception entry and return, and at a reset. The refill is the one sequential word the core may have
  requested and then throws away; it is never two, and whether it is zero or one is unknown, so it is an option per
  class (both default to 1) and a comparison has to run all four combinations. A `b`, `bl` or taken conditional right
  after a load is in the first class. A refill is complete before an exception is taken at
  the target. Its cycles belong to the branch, like the two refill cycles at N = 0. The limits of the model:
  - The vector charge assumes that address 0, where the vector table lies, is flash and not a RAM or ROM alias [I].
  - An exception entry pays no refill, and it starts at an instruction boundary: on the chip it can start up to N
    cycles later, behind a transfer that is still waiting, in either image of a comparison [I].
  - A timed event (timer expiry, end of a conversion, I²C event) that falls into the fetch stall of an instruction is
    applied after that instruction. On the chip it comes before the instruction executes, and so does the interrupt
    it raises [I]. The model can therefore hide lateness or a lost wake-up. Seen with test code at `word` N = 2:
    - A `wfi` in flash: the interrupt is taken before it and makes the exit condition true, so the chip sleeps until
      the next interrupt. The model enters the `wfi` first and the same interrupt ends it at once.
    - A store to a peripheral: the interrupt is taken before it and its whole handler delays the store, also when the
      event belongs to another peripheral. The model stamps the store first.
    - `cpsid i` or `msr primask`: the interrupt is taken before the masked section, in the model after it.
    - A write to the timer's reload register cancels an expiry that is already due.
    - The returning instruction of a handler: the event is applied after the instruction, but before the tail-chain
      decision. That is the order of the chip for an interrupt that cannot preempt the handler. One of higher
      priority is taken before the instruction on the chip, with a full entry. The default variant `preempt` of
      `return_arrival` does the same; `tail_chain` does not.
  - **Check for these events.** A comparison checks, in both images, every flash instruction that paid a fetch stall:
    at least every read and write of a peripheral or of the SCS (NVIC, SCR), every `wfi`, every `cpsid i` and
    `msr primask`, and every access to RAM shared with an interrupt
    handler. Returning instructions are covered by `chip.return_counts`, also without a stall. It is a hit when any queued event that is not cancelled is due after `chip.insn_t0` and not later than
    `chip.insn_t0` plus the stall. Each hit needs both proofs, otherwise the marks after it are not valid in that
    corner [I]:
    - the event changes nothing that the instruction reads, clears or overwrites (this includes cancelling the event);
    - the event cannot raise an interrupt that can be taken there (not enabled, masked by PRIMASK, or its priority is
      not above the running one), or taking it before the instruction makes no mark late and turns no `wfi` into a
      lost wake-up.
  - Hooks for the check: `chip.next_event_time()` gives only the first event, so all of `chip.events` without
    `chip.cancelled` have to be looked at. `chip.mmio_listeners` sees only peripheral writes, not reads and not SCS
    accesses. `chip.insn_listeners` runs before the access, where `chip.cur_t0` is the end of the stall, but it does
    not run for a `wfi`. For a `wfi` the end of the stall is the time of the `sleep` notification minus the 2 cycles
    of the instruction; with SCR.SLEEPDEEP the timer has already cancelled its event by then.
  - The counts in #291 for the image of #275 at d4ddb9cc (at most 28 hits in a run) and for the vendor image (none)
    cover only accesses to peripherals and do not have the second proof. Both images have to be checked again.
  - The two flash reads of the reset vector (stack pointer and reset handler) are not charged; every image pays them
    once per reset.
  - ROM fetches cost 0 because the ROM's wait states are unknown (G-TIME-3).
  - A prefetch buffer or a wide flash is not part of it; the `line` model below shows the direction.
- **Flash wait states, `line` model.** `flash_ws_model` `line` pays N for each new line of `flash_line_bytes` (8 or
  16) and nothing for other instructions of that line. The line buffer is kept across branches, ROM code and
  exceptions, and only instruction fetches fill it; data reads, vectors and refills are charged as in the `word`
  model. That only fetches fill it is an assumption [I]: it describes a line buffer reserved for instructions. If the
  flash kept one line for all reads, a literal, a table read or a vector from another line would replace the
  instruction line, and the next instruction would pay N again. The model is informational and is meant for
  `flash_refill_branch` = `flash_refill_busy` = 0; a comparison gates on it when our image is late in it.
- **Transfer counts.** The `word` and `line` models count in `chip.fetch_counts` the flash words or lines fetched
  (`fetches`), data reads (`beats`), vectors, the taken branches per refill class (`branches`, `busy_branches`) and
  the executed `wfi`. The counts are the slope of the time in N: on a fixed path the time at N minus the time at 0 is
  N × (fetches + beats + vectors + refill × branches), with each class's own refill and with the polled passes below
  added back. Without a sleep in between this holds at every mark: an instruction is stamped (`now()` in a listener, a
  call watch or a peripheral access) after its own fetch, which `fetches` already contains, so a store has the same
  stamp offset at `%4 == 0` and at `%4 == 2`. A `wfi` that waits for an event at an absolute time absorbs the stalls
  before it, so the difference starts again at each wake-up. `chip.insn_t0` is the time before the fetch, the
  instruction boundary at which an interrupt can be taken; it equals the stamp in the `uniform` model with
  `take_point` `instr`, which stamps before its charge, and is not kept in `block` mode. Interrupts and timer events
  arrive at absolute times, so the path, the polling loops and the number of sleeps change with N; every value of N
  and of the refill options has to be simulated, never interpolated.
- **Idle polling.** A pass of a polling loop that did nothing is moved from `fetch_counts` to `chip.poll_counts`
  (`iterations` counts the passes), so that waiting is not compared as work. A pass counts as idle when a `b` or a
  taken conditional in flash jumps back to the same loop head with the same registers, flags and RAM as the last
  time, without a store outside the stack and without an exception in between. Calls and returns close no pass, so a
  loop that polls through a function is seen too. What stays in `fetch_counts`: a loop with a second backward jump
  inside, a loop that counts its passes (in a register or on the stack), a loop that keeps a changing input such as a
  timer count in a register, a pass in which an interrupt is taken (also one that ends a `wfi`), and the pass that is
  open when the counts are read. A masked interrupt that only wakes a `wfi` leaves the pass idle. A comparison has to
  look at these separately.
- **Pairing `wfi` marks.** Two images can sleep a different number of times, so a comparison pairs the `wfi` marks
  not by their index but by the interrupts taken before them: the same number of interrupts of every exception
  number. The total alone is not enough, because interrupts of different numbers can swap their order.
  Sleeps with the same interrupts before them (a masked interrupt wakes without being taken) are paired in order, and
  what is left over is unpaired.
  - The k-th interrupt of each number has to come from the same source event in both images (timer expiry, conversion,
    byte of an I²C transfer). From the first one that does not, or if the numbers differ at the end of the run, later
    marks are unpaired until the difference falls under an approved rule: one interrupt more on one side shifts every
    later pair and can hide lateness.
  - Equal interrupts do not make a true pair: in #291 one pair joined sleeps of two different rows in `main_scan`.
    Both sleeps have to be in the same loop and wait for the same thing (frame, row). If not, both are unpaired.
  - A paired mark of ours that is later counts as lateness until that mark has been inspected (the loop, the
    interrupts before it, which image slept more, the active cycles of both) and shown to fall under an approved rule.
    A difference in the number of sleeps alone explains nothing.
  - A lost wake-up is a `wfi` executed although its exit condition is already true: the interrupt came between the
    check and the `wfi`. It costs time without any work, so it is counted separately for both images, per wait (frame
    and row) and per run. Our image must have none on a wait where the vendor image has none, and not more than the
    vendor image in any run. A lost wake-up of the vendor image on one wait does not allow one of ours on another.
  - An unpaired mark is never dropped. An unpaired `wfi` of the vendor image is a sleep that our image missed, a
    regression unless it falls under an approved rule. An unpaired `wfi` of ours needs a one-to-one proof that our
    image slept where the vendor image was still awake, in a wait loop for which such a wake-up has been approved.
- **Code memory** is mapped read-only; a store to it is a `code_write` finding and a HardFault. The HardFault is a
  model choice: what the chip does with a store to a flash address is [U] (G-I2C-6), and the vendor image can make
  one through the trailer windows.
- **Sleep.** `wfi` sleeps until an enabled interrupt is pending (also with PRIMASK set); with SCR.SLEEPDEEP the
  timer stops (no watchdog in deep sleep, as measured) and an I²C address phase can raise IRQ2. The waking
  transaction is served like any other; what the chip does with it is [U]; `wake_nack` NACKs it instead.
- **Reset and boot.** SYSRESETREQ, the watchdog or the host's reset line reset the core and peripherals. While the
  host holds the line, the peripherals are held in reset and INT is released to its pull-up level at once. RAM
  follows `ram_policy`; the application starts 28 ms after reset release. The boot loader is not modelled: every
  host transaction before the application starts is refused and reported as `boot_window_traffic`, and the host
  models refuse any `0xA0xx` transaction. `boot_residue=checksum` writes what the boot loader is inferred to leave
  behind [I], after the RAM policy at power-on and at every reset: the trailer checksum word (flash `0x1dfc`, 4 bytes)
  at `report_buf` (`0x20000010`), from `vendor_params.json`. Evidence, batch F (fitted on F, in sample, image S
  only): after a reset with RAM kept, bytes 1-3 of the first `0xD000` read are always `8f 09 42` (S checksum bytes
  1-3, LE) and byte 4 is byte 4 of the last report before the reset (8 of 8). Untested: the power-on case (F saw
  only resets with RAM kept) and whether the word is the running image's checksum or a constant (needs a second
  image). The application's unused scatter table would put the word at `0x20000000` (G-BOOT-4). Default `none`.
- **Not modelled.** The I²C pin and pad set-up (`0x40001001-0x40001005`, `0x40002048`): the slave answers once its
  address register is written and INT follows bit 2 of `0x40001000` from the first write of that register, so a
  wrong pad configuration in own firmware (for example in an `int_pin_init` like `0x0918`) is not detected; the
  read side effect variant of `0x40000202`; a clock change through `0x40000000` (T2); SVCall; the effect of a store
  to flash (a HardFault here, [U] on the chip).

### Peripherals

| Block | Model | Variants (option) | Open question |
|---|---|---|---|
| Timer `0x40000200` | a write to `0x4000020a` restarts the period `n·a + c` (a 0.993 ms, c 0.15 ms) and marks a frame boundary; expiry sets status bit 0 (write-one-to-clear), raises IRQ1 and counts the watchdog; a feed (`0x40000204`) clears it; with bit 5 of `0x40000200` a count ≥ K resets the chip; deep sleep stops it, and after a deep-sleep wake it stays stopped until the next reload write | `watchdog_k`, `reload_restarts`, `timer_unit_us`, `timer_fixed_us`, `timer_after_wake` (`reload` default, `resume`) | G-SIM-20, G-SIM-21, G-SIM-31 |
| GPIO `0x40001000` | INT is bit 2 of the output register once the firmware has written it (pull-up high before and while reset is held); bit 0 of `0x40001006` enables the deep-sleep wake | | G-PWR-1 |
| AFE `0x40001010-0x4000109f` | registers stored; a start schedules completion after the duration of the `0x40001086` code (339 → 0.771, 360 → 1.975, 320 → 3.50, 170 → 1.146 ms measured; `0x11` → `q_listen`; `0x81` (mode 6) unknown); at completion the panel model is called and the eight results are written to `+2` of the channel registers; IRQ3 line as above; TX rows decoded from the pin registers and the wiring parameters | `trigger` H-a (default: bit 0 enable, bit 1 start, bit 2 reset, strobes read back 0), H-b, H-c, H-d; `busy`; `q_listen_us`; `d81_us` | G-SIM-22, G-TIME-5, G-SIM-4 |
| I²C slave `0x40002000` | one event at a time (9 address match, 1 byte received, 5 byte requested), IRQ4 line as above; a command write ends the event; the next byte follows one byte time later (100 kHz); a transfer the firmware does not answer within `bus_timeout_ms` is aborted by the host with a `bus_timeout` finding | `stop_event`, `i2c_timing` (`stretch`; `deadline` reports answers later than one byte time, one ninth before a STOP, but does not lose the byte), `wake_nack` | G-SIM-26, G-I2C-9 |
| System block `0x40000000` | stored | `f_cpu_hz` | G-AFE-3, G-SIM-24 |

### Host models

`mainline_driver` follows the probe of the mainline driver: reset, 60 ms, `D1 01`, check code `0xD1FC`, version
`0xD208`, `D1 09`, interrupt request, then per INT fall the 28-byte read at `0xD000` and the `D0 00 AB`
acknowledge. A transfer error, a check code whose high half is not `0xcaca` or the version `0xa5a5a5a5` ends the
program with a `probe_failed` finding, as the driver gives up without an input device. The first edge wait only
sees falls after the interrupt request. Every host transfer has a timeout (1 s, as the Rockchip adapter): an
unanswered transfer fails with a `bus_timeout` finding instead of hanging the run.

### Recording-tool twin (`recording.py`)

The twin is the C code of `cstfw-rec` (`tools/touchfw/cstfw.c` in `CSTFW_RECORD_ONLY` form, plan revision 5 of the
panel role) written as a host program: reset pulse and quiet rule, `app_mode`, early and late entry, schedules
`0`, `0t`, `1`, `4`, `5`, `15`, `415`, framing classes including the one-byte shift, `V` checks (`eaten`, `shift1`,
`stopmodel`, `detect_thr`, `framing`, `nosnap`, `norelease`), touch detection, the unexpected-reset path (`U`,
rc 8), the end snapshot and `restore`. Where the code and the plan text differ, the twin follows the code: there is
no INT re-read after a mode command; a swallowed command shows as a dump of the other class (`V eaten`) and the
alternation continues from the class read. `R`/`F` lines in `record.txt` carry the time the tool's polling would see
the edge; `trace.json` carries the true chip edges.

`trace.json`, format 2 (the trace set the panel role's fake-bus test replays): `opts` (all model options plus
`ram`, `stop_event`), `runs[]` with `run` = `[sched, cap_ms, maxd, entry]` (`["reset", 0, 0, "none"]` for
`cstfw-rec reset`), `rc`, `lines` (absolute ms: `[t, "Z"]` at the reset assertion, `[t, "R"|"F"]`,
`[t, "K", code, int_level, ok]` at the bus start, `[t, "C", hex, t0, t1]` with t = t1,
`[t, "P", class, req_start, req_end, read_end, len, hex, fall, shift, expected_mode]` printed after the fall,
`[t, "D", t0, t1, hex]`, `[t, "A", ok]`, `[t, "I", reg, hex]`, `V`, `U`, `M`, `W`, `X`, `[t, "END", rc]`),
`transactions` and `int` relative to the run's first reset, `expect` (dumps, snapshots, `shift1`, `frame4`,
`touch`, per dump its class, shift, length and frame = following counter − 1) and `output` (the tool's text).
`cstsim.py twin` regenerates the whole set the fake-bus test uses from the repository and `local/`: on S the
variants zero RAM with H-a, the STOP event, H-b, random RAM seeds 1 and 3, and the two snapshot runs; on the vendor
image zero RAM, kept RAM, kept RAM with the STOP event, H-b with kept RAM, random RAM seeds 1 and 2; each with
`record 4 10 1 early|late`, `record 1 60 30 early`, `record 15 120 60 late`, `record 0 10 0 none`.

On S (short batch: `reset`, `record 4` early and late, `record 1 3 40 early`, `record 15 120 24 late`,
`record 415 120 12 early`, `record 0 2 0 none`, `reset`; all rc 0) the twin gives [C, sim]: dump spacing
`req_start(k+1) − read_end(k)` 58.1-58.8 ms without the STOP event and 25.05-25.76 ms with it; read end to INT fall
33.12 ms and 0 ms (every dump and snapshot shifted by one byte with the STOP event); `D1 0C` to the snapshot offer
12.36 ms (early entry) and 7.69 ms (late); first counter after the first dump of `record 1 … early` 7 with zero RAM,
5 (frame4=yes) with random RAM seeds 1 and 2. These lie inside the frozen intervals of `predictions-U2.json`
(SIM-U2-3, -6, -9, -10, -11), which were made with the prototype engine.

### Lockstep (`lockstep.py`)

The host-visible stream of a run is the ordered list of INT edges, I²C transactions (bytes written, lengths and bytes
read, ACK/NACK) and chip resets other than the host's own. Two streams compare as **identical**, **timing** (same
content and order, every time shift at most one conversion quantum, 0.77 ms) or **host** (different content or
order, a different count, or a shift above the quantum); the report names the first differing event, the 20
events before it, and the reproduction data (images by sha256, options, seed, scenario, versions). The reference
arm contributes only its stream in the `host` profile; the candidate's `mmio.txt` and `coverage.txt` are written.
The `deep` profile adds per frame boundary (each `0x4000020a` write) a RAM image of `0x20000000-0x20000aef` and a
hash of the ordered MMIO writes of both arms, compared frame by frame and named through `tools/touchfw/re/symbols.tsv`,
and the reference arm's `mmio.txt`, `coverage.txt` and `frames.jsonl`.

**Re-synchronisation** (`--resync`, same-layout images): at every frame boundary of arm A the run stops at the next
block boundary (no extra interrupt take point), arm B runs to the same time, the host events of the frame are
compared, and B receives A's complete state: CPU registers, RAM and MMIO, NVIC (enable, pending, priorities, active
list), every peripheral's state including a running conversion and the timer phase, simulated time, the event queue
(events bound to A's objects are rebound to B's by name; cancelled events are dropped) and the host programs' wait
state, tokens and edge history. Host programs are generators and are not copied: a boundary is used only when it is
quiescent (no I²C transfer in flight, no host transfer pending) and both arms' programs stand at the same yield
point, with no transfer result waiting to be consumed; their local variables are not copied and are taken as dead
there, which holds for the mainline driver's report loop and the timed programs at those points. Other boundaries
are skipped and counted; a difference that arises in a skipped frame is carried into the next compared frame, so
attribution is to the span between two transfers. The transfer is split into nine components (simulator fields and
time, event queue, NVIC enable/pending/priorities, active exception list, CPU registers, RAM, MMIO page and store,
peripheral state, host program state); a test scrambles each component in the candidate just before a boundary,
transfers, and requires identical state digests and identical runs afterwards, and requires that leaving that one
component out of the transfer is detected. The plain null test (A against A) cannot see an incomplete transfer,
since both arms already hold the same state; the component test is what gates `--resync` results.

### Mutation framework (`mutate.py`, `re/sim/mutants.py`)

Operators on Thumb-1 code: condition inversion and boundary neighbour, immediate ±1 (`movs`, `cmp`, `adds`,
`subs`), shift ±1, load/store offset ± one element, width and sign (`ldrb`↔`ldrsb`, `ldrh`↔`ldrsh`,
`strb`↔`strh`), store deleted, `bl` removed, operands swapped (`subs`, `cmp`), `cpsie` removed; data byte ±1 and
single bit. Population (vendor image): the live flash functions, defined from the image at run time as the vector
handlers, `bl` targets and callback pointers, live when the reference run covers them (27 functions); 15 mutants per
function drawn evenly over the operators (fewer where a function has fewer candidates), 359 in total. Code that the
symbol map marks as unreachable or unreferenced is excluded from the population; the first sample was drawn before
that rule and had dead code in it, because the range of `cb_edge` ran over the unreferenced functions at `0x0b1e`
and `0x0c32`; `cb_edge` was redrawn for the corrected population. `--triage` sorts the mutants that were not killed at host level into dead code,
not reached by the scenarios (instruction coverage of the reference runs), reached but never infected (the state
after the mutated instruction equals the reference's at every execution, `instr` mode) and infected but masked. Calibration:
Δ1 `cfg[0xae]`, Δ2 `cfg[0xb2]`, Δ3 the two branch bytes `0x0f71`, `0x0f8b`, Δ4 the hook at `0x1980-0x19a3` with its
call site `0x126a-0x126d`, taken from `diff(vendor, S)` at run time (vendor + Δ1-Δ4 + the checksum trailer = S,
checked), and every local one-byte sweep image. Each mutant runs alone against a cached reference run of the vendor
image per scenario (`standard`, `targeted`, `edges`, `palm`, `recal`, `i2c`), stops at the first host-level
difference, and gets one verdict: host-level kill, deep-only kill (host identical, RAM or MMIO writes differ at a frame
boundary), timing-only kill, crash/timeout, survived. Gate (plan V4): host-level kills ≥ 90 % with a Wilson 95 % lower
bound ≥ 85 %, host plus deep ≥ 97 %, equivalents ≤ 5 %. The denominator is the whole population: a timing-only kill
counts as not killed (only the timing operators, of which this operator set has none, stay outside).

### Interrupt sweep (`sweep.py`)

In `instr` mode an interrupt is forced at the boundary after the k-th execution of an instruction in an address
range, for every k of a reference run, and an observation function is evaluated per run. Limits: it runs on the open
test firmware only (no sweep yet over the vendor I²C handler or `publish`), and it forces one interrupt per run at
thread level, so positions inside handlers (nesting, tail-chain) are not swept.

### Frame source interface

`PanelModel.convert(t0_ns, t1_ns, kind, tx_rows, afe, frame_seq) -> list[int]`, called once per conversion at
its completion; 8 u16 result values, columns 0-7. `kind` is assigned from registers only (`row`: drive bits 1-2 of
`0x4000103c` set and exactly one TX row driven; `listen`: drive bits clear; `single`: a start without the IRQ
enable, only under H-b; `other`). `afe` holds every AFE register value written so far and the channel register
addresses; `frame_seq` counts `0x4000020a` writes. One count is 2 LSB of a result. The model is a pure function of
its arguments and a seed. The signal-processing expert's `stimulus.PanelModel` implements it.

## Frame source, scenarios, metrics and the hold study

Written by the signal-processing role of issue #67. The frame source, scenarios, replay and host metrics in
`tools/touchfw/sim/` are original work and run without `tools/touchfw/re/`; the hold study and the deep metrics
read vendor RAM and live in `tools/touchfw/re/sim/`.

### Frame source (`stimulus.py`, `params-default.json`)

`PanelModel(scenario, channels=None, params=None, seed=0)` implements the engine's conversion contract
`convert(t0_ns, t1_ns, kind, tx_rows, afe, frame_seq) -> 8 × u16`. It is a pure function of its arguments and the
seed: white noise is a counter-based hash of `(seed, t0_ns, row, column)`, the row offset of `(seed, t0_ns, row)`;
mains, tremor and drift are functions of time. The column order comes from `afe["channels"]`, so the file holds no
wiring table.

- **Transfer.** For a row conversion `raw = K0[r][c] − a·line + b·comp − D + noise`, where `line` is the value of
  `0x4000108c`, `comp` the 6-bit code of the channel register, and `D` the stimulus in counts. The register returns
  `2·round(raw) + lsb`, clamped to 16 bits, so the firmware sees `min(round(raw), 255)`. Defaults `a` = 8, `b` = 1,
  `K0` ≈ 640 are guesses; on the vendor ROM they calibrate to `line_cal` 61-62, comp 39-52 and a reference of
  196-203. Once mode-4 snapshots exist, the recorded codes are loaded after calibration (the engine's calibration
  override) and `K0` is solved per node from the recorded idle baseline (`solve_k0`), so post-calibration frames do
  not depend on the transfer.
- **Listen.** A listen conversion returns `λ·g + e`, where `g` is the high byte of `0x4000106e`; with `λ` = 1 the
  frame-1 gain search settles at `g` = 7.
- **Touch.** Gaussian footprint (σ prior 31 units, about 5 mm) or a contact disc integrated over the node cell; a
  finger's amplitude is capped at the node's baseline minus 10 counts unless the scenario labels a clamp case;
  capped conversions are counted (`PanelModel.capped`).
- **Noise.** White, row offset, finger-coupled (`sigma_fc`), tremor (`sigma_trem_units`, a sum of three sines at
  1-8 Hz with seeded phases, not a random walk), mains in the listen (`m_listen`, finger columns only), mains in the
  scan (`m_scan`, default 0), ambient mains in every node and column (`m_ambient`), drift and bursts from the
  scenario. Every value in `params-default.json` is a prior until the fit step W6 of the signal plan; the file's
  `fit` block names the target of each parameter.

### Scenarios (`scenarios.py`)

`scenarios.py list | describe <id> | truth <id>`. The catalogue is the signal plan's §3 with the IDs `S00`,
`S00.m3`, `S01.single`, `S01.double`, `S01.apart100`, `S01.apart150`, `S01.fast`, `S02`-`S12`, `S13.0`, `S13.a`,
`S13.b`, `S13.c`, `S13.d`, `S14`-`S17`. Every scenario except `S14` keeps the glass free during calibration and the
reference frames (first finger at 600 ms). `S13.*` are frame-keyed: gaps of k = 1-12 frames (variant b: 3-12) start
at `frame_seq` 120, one every 53 frames (odd, so the scan parity alternates), noise off; the finger stays long enough
for 25 ms frames (vendor image 15.6 ms, S 12.9 ms). Variant 0 uses a finger moving along row 5; a-d a finger resting
at T1 (variant b so that its single hit gives a candidate in either scan parity). Variant a sets two anti-diagonal nodes to 80 counts (above both the 74 of the row common mode
and the 60 of the flash correction), variant c moves the finger 350 units (L1, beyond the 300 of the continuation
rule), variant d shows one flat palm frame (disc of 220 units at 120 counts) in the middle of the gap, with gaps 101
frames apart so the 60-frame palm hold-off ends before the next one. `S00.m3` and `S10` set
their noise terms absolutely (ambient mains 3 counts and white ×2; listen mains ramp 0 → 8 counts), so they act
while the priors are 0. `S17` needs a recording.

### Replay (`replay.py`)

`replay.py summary | decode <file>` reads the recording format of `docs/touch-raw-recording.md` (lines `T`, `Z`, `K`,
`R`, `F`, `P`, `D`, `A`, `C`, `M`, `X`, `V`, `W`, `U`) and decodes mode-1, mode-5 and mode-4 dumps, including the
one-byte shift (byte 0 unknown, last byte dropped). A dump is rejected (counted as misaligned, with the reason in
`summary`) when the payload length differs from the `P` line's length field or from the mode's length (270, 152),
when all its bytes are equal, or when it matches neither frame; an error in a line names the line number. When two
dumps share one counter read, only the last gets a frame. The frame of a dump is the following counter read minus one
(G-SIM-21); the summary warns when this disagrees with the tool's `frame4=` field. One reference per run: the run's
frame-4 dump, or else the quiet-dump rule (per node the 80th percentile of the run's mode-1 dumps as the untouched
level, then the mean of the dumps with no node 24 or more below it; valid while a finger covers a node in less than
80 % of the dumps; dumps whose median raw lies outside 100-250 are left out). Above that limit the rule refuses
(`ReferenceRefused`) when any dump has a node 24 or more above the chosen level, since a finger only lowers raw.
`ReplayScenario` takes one run. It adds no synthetic noise: the recorded single-conversion noise
is used for every conversion until the next dump, so re-converted rows keep the noise of one conversion instead of
the filtered noise of three, and a replay reproduces dump-level pictures, not report jitter or miss statistics.

### Metrics (`simmetrics.py`)

- `analyse <captures>`: the PR #24 metric definitions (contacts, dropouts, lifts, phases, rates, jitter, corner
  crossings, snaps), reimplemented. `equivalence` extracts PR #24's `touchmetrics.py` and captures from their branch
  into `out/` at run time, runs it there, and compares every field: 157 captures, 48 fields each, no mismatch;
  dropouts F 18, 2, 4, 0 and H 25, 16, 18, 12, 11, 15 reproduced. It also checks the capture count (157) and prints the
  branch commit. `equivalence --fault` must report mismatches. Limits: the captures contain only the statuses 0, 3 and
  5, no recording-format lines, no counter read after every report and only point 0 per read; the converter, other
  statuses, the boundaries of the definitions (399/400/401 ms, 1499/1500 ms) and the multi-point decoding are covered
  by unit tests instead.
- `host <capture> --scenario <id>`: host-profile metrics against the scenario's truth: touch-down latency, lift
  latency to the event-0 and the count-0 read, last move to release, release velocity ratio (50 and 100 ms),
  position error (at the publish edge and at read time, interior and edge), truth jitter and snaps, step error after
  a silent gap and at an extrapolated report (normalised by the image's ordinary error at the same speed),
  double-tap separation off-time, ghost and stale points, id switches, smallest separation still reported as two,
  amplitude-byte wraps and stale amplitudes, true path length and corner crossings. The truth is taken at the INT
  fall of the report minus `--truth-offset-ms` (default 0); the scan mid time is earlier by about half a scan plus
  detection, so without an offset a moving finger shows a lag proportional to its speed. A "silent gap" is a step of
  3 frames or more by `step_rule` when the capture has a counter read after every report, otherwise an interval
  above 2.5 times the median and 25 ms; the output names the rule used.
- `convert <recording>` turns the recording format into the touchprobe format. `step_rule` is the frame-step rule of
  the frozen predictions (v4): the counter difference, corrected by ±1 only when the time between the INT falls lies
  outside (s − 1) · 9.08 ms − 8 ms to + 30 ms. `frame_steps` and `hold_events` classify the reads of a contact:
  steps above 3 (5 on S7), hidden-type events (a step of exactly 5 followed by a pressed read) and visible dropouts.
  `step_rule_v7` (draft signal v7, `frame_steps(..., rule=step_rule_v7)`) takes the counter difference s whenever
  (s − 1) · 9.08 ms − 8 ms ≤ dt ≤ s · 50 ms and no step otherwise. Batch F showed that a touched frame is not
  9.08 ms: pressed-to-pressed steps of one counted frame take 14.1 ms (light) and 19.1 ms (firm) at the median, up
  to 47.6 ms per frame, so the v4 rule moved correct counter steps; the 50 ms bound is fitted on F, in sample.
  On F it rejects 0 of 10,241 contact steps (the v6 rule: 524 unresolved, 433 moved), so in practice it takes the
  counter difference: the bound has no discriminating power there (largest two-frame step 95.16 ms in F06 against
  100 ms) and cannot catch a counter read that lands one frame late. Steps of 4 (60.73-94.65 ms) rest on the
  counter alone.

### Hold study (`tools/touchfw/re/sim/study_hold.py`, `simdeep.py`)

Image variants are made in memory from image S: S6 and S7 (`cfg[0x2d]` = 6, 7) and two fault images (S7 with the
release compare `cmp r0, #6` changed to 7 and to 5); the vendor image runs unchanged. The tool checks the bytes it
changes before changing them.

- `captures`: the dropout classes of the existing PR #24 captures (visible, hidden, ambiguous) with cluster
  bootstrap intervals; reproduces the signal plan's §5.2 table.
- `gaps`: runs `S13.*` on each image, maps every host read to its frame through a tap at `publish`, and compares each
  gap with a prediction from the tracker and `publish` code. Visibility is judged for the tracked id over all points
  of a read (in two-slot cases the dying slot is not always point 0). A gap counts only if the frame trace shows the
  variant's condition and a candidate in the frame after the gap (otherwise the miss run is longer than k); the run
  fails if the truth has no finger before or after any gap, or if a k has no valid gap. On the resting finger
  (a-d) every gap must count, and an excluded gap is a mismatch. Variant 0 on the moving finger excludes gaps whose
  return frame is a half-row parity frame (rows 4 and 6 only) with the finger near a column boundary: the signal
  stays at 33-34 counts, below `detect_thr` 37, so the miss run is longer than k. The gap layout depends on the
  repetition count, so a run with one repetition fails (the k is listed under `k_without_valid_gap`) if this hits the
  only gap of a k; on S and S7 it does not. Predictions, with hold = `cfg[0x2d]`:
  - 0 and a: visible iff k ≥ hold − 1; count-0 inside the gap iff k ≥ 6 and hold ≤ 6 (variant a: never, because a
    node above 60 keeps `quiet_frames` down);
  - b: visible iff the longer side of the hit (k // 2 or k − k // 2 − 1) ≥ hold − 1;
  - c: the old slot misses k frames if it is still on its touch-down point, k − 1 if the parity scan splits the
    displaced finger into two candidates in the first gap frame (one is matched to the old slot, the other starts
    a new slot that wins the following frames), and 0 if there is one candidate (the old slot is dragged: a step,
    not a lift); visible iff those misses ≥ hold − 1. This parity dependence is the alternating pattern of earlier
    runs;
  - d: always visible; a count-0 read (the empty palm report) iff the old slot is still alive in the palm frame
    (k // 2 ≤ hold − 2), or k // 2 ≥ 6 and hold ≤ 6 (the release at `quiet_frames` = 6 before the palm). The count-0
    rule was derived after a first run; the confirming run with seed 2 is a weak check, because `S13` runs without
    noise and the seed changes only the baseline map. Hypothesis (G-TIME-7): one large-object frame, with more than
    30 nodes above 30, starts the palm hold-off and silences every report for up to 60 frames (0.5-0.9 s) apart from
    the empty palm reports at its start and end, a candidate for the 0.45-1.3 s gaps of the guided captures; testable
    from the 28-byte logs of the F3 runs through the empty palm report (`D000` = `0xAB`, count 0) at the start of a
    gap.
  Development runs (20 repetitions, d 10): no mismatch on S, S6 and S7 in any variant, nor on the vendor image in
  variant 0; valid gaps 0: 224-231 of 240, a and c: 240 of 240, b: 200 of 200 on the resting finger (seed 0; 175-182 on the moving finger), d: 120 of 120. With one and two repetitions on S and S7 every variant passes, and only variant 0 excludes gaps (0 and 2 per image).
- `h3`: three lifts from rest and three from motion (100, 200, 400 mm/s) with lift phases drawn over the frame
  grid, each followed by 3 s idle. Count-0 report exactly 2 frames after the event-0 read on S, 1 on S6 and 200 on
  S7, in all six lifts; the fault images give 1 and 199 and must fail.
- `w5b`: `S13.0` with a host that reads the frame counter after every report (`counter_driver`). With 2 repetitions on
  S and S7 the v4 step rule matches the true frame step in all 2456 steps; hidden-type events appear exactly at the
  k = 4 and 5 gaps on S7 and never at k = 6; event-0 patterns (1, 3) on S and (1, 5) on S7. In an earlier run with 1
  repetition (1367 steps) the v3 window had turned 9 steps wrong. The v4 window corrects only gross disagreements, so
  a result rests on the counter itself: before any F3 entry is scored, the counter's error rate is measured on
  stretches where every frame reports (consecutive pressed reads one frame apart by time must differ by exactly 1);
  unless that rate is 0, a single violation of a step entry is "to inspect", not "miss".
- `simdeep.py`: frame records at `publish` (candidates, slots, touch count, `quiet_frames`, `detect_thr`,
  `noise_mask`, palm hold-off, period, and the largest difference before detection), miss-run attribution against
  the truth, and frame anatomy. Deep profile, vendor-internal.

Study runs refuse to start unless `params-default.json` is committed unchanged and its hash is given
(`--params-sha`); `--dev` marks a run as development and not a study result.

### Checks

`selftest` of each module runs its unit tests; `selftest --fault` plants one error and must fail: `simmetrics`
(dropout limit), `stimulus` (comp-code width), `scenarios` (gap slot), `replay` (signed difference), `study_hold`
(visibility rule). The unit tests pin a digest of every scenario's truth and of a `convert` sequence; any change of
behaviour shows as a changed digest in review. The noise depends on the exact `t0_ns`, so two engine versions that
differ by one cycle in timing give different noise. Mutation score of the unit tests (one-token mutants, 120 drawn
per module, many of the survivors equivalent): `stimulus` 98, `scenarios` 108, `replay` 98, `simmetrics` 78 killed
(the PR #24 definitions of `simmetrics` are covered in addition by the equivalence check). The equivalence test and
the study need the PR #24 branch and the local vendor files; the unit tests need neither.

## Time model

24.19 MHz is calibration (it comes from the 100 000-pass ROM loop of the mode-1 offer timeout); the model is
under-determined, so four hypotheses are carried side by side and none is fitted to the INT-high-to-low path (R → F,
measured 0.66-0.70 ms on `cfg[0x01]` 48-127 images), which stays held out:

| Hypothesis | R → F vendor / S (plan E10) | R → F S, standard scenario (V8) |
|---|---|---|
| T1 one clock 24.19 MHz, no wait states | 0.553 / 0.569 ms | 0.592 ms |
| T2 mode-0 clock 2/3 of mode 1 | 0.829 / 0.853 ms | 0.887 ms (16.13 MHz everywhere) |
| T3 flash +0.74 cycles per flash access (fetch and data read) | 0.574 / 0.594 ms (fetches only, before 2026-12-08) | 0.630 ms (0.628 with fetches only) |
| T4 one RAM wait state, 27.22 MHz | 0.601 / 0.617 ms | not modelled yet |

Calibration targets (idle and post-lift periods, the two timeout loops, q, `D1 0E` reset, bare-frame comb) and
held-out targets (post-reset INT time and width, R → F, touched periods, report read duration, dump-mode rates)
are fixed in the plan (§4); held-out misses stay here as "not reproduced". Not reproduced so far: the INT rise after
`D1 09` in mode 1 (probe runs 72/73: 3.1-3.5 ms on the chip, 5.5 ms in the simulator); in batch U
(`touch-raw-recording.md` §11) the time from `K d10c` to the next R of the early record 4 (11.46-11.65 ms against
11.9-12.6 ms) and of the end snapshots (1.00-3.96 ms against 5.1-7.9 ms). The batch U dump spacing (SIM-U3-9) missed
because the predicted median came from a simulated run whose gaps lie mostly before frame 200; after that frame the
simulator gives the panel's spacing (30.95 against 30.87 ms).

## Validation status (milestone 2)

Every number below was measured on the worktree of this milestone (macOS arm64, Python 3.15.2); "calls" are
function entries seen by the call watches.

**V1, core self-tests** (`test_core.py`, 50 tests, and `test_lockstep.py`, 9 tests, both in CI without vendor files):
priorities, nesting (IRQ1 inside IRQ4 inside IRQ3) and tail-chaining in both take-point modes; the stacked frame
inside a handler (SP realigned from an odd-word thread stack, stacked xPSR with N, Z, C, V and bit 9, stacked LR,
EXC_RETURN), and LR, flags and SP after the return; equal-priority order (lowest number first, no preemption),
PRIMASK holding a pending IRQ, `wfi` waking under PRIMASK; one cycle count per instruction class and for exception
entry, return and tail-chain, `ldm`, `stm` and `wfi` (15 loops, exact); IPSR after a nested return, ICPR clearing a
pending interrupt, no tail-chain while the returning handler set PRIMASK (arrivals around a return are in
`test_return.py`: `bx lr` and `pop {pc}`, flash and ROM, plain and nested, all models and both take points, resets), a nested handler returning with the thread
value faulting, SYSRESETREQ only with the key; level against pulse lines (an unacknowledged timer IRQ is entered
three times or once; a line enabled by a peripheral write pends at once); timer period, write-one-to-clear status and `wfi`; a fed watchdog never resetting; the reload-restart option; INT
pulled up until the first write; an active handler not re-pending its own line; a start without enable converting
only under H-c; the probe failing on version `0xa5a5a5a5`; the host's gap after a transfer; the STOP event one
ninth of a byte time after the last byte; SYSRESETREQ; watchdog reset at the second
(K = 1) and third (K = 2) expiry; unaligned access, a Thumb-2 instruction at its own address and a store to code
memory ending in HardFault; AFE conversions identical under H-a, H-b, H-c; I²C with an interrupt-driven and a polled
slave (no IRQ4 from a control write without bit 7; `deadline` reports exactly the one answer later than a byte time);
the probe passing with the check code, failing on a wrong one, and failing by bus timeout on an unanswered transfer;
the reset line releasing INT at assertion; the boot residue written after the RAM policy at power-on and at every
reset, under `kept` and `zero`, and absent by default; unknown residue names refused; boot-window traffic refused and
reported; `0xA0xx` refused; deep sleep stops the watchdog and bus activity wakes the chip; the same output hash in two
processes with different `PYTHONHASHSEED`; a golden digest of 11 test modes in both take points over observables that
do not depend on the code layout (the result words except absolute stack addresses, the handler log, the reset
causes, the finding kinds, the number of INT edges, the cycle counts of the two assembler modes and the bytes the host
read; `53db801be9643179`, the same with the test firmware built at `-Os` and `-O2`); a change of the constant needs a
reviewer's sign-off, since updating it is the easy way out of a failing test; source rules (no
vendor-derived imports in the engine and in the signal expert's files, no wall clock or unseeded randomness, no
comments). **Engine mutants** (`engine_mutants.py`): the unmutated copy must pass and a no-op control must survive,
otherwise there is no verdict (the first version could not report a survivor: its copy lacked a file two source-rule
tests read). Sets: the listed 34 (the milestone-1 review's 25 and 9 written with the fixes), a fresh set of 14
written before any new test (7 killed by the tests as they were; one is equivalent and is listed with its argument),
the milestone-2 review's 9 (1 killed before the new tests), 9 re-sync omissions and 4 boot-residue mutants written
with that option; after the tests above, 69 of 69 were killed, each by a named test. The later sets came with their
options: 17 for the taken branch and the data reads (#286, #288), 119 for the fetch models (`fetch`, #290), one or
more per rule of the model, of its counts and of its option checks, and 69 for arrivals around an exception return
(`return`, #296); 274 of 274 are killed. The fresh-set figure (7 of 13
non-equivalent, 54 %) is the measure of the test
suite against errors it was not written for; the 69 of 69 is a regression list. **Lockstep tests** (open
test firmware): A against A re-synchronised at every frame boundary gives the stream of A alone, also with a host
program and I²C traffic; an extra INT pulse in frame 5 is located at its first event; a RAM difference without host
effect is reported only by `deep`, at frame 1 and its address; a two-cycle code shift is "timing"; the early stop and
the per-frame report work; every component of the re-sync transfer is shown to be transferred and its omission seen. **Interrupt sweep:** IRQ3 forced at each of 77 instruction boundaries of a thread loop that
logs through a read-modify-write helper: 24 boundaries lose the interrupt's log entry, all between the load and the
store of the log count; the other 53 keep all five entries. **QEMU cross-check** (`qemu_cross.py`, QEMU 11.1.0
`-M microbit`): each program declares the values it produces (the end marker, the registers and stack values it
stores, the handler log), 22, 9, 12 and 2 values, all non-zero, for exceptions, nesting, tail-chain and stacking;
frame, flags, LR and realignment; equal priority and PRIMASK; SYSRESETREQ. QEMU is read once the end marker is
set. All four are identical to the simulator's; a negative control (the priority program built with IRQ4 above
IRQ3 for the simulator only) must differ and does. The peripheral-dependent programs (timer, AFE, I²C, cycle
counts) do not run on that board and are not compared; IPSR after a nested return and an invalid EXC_RETURN are not
in these four programs and are covered by the self-tests only.

**V2, per-function models inside whole runs** (`check`, scenarios `standard` (7.6 s: calibration, a resting finger,
a moving finger, three fingers with a weak one, a palm-sized blob, a corner touch, a negative image, `D1 05`/`D1 06`
with recalibration, proximity enabled, frame counter reads) and `targeted` (4.9 s: three strong and two weak
fingers, a palm with a clamped node, two fast swipes, a slow hover ramp near the top rows)):

| Image | Calls (standard + targeted) | Mismatches | Calls excluded because an interrupt changed the model's fields | Interrupted I²C events replayed |
|---|---|---|---|---|
| vendor | 49 154 + 29 940 over 21 functions | 0 | 0 | 1 |
| S | 50 861 + 30 673 | 0 | 0 | 0 |

A call is excluded only when an interrupt changed a field the model reads or writes (snapshot at exception entry and
return; a tail-chained handler is bracketed on its own), and every excluded call is printed with the fields that
changed. For `i2c_slave` the RAM and MMIO writes of a nested handler are replayed into the model's expected state
when they do not touch an address the model reads or writes; the one such event (IRQ1 inside the I²C handler on the
vendor image) then agrees. The milestone-1 document gave 63 190 and 63 838 calls for `standard`; that count is not
reproducible from the committed code, the figures above are. With `--fault` every adapter has its own planted
error, and all 21 are caught on both images over the two scenarios (the five adapters without a working plant in
milestone 1 got one: weak candidates kept, proximity hold 19, comp code shifted by 3, last RX pin not written, and
for `smooth` k = 9 treated as k = 8 so that it fires on the vendor image too).

**V3 and lockstep on the vendor images:** S against S re-synchronised (`standard`): 617 state transfers, 25
boundaries skipped (I²C transfer in flight), both arms and a single run of S give the same stream digest. Vendor
against S (`host`): host-level difference.

**V4, mutation** (vendor image): calibration: Δ1-Δ4 and the 32 local one-byte sweep images are all host-level kills.
Flash sample over the six scenarios, corrected population (359 mutants; `cb_edge` redrawn without the dead code):

| Function | Mutants | Host-level kill | Deep only | Timing only | Survived |
|---|---|---|---|---|---|
| `irq1_tick` | 15 | 9 | 1 | 0 | 5 |
| `irq2_gpio_wake` | 15 | 3 | 8 | 0 | 4 |
| `irq3_afe` | 10 | 6 | 4 | 0 | 0 |
| `irq4_i2c` | 15 | 13 | 2 | 0 | 0 |
| `cb_afe_loader` | 15 | 9 | 2 | 0 | 4 |
| `app_init` | 15 | 9 | 3 | 0 | 3 |
| `row_spread_stat` | 15 | 12 | 0 | 0 | 3 |
| `frame_loop` | 15 | 7 | 0 | 0 | 8 |
| `main` | 15 | 9 | 0 | 0 | 6 |
| `reset_handler` | 1 | 1 | 0 | 0 | 0 |
| `cb_div` | 1 | 1 | 0 | 0 | 0 |
| `cb_mod` | 2 | 1 | 0 | 0 | 1 |
| `frame_wait` | 15 | 8 | 5 | 0 | 2 |
| `raised_map_counter` | 15 | 10 | 1 | 0 | 4 |
| `publish` | 15 | 10 | 0 | 0 | 5 |
| `noise_stat_cm` | 15 | 7 | 2 | 0 | 6 |
| `int_pin_init` | 15 | 7 | 5 | 0 | 3 |
| `gesture_post` | 15 | 0 | 0 | 0 | 15 |
| `i2c_vars_init` | 15 | 7 | 0 | 0 | 8 |
| `proximity` | 15 | 13 | 0 | 1 | 1 |
| `i2c_slave` | 15 | 11 | 1 | 0 | 3 |
| `cb_row` | 15 | 11 | 1 | 0 | 3 |
| `trk_smooth_post` | 15 | 10 | 0 | 1 | 4 |
| `trk_rule` | 15 | 5 | 0 | 1 | 9 |
| `tracker` | 15 | 11 | 0 | 1 | 3 |
| `aeabi_idivmod` | 15 | 11 | 0 | 0 | 4 |
| `cb_edge` | 15 | 12 | 0 | 0 | 3 |
| **all** | **359** | **213** | **35** | **4** | **107** |

Gate: host-level kills 213 of 359 = 59.3 % (Wilson lower bound 54.2 %), host plus deep 248 of 359 = 69.1 %; with the
4 timing-only kills taken out of the denominator, as the first version of the gate did, 213 of 355 = 60.0 %. The
first run with two scenarios and the uncorrected population gave 49.2 % (173 of 352). **The V4 gate is not met.**

Triage of the 146 mutants without a host-level kill (`mutate --triage`):

| Class | Survived | Deep only | Timing only |
|---|---|---|---|
| equivalent: dead code (the symbol map's unreachable or unreferenced code) | 1 | 0 | 0 |
| equivalent: unreachable in this firmware (`gesture_post` beyond `0x0978`: `gesture_state` is never set) | 14 | 0 | 0 |
| not reached by the six scenarios | 29 | 1 | 0 |
| reached, never infected (the state after the mutated instruction equals the reference's at every one of up to 300 executions) | 47 | 14 | 1 |
| reached, infected, masked (the state differed, but no RAM, MMIO write or host byte did at any frame boundary) | 16 | 20 | 3 |

Equivalents are 15 of 359 (4.2 %, inside the 5 % limit); without them the host-level rate is 213 of 344 = 61.9 %.
Instruction coverage of the live flash code (dead code excluded) over the six scenarios is 82.7 % (1877 of 2269
instructions; `standard` alone 79.8 %); the least covered are `gesture_post` (7 of 61, the rest is the unreachable
gesture path), `main` (7 of 52) and `irq4_i2c` (17 of 26). The "not reached" class sits in the frame loop's mode
branches, `main`, `publish`, `noise_stat_cm`, `trk_rule` and `cb_afe_loader`; "never infected" means the inputs never
produced the value the mutation changes (a counter limit not reached in seconds, a boundary value of a compare that
never occurs, an offset that reads the same byte), which is a missing input unless the value cannot occur;
"infected, masked" mutants change a register or a branch that later code overwrites or rejoins, which is either an
equivalent or an observation the comparison lacks. Each of these 92 survivors still needs a written argument; the
table above is the automatic part.

**Why the gate is not met in phase 1, and what that means.** The population is vendor code that the vendor
configuration and the hosts of phase 1 only partly exercise; the gate counts unreached code as survived. With six
scenarios 17 % of the live instructions never run, and a further 61 mutants run but never see the value that would
change their result. More scenarios close part of this (mode commands, I²C error paths, long runs for counters and
tracker corner cases), but for code that only an unusual host or hours of operation reach the gate is not reachable
in phase 1 with the vendor image as population. For own-firmware sign-off this means: (1) a lockstep or host-level
agreement between our firmware and a reference is evidence only for the code and the values the scenarios reach, so
every sign-off states its instruction coverage and lists uncovered code as unverified; (2) phase 2 applies the
mutation gate to all first-order mutants of our own code, measured on executed code, with unreached mutants reported
against a coverage target instead of being argued away; (3) for code reached but not observable at host level (the
deep-only class, 35 mutants here) the deep profile against the specification is required; (4) behaviour outside the
scenario set (long-duration counters, error paths, host behaviour the recording tool and the kernel driver do not
show) still needs panel validation.

**V8, fault-injection matrix** (`matrix`, image S; each row has an expected outcome and the command exits 1 on any
other):

| Choice | Result | Consequence |
|---|---|---|
| `0x40001080` trigger | H-a, H-b, H-c: identical host bytes and times; H-b also reports a first-frame `= 5` start before `0x40001086` is loaded; H-d: no conversion completes, no report, watchdog resets | H-d rejected; H-a/H-b/H-c indistinguishable with S; own firmware must start conversions identically under all three |
| start while busy (H-b) | ignore: with level lines the image runs, but its idle frames are scan-bound and take 15.7 ms in the fast phase (18.7 ms after it) instead of 9.094 ms (12.07); with pulse lines no report and watchdog resets; queue: idle period 9.094 ms, post-reset pulse 12.73 instead of 12.11 ms | ignore rejected by the measured idle frame rate (9.09 and 12.07 ms, measured many times; no timer parameter changes a scan-bound frame); queue against restart stays open, decided by the post-reset pulse (held out). The matrix prints the idle period of every run |
| watchdog K | K = 0 resets 88 ms after release and every 88 ms; K = 2 moves the `D1 0E` reset by about 1 ms | K = 1 (measured 1.3-2.5 ms) |
| timer reload restart | without restart the `D1 0E` reset moves | restart |
| STOP event | 209 instead of 211 reports in `standard`; in dump mode every dump and snapshot shifted by one byte, spacing 25.05 instead of 58.15 ms, read end to fall 0 instead of 33.12 ms | decided by the recordings (`predictions-U2.json`; variant S2, an event only at the STOP after a read, in `predictions-U3.json`, see `touch-raw-recording.md` 8.0.1) |
| RAM at reset | kept = zero after power-on; random: first report bytes `D001-D004` differ; in dump mode random RAM makes the first dump a frame-4 dump (first counter 5 instead of 7) | decided by the recordings |
| take point | block against `instr` with the scan noise of the affine panel: 168 of 211 report lines differ in content, 642 against 640 frames; with the scan noise off: identical content, INT edges within 29 µs | the difference is the time-keyed noise, not the interrupt model; both arms of a comparison use the same take point; `instr` for own firmware |
| I²C stretch or deadline | identical, no overrun, also in dump mode | the vendor handler answers within one byte time |
| `q_listen` 30 / 60 / 120 µs | post-reset pulse 11.88 / 12.11 / 12.60 ms | `q_listen` is fitted on the bare-frame comb (C6) |
| CPU clock, flash wait states | R → F 0.592 (T1), 0.630 (T3), 0.887 ms (16.13 MHz) | held out (H2) |
| interrupt lines level or pulse | identical with H-a and restart | constraint on own firmware: it must acknowledge every interrupt it takes |
| mode-6 conversion duration `0x81` | unknown (0.771 ms fallback): watchdog reset after `D1 20` … `D1 09`; 60 µs: no reset | S5 below |
| mode 1, then `D1 09` (probe runs 72, 73) | no reset, 100 `ok` reads | matches the chip |
| timer after a deep-sleep wake (probe runs 100-102) | `D1 05`, then 20 counter reads, `D1 06`: with `reload` the reads are answered, the counter stays frozen, no reset, and it counts on after `D1 06`; with `resume` the first read wakes the chip, the frame loop waits for `D1 06` while the tick counter climbs, and the watchdog resets it about 215 ms later | `reload`, as on the chip; held out: after `D1 06` the counter advances 281 frames in 3.03 s (about 279 in 3 s) against 274 on the chip (199/200 to 473/474); the same wake through a report read right after `D1 05` (a host that keeps serving INT) resets the vendor image under `resume` only |

**S5, the watchdog reset after the mode-6 stay** (E8b: `D1 20`, 130 ms, `D1 09`, reset about 100 ms later under
H-a, H-b, H-c) [C, sim; code C]: the mode-6 loop `0x8452` reloads the timer, feeds the watchdog (`0x8486`) and clears
the tick counter `0x20000aa0` (`0x848c`, and `0x8b34` in `m6_transmit`) once per pass; the IRQ1 handler (`0x00fa`)
counts ticks and feeds only while the counter is below 24; the dispatcher clears bit 5 of `0x40000200` (watchdog
reset off) on entry to modes 1-6 and sets it again for `D1 09` (`0x8aa8`). The loop leaves mode 6 only at the end of a
pass (`0x8516`). In the simulator one pass of `m6_scan` (`0x82be`, two calls, about 160 conversions of the code
`0x40001086` = `0x81`) takes more than 24 ticks of the mode-6 period (9.09 ms each, 218 ms) because the duration of
that code is unknown and falls back to 0.771 ms; while mode 6 lasts, bit 5 is clear and nothing happens; `D1 09`
sets bit 5 during the pass, the counter reaches 24, the feeds stop and the next expiries reset the chip. With 60 µs
per conversion the passes take 34-85 ms and no reset follows; with 300 µs the reset still comes. So the reset is the
firmware's rule applied to an unmodelled duration: it is the model's open variant `d81_us`, not an engine error, and
mode 6 is not used for any claim until that duration is measured. **Mode 1, then `D1 09`** (twin of probe runs 72/73:
`cstfw reset`, `watch 0 4 0xd10a`, `watch 100 10 0xd109`): no reset, `D1 09` at the first try, 100 `ok` reads,
mode-0 period 12.07 ms (chip 12.044 ms); the single INT rise after `D1 09` comes after 5.5 ms (chip 3.1-3.5 ms, not
reproduced).

**Run time** (macOS arm64, Python 3.15.2): image S with a finger and the kernel host about 1.6 s wall per
simulated second; with the in-situ checks about 2.1 s; `instr` mode about ×3; the short recording batch (24 s
simulated) about 55 s; the flash mutation sample (359 mutants, six scenarios) 47 min on seven workers; the triage
about 30 min on eight.

**CI and attestation.** The workflow runs the self-tests, the engine mutants and `attest.py check quick`, which
requires `tools/touchfw/sim/attestation/quick.json` written by `cstsim.py verify-all --tier quick` with the vendor
files, and fails when its source hash (all files under `tools/touchfw/sim/` and `tools/touchfw/re/` except the
attestation directory, caches and dot-files) differs from the tree or a step failed. Quick tier: V1 with the frame
source tests, the engine mutants, the vendor parameter check, V2 with and without faults, the null test and vendor
against S, the matrix rows for the trigger, K, the reload restart, mode 6, probe 72 and the timer after a wake, and the calibration
mutants. Full tier: also the whole matrix, the flash mutant sample (gate), the recording twin and the QEMU
cross-check. The quick tier also runs the S7 study's checks `study_hold.py h3`, `gaps` (S and S7, two
repetitions, as the verification review ran it) and `w5b` (one repetition) as development runs. The attestation holds tier, date, source hash, image and ROM sha256,
tool versions, operating system and architecture, per-step pass/fail and output hashes (V2 call counts, null-test
and vendor/S digests); no paths, host or user names. What it is: an honesty record between agents that detects a
stale tree, not a forged one. In a public repository without the vendor files in CI there is no secret, so a
hand-edited file passes the check; CI recomputes what it can without vendor files (self-tests, golden digest, engine
mutants), and the vendor-run digests it records must be reproduced by anyone who reruns the tier, so a hand edit
shows at the next run. `verify-all` runs on the uncommitted tree by design (the attestation is committed with the
change it attests) and does not record a commit.

**Effect of the return window fix (2026-12-10, #296).** The golden digest of the open test firmware and every digest and
call count of the quick tier (null test, vendor and S) are the same before the fix, with `tail_chain` and with the
default `preempt`, so none of these observables shows the old defect or the option.

Gate scenarios: five scenarios, N = 0, `word` N = 1 b0 p0 and the four refill combinations of `word` N = 2, our image of
#275 (sha256 `264cac22...`, built by fef025f4) and the vendor image, 60 runs (separate reviewer, numbers only).
`stall`, `branch` and `end` are 0 in all of them, and every counter is 0 at N = 0 and N = 1 and in `idle` and `touch`.
The other runs, all at N = 2, with the default `preempt`; the numbers in brackets are exceptions:

| Corner | Scenario | Ours: `pop` | `tail` | `unstacking` | `stacking` | Vendor: `pop` | `unstacking` |
|---|---|---|---|---|---|---|---|
| b0 p0 | `driver` / `three` / `palm` | 0 | 0 | 0 / 11 / 13 | 0 | 0 | 2 / 58 / 56 (19, 20) |
| b0 p1 | `driver` / `three` / `palm` | 0 | 0 | 1 / 13 / 14 | 0 / 12 / 13 (20) | 0 / 1 (17) / 0 | 2 / 58 / 56 (19, 20) |
| b1 p0 | `driver` / `three` / `palm` | 0 | 0 / 12 / 13 (19) | 2 / 37 / 41 (19, 20) | 0 | 0 | 0 / 9 / 0 (17) |
| b1 p1 | `driver` / `three` / `palm` | 1 / 25 / 27 (20) | 0 | 1 / 15 / 14 (17, 19) | 0 | 0 | 1 / 1 / 1 (17) |

`tail` and `stacking` are 0 in the vendor image. Four scenarios and corners have a higher-priority arrival in a returning
instruction of either image, so there both variants count for the gate (`preempt` / `tail_chain`):

| Run | Image | Worst latency of exception 20, cycles | Lost wake-ups | INT edges of `preempt` against `tail_chain`, worst |
|---|---|---|---|---|
| b1 p1, `driver` | ours | 21.1 / 21.0 | 1 / 0 | 25 cycles (1.0 µs) later |
| | vendor | 26.6 / 26.6 | 0 / 0 | none |
| b1 p1, `three` | ours | 21.5 / 21.0 | 24 / 12 | 559 cycles (23.1 µs) later |
| | vendor | 26.6 / 26.6 | 0 / 0 | none |
| b1 p1, `palm` | ours | 21.5 / 21.0 | 27 / 13 | 610 cycles (25.2 µs) later |
| | vendor | 26.6 / 26.6 | 0 / 0 | none |
| b0 p1, `three` | ours | 34.6 / 34.6 | 11 / 11 | none |
| | vendor | 28.3 / 28.3 | 2 / 2 | none |

- INT edges, ours minus vendor, worst case in both variants: 1057 cycles (43.7 µs) earlier at b1 p1 and 779 cycles
  (32.2 µs) earlier at b0 p1 `three`. No edge of our image is later than the vendor's in any run. The contents and the
  order of the host events do not depend on the variant.
- Each of the 25 arrivals of our b1 p1 `three` run starts exception 20 7 cycles later with `preempt` and resumes the
  thread 33 cycles later (26 + 7).
- At e683d9a8, where every arrival up to E tail-chained, the lost wake-ups of our b1 p1 runs fell from 1 / 24 / 27 to
  0 / 12 / 13. With `preempt` that gain is gone, so it rests on the variant.
- In our b1 p0 runs `three` / `palm` the fix lowers the lost wake-ups from 22 / 26 to 12 / 13 in both variants (worst
  latency 31.2 cycles). These are the `tail` arrivals of exception 19: if the chip decides before E, the gain is gone
  (G-SIM-33).
- One run samples one phase between the host and the frames, so these counts are no rates.

## Open questions (provisional IDs)

| ID | Question |
|---|---|
| G-SIM-20 | timer: origin of the fixed term c, restart at reload, status layout |
| G-SIM-21 | watchdog count and enable semantics |
| G-SIM-22 | `0x40001080` bit semantics (H-a, H-b, H-c remain) |
| G-SIM-23 | register state at application start (left by the boot loader) |
| G-SIM-24 | CPU clock per mode and wait states (T1-T4) |
| G-SIM-25 | interrupt line semantics and acknowledges (level by default; vendor and S behave the same under both) |
| G-SIM-26 | I²C peripheral between events (STOP event, prefetch, deadline, the waking transaction) |
| G-SIM-27 | RAM at reset |
| G-SIM-28 | AFE register envelope |
| G-SIM-29 | replay fidelity limit |
| G-SIM-30 | duration of the mode-6 conversion code `0x40001086` = `0x81` (decides the watchdog reset after a mode-6 stay) |
| G-SIM-31 | the timer after a deep-sleep wake: stopped until the next reload (fits probe runs 100-102) or another gate, for example bit 3 of `0x40000000`, which the sleep path sets and only a mode entry clears |
| G-SIM-32 | flash wait states on the chip: their number N, the refill after a taken branch (zero or one word, per class), a prefetch buffer or a line wider than 32 bits, and whether address 0 is flash. The `uniform` model is not a bound; a parity gate has to simulate the `word` model at N = 0, 1 and 2 with every combination of the two refill options (#290). N ≤ 2 is an assumption [I]. It may be dropped only when, on a fixed path and at every mark, our image is not above the vendor image in any of the four slopes fetches + beats + vectors + b × branches + p × busy_branches with b, p ∈ {0, 1}, counted since the last wake-up (before the first one since reset). The totals since reset are not enough: a sleep absorbs the stalls before it, so fewer transfers before a wake-up do not make up for more after it. The two slopes with b = p do not cover the mixed ones: fewer plain branches can hide more busy branches. The image of #275 at d4ddb9cc already fails at b = p = 0 (gate run in #291), so the assumption stands. Only timed loops on the chip settle it |
| G-SIM-33 | the last moment of an exception return at which an arriving interrupt still tail-chains: the manuals leave it open, the model takes the end of the returning instruction, and the chip can be earlier or later. Also whether and up to which cycle an interrupt of higher priority preempts the returning instruction (`return_arrival`): its fetch stall, `pop {..., pc}`, `bx lr`, the refill |
| G-SIM-1, G-SIM-3, G-SIM-4 | transfer function, scan noise, listen conversion (signal-processing expert) |

## Related documents

- [touch-controller.md](touch-controller.md): entry point, panel procedures, experiment history.
- [touch-firmware.md](touch-firmware.md): architecture, interrupts, modes and dumps, route-A guide and staged test plan.
- [touch-firmware-algorithms.md](touch-firmware-algorithms.md), [touch-firmware-reference.md](touch-firmware-reference.md), [touch-firmware-config.md](touch-firmware-config.md), [touch-firmware-gaps.md](touch-firmware-gaps.md).
- [touch-raw-recording.md](touch-raw-recording.md): the recording tool the twin follows.
- [touch-readonly-probes.md](touch-readonly-probes.md): probe runs 72/73 (mode 1, then `D1 09`).
- [tools/touchfw/re/README.md](../tools/touchfw/re/README.md): the per-function emulation checks this simulator builds on.
