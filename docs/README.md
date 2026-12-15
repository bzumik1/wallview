# Documentation index

> [!WARNING]
> **On original firmware, stop before writing to the panel.** The old procedure overwrites `recovery` and the loader writes to `misc`. From the code, the first boot is expected to fail before login. This has not been tried on a stock panel ([#251](https://github.com/bzumik1/wallview/issues/251)). A full development image can erase Android data. Use only the [read-only inventory and backup](bring-up-guide.md#step-1-full-backup).

Every document under `docs/`, grouped by topic; HTML mockups and prototypes under `design/` are linked from the documents they belong to. Read the [architecture overview](architecture.md) first. A note in brackets gives a document's status where it is a design, a study or history.

## Start here

- [Architecture overview](architecture.md): boot chain, A/B updates, processes on the panel, how a change reaches a panel, repository layout.
- [Project README](../README.md): hardware status, phases, licence.
- [Project plan](plan/plan.md): goals, phases and decisions of the project, English transcription of the [original Czech PDF](plan/WallView-projektovy-plan.pdf) (original of 2026-11-09).
- [Development environment](dev-environment.md): macOS test station, Lima build VM, tools.

## Owners: install, recovery and Home Assistant

- [Stock panel](bring-up-guide.md) — Read-only backup, what each layout overwrites and why installation and restoration are on hold.
- [Recovery](recovery.md) — For existing WallView panels, find a symptom, check the layout and see when to stop.
- [Home Assistant integration](home-assistant.md): adding the panel, entities, the kiosk sign-in, diagnostics, Bluetooth proxy, Zigbee and Thread.
- [Home Assistant dashboard](ha-dashboard.md): the WallView dashboard and cards shown on the panel (design; its status line says implementation in progress, PR #75 with the integration's dashboard is merged).
- [Incident 2026-11-11](incident-2026-11-11-recovery-boot.md): loss of Loader mode and the unsuccessful UART search on the first unit.

## OS and boot

- [WallView OS](wallview-os.md): eMMC layout, boot flow, health supervisor, root file system and its upstream version watch, logs, `/data` and `userdata`, thermal protection, DRAM rate, crash records, building a slot.
- [Logging and diagnostics](logging.md): what the panel records after a crash, a power cut, a reset or a failed update, and what reaches Home Assistant (design of issue #76, implemented; status at the top).
- [Writing the open boot chain](open-boot-chain-write.md): mainline TPL, SPL, TF-A and U-Boot on the dev panel: protection design, pins, the staged write S1 to S5 with its results, failure modes.
- [BOOT key in the open boot chain](open-boot-chain-boot-key.md) — How the bootloader reads the button and selects a boot path.
- [BOOT key write plan](open-boot-chain-boot-key-write.md) — Historical test plan for one development panel, including checks and recovery limits.
- [Open boot chain without USB](open-boot-chain-no-usb.md): the study behind it, the `kexec` trials and the reset measurements.
- [Open boot chain rescue](open-boot-chain-rescue.md): micro-USB rescue after opening the panel, a last resort.
- [Mainline U-Boot](mainline-uboot.md): replacing the vendor U-Boot without USB access (analysis of 2026-12-01).
- [DRAM at 666 MHz with an open boot chain](dram-666-open.md): whether the full open boot chain can keep today's DRAM rate (research, the one-shot trial on the closed panel and its results).
- [DRAM at 666 MHz on every start](dram-666-every-start.md): the design and run plan of phase 2, with 333 MHz as the fallback (built, not run on a panel).

## Updates and migration

- [Over-the-air updates](ota.md): A/B slots, the boot copy, guard, trial, golden, RAUC, signing, channels and the update entity; the [breaker procedure](ota.md#breaker-procedure) is the way into golden without SSH.
- [Recovery after A/B migration](migration/ab-recovery.md) — For owners of an already migrated development panel with the vendor bootloader only. Includes golden diagnostics and the limits of USB loader repair.
- [Migration runbook](migration/README.md): order, variables and helpers of the steps that moved the development panel to the A/B layout (historical: completed 2026-12-04).
- [M0: backup](migration/m0-backup.md): read-only backup of all relevant partitions to the Mac.
- [M1, part 1: Wi-Fi and SSH from `/data`](migration/m1-persistent-access.md): making Wi-Fi and the SSH key persistent outside the image.
- [M1, part 2: the breaker session](migration/m1-breaker-session.md): power-cut measurements, including the timing of the breaker procedure.
- [M2: write the slots](migration/m2-write-slots.md): slot A and slot B written, state record created.
- [M3: kexec smoke test of slot A](migration/m3-kexec-slot-a.md): first run of the A/B path from a running system.
- [M4: trial of slot A](migration/m4-trial-slot-a.md): slot A on the real boot path with a manual mark-good.
- [M5: update into B](migration/m5-update-into-b.md): a real update from Home Assistant, then two deliberate failures.
- [M6: the new golden](migration/m6-new-golden.md): replacing golden in `backup` with a good slot's boot image.

## Hardware and bring-up

- [Phase 0 findings](phase0-findings.md): the unit, firmware, partitions, vendor device tree and vendor U-Boot behaviour (historical survey of 2026-11-11).
- [Board notes and test points](board-nspanel-pro-86.md): photos and measured voltages of both board sides.
- [Test log](test-log.md): chronological record of what was tried on the hardware and what happened.
- [Display refresh rate](display-refresh.md): limits of the display chain and how 75 or 90 Hz could be tried (study and plan; its status line says nothing changed on a panel, but the document records a 90 Hz trial on the development panel, and kernel patch `0008` adds the mode as an opt-in).

## Touch

- [Touch controller](touch-controller.md): CST226SE wiring, the controller image on the development panel, safe flashing, experiment history; the entry point to the documents below.
- [Touch firmware](touch-firmware.md): architecture, control flow and the ROM contract of the controller firmware.
- [Touch firmware algorithms](touch-firmware-algorithms.md): signal path and algorithms.
- [Touch firmware configuration](touch-firmware-config.md): every byte of the configuration area.
- [Touch firmware reference](touch-firmware-reference.md): memory map, RAM variables, registers, function catalogue.
- [Touch firmware gaps](touch-firmware-gaps.md): open questions with stable IDs.
- [Touch read-only probes](touch-readonly-probes.md): a read-only measurement session and its results (historical: executed 2026-12-01).

## Audio and voice

- [Voice assistant](voice-assistant.md): audio hardware and the Home Assistant Assist satellite in the agent (study of 2026-11-29; the agent part is implemented; its status line says not yet tested on the panel, but the document records a run on the development panel with injected audio).
- [Voice assistant screen](design/voice-assistant-screen.md) — Design of the native screen shown during a voice conversation.
- [Media player](media-player.md): the panel as a Home Assistant speaker, and the speaker tuning switch.
- [Speaker acoustics](speaker-acoustics.md): speaker measurements with the panel's microphones and the evidence behind the tuning chain.
- [Acoustic echo cancellation](aec.md): removing the panel's own speaker from the microphone signal (design and offline bench; in the agent behind a setting that is off by default).
- [AEC night test](aec-night-test.md): an unattended recording run for the echo canceller work (procedure).
- [Voice calibration and room tests](voice-calibration.md): measuring the wake word, end of speech, latency, the Sound level and the echo canceller in a room with a calibrated talker (procedure and `tools/voice-room/`).

## Radio

- [Radio modes](radio-modes.md): Zigbee coordinator, Zigbee router and Thread images for the EFR32MG21, built from source.
- [Zigbee radio firmware upgrade](zigbee-radio-firmware.md): the first upgrade of the radio and the procedure every later flash follows.
- [Radio firmware builds](../radio-firmware/README.md): build manifests and licences of the radio images.

## Browser, UI and performance

- [Kiosk performance](performance.md): how the dashboard's frame rate is measured, what was found and what was tried.
- [Chromium](chromium.md): the plan to make Chromium the default kiosk engine with WebKit as fallback (design; partly implemented: development images take the Chromium path when chosen and start the browser once `browser-allowed` is written; WebKit stays the default).
- [On-panel UI](panel-ui.md): the native screens that work without Home Assistant: first start, boot, offline, update, screensaver (design; partly implemented: `wallview-ui` draws boot, setup and offline in Chromium mode, info only in renders).
- [Design](design/README.md): WallView OS design kit, logo, colour tokens, typography.

## Project process and history

- [Agent cost](agent-cost.md): measurements and rules that keep the cost of the coding agents down.
- [Upstream register](upstream.md): every change carried against an upstream project and every upstream bug found; updated by every pull request that changes such a patch.
