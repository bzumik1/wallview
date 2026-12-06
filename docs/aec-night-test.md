# AEC night test (#165)

An unattended, quiet run on the development panel that records the echo of the panel's own speaker for the acoustic echo canceller work in [#165](https://github.com/bzumik1/wallview/issues/165). No person is needed. The panel plays short test signals and records both the microphones (PDM card) and the electrical speaker loopback (codec card `Pro`, channel 0, the AEC reference). Everything else is computed offline from the captures: the echo path impulse response and delay, the canceller's ERLE over time and its convergence, the effect of the speaker chain (off, current, #172 R2m), level series, and a silence baseline for noise. Double talk is simulated offline by mixing near-end speech into these far-end-only captures, so the panel never has to play two sources.

The AEC design and the offline bench are described in [aec.md](aec.md). Microphone and loopback facts come from [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164); the capture path and the level rules from [speaker-acoustics.md](speaker-acoustics.md).

## What it touches

- Plays and records with `aplay` and `arecord` only. Nothing is installed, nothing persistent changes, no reboot, no OTA, no agent or Home Assistant setting.
- Changes one runtime mixer value: `Master` playback, set to 168 for the run with `amixer -c Pro sset Master playback 168` and restored to the value read before the run. `Mic Boost` must already be 0; the script refuses to run otherwise and never writes it.
- Writes only under `/tmp/aec-night` on the panel (about 110 MB of captures at most, removed after each pass is fetched) and under `~/WallView/out/aec-165/night-<date>/` on the Mac.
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
- On the panel: the running slot is not on trial (`wallview-state is-trial` fails), uptime at least 10 min, 1-minute load at most 2.0, `MemAvailable` at least 300 MB, `/tmp` at least 256 MB free, no process holds a sound device (`fuser /dev/snd/pcm*`), `Mic Boost` 0, `Master` left equal to right, no leftover `/tmp/aec-night`.

Command, from the repository root on the Mac (`caffeinate` keeps the Mac awake):

```sh
WALLVIEW_PANEL=root@PANEL caffeinate -i tools/aec/night-erle.sh
```

With the chain variants:

```sh
WALLVIEW_PANEL=root@PANEL caffeinate -i tools/aec/night-erle.sh --render-current /path/to/tuning-offline-current --render-r2m /path/to/tuning-offline-r2m
```

`--signals-only` generates and checks the signals without contacting the panel. `--out DIR` overrides the output directory. The run takes about 6 minutes.

What the script does: generate and check the signals; check that the lock is free and take it; run the panel checks above and snapshot the whole `Pro` mixer (`mixer-before.txt`, fetched to the Mac at once); upload the signals and a small runner to `/tmp/aec-night` and verify their SHA-256; run pass 1, fetch its captures with their SHA-256 list, verify, delete them on the panel; wait until 60 s after the end of pass 1; the same for pass 2; compute capture levels. On every exit, also after an error or Ctrl-C, it stops its own runner by the PID the runner wrote, sets `Master` back, saves the mixer again and compares it with the snapshot, removes `/tmp/aec-night`, releases the lock and writes `summary.json`. The panel-side runner restores `Master` itself on exit and on a lost connection.

Output in `~/WallView/out/aec-165/night-<date>/`: `stage/` (signals, plans, runner), `captures/pass1`, `captures/pass2` (`pdm_*.wav`, `pro_*.wav`, `status_*.txt`, `mixer-after.txt`, `SHA256SUMS`), `mixer-before.txt`, `mixer-final.txt`, `manifest.json` (signal levels), `levels.json` (capture levels), `summary.json`, `run.log`. The captures are room recordings and stay private on the Mac; they are never committed or posted.

## Coordination texts

Before the run, in #7:

> Start T3 Code · AEC night ERLE #165. Lock `T3 Code · AEC night ERLE #165`. Quiet test signals (sweep, pink noise, speech-shaped noise; at most 74 s of sound, DAC peak ≤ −33.6 dB) at `Master` playback 168, recorded on PDM and the `Pro` loopback into `/tmp/aec-night`; nothing installed, nothing persistent. Way back: `amixer -c Pro sset Master playback <value before>` (in `/tmp/aec-night/master0.txt` and the Mac's `mixer-before.txt`), `rm -rf /tmp/aec-night`, `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`.

After the run:

> Done T3 Code · AEC night ERLE #165: run_pass `<true|false>`, `<n>` s of sound, mixer restored `<true|false>`, `/tmp/aec-night` removed `<true|false>`, lock released `<true|false>`. `<failures, or none>`. Way back if anything is left: as in the Start comment.

If the lock was held or a precondition failed, post `Note` instead of `Done`: what stopped the run, and that nothing was played.

## Way back

If the script dies mid-way (Mac asleep, network lost, killed) and its cleanup did not run, in this order:

1. Wait 30 s: the panel-side `arecord` and `aplay` stop by themselves within their set durations (at most 16 s), and the runner restores `Master` when its connection drops.
2. Check: `ssh root@PANEL 'cat /tmp/aec-night/run.pid 2>/dev/null; amixer -c Pro sget Master'`. If `run.pid` still exists and that PID is a running `sh run.sh`, `kill <that PID>` (only that PID); the runner then restores `Master`.
3. `ssh root@PANEL 'amixer -c Pro sset Master playback <value before>'`, the value from `/tmp/aec-night/master0.txt` on the panel or from `mixer-before.txt` on the Mac (168 unless someone changed the volume). Compare `amixer -c Pro` with `mixer-before.txt`.
4. `ssh root@PANEL 'rm -rf /tmp/aec-night'`.
5. `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`.
6. Post the `Done` comment with what was left and what was done.

Nothing else on the panel changes, so a reboot is never needed to undo this test.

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
Run the AEC night test for #165 exactly as in ~/WallView/docs/aec-night-test.md (sections "Running it" to "Way back").
If that file is missing, or #7 has no coordinator GO for tonight, stop and report; do not improvise.
Post Start before and Done or Note after in #7 with the texts from that file; never break a held lock.
Report summary.json's run_pass and failures to the coordinator in at most ten lines.
```

The path names the main checkout, so this procedure must be merged before the task is scheduled.
