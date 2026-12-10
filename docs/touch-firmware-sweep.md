# Touch firmware: host phase sweep

`tools/touchfw/app/hostsweep.py` runs one scenario and corner of the [route A application](touch-firmware-app.md) with
the host shifted in cycles, and judges lost wake-ups over the whole sweep. A single simulator run has one fixed host
phase, so it shows either no collision in ROM `main_scan` or the same one in every frame.

The clean-room rule (section 1 of the application document) holds: developers run `--image build` only, `--image vendor`
is for the reviewer.

## Use

```
python3 hostsweep.py reference --image vendor --scenario three --corner "word N=2 b=1 p=1" --out ref.json
python3 hostsweep.py sweep --image build  --reference ref.json --points 0:2178 --out ours.jsonl
python3 hostsweep.py sweep --image vendor --reference ref.json --points 0:2178 --out vendor.jsonl
python3 hostsweep.py judge ours.jsonl vendor.jsonl
```

Both images use one reference file. It pins the panel data per frame and conversion, the first frame and the number of
frames, so both do the same work. A second `sweep` on the same output file does only the missing points. A file of
another image, reference or version of the tool is refused.

| Command | Purpose |
|---|---|
| `reference` | One run at host phase `--host`. `--pinned` takes the panel data and window of another reference. |
| `sweep` | Points as `from:to:step`, a list, or a JSON file. At most 4 processes. |
| `probe`, `edges` | Points that move the first and last event of a report and an acknowledge over a conversion end. |
| `ticks` | Points that move the timer tick in 1-cycle steps over the row work and the conversion end. |
| `host-over` | The host phase that puts a host read over the row of a tick sweep. |
| `refine` | 1-cycle points around every hit of the given sweeps. |
| `summary`, `judge` | Numbers of one image; all conditions of both. |

The edges are aimed, because `main_scan` starts earlier or later when the transfer moves: `probe` lists coarse points,
`sweep --edges` runs them on both images, and `edges` takes the span of either image in which the event passes from one
exception 20 path before the conversion end to 16 cycles after it. The sweep over these points also runs with `--edges`.

```
python3 hostsweep.py probe ref.json --out probe.json
python3 hostsweep.py sweep --image build --reference ref.json --points probe.json --frames 1 --edges \
  --out probe-ours.jsonl
python3 hostsweep.py edges ref.json probe-ours.jsonl probe-vendor.jsonl --out edges.json
```

A tick point is an offset from the end of one conversion of the image itself, because the two images reach that
conversion thousands of cycles apart after the start-up. `ticks` takes a reference of each image (the second with
`--pinned`), and `sweep` takes the image's own one with `--own`. Without a host read use the `host-off` scenarios. With
one, take the references at the phase that `host-over` prints and pass `--read`, which refuses a row that no transfer
covers.

## How a point is run

- The start-up is simulated once. The run forks at the first INT edge after the start of the scenario (`after_ms`, just
  before the finger in `three` and `palm`), so a report before that has the default phase at every point. A tick sweep
  forks 1 ms before the first moved tick.
- The phase is added to the IRQ latency of `mainline_driver` (200 µs). One cycle is 41.339 ns, one byte 2177.12 cycles.
- The window is a fixed number of whole frames, so the sums of both images cover the same frames.

Each line of the output holds, for the window: duration and active cycles of every frame, `main_scan` and `noise_listen`
call (sum, maximum, number), `publish` and INT edge times in total and per frame, exception cycles per exception split
into entry, body and return, the longest handler and entry, waits, exposure, words fetched again, where each handler
returned to, chains and nested entries per pair of exceptions, flash and handler cycles of `main_scan`, flash words and
data beats, blocked cycles, and each lost wake-up with its row, what ended it, its length and the delay of `cb_row`.

## What is judged

Zero tolerance, on the same points for both images. The run itself must be sound: two different images, every point
that was asked for (a full period unless `--points` says otherwise, so a sample never passes), whole windows with the
same number of frames (a period sweep: all of the scenario), calls and reports, no panel data missed, no finding of the
simulator, and collision windows measured in 1-cycle steps.

- None lost in our flash loops, none without host traffic, none in another ROM loop where the vendor has none.
- In ROM `main_scan` with host traffic, ours not above the vendor's in: points with a lost wake-up, number, number per
  conversion that a transfer overlaps, lost cycles (sum, longest), the same split by what ended the sleep and for the
  last row of a pass, the delay of `cb_row` entry, return and pass end, and the widest window.
- Frame, `main_scan` and `noise_listen` duration and active cycles: mean and maximum not above the vendor's. Frame
  start, `publish` and INT edge per frame index, absolute and from the start of the frame, so the lead of our start-up
  hides nothing.
- Every edge must reach a lost wake-up in the last row of a pass on both images; without one it proves nothing.
- A tick sweep is judged at every step instead: no lost wake-up in the row of the tick (without host traffic: in any
  row) that the vendor has not, no conversion, callback or return later in its call, blocked cycles, longest blocked
  stretch, flash and handler cycles and exception entry not above the vendor's.

`also_run` names the simulator variants that a hit makes necessary, as in `accept.py`: the corner with
`return=tail_chain` appended, and `--early` (give it to `reference`) for open stall hits. The exit status is 0 only
when none is left to run, 2 when this run passes and a variant is missing, and 1 when a condition fails.

## A phase is not a point on a circle

A shift by one whole byte puts every byte on the place of the next one, but one byte falls away at the head of the
transfer and one is added at its tail. Inside a transfer the lost wake-ups are the same (a test checks this). If the
head or the tail meets `noise_listen`, which polls, or an IRQ3, the conversions after it move by a handler length. With
the default latency the head does meet `noise_listen`, so a second period gives other collisions than the first.

For the same reason a collision does not have one narrow phase. While a byte handler holds up the code that starts the
next conversion, that conversion moves with the host, and the collision stays for hundreds of phases with single-cycle
holes in it.

So the step is one cycle. The core takes an exception on its own cycle grid, and single-cycle windows were seen; a
sample at half cycles (240 phases over the window edges of `three`) showed no loss that both whole-cycle neighbours
lack.

The `palm` window starts at 1700 ms, when the palm lands; the run of the acceptance script ends before that.
