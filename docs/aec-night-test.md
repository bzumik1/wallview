# AEC night test (#165)

An unattended, quiet run on the development panel that records the echo of the panel's own speaker for the acoustic echo canceller work in [#165](https://github.com/bzumik1/wallview/issues/165). No person is needed. The panel plays short test signals and records both the microphones (PDM card) and the electrical speaker loopback (codec card `Pro`, channel 0, the AEC reference). Everything else is computed offline from the captures: the echo path impulse response and delay, the canceller's ERLE over time and its convergence, the effect of the speaker chain (off, current, #172 R2m), level series, and a silence baseline for noise. Double talk is simulated offline by mixing near-end speech into these far-end-only captures, so the panel never has to play two sources.

A third pass, the agent pass, records new material (chime, DTMF and ring tones, music, new speech-shaped sound, `Master` 168 and 200, a `Master` step and an `arecord` restart during playback) through exactly the capture path of the agent's echo canceller, and the offline binary `aec-replay` runs those captures through the agent's own code. The night test therefore does not need an agent build with the canceller on the panel, and the `echo-cancellation` switch stays `off`. Whether the canceller works live (switch on, a Listen press while the panel plays) is a separate daytime step for later, not part of this test.

The AEC design and the offline bench are described in [aec.md](aec.md). Microphone and loopback facts come from [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164); the capture path and the level rules from [speaker-acoustics.md](speaker-acoustics.md).

## What it touches

- Plays and records with `aplay` and `arecord` only. Nothing is installed, nothing persistent changes, no reboot, no OTA, no agent or Home Assistant setting.
- Changes one runtime mixer value: `Master` playback, set per capture to 168 or 200 with `amixer -c Pro sset Master playback <value>` (once stepped from 168 to 200 during playback) and restored to the value read before the run. `Mic Boost` must already be 0; the script refuses to run otherwise and never writes it.
- Writes only under `/tmp/aec-night` on the panel and under `~/WallView/out/aec-165/night-<date>/` on the Mac. `/tmp` is RAM. Passes 1 and 2 capture 36 bytes per 48 kHz frame, 1.73 MB per second: 92 MB each without the chain variants, 147 MB for pass 1 with them. The agent pass captures 16 bytes per 16 kHz frame plus 4 bytes per 48 kHz frame, 0.45 MB per second: 41 MB. Signals: 17 MB (22 MB with the variants). A pass is removed once it is fetched, so the largest pass plus the signals is the peak.
- Runs under the panel lock with the text `T3 Code · AEC night ERLE #165`.

## What plays

All signals are 48 kHz stereo S16 with the same content on both channels (the loopback carries (L+R)/2), generated deterministically on the Mac by `tools/aec/night-signals.py` (seed 165, agent material seed 1652; two runs give the same SHA-256), and played at `Master` playback 168 (−32.6 dB) or 200 (−20.6 dB). Every file starts and ends with a fade (50 ms; 30 ms per pink burst; 5–20 ms per tone, chord or piece of the agent material; speech-shaped sound in addition has a Hann shape per syllable).

| Signal | Content | Sound | Source peak / RMS | DAC peak / RMS / loudest 100 ms |
|---|---|---|---|---|
| `silence_a`, `silence_b` | nothing played, 11 s capture at the start and at the end | 0 s | | |
| `sweep.wav` | exponential sweep 50 Hz–20 kHz, 4 s, then 1 s of silence | 4 s | −9 / −12 dBFS | −41.6 / −44.7 / −44.5 dB |
| `pink_lo.wav` | 3 pink-noise bursts of 1.2 s, 0.6 s apart | 4.8 s | −13 / −24 dBFS | −45.6 / −56.8 / −56.1 dB |
| `pink_hi.wav` | the same, 10 dB louder | 4.8 s | −3 / −14 dBFS | −35.6 / −46.8 / −46.2 dB |
| `far_off.wav` | speech-shaped noise, 12 s: pink noise shaped like the long-term speech spectrum (high-pass 120 Hz, −9 dB/octave above 800 Hz), modulated into syllables of 120–300 ms in phrases of 1.5–3 s with pauses; no recorded voice | 12 s | −3 / −21 dBFS | −35.6 / −53.8 / −47.1 dB |
| `far_cur.wav`, `far_r2m.wav` (optional) | `far_off.wav` rendered offline through the agent's speaker chain, current defaults and #172 R2m | 12 s each | −1 / −17 dBFS | −33.6 / −49.9 dB |
| `agent_silence_a`, `agent_silence_b` | nothing played, 8 s capture at the start and at the end of the agent pass | 0 s | | |
| `agent168.wav`, `Master` 168 | 1 s silence; doorbell-like chime (two ding-dongs, 659/523 Hz with inharmonic partials 2, 2.76, 4.07, overlapping decays), 1 s silence; DTMF `16509#` (100 ms tones, 80 ms gaps) and a ring cadence (400 + 450 Hz, 0.4/0.2/0.4 s), 1 s silence; music-like clip (four chords with bass, kick and hi-hat, 4 s), 1 s silence; new speech-shaped sound (8 s: a pulse train with a varying pitch through vowel formants, a quarter of the syllables noise, soft-limited), 1.5 s silence | 20.2 s (12.9 s with `--no-tonal`) | −5.0 / −18.9 dBFS | −37.6 / −51.6 / −44.6 dB |
| `agent200.wav`, `Master` 200 | the chime and the tones as above and 6 s of other speech-shaped sound, all 12 dB lower in the file | 13.1 s (5.6 s with `--no-tonal`) | −18.0 / −30.0 dBFS | −38.6 / −50.7 / −44.6 dB |
| `agent_step.wav` | 8 s of other speech-shaped sound; `Master` 168, stepped to 200 five seconds after `aplay` starts (four seconds into the sound) | 7.6 s | −19.6 / −32.7 dBFS | −40.3 / −53.3 / −44.4 dB at 200 |
| `agent_restart.wav`, `Master` 168 | 8 s of other speech-shaped sound; the loopback `arecord` is killed by its PID five seconds after `aplay` starts and restarted | 7.5 s | −7.1 / −23.6 dBFS | −39.7 / −56.2 / −44.6 dB |

Order: pass 1 = `silence_a`, sweep, pink low, pink high, speech-shaped (then the two chain variants if given); 60 s of quiet; pass 2 = sweep, pink low, pink high, speech-shaped, `silence_b`; 60 s of quiet; pass 3 (agent pass) = `agent_silence_a`, `agent_168`, `agent_200`, `agent_step`, `agent_restart`, `agent_silence_b`. Pass 2 is the repeatability check. Every agent-pass file starts with 1 s of silence and the capture starts 1 s before `aplay`, so the canceller sees about 1.75 s of quiet before the first sound (it needs one quiet window to learn its floors), and the gaps inside the files are the silences between.

`--no-tonal` drops the chime and the DTMF and ring tones from `agent168.wav` and `agent200.wav`; everything else, music and speech included, stays sample for sample the same (the tonal pieces use no random numbers), and `sections.json` then lists no tonal pieces, so the tonal criterion below has nothing to score. The ding-dong and the 400 + 450 Hz ring cadence are the sounds most likely to wake someone or to be taken for a real doorbell or phone at night, so they are played only with Jakub's explicit OK in the coordinator's thread for that night; without it the run uses `--no-tonal`.

Total sound: pass 1 25.2 s (48.5 s with the variants), pass 2 25.2 s, pass 3 48.4 s (33.5 s with `--no-tonal`); 98.9 s without the chain variants, 122.2 s with them; with `--no-tonal` 84.0 s and 107.3 s (counted from the first to the last audible sample of each file, gaps inside a file included, so the 1 s silences inside the agent files count as sound). The script refuses more than 125 s. The cap was 90 s; the agent pass needs the four material types at 168, the tonal material and speech again at 200, and one clip each for the step and the restart, about 48 s, and this is the smallest set that covers every item of [aec.md](aec.md#night-recording-additions). It stays under 150 s for the whole night, at the same levels as before.

Level limits, checked by the script before it touches the panel, at the highest `Master` a file is played at (200 for `agent_step.wav` because of the step): DAC peak (source peak + `Master` dB) at most −33.0 dB, DAC RMS at most −44.0 dB, and the loudest 100 ms RMS (windows every 50 ms) at most −44.0 dB DAC, so that no syllable, chord or tone burst is held loud even when the file's average is low. At `Master` 200 that means a source peak of at most −12.4 dBFS and an active RMS of at most −23.4 dBFS, so the files for 200 are 12 dB lower and the sound in the room is no louder than at 168. Only 168 and 200 are allowed. For comparison, the #162 runs went up to −29.1 dB DAC peak (level series, −16 dBFS at `Master` 220) and −33.6 dB (speech, −1 dBFS at 168). No peak here reaches those; #162 did not measure 100 ms RMS, so that limit has no comparison and stands on its own. The chain variants are checked against the same limits and the script refuses them if their rendering is louder. The loopback is expected at about source + `Master` dB − 2 dB, so its peaks stay between about −48 and −36 dBFS, far below clipping.

R2m (#172) is a setting of the agent's software chain, not of the mixer or ALSA, and `aplay` bypasses the agent. The chain variants are therefore rendered on the Mac before the run, with the offline renderer the speaker work built from the agent's `tuning.rs` (`tuning-offline render IN.wav OUT.wav`; one binary built against `main`'s `agent/src/media/tuning.rs` for current, one against #172's for R2m). Without the two renderers the run plays only the chain-off signals.

## Capture path

Passes 1 and 2: the same as #162 and #164, two `arecord` processes started together, `hw:CARD=PDM,DEV=0` 8 channels S32_LE 48 kHz (microphones on channels 2 and 3) and `hw:CARD=Pro,DEV=0` 2 channels S16_LE 48 kHz (loopback on channel 0, inverted), playback with `aplay -D plughw:CARD=Pro,DEV=0` one second after the captures start. One second after the start the script also saves `/proc/asound/{PDM,Pro}/pcm0c/sub0/status` of both streams (`status_<name>.txt`, trigger time and hardware pointer), so the start skew between the two `arecord` processes can be separated from the acoustic delay offline. The first 0.4 s of every PDM capture is start-up garbage and is ignored.

Pass 3 (agent pass): the two `arecord` processes of the agent's canceller, started in the agent's order (microphone first), with exactly its arguments plus `-d` and the output redirected to a file:

```
arecord -q -D hw:CARD=PDM,DEV=0 -t raw -f S32_LE -r 16000 -c 4 -F 32000 -B 256000 -d <s> >pdm_<name>.raw
arecord -q -D hw:CARD=Pro,DEV=0 -t raw -f S16_LE -r 48000 -c 2 -F 32000 -B 256000 -d <s> >pro_<name>.raw
```

They are the arguments of `Capture::open` and `open_reference` (`agent/src/voice/audio.rs`, constants in `microphone.rs` and `echo.rs`) and must match the agent build that will run the canceller; the plan step reads those constants from the checked-out source and the written runner and refuses to run on a difference, so a change there must be made in `night-erle.sh` too. Each `arecord`'s stderr goes to `<pdm|pro>_<name>.err` (the agent watches it for `overrun`). One second after the start, `/proc/asound/<card>/pcm0c/sub0/status` and `hw_params` of each stream are saved as `status_<name>_pdm.txt` and `status_<name>_pro.txt`: the trigger times give the start skew, `period_size` and `buffer_size` the periods the replay uses. For the restart, the runner kills the loopback `arecord` by the PID it captured when it started it (`$!`), and only if `/proc/<pid>/cmdline` still contains `arecord`; otherwise it stops the pass with an error. The process is its own child and is not reaped before the `wait`, so the PID should not be reused, but if that `arecord` already ended early the check keeps a stray `kill` from reaching anything else. It then waits for it, starts a new one into `pro_<name>_b.raw` for the rest of the capture and saves `status_<name>_pro_b.txt`. For the step it runs `amixer -c Pro sset Master playback 200` while `aplay` plays. Both are logged in `pass3.log` (`restart <name>`, `step <name> 200`).

## Agent replay (`aec-replay`)

`agent/src/bin/aec-replay` feeds the agent-pass captures through the agent's own code: the microphone through `Conditioner` (`agent/src/voice/microphone.rs`: channel 2, 100 Hz high-pass, first 250 ms dropped) with an `EchoPath` of the chosen preset, the loopback through `ReferenceConditioner` (decimator, high-pass, 250 ms dropped) and `echo::deliver`, which the live reader thread also uses. The two raw streams are cut into their periods and delivered in the order in which they would arrive: period k of a stream at its trigger time + (k + 1) periods, the loopback first on a tie. The second loopback stream of the restart raises the loopback's overrun flag at its first period, as an `overrun` line from `arecord` would, so `EchoPath` realigns the streams without resetting the canceller (the live agent treats an ended loopback as the end of cancellation until the microphone reopens; an `overrun` and this restart both break the alignment, and the realign is the path under test). A second `Conditioner` without the canceller gives the microphone stream the output is compared with.

Output: the canceller's output as delivered by the agent (`<name>.wav`, 16 kHz mono S16, gain 0 dB) and `<name>.json`: lag changes with time, realigns, the number of blocks and the time per block (on the machine that runs the replay, not the panel), the loopback onset, and for every 250 ms segment of the microphone stream the loopback RMS and the microphone, output and linear (MDF error) levels in dBFS in 300–7000 Hz and in 300–500, 500–1000, 1000–2000, 2000–4000, 4000–7000 Hz (Welch, 512-point Hann frames). The output is compared one block (128 samples) later than the microphone, the delay the canceller and the delayed pass-through both add. Times are seconds from the start of the microphone stream. The onset and the loopback RMS are taken on the loopback as the canceller sees it (decimated, 100 Hz high-pass, first 250 ms dropped, with the decimator's delay taken out), because the raw loopback carries a DC offset of about −40 counts at `Mic Boost` 0 and a step when the stream opens ([#164](https://github.com/bzumik1/wallview/issues/164)), which on the raw samples put the onset at the first sample and the RMS of silence near −58 dBFS. The loopback RMS therefore leaves out content below 100 Hz, and reads −200 dBFS where no stream has a sample, such as the first 250 ms after the restart. The onset is found on 5 ms frames of that loopback. The threshold is the higher of 35 dB below the loudest frame and 6 dB over the 1st percentile of all frames (the noise). The onset frame is the first that starts a run of 3 consecutive frames at the threshold and has at least 8 of the 12 frames from it at the threshold; within it the onset is the first sample at the threshold's amplitude, so its resolution is about 5 ms. A click of a few milliseconds, such as the one when the codec powers its playback path up as `aplay` opens or down a few seconds after the last file, is therefore no onset, and a capture with no sustained sound has none. A quiet start counts when it is within 35 dB of the loudest frame; a stream that holds sound in more than 99 % of its frames has no noise estimate and no onset. The onset cannot see sound below the threshold. On the 2026-12-07 captures the noise is about −85 dBFS and the threshold about −79 dBFS in 5 ms frames, while the first 100 ms of `agent_step` and the first 50 ms of `agent_restart` (the files made for `Master` 200, played at 168) lie at −108 to −75 dBFS. Their onsets therefore come late. The scorer does not place the pieces from the onset for this reason, but from the envelope match below.

```
aec-replay --microphone pdm_<name>.raw --reference pro_<name>.raw <start_s> [--reference pro_<name>_b.raw <start_s>] \
  [--preset balanced|near|strong] [--microphone-period 512] [--reference-period 1536] --output OUT.wav --json OUT.json
```

`night-signals.py agent-score` computes the start offsets from the trigger times and the periods from `hw_params`, runs the replay for every agent-pass capture and applies the criteria below (`aec.json`, the replays in `aec/`). The agent crate builds only on Linux, so the replay runs in the build VM. For the scoring the binary is built from `main` (the canceller code that is merged), in a target directory of the thread that scores, for example:

```sh
mkdir OUT/replay-src
git -C ~/WallView archive origin/main agent | tar -x -C OUT/replay-src
limactl shell wallview -- bash -c 'cd OUT/replay-src/agent && CARGO_TARGET_DIR=~/WallView/out/aec-replay-target cargo build --release --locked -j3 --bin aec-replay'
python3 tools/aec/night-signals.py agent-score --manifest OUT/manifest.json --captures OUT/captures --out OUT/aec.json \
  --replay "limactl shell wallview -- $HOME/WallView/out/aec-replay-target/release/aec-replay"
```

`OUT` is the absolute path of the run's output directory. The source comes from `origin/main` by `git archive` into the scored run's own directory, for the daytime scoring of saved captures (afterwards `rm -rf OUT/replay-src`); a `--replay` during the night run needs a binary built beforehand elsewhere, because the script refuses an existing `OUT`; never from the working tree of `~/WallView`, which may hold other agents' work. `OUT` must be under `~/WallView`, which the VM mounts at the same path. With `--replay` the night script does the same right after the captures, so the night needs nothing else; without it the scoring is a daytime step on the saved captures. The replay's unit tests check that it gives the same output and lag changes as the same `Conditioner`, `ReferenceConditioner` and `EchoPath` fed by hand in the same order, that a second loopback stream realigns once without a reset, and the band levels of a sine.

## Running it

Preconditions, all checked before the first sound:
- The coordinator's GO for that night in #7. Earliest night: 2026-12-07 to 12-08, after the 24 h Chromium soak.
- Tonal material: the GO says either "tonal OK" (Jakub's explicit OK for that night, given in the coordinator's thread) or nothing; without "tonal OK" the run uses `--no-tonal`. The coordinator checks this in the GO checklist.
- `tools/panel-lock.sh root@PANEL status` says `free` (the script stops with exit code 75 otherwise and does not wait).
- The panel's voice mode is Off or Button. In wake word mode the agent keeps `hw:CARD=PDM,DEV=0` open (`agent/src/voice/audio.rs`), so the script refuses to run, nothing is played, and the run ends with a `Note` in #7. The coordinator checks this in the GO checklist. A Listen press or an answer played during the run only fails to open the device; it cannot damage anything.
- The agent on the panel can be any build; it needs no canceller code, and `echo-cancellation` stays `off` (the agent-pass captures are scored offline by `aec-replay`).
- On the panel: the running slot is not on trial (`wallview-state is-trial` fails), uptime at least 10 min, 1-minute load at most 2.0, `MemAvailable` at least the largest pass plus the signals plus 300 MB (computed by the script from the signal plan: 404 MB without and 461 MB with the chain variants), `/tmp` free at least the largest pass plus the signals plus 128 MB and not under 256 MB (256 MB without and 290 MB with the variants), no process holds a sound device (`fuser /dev/snd/pcm*`), the `Pro` playback device and both capture devices are `closed` in `/proc/asound/*/pcm0*/sub0/status`, `Mic Boost` 0, `Master` left equal to right, no leftover `/tmp/aec-night`.

Command, from the repository root on the Mac (`caffeinate` keeps the Mac awake):

```sh
WALLVIEW_PANEL=root@PANEL caffeinate -i tools/aec/night-erle.sh
```

The night of #165 runs without the chain variants: they are optional, #172 is not decided, and their speech-shaped files are expected to fail the 100 ms RMS cap, in which case the script stops before it takes the lock. With the chain variants, once they pass the level check:

```sh
WALLVIEW_PANEL=root@PANEL caffeinate -i tools/aec/night-erle.sh --render-current /path/to/tuning-offline-current --render-r2m /path/to/tuning-offline-r2m
```

`--signals-only` generates and checks the signals without contacting the panel. A panel run refuses an `OUT` outside `~/WallView/out/aec-165/` and stops if that directory is missing or not ignored by git, so it never writes to a tracked path. `--out DIR` overrides the output directory. `--no-tonal` leaves out the tonal material (above). `--replay COMMAND` scores the agent pass after the captures (above); its result does not change `run_pass`. The run takes about 9–10 minutes (the panel plays and records for about 3.5 minutes, plus two 60 s gaps, fetching about 225 MB over Wi-Fi and the level analysis), so a caller that limits a command's run time must allow at least 20 minutes. Worst case, the guard ends the panel side 20 min after its start, the release then takes at most about 2 min (two ssh calls with 10 s connect and 15 s keepalive limits, up to 30 s for the runner to stop, `amixer`, `rm`, the lock), the level analysis about 1 min, and with `--replay` the six agent-pass replays at most 120 s each, 12 min: about 35 min in all. The panel address comes from `WALLVIEW_PANEL` (or `--panel`); it is never written in the repository.

What the script does: generate and check the signals; check that the lock is free and take it; run the panel checks above and snapshot the whole `Pro` mixer (`mixer-before.txt`, fetched to the Mac at once); start a guard on the panel (below); upload the signals and a small runner to `/tmp/aec-night` and verify their SHA-256; run pass 1 detached on the panel (`sh run.sh pass1 >pass1.log 2>&1` in its own session, so a dropped ssh connection does not touch it) and poll for its exit code, then fetch its captures and log with their SHA-256 list, verify, delete them on the panel; wait until 60 s after the end of pass 1; the same for pass 2 and, after another 60 s, pass 3; release the panel (below) and write a provisional `summary.json` (it says `run_pass: false`, `levels.json` missing, until the next step); compute capture levels; with `--replay`, score the agent pass (each `aec-replay` run limited to 120 s) and write `summary.json` again with the result. The panel is released before the analysis and the scoring, so the lock is not held while the Mac computes. On every exit, also after an error or Ctrl-C, if the panel is not released yet, it stops the guard by its saved PID, stops its own runner by the PID the runner wrote (only if `/proc/<pid>/cmdline` contains `run.sh`), sets `Master` back, saves the mixer again and compares it with the snapshot, removes `/tmp/aec-night`, releases the lock and writes `summary.json`; after a failed pass it first fetches whatever captures, `status_*.txt` and logs exist. The panel-side runner restores `Master` itself on exit, on INT, TERM, HUP and PIPE.

The guard is a small `sh` script started with `setsid` right after the preflight. If the run has not ended 20 min after the guard started (twice the whole run; the Mac or the Wi-Fi is gone), it stops the runner (only if `/proc/<pid>/cmdline` matches `run.sh`), sets `Master` back from `master0.txt`, removes `/tmp/aec-night` and releases the panel lock only if its owner text is the one of this run. On a normal end the Mac kills the guard, which also exits by itself when `/tmp/aec-night` is gone.

Output in `~/WallView/out/aec-165/night-<date>/`: `stage/` (signals, `sections.json` with the position of every piece in the agent files, plans, runner), `captures/pass1`, `captures/pass2` (`pdm_*.wav`, `pro_*.wav`, `status_*.txt`, `mixer-after.txt`, `SHA256SUMS`), `captures/pass3` (`pdm_*.raw`, `pro_*.raw`, `*.err`, `status_*_{pdm,pro,pro_b}.txt`, `mixer-after.txt`, `SHA256SUMS`) and `captures/pass*.log`, `mixer-before.txt`, `mixer-final.txt`, `manifest.json` (signal levels, plan, sections, the agent's `arecord` arguments), `levels.json` (capture levels), with `--replay` `aec.json` and `aec/` (replay output and JSON), `summary.json`, `run.log`. The captures and the replay output are room recordings and stay private on the Mac; they are never committed or posted.

## Coordination texts

Before the run, in #7:

> Start T3 Code · AEC night ERLE #165. Lock `T3 Code · AEC night ERLE #165`. Quiet test signals (sweep, pink noise, speech-shaped sound, music`<, chime, DTMF and ring tones: only with Jakub's OK for tonight>`; at most `<99|123 with tonal, 84|108 with --no-tonal>` s of sound, DAC peak ≤ −33.0 dB, loudest 100 ms ≤ −44.0 dB) at `Master` playback 168 and 200, recorded on PDM and the `Pro` loopback into `/tmp/aec-night`; nothing installed, nothing persistent, `echo-cancellation` stays off. Way back: `amixer -c Pro sset Master playback <value before>` (in `/tmp/aec-night/master0.txt` and the Mac's `mixer-before.txt`), `rm -rf /tmp/aec-night`, `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`. A panel-side guard does the same by itself 20 min after the start if the run has not ended.

After the run:

> Done T3 Code · AEC night ERLE #165: run_pass `<true|false>`, `<n>` s of sound, mixer restored `<true|false>`, `/tmp/aec-night` removed `<true|false>`, lock released `<true|false>`. `<failures, or none>`. Way back if anything is left: `ssh root@PANEL 'amixer -c Pro sset Master playback <value before>'`, `ssh root@PANEL 'rm -rf /tmp/aec-night'`, `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`.

If the lock was held, the voice mode was wake word or another precondition failed, post `Note` instead of `Done`: what stopped the run, and that nothing was played.

## Way back

If the script dies mid-way (Mac asleep, network lost, killed) and its cleanup did not run, in this order:

1. Wait 30 s: the panel-side `arecord` and `aplay` stop by themselves within their set durations (at most 26 s), and the runner is detached from the ssh connection, so it finishes its pass and restores `Master` on its own. If nothing else happens, the panel-side guard does all of steps 2-5 about 20 min after the start of the run.
2. Check: `ssh root@PANEL 'cat /tmp/aec-night/run.pid 2>/dev/null; amixer -c Pro sget Master'`. If `run.pid` still exists and that PID is a running `sh run.sh`, `kill <that PID>` (only that PID); the runner then restores `Master`. Do the same for `/tmp/aec-night/guard.pid` (`sh guard.sh`) before step 4, or it only exits by itself.
3. `ssh root@PANEL 'amixer -c Pro sset Master playback <value before>'`, the value from `/tmp/aec-night/master0.txt` on the panel or from `mixer-before.txt` on the Mac (not 168 or 200 left by the test, but the value before it). Compare `amixer -c Pro` with `mixer-before.txt`.
4. `ssh root@PANEL 'rm -rf /tmp/aec-night'`.
5. `tools/panel-lock.sh root@PANEL release "T3 Code · AEC night ERLE #165"`.
6. Post the `Done` comment with what was left and what was done.

Last resort, only by the coordinator and only if the panel does not answer ssh at all: power-cycle it with the Home Assistant switch of its smart plug (always switch it back on). `/tmp` is RAM, so the reboot also removes `/tmp/aec-night` and the lock, and `Master` is a runtime value that starts at its default. Nothing else on the panel changes, so nothing more is needed to undo this test.

## Pass criteria for the run

`summary.json` has `run_pass: true` when all of these hold:
- All three passes' captures fetched and their SHA-256 verified on the Mac; every `pdm_*` and `pro_*` capture of the plan present, in the expected format and at least 95 % of the planned length (for the restart: the first loopback capture cut, at least 90 % of the time up to the restart, and the second one at least 95 % of the rest).
- Agent pass: `hw_params` of every stream show the format, rate and channels of the agent's arguments, every stream has a `trigger_time`, no `arecord` reported an `overrun`, and `pass3.log` shows the step and the restart. The agent's arguments in the source and the runner agree (plan step).
- The level gates below measure in 300–7000 Hz, the scoring band, filtered by an 8th-order Butterworth high-pass at 300 Hz and a 4th-order low-pass at 7 kHz, which runs over up to 0.5 s before the measured part but never over the first 0.4 s of a capture (the PDM's start-up). A played capture is measured over the sound window of its file, a silence from 0.9 s to its end. "Loudest second" is the highest RMS of 1 s windows every 100 ms (and the last full window). The silence floor of each microphone is the median of the RMS of 250 ms frames over the silence, so that one room noise in it does not raise the floor (0.5 s at −65 dBFS in an 8 s silence at −90 dBFS, measured from 0.9 s, raises the mean by 13.6 dB and leaves the median where it was). `levels.json` holds both for every channel (`band_loudest_dbfs`, `band_median_dbfs`).
- Loopback (`Pro` channel 0) never clips (no sample at 99.9 % of full scale). For every played signal its peak is between −60 and −20 dBFS (expected −48 to −36 dBFS) and its loudest second is above −70 dBFS, so the DC offset and a click alone do not pass for playback. During the four silences its loudest second stays at or below −70 dBFS (nothing else played).
- Microphones (PDM channels 2 and 3) never clip, peak at most −6 dBFS, and the loudest second of each during every played signal is at least 10 dB over that microphone's silence floor in `silence_a` (passes 1 and 2) or `agent_silence_a` (pass 3).

Both gates were full-band until the run of 2026-12-07, and failed it for reasons that have nothing to do with the captures. The microphones' full-band RMS in silence (−56 dBFS in the bench passes, −58 dBFS in the agent pass) is set by noise below 100 Hz and by PDM noise above 7 kHz, while in 300–7000 Hz silence is at −90 dBFS. The full-band loopback carries a DC offset of about −57 dBFS. The two silences that follow playback (`silence_b`, `agent_silence_b`) each hold one click of about 1.5 ms at −42 dBFS peak, 2.6–3.0 s into the capture, probably the codec's playback path powering down after the previous file. A 4th-order high-pass let the low-frequency noise raise the silence floor by 2 dB over a Welch estimate of the band, so the high-pass is 8th order. The loudest second, rather than the mean over the sound window, judges quiet material such as `agent_step`, which plays the files made for `Master` 200 at 168 until the step. The loopback gate is blind below 300 Hz and above 7 kHz on purpose: anything else played through the panel has sound in the band. Re-scored with these gates, the 2026-12-07 captures pass:
- The silence floors of the microphones (channels 2 / 3) are −90.7 / −90.6 dBFS in `silence_a` and −90.6 / −90.5 dBFS in `agent_silence_a`; `silence_b` and `agent_silence_b` read −90.5 / −90.3 and −90.5 / −90.4.
- Microphones are 11.9–42.2 dB over silence. The weakest is `agent_step` (13.8 / 11.9 dB on channels 2 / 3), marginal by design because of its quiet material, so a noisier night can fail it with nothing wrong; the next is `agent_restart` (20.2 / 18.2 dB) and `far_off` (23.8 / 21.0 dB).
- The loopback's loudest second in the four silences is at −84.5, −79.5 (click), −85.1 and −79.6 (click) dBFS. The quietest played loopback, `pink_lo` and `agent_step`, reaches −62.3 and −62.0 dBFS.
- Signal levels within the limits above at the `Master` they are played at, only 168 and 200, total sound at most 125 s.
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

Agent pass, scored by `night-signals.py agent-score` through `aec-replay` with `BALANCED`, the criteria of [aec.md](aec.md#night-recording-additions); `aec.json` has `aec_pass: true` when all of these hold (summary.json repeats it as `aec_pass`, separate from `run_pass`):
- Segments are the 250 ms segments of the replay. The lock is the first lag change of the delay estimator; "after the lock" means segments that start at or after it. The microphone floor per band is the median over `agent_silence_a` (from its third segment). ERLE is microphone minus output (output ERLE) or microphone minus linear error (linear ERLE) in 300–7000 Hz, on segments that lie wholly inside a piece of material, start after the lock and have a microphone level at least 15 dB over the floor; the mean is taken as a power ratio, −10 log10(mean(10^(−ERLE/10))), and p10 is the 10th percentile. The pieces are placed from `sections.json` and the play start. The play start comes from matching the envelope of the loopback against the source file:
  - Envelopes: both are high-passed at 100 Hz (one pole), and their energy is taken in 5 ms windows every 1 ms, in dB.
  - Gain and clamping: the source is shifted by `Master` dB − 2 dB. Both are clamped from below at the loopback's 10th percentile + 3 dB, so sound under the loopback's noise does not count.
  - Matched span: the first loopback stream against the whole file, or for a step or restart the file up to 0.5 s before it, cut further so that the latest play start searched still fits in the loopback (for the restart about 3.5 s).
  - Search: the highest Pearson correlation for play starts of 0.5–2.5 s in microphone-stream time, at 5 ms steps and then ±5 ms at 1 ms.
  - Gate: a played capture whose peak correlation is below 0.6, or whose best correlation more than 100 ms away is less than 0.1 lower, has no play start; it fails and its pieces are not scored.

  `aec.json` holds the match (`play_match`, with `failed` and the reason when no play start was found: the gate, a source that is missing, unreadable or not 48 kHz, or a loopback that is missing, too short or starts too late) and the replay's onset (`reference_onset_s`) for every capture. A played capture without a play start is not checked for false locks, because its silences are unknown.
- Every played capture locks; no 250 ms segment after the lock has output more than 1 dB above the microphone, in 300–7000 Hz or in any of the five bands.
- Tonal material (`chime`, `dtmf_ring` at 168 and at 200, absent with `--no-tonal`): linear ERLE p10 ≥ 0 dB, with at least 4 scored segments each.
- Speech at `Master` 168 (`agent_168`): output ERLE mean ≥ 20 dB and p10 ≥ 12 dB, with at least 4 scored segments.
- Restart (`agent_restart`): the second loopback stream realigns the streams, and the delay estimator reports a lag change within 1.5 s of the realign, or, if it reports none (the new lag is within the estimator's 4-sample dead band of the old one), the output ERLE over 0.5–1.5 s after the realign is at least 12 dB.
- No false lock in silence: no lag change in `agent_silence_a` or `agent_silence_b`, before the sound of any capture starts (play start + the file's first sample above −80 dBFS), or between pieces from 1 s after the end of one to the start of the next.
- Reported without a limit: music ERLE, ERLE at 200, output ERLE in the 2 s before and after the `Master` step, the time per block of the replay machine.
- Near-end loss ≤ 3 dB at −18 dB NER and ≤ 1 dB at 0 dB NER on the new material: by the bench's double-talk mix (outside the repository) on the agent-pass captures, not by `agent-score`.

## Scheduling it as a one-shot task

A one-shot scheduled task with `freshSession: true`, bound to a short dedicated thread, at a time inside the night slot the coordinator gave.

The run never uses the working tree of `~/WallView`: it may hold other agents' uncommitted work, which nobody moves or cleans. The task makes its own detached worktree of `origin/main` and runs everything from it. Shell variables and `cd` do not last from one tool call to the next, so the coordinator writes the worktree's literal absolute path into the prompt when scheduling: `/Users/jakub/.t3/worktrees/WallView/aec-night-<YYYYmmdd>` with the night's date, written as `<W>` below, and every command names that path. At the end the task removes that one worktree with `git worktree remove` (never `--force`, never a pattern). The captures go to `~/WallView/out/aec-165/night-<date>/` as before (ignored by git, checked by the script). If the run is still going when the task stops waiting, the worktree stays; the coordinator removes it once the run has ended (`git -C ~/WallView worktree remove <W>`), as the task's `Note` says.

Prompt, at most five lines, with `<W>` replaced by the literal path:

```
Run `git -C ~/WallView fetch origin` and `git -C ~/WallView worktree add --detach <W> origin/main` (if it fails, for example because <W> exists, post a Note and stop without removing anything); never touch ~/WallView's working tree; follow <W>/docs/aec-night-test.md ("Running it" to "Way back") exactly, and if that file is missing stop and report.
Check that #7 has the coordinator's GO for tonight, that `git -C <W> status --porcelain` is empty, that `git -C <W> rev-parse HEAD` equals `git -C ~/WallView rev-parse origin/main`, and `git -C <W> merge-base --is-ancestor ad276b8 HEAD`; otherwise post a Note, run `git -C ~/WallView worktree remove <W>` and stop; do not improvise.
Run as one command with run_in_background: `cd <W> && caffeinate -i tools/aec/night-erle.sh` (WALLVIEW_PANEL comes from this Mac's local environment), plus --no-tonal unless the GO says "tonal OK"; wait at most 40 min; if it still runs then, leave it and <W> in place and post a Note in #7 that asks the coordinator to run `git -C ~/WallView worktree remove <W>` after it ends.
Post Start before and Done or Note after in #7 with the texts from that file (the Done carries its way back inline); never break a held lock.
Then `git -C ~/WallView worktree remove <W>` (that path only) and report summary.json's run_pass and failures to the coordinator in at most ten lines.
```
