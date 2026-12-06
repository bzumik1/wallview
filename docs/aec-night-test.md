# AEC night test (#165)

An unattended, quiet run on the development panel that records the echo of the panel's own speaker for the acoustic echo canceller work in [#165](https://github.com/bzumik1/wallview/issues/165). No person is needed. The panel plays short test signals and records both the microphones (PDM card) and the electrical speaker loopback (codec card `Pro`, channel 0, the AEC reference). Everything else is computed offline from the captures: the echo path impulse response and delay, the canceller's ERLE over time and its convergence, the effect of the speaker chain (off, current, #172 R2m), level series, and a silence baseline for noise. Double talk is simulated offline by mixing near-end speech into these far-end-only captures, so the panel never has to play two sources.

The AEC design and the offline bench are described in [aec.md](aec.md). Microphone and loopback facts come from [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164); the capture path and the level rules from [speaker-acoustics.md](speaker-acoustics.md).

## What it touches

- Plays and records with `aplay` and `arecord` only. Nothing is installed, nothing persistent changes, no reboot, no OTA, no agent or Home Assistant setting.
- Changes one runtime mixer value: `Master` playback, set to 168 for the run with `amixer -c Pro sset Master playback 168` and restored to the value read before the run. `Mic Boost` must already be 0; the script refuses to run otherwise and never writes it.
- Writes only under `/tmp/aec-night` on the panel (`/tmp` is RAM: one pass is 36 bytes per captured frame, 1.73 MB per second, so 92 MB for each pass without the chain variants and 147 MB for pass 1 with them, plus 5 MB of signals (15 MB with the variants); a pass is removed once it is fetched) and under `~/WallView/out/aec-165/night-<date>/` on the Mac.
- Runs under the panel lock with the text `T3 Code · AEC night ERLE #165`.

## What plays

All signals are 48 kHz stereo S16 with the same content on both channels (the loopback carries (L+R)/2), generated deterministically on the Mac by `tools/aec/night-signals.py` (seed 165), and played at `Master` playback 168 (−32.6 dB). Every file starts and ends with a fade (50 ms; 30 ms per pink burst; speech-shaped noise in addition has a Hann shape per syllable).

| Signal | Content | Sound | Source peak / RMS | DAC peak / RMS |
|---|---|---|---|---|
| `silence_a`, `silence_b` | nothing played, 11 s capture at the start and at the end | 0 s | | |
| `sweep.wav` | exponential sweep 50 Hz–20 kHz, 4 s, then 1 s of silence | 4 s | −9 / −12 dBFS | −41.6 / −44.6 dB |
| `pink_lo.wav` | 3 pink-noise bursts of 1.2 s, 0.6 s apart | 4.8 s | −13 / −24 dBFS | −45.6 / −56.7 dB |
| `pink_hi.wav` | the same, 10 dB louder | 4.8 s | −3 / −14 dBFS | −35.6 / −46.7 dB |
| `far_off.wav` | speech-shaped noise, 12 s: pink noise shaped like the long-term speech spectrum (high-pass 120 Hz, −9 dB/octave above 800 Hz), modulated into syllables of 120–300 ms in phrases of 1.5–3 s with pauses; no recorded voice | 12 s | −3 / −21 dBFS | −35.6 / −53.7 dB |
| `far_cur.wav`, `far_r2m.wav` (optional) | `far_off.wav` rendered offline through the agent's speaker chain, current defaults and #172 R2m | 12 s each | −1 / −17 dBFS | −33.6 / −49.9 dB |

Order: pass 1 = `silence_a`, sweep, pink low, pink high, speech-shaped (then the two chain variants if given); 60 s of quiet; pass 2 = sweep, pink low, pink high, speech-shaped, `silence_b`. Pass 2 is the repeatability check.

Total sound: 50.5 s without the chain variants, 73.8 s with them (counted from the first to the last audible sample of each file, gaps inside a file included). The script refuses more than 90 s.

Level limits, checked by the script before it touches the panel: DAC peak (source peak + `Master` dB) at most −33.0 dB, DAC RMS at most −44.0 dB. For comparison, the #162 runs went up to −29.1 dB DAC peak (level series, −16 dBFS at `Master` 220) and −33.6 dB (speech, −1 dBFS at 168). Nothing here is louder than that. The loopback is expected at about source + `Master` dB − 2 dB, so its peaks stay between about −48 and −36 dBFS, far below clipping.

R2m (#172) is a setting of the agent's software chain, not of the mixer or ALSA, and `aplay` bypasses the agent. The chain variants are therefore rendered on the Mac before the run, with the offline renderer the speaker work built from the agent's `tuning.rs` (`tuning-offline render IN.wav OUT.wav`; one binary built against `main`'s `agent/src/media/tuning.rs` for current, one against #172's for R2m). Without the two renderers the run plays only the chain-off signals.

## Capture path

The same as #162 and #164: two `arecord` processes started together, `hw:CARD=PDM,DEV=0` 8 channels S32_LE 48 kHz (microphones on channels 2 and 3) and `hw:CARD=Pro,DEV=0` 2 channels S16_LE 48 kHz (loopback on channel 0, inverted), playback with `aplay -D plughw:CARD=Pro,DEV=0` one second after the captures start. One second after the start the script also saves `/proc/asound/{PDM,Pro}/pcm0c/sub0/status` of both streams (`status_<name>.txt`, trigger time and hardware pointer), so the start skew between the two `arecord` processes can be separated from the acoustic delay offline. The first 0.4 s of every PDM capture is start-up garbage and is ignored.

## Running it

Preconditions, all checked before the first sound:
- The coordinator's GO for that night in #7. Earliest night: 2026-12-07 to 12-08, after the 24 h Chromium soak.
- `tools/panel-lock.sh root@PANEL status` says `free` (the script stops with exit code 75 otherwise and does not wait).
- The panel's voice mode is Off or Button. In wake word mode the agent keeps `hw:CARD=PDM,DEV=0` open (`agent/src/voice/audio.rs`), so the script refuses to run, nothing is played, and the run ends with a `Note` in #7. The coordinator checks this in the GO checklist. A Listen press or an answer played during the run only fails to open the device; it cannot damage anything.
- On the panel: the running slot is not on trial (`wallview-state is-trial` fails), uptime at least 10 min, 1-minute load at most 2.0, `MemAvailable` at least the largest pass plus the signals plus 300 MB (computed by the script from the signal plan, about 400 MB without and 460 MB with the chain variants), `/tmp` free at least the largest pass plus the signals plus 128 MB and not under 256 MB, no process holds a sound device (`fuser /dev/snd/pcm*`), the `Pro` playback device and both capture devices are `closed` in `/proc/asound/*/pcm0*/sub0/status`, `Mic Boost` 0, `Master` left equal to right, no leftover `/tmp/aec-night`.

Command, from the repository root on the Mac (`caffeinate` keeps the Mac awake):

```sh
WALLVIEW_PANEL=root@PANEL caffeinate -i tools/aec/night-erle.sh
```

With the chain variants:

```sh
WALLVIEW_PANEL=root@PANEL caffeinate -i tools/aec/night-erle.sh --render-current /path/to/tuning-offline-current --render-r2m /path/to/tuning-offline-r2m
```

`--signals-only` generates and checks the signals without contacting the panel. `--out DIR` overrides the output directory. The run takes 5-6 minutes, so a caller that limits a command's run time must allow at least 10 minutes. The panel address comes from `WALLVIEW_PANEL` (or `--panel`); it is never written in the repository.

What the script does: generate and check the signals; check that the lock is free and take it; run the panel checks above and snapshot the whole `Pro` mixer (`mixer-before.txt`, fetched to the Mac at once); start a guard on the panel (below); upload the signals and a small runner to `/tmp/aec-night` and verify their SHA-256; run pass 1 detached on the panel (`sh run.sh pass1 >pass1.log 2>&1` in its own session, so a dropped ssh connection does not touch it) and poll for its exit code, then fetch its captures and log with their SHA-256 list, verify, delete them on the panel; wait until 60 s after the end of pass 1; the same for pass 2; compute capture levels. On every exit, also after an error or Ctrl-C, it stops the guard by its saved PID, stops its own runner by the PID the runner wrote (only if `/proc/<pid>/cmdline` contains `run.sh`), sets `Master` back, saves the mixer again and compares it with the snapshot, removes `/tmp/aec-night`, releases the lock and writes `summary.json`; after a failed pass it first fetches whatever captures, `status_*.txt` and logs exist. The panel-side runner restores `Master` itself on exit, on INT, TERM, HUP and PIPE.

The guard is a small `sh` script started with `setsid` right after the preflight. If the Mac or the Wi-Fi is gone for about 15 min (longer than the whole run), it stops the runner (only if `/proc/<pid>/cmdline` matches `run.sh`), sets `Master` back from `master0.txt`, removes `/tmp/aec-night` and releases the panel lock only if its owner text is the one of this run. On a normal end the Mac kills the guard, which also exits by itself when `/tmp/aec-night` is gone.

Output in `~/WallView/out/aec-165/night-<date>/`: `stage/` (signals, plans, runner), `captures/pass1`, `captures/pass2` (`pdm_*.wav`, `pro_*.wav`, `status_*.txt`, `mixer-after.txt`, `SHA256SUMS`), `mixer-before.txt`, `mixer-final.txt`, `manifest.json` (signal levels), `levels.json` (capture levels), `summary.json`, `run.log`. The captures are room recordings and stay private on the Mac; they are never committed or posted.

## Coordination texts

Before the run, in #7:

> Start T3 Code · AEC night ERLE #165. Lock `T3 Code · AEC night ERLE #165`. Quiet test signals (sweep, pink noise, speech-shaped noise; at most 74 s of sound, DAC peak ≤ −33.0 dB) at `Master` playback 168, recorded on PDM and the `Pro` loopback into `/tmp/aec-night`; nothing installed, nothing persistent. Way back: `amixer -c Pro sset Master playback <value before>` (in `/tmp/aec-night/master0.txt` and the Mac's `mixer-before.txt`), `rm -rf /tmp/aec-night`, `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`. A panel-side guard does the same by itself 15 min after the start if the Mac is gone.

After the run:

> Done T3 Code · AEC night ERLE #165: run_pass `<true|false>`, `<n>` s of sound, mixer restored `<true|false>`, `/tmp/aec-night` removed `<true|false>`, lock released `<true|false>`. `<failures, or none>`. Way back if anything is left: `ssh root@PANEL 'amixer -c Pro sset Master playback <value before>'`, `ssh root@PANEL 'rm -rf /tmp/aec-night'`, `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`.

If the lock was held, the voice mode was wake word or another precondition failed, post `Note` instead of `Done`: what stopped the run, and that nothing was played.

## Way back

If the script dies mid-way (Mac asleep, network lost, killed) and its cleanup did not run, in this order:

1. Wait 30 s: the panel-side `arecord` and `aplay` stop by themselves within their set durations (at most 16 s), and the runner is detached from the ssh connection, so it finishes its pass and restores `Master` on its own. If nothing else happens, the panel-side guard does all of steps 2-5 about 15 min after the start of the run.
2. Check: `ssh root@PANEL 'cat /tmp/aec-night/run.pid 2>/dev/null; amixer -c Pro sget Master'`. If `run.pid` still exists and that PID is a running `sh run.sh`, `kill <that PID>` (only that PID); the runner then restores `Master`. Do the same for `/tmp/aec-night/guard.pid` (`sh guard.sh`) before step 4, or it only exits by itself.
3. `ssh root@PANEL 'amixer -c Pro sset Master playback <value before>'`, the value from `/tmp/aec-night/master0.txt` on the panel or from `mixer-before.txt` on the Mac (168 unless someone changed the volume). Compare `amixer -c Pro` with `mixer-before.txt`.
4. `ssh root@PANEL 'rm -rf /tmp/aec-night'`.
5. `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`.
6. Post the `Done` comment with what was left and what was done.

Last resort, only by the coordinator and only if the panel does not answer ssh at all: power-cycle it with the Home Assistant switch of its smart plug (always switch it back on). `/tmp` is RAM, so the reboot also removes `/tmp/aec-night` and the lock, and `Master` is a runtime value that starts at its default. Nothing else on the panel changes, so nothing more is needed to undo this test.

## Pass criteria for the run

`summary.json` has `run_pass: true` when all of these hold:
- Both passes' captures fetched and their SHA-256 verified on the Mac; every `pdm_*.wav` and `pro_*.wav` of the plan present, in the expected format and at least 95 % of the planned length.
- Loopback (`Pro` channel 0) never clips (no sample at 99.9 % of full scale), and its peak for every played signal is between −60 and −20 dBFS (expected −48 to −36 dBFS). During the two silences its peak stays at or below −50 dBFS (nothing else played).
- Microphones (PDM channels 2 and 3) never clip, peak at most −6 dBFS, and their RMS during every played signal is at least 10 dB over the RMS of `silence_a`.
- Signal levels within the limits above, total sound at most 90 s.
- Mixer after the run identical to the snapshot, `/tmp/aec-night` removed, lock released, exit code 0.

A failed run is not repeated the same night without the coordinator.

## Pass criteria for the AEC analysis

To be filled with numbers by the offline bench ([aec.md](aec.md)) before the run, and not changed after its data are seen. Every value marked **TBD** is a placeholder.

- Echo path: impulse response from the sweep, both microphones; the delay of the direct path behind the loopback after removing the start skew from `status_*.txt`; tail length to −40 dB. Required: the delay of the two passes agrees within **TBD** ms; the tail fits the canceller's filter length of **TBD** ms.
- ERLE of the canceller (bench configuration **TBD**) on `far_off` and the pink bursts, per 0.5 s block and as a median over the converged part: at least **TBD** dB at `pink_hi`, at least **TBD** dB at `pink_lo`, at least **TBD** dB on `far_off`. Report the bound set by the loopback's own noise (about −78 dBFS RMS, so roughly 30 dB of reference SNR at `pink_hi` and 20 dB at `pink_lo`).
- Convergence: time to reach ERLE − 3 dB of the converged median from a cold start: at most **TBD** s.
- Chain variants (if played): ERLE on `far_cur` and `far_r2m` within **TBD** dB of `far_off`, or the difference explained by the speaker's nonlinearity.
- Repeatability: pass 1 against pass 2, ERLE within **TBD** dB, impulse response energy within **TBD** dB.
- Noise: microphone RMS and spectrum of `silence_a` and `silence_b` as the near-end noise floor; the residual echo after the canceller compared with it (target **TBD** dB above the floor at most).
- Double talk (offline mix of near-end speech at **TBD** dB SIR into the far-end captures): no divergence, ERLE loss at most **TBD** dB.

## Scheduling it as a one-shot task

A one-shot scheduled task with `freshSession: true`, bound to a short dedicated thread, at a time inside the night slot the coordinator gave. Prompt, at most five lines:

```
Run the AEC night test for #165 exactly as in /Users/jakub/WallView/docs/aec-night-test.md (sections "Running it" to "Way back"); if that file is missing, stop and report.
First check that #7 has the coordinator's GO for tonight and that ~/WallView is clean with HEAD equal to origin/main (git fetch, status --porcelain, rev-parse); otherwise post a Note and stop; do not improvise.
The panel address is the WALLVIEW_PANEL environment variable of this Mac's local environment; the run takes 5-6 min, so run the script with Bash timeout 600000 ms or run_in_background.
Post Start before and Done or Note after in #7 with the texts from that file (the Done carries its way back inline); never break a held lock.
Report summary.json's run_pass and failures to the coordinator in at most ten lines.
```

The path names the main checkout, so this procedure must be merged before the task is scheduled.
