# Touch firmware simulator (CST226SE)

Status: plan under review (issue #67, phase 1 of #66). This page grows into the design, usage and validation record of the simulator as the work lands.

## Purpose

A "virtual chip" for the Hynitron CST226SE touch controller:

- runs a complete flash image (the vendor image, image S of the development panel, or our own build) together with the ROM dump, from the reset vector, with models of the peripherals on the live code path;
- drives it the way the host does (the kernel driver's I²C transactions, the INT pin);
- feeds the analog front end from synthetic touch scenarios or from raw frames recorded read-only on the panel;
- runs two images in lockstep on the same input and reports every difference the host can see.

Most firmware development and tuning then happens offline, and the single development panel is used only for final validation. Vendor images and the ROM are read from the git-ignored `local/` at run time. No vendor binary, dump, listing or data table is committed; models written from the disassembly of vendor code live under `tools/touchfw/re/sim/` and are marked as such. The simulator engine in `tools/touchfw/sim/` runs without them on the open test firmware; runs of vendor images use them.

## Related documents

- [touch-controller.md](touch-controller.md): entry point, panel procedures, experiment history.
- [touch-firmware.md](touch-firmware.md): architecture, interrupts, modes and dumps, route-A guide and staged test plan.
- [touch-firmware-algorithms.md](touch-firmware-algorithms.md), [touch-firmware-reference.md](touch-firmware-reference.md), [touch-firmware-config.md](touch-firmware-config.md), [touch-firmware-gaps.md](touch-firmware-gaps.md).
- [tools/touchfw/re/README.md](../tools/touchfw/re/README.md): the per-function emulation checks this simulator builds on.
