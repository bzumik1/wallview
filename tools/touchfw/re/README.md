# CST226SE reverse-engineering tools

`cstre.py` disassembles the controller's flash image and the ROM dump, annotates every instruction from
`symbols.tsv`, and checks the addresses in `docs/touch-*.md` against both. It reads only the git-ignored vendor
material under `local/` and writes only to the git-ignored `out/`; nothing it produces may be committed. The
documents it serves are the touch documents `docs/touch-*.md`: [touch-controller.md](../../../docs/touch-controller.md)
(entry point), [touch-firmware.md](../../../docs/touch-firmware.md) (architecture),
[touch-firmware-reference.md](../../../docs/touch-firmware-reference.md) (tables),
[touch-firmware-algorithms.md](../../../docs/touch-firmware-algorithms.md) (signal path),
[touch-firmware-config.md](../../../docs/touch-firmware-config.md) (configuration bytes) and
[touch-firmware-gaps.md](../../../docs/touch-firmware-gaps.md) (open questions).

## Setup

```
python3 -m venv out/venv && out/venv/bin/pip install capstone==5.0.7
```

Inputs (defaults, override with `--flash` / `--rom` before the command):

- `local/firmware/hynitron/cst226se-vendor-0x03000001.bin`: vendor flash image (7680 bytes, sha256 `0496946b…bbf1`).
  Any other image of the same layout works, for example `snap-P.bin` (image S) or a `sweep-*.bin`.
- `local/firmware/hynitron/rom/rom.bin`: ROM `0x8000-0xDFFF` (24576 bytes, sha256 `d677c79c…eb25`). Without it only
  the flash image is analysed.

How both were obtained: `docs/touch-controller.md` ("Where the firmware is", "ROM read (2026-11-30)") and
`docs/touch-firmware.md` §1.

## Commands

Run from the repository root as `out/venv/bin/python -B tools/touchfw/re/cstre.py <command>` (below `$PY` stands for
`out/venv/bin/python -B`; `-B`, or `PYTHONDONTWRITEBYTECODE=1`, keeps Python from writing a `__pycache__` next to
the script; `.gitignore` ignores `__pycache__/` anyway):

| Command | What it does |
|---|---|
| `$PY tools/touchfw/re/cstre.py listing` | writes `out/touchfw-re/<image>.lst` (annotated listing of flash and ROM) and next to it `.functions.tsv`, `.xrefs.tsv` (every call, pointer, indirect call and resolved RAM/MMIO/cfg access with site, function, width and stored value), `.cfg.tsv` (static readers per configuration byte) and `.coverage.txt` (unreached spans, unused veneers, live and dead direct ROM calls) |
| `... func 0x12e0 0xd49e` | prints the annotated function that contains each address |
| `... xref 0x20000aa0 0x95a4` | every call, read, write, pointer and literal that refers to each address (`--block 0x40` also lists accesses inside the following bytes) |
| `... cfg 6a 6b 8c` | static readers of `cfg[0x6a]`, `cfg[0x6b]`, `cfg[0x8c]`; without arguments the whole main table |
| `... diff <a.bin> <b.bin>` | bytes in which two images differ, with the instruction and function or `cfg[]` index they belong to |
| `... check-docs [files]` | checks every `0x…` address, `cfg[0x..]` index, `dfXX→XXXX` veneer pair and gap ID (`G-…`) in `docs/touch-*.md` (or the given files) |
| `... check-symbols` | checks `symbols.tsv`: bad rows, conflicting names, code addresses that are not instructions, and lists functions with several callers that have no name yet |

`check-docs` prints one line per address that needs a look:

- `unknown`: a RAM or MMIO address that is not in `symbols.tsv`, or a gap ID that `docs/touch-firmware-gaps.md`
  does not define;
- `inconsistent`: a code address that falls in the middle of an instruction, an odd address that is not a Thumb
  function pointer, a veneer pair that does not match the ROM, a `cfg[]` index beyond the configuration area, a
  withdrawn `FW-nn` gap ID;
