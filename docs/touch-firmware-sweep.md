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
| `edges` | Points that move the first and last event of a report and an acknowledge over a conversion end, for a middle row and the last row of a pass. `--handler` is the longest exception 20 path of the other image. |
| `ticks` | Points that move the timer tick in 1-cycle steps over the row work and the conversion end, for the references of one or both images. `host-over` gives the phase that puts a host read there; take a `reference` at that phase first. |
| `refine` | 1-cycle points around every hit of the given sweeps. |
| `summary`, `judge` | Numbers of one image; all conditions of both. |

## How a point is run

- The start-up is simulated once. The run forks at the first INT edge after the finger, because the phase has no effect
  before it. A tick sweep forks 1 ms before the first moved tick.
- The phase is added to the IRQ latency of `mainline_driver` (200 µs). One cycle is 41.339 ns, one byte 2177.12 cycles.
- The window is a fixed number of whole frames, so the sums of both images cover the same frames.

Each line of the output holds, for the window: duration and active cycles of every frame, `main_scan` and `noise_listen`
call (sum, maximum, number), `publish` and INT edge times, exception cycles per exception split into entry, body and
return, the longest handler, waits, exposure, words fetched again, where each handler returned to, chains and nested
entries per pair of exceptions, flash words and data beats, blocked cycles, and each lost wake-up with its row, what
ended it, its length and the delay of `cb_row`.

## What is judged

Zero tolerance, on the same points for both images:

- none lost in our flash loops, none without host traffic, none in another ROM loop where the vendor has none;
- in ROM `main_scan` with host traffic, ours not above the vendor's in: points with a lost wake-up, number, number per
  conversion that a transfer overlaps, lost cycles (sum, longest), the same split by what ended the sleep and for the
  last row of a pass, the delay of `cb_row` entry, return and pass end, and the widest window;
- frame, `main_scan` and `noise_listen` duration and active cycles, `publish` and INT edge times: mean and maximum not
  above the vendor's;
- with a moved tick, no conversion, callback or return later than the vendor's, point by point.

## A phase is not a point on a circle

A shift by one whole byte puts every byte on the place of the next one, but one byte falls away at the head of the
transfer and one is added at its tail. Inside a transfer the lost wake-ups are the same (a test checks this). If the head
or the tail meets `noise_listen`, which polls, or an IRQ3, the conversions after it move by a handler length. With the
default latency the head does meet `noise_listen`, so a second period gives other collisions than the first.

For the same reason a collision does not have one narrow phase. While a byte handler holds up the code that starts the
next conversion, that conversion moves with the host, and the collision stays for hundreds of phases with single-cycle
holes in it.
