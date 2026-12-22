# Touch controller firmware tools

Tools for the Hynitron CST226SE touch controller of the NSPanel Pro 86. Everything about them, the controller and its firmware is in [docs/touch-controller.md](../../docs/touch-controller.md); read it before you run anything here.

> **Warning: flashing the touch controller can leave the panel without touch.**
> The mainline driver never writes the controller's flash (inferred from its source, not yet confirmed: it has no update hook); in WallView only these tools do (the vendor Android kernel is expected to re-flash its own image at probe, never tried). A failed or wrong flash can leave a controller that no longer answers, and its way back depends on the controller's own boot loader, which is neither documented nor dumped. Beyond that there is only SWD with the panel opened (pins unknown) or a replacement controller or board.
>
> The documented order is mandatory; the [flashing procedure](../../docs/touch-controller.md#flashing-procedure) lists all preconditions, among them the vendor image's sha256 checked right before flashing:
> 1. `boot-check` passes on this panel with the same `cstfw` build, and `info` shows the seven expected rows.
> 2. No-op re-flashes of the vendor image succeed before any modified image is flashed.
> 3. After a failed flash (the marker `/data/wallview/cstfw-failed` exists), only `recover` with the vendor image touches the chip: do not power off or reboot, do not bind the driver, do not run any other command that touches the chip (`flash`, `boot-check`, `boot-checksum`, `info` or the probes); `panel-cstfw.sh state` and `follow` only read; [states and commands](../../docs/touch-controller.md#states) ([way back by hand](../../docs/touch-controller.md#way-back-by-hand)).
>
> In this project every flash also needs the owner's explicit approval, an independent review of any modified image, the panel lock and a written way back.

| Tool | Runs on | Purpose |
|---|---|---|
| `cstfw.c` | panel | `info`, `boot-check`, `boot-checksum`, `flash`, `flash --recover`, and the read-only probes `reset`, `boot-probe`, `watch`, `peek` |
| `panel-cstfw.sh` | Mac | `build` of the pinned writer; sessions, reads and `watch`, `flash` of the vendor image or a candidate with a manifest, `release`, `return`, `recover`, rehearsals, `follow`, `state` |
| `cstfw-run.sh` | panel | every check and state change on the panel and the detached runner; `recover` by hand without the Mac |
| `cstimg.py` | Mac | `show` an image's fields, `set` configuration bytes into a new file with a new checksum |
| `cst-read-trampoline.py`, `cstrom.c` | Mac, panel | the ROM-read image and the reader that uses it |
| `re/` | Mac | reverse-engineering and emulation checks ([README](re/README.md)) |

Exit codes and what to do after each are in the [`cstfw` section](../../docs/touch-controller.md#cstfw-on-the-panel). The vendor image is vendor firmware and is never part of this repository; where it comes from is in [where the firmware is](../../docs/touch-controller.md#where-the-firmware-is).