- `unreached`: a flash or ROM address that no static path reaches and no symbol names (wrong address, data, or dead code);
- `ambiguous`: a short form such as `0x1086` that is both a flash address and the low half of a named MMIO
  register (`0x40001086`), or a `0xD0xx` / `0xA0xx` value that is both an I²C register and ROM code; write the full
  MMIO address, put the word `flash` or `ROM` right before the address, or name the I²C register in `symbols.tsv`;
- `noreader` (only with `--noreader`): a `cfg[]` index with no statically resolved reader.

`--all` prints the addresses that check out too, with the function or symbol they resolve to. `--strict` makes both
check commands exit 1 when something needs a look. Exit 0 with "0 findings" is the state the docs should be in
before a commit.

## How the analysis works

- Code is found by recursive descent from the 21 vector-table words, the 27 ROM veneers (`0xDF18-0xDFEF`), every
  `bl`/`b` target, every odd literal-pool word that points at undecoded code (callbacks such as `0x0e95`), and,
  last, every flash or ROM address named in `symbols.tsv` that nothing else reaches. Functions found only through
  that last step are reported as having no live static path (`coverage.txt`; for example the Keil start-up code at
  `0x0054` and the dead functions `0x0b1e` and `0x0c32`).
- The Keil switch helper `0xd53c` (`bl` followed by a byte table) is recognised from its instruction pattern and
  its case targets are followed.
- Register values are tracked per function by constant propagation over the control-flow graph: literal loads,
  `adr`, `movs`/`adds`/`subs`/`lsls`/`lsrs` with known operands, stack slots (`push`/`pop`, `str`/`ldr [sp, #n]`,
  `sub`/`add sp`), and RAM words that every resolved write sets to the same pointer (the configuration pointer
  `0x20000ae8` → `0x1604`, the callback slots, the table pointers `0x20000a8c-0x20000a9c`). Where two paths meet
  with different addresses the register keeps up to four alternatives (shown as `(alt)` / "one of several"); a
  pointer that walks an array in a loop is widened to its start address and its accesses are listed as
  `+index`. A load or store whose base is known is annotated with the RAM variable, MMIO
  register or `cfg[0xNN]` index; a store of a Thumb function pointer is recorded as a callback registration, and a
  `blx` through a register loaded from such a slot is resolved to the callback (for example `0xab3e` in the ROM
  centroid calls `0x0aa8` through `0x20000abc`).
- Not resolved: pointers that arrive as function arguments, and the extent of an indexed or array access (only its
  start is recorded, so `cfg[0x33]` inside a table starting at `cfg[0x32]` shows no reader). A callee is assumed to
  write only the stack word whose address it receives. A `cfg[]` byte without a static reader may still be read;
  `cfg` and `check-docs --noreader` say "no static reader found", never "unused".

## symbols.tsv

Tab separated, one header row, columns `address region name role confidence doc`:

- `address`: hex, either one address or an inclusive range `0xSTART-0xEND` (blocks, tables, register windows).
  Function addresses are even (no Thumb bit). Annotations name an address inside a range as `name+0xOFF` only for
  ranges shorter than 1 KiB; longer ranges only count as known for the checks.
- `region`: `flash`, `rom`, `ram`, `mmio` or `i2c` (I²C register numbers such as `0xD040` or `0xA003`, which
  overlap ROM addresses numerically).
- `name`: snake_case, the name used in the docs where one exists; `v_<name>` for a veneer, `lit_<name>` for a
  literal-pool word, a `_site` or descriptive suffix for an instruction inside a function.
- `role`: one line, with the evidence that matters (registers, values, callers).
- `confidence`: `[C]` confirmed from instructions or measurement, `[I]` inferred, `[U]` unknown or disputed; split
  where the parts differ, for example `[C] writes, [U] meaning`.
- `doc`: the document that describes it.

Append rows, keep one name per address, and run `check-symbols` after editing. The file holds names and roles
only, never bytes or listings of the vendor code.
