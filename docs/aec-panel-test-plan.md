# AEC panel test plan (daytime and attended, not run)

The night recording ([aec-night-test.md](aec-night-test.md)) measures the canceller on the panel's own quiet playback in an empty room. It cannot answer what decides whether echo cancellation can be on by default and barge-in unlocked ([aec.md](aec.md#open-risks), [#165](https://github.com/bzumik1/wallview/issues/165)): the CPU on the PX30, the `Pro` card's sample rate when playback and the loopback run together, loud playback, which microphone hears a person better, and what the wake word and speech-to-text do during playback. This page plans those runs. None of them has run.

## Rules

- Each block runs only after a go from the coordinator, under the panel lock, with `Start` and `Done` in [#7](https://github.com/bzumik1/wallview/issues/7), and after a reviewer has read its procedure. Every block names its way back in its `Start`.
- The pass criteria below are proposals. They are posted unchanged or corrected on #165 before the block's first capture exists, and scored only after that.
- Synthetic speech only: Czech commands rendered by a TTS engine on the Mac (Piper or macOS `say`), and the synthetic signals of the night test. No person's voice and no household sound is recorded; every capture runs in an empty room. Recordings stay on the Mac, git-ignored, next to the night captures; only numbers go to GitHub.
- No household device is controlled. The panel's own speaker and, in block C, one loudspeaker that a person starts by hand are the only sound sources.
- No codec register is written. `ACLASSD_CFG2` (0x41) is only read, and only as described under [Level limits](#level-limits-and-stop-rules-a3-a4); its write test is the separate reviewed run in [speaker-acoustics.md](speaker-acoustics.md#hardware-observations).
- Way back for every block:
  - Before the block the whole settings file `/data/wallview/voice` is copied to `/tmp/voice.before`. After it the agent is stopped, the file is copied back and the agent is started again. Editing only the `echo-cancellation` line is not enough, because the agent rewrites the whole file on any setting change.
  - The output of `amixer -c Pro` is saved before the block and compared after it, as in the night test. `Master` is restored with `amixer -c Pro sset Master playback <value before>` (plain `sset Master` also moves the capture volume), and any other control that differs is set back by name.
  - Test files live only in `/tmp` and `/run/wallview/voice-test/` on the panel and are removed after the block.

## Block A: daytime, empty house, unattended

Daytime, because the levels are loud; empty, because the panel plays at up to `Master` 247 and records the room.

| Step | What runs | Question | Proposed pass criterion |
|---|---|---|---|
| A1 CPU | `aec-replay` built for aarch64, run on the panel on the night's pass 3 captures, with the dashboard on screen; then the live agent with `echo-cancellation=balanced` for 10 min of playback against 10 min with `off`, CPU from `/proc/<pid>/stat` | What the canceller costs on the PX30; the 43 µs per block in [aec.md](aec.md#cpu) is from the Lima VM | Below 1.2 ms per 8 ms block (15 % of one core) in `aec-replay`; the live agent's extra CPU below 20 % of one core; no `overrun` in the agent log |
| A2 rates | The live agent with `balanced`, in both orders: a 16 kHz voice sound or 44.1 kHz media starts first and the microphone opens after it, and the microphone with the loopback opens first and playback at 16, 22.05 and 44.1 kHz starts after it. Each time `/proc/asound/card*/pcm0p/sub0/hw_params` and `pcm0c` are read and the loopback is captured | The I2S1 playback and capture share one rate ([#164](https://github.com/bzumik1/wallview/issues/164)). If a 16 kHz stream opens `Pro` first, the 48 kHz `hw:` loopback cannot open and the agent runs without the canceller; if the loopback opens first, `plughw:` playback is resampled by ALSA's linear converter | Report the hardware rate and whether the loopback opened in every order. Pass when the canceller runs in every order, or every refusal is logged; imaging above 8 kHz in the loopback reported. A fail opens an issue for resampling all `Pro` playback to 48 kHz in the agent |
| A3 loud speaker | Pre-rendered WAVs through `aplay` with the agent's voice off, at `Master` 220, 240 and 247, stepped up as under [Level limits](#level-limits-and-stop-rules-a3-a4). Per `Master`: the sweep 100–7500 Hz (3 s) at −24 and −12 dBFS and the level series (315 / 500 / 1000 / 2000 Hz, −30 to −6 dBFS in 6 dB steps, 1 s each) of [speaker-acoustics.md](speaker-acoustics.md#measurement-method), both untuned; then synthetic Czech TTS at −1 dBFS and the two-tone, each rendered with the makeup on `main` (+4 dB), the #172 R2m chain (+6.3 dB) and R2m with +2.5 dB. Also the panel's own sweep at `Master` 220 for C1 | Compression and distortion at real loud levels: THD at 400–2500 Hz and H6–H15 at 300–500 Hz from the sweeps, compression per frequency from the level series, the chains' level and distortion at the microphone; whether 247 is safe. All earlier speaker runs were at `Master` 168–220 with sources at −24 to −30 dBFS | 247 against 240 by the rule of [speaker-acoustics.md](speaker-acoustics.md#open-items-and-panel-runs-not-yet-run): THD at 400–2500 Hz rises less than 1.5 ×, compression stays under 1 dB and H6–H15 does not rise. Per chain: compression below 1 dB at 240 for the chain that #172 keeps. The limiter's gain reduction (p95, share of time limited) is computed offline from the rendered files with the agent's `tuning.rs` and reported per chain; the panel adds no limiter data |
| A4 loud echo | The night test's pass 3 capture procedure at `Master` 220 and 240 (each only if A3 reached it) with the synthetic TTS of A3 and a 30 s music excerpt rendered from synthetic tones, scored by `night-signals.py agent-score` with `aec-replay` | ERLE when the speaker distorts more; the night run stays at most −33 dB re DAC full scale at the peak (`Master` 168 and 200, the 200 files 12 dB down) | Per band and in 300–7000 Hz: converged output ERLE at least 15 dB at 220 and 12 dB at 240; never amplifies by more than 1 dB where the microphone is at least 6 dB above its floor; the canceller keeps adapting through the 30 s excerpt |

Order: A1 and A2 first (they gate the rest), then A3, then A4 with the chain A3 keeps. About 1.5 h of panel time with the lock.

### Level limits and stop rules (A3, A4)

A3 and A4 are louder than any earlier run: the loudest, in #162, peaked at −29.1 dB re DAC full scale. The DAC peak is the source peak in dBFS plus `Master` in dB, (`Master` − 255) × 0.375: 220 is −13.1 dB, 240 −5.6 dB, 247 −3.0 dB.

- **Ceiling.** The DAC peak never exceeds −4.0 dB re full scale: a −1 dBFS source at `Master` 247, the agent limiter's ceiling at the vendor maximum. No file has a source peak above −1 dBFS.
- **Step-up.** The DAC peak rises in steps of at most 6 dB from the last measured level: −24, −18, −12, −6 and −4 dB re full scale. Each step starts with a 3 s check file (the two-tone at that step's level); the step's other files play only after the check passes. A step is first played at `Master` 220 where that reaches it (up to −13.1 dB), then at 240 (up to −6.6 dB), and 247 is used only for the −4 dB step.
- **Duration.** One file at most 10 s, at least 30 s of silence between files at `Master` 240 and 247, and at most 90 s of sound in all at those two levels, A3 and A4 together. A4's 30 s excerpt counts toward that budget.
- **Live checks.** The Mac runner plays one file at a time. After each file it fetches the loopback and microphone captures (a few hundred kB) and `dmesg`, and checks the stop rules before the next file is copied.
- **Stop rules.** Any of these ends the block at once: `Master` back to its value before, the way back runs, and the `Done` names the rule.
  - The loopback has a sample at full scale (±32767 or −32768), or its peak differs by more than 2 dB from the source peak + `Master` + the loopback offset measured at the previous step. The loopback is electrical; a deviation means the amplifier or its protection acts.
  - `dmesg` has a new line from the codec, the RK809, I2C or ASoC since the block started.
  - 0x41 differs from its value before the block (only where it is read, below).
  - ssh to the panel fails twice in a row, or the panel's uptime shows a reboot.
- **No further step up.** These end the step-up but not the block; the remaining files run at the last level that passed.
  - The 1 kHz or 2 kHz line in the level series grows by less than 4 dB for a 6 dB step. Those frequencies were linear up to now.
  - THD at 400–2500 Hz more than doubles from the previous step.
  - H6–H15 at 300–500 Hz rises by more than 6 dB from the previous step.
- **0x41.** The register has no ALSA control. #164 read the codec registers from the RK809's own regmap file in debugfs (`/sys/kernel/debug/regmap/0-0020/registers`, one file, by exact path, never a loop). [speaker-acoustics.md](speaker-acoustics.md#measurement-method) forbids reading debugfs regmaps since a loop over all of them likely caused a watchdog reset on 2026-12-06. The single read before and after each `Master` level therefore needs the block reviewer's explicit OK. Without it, 0x41 is left out, and the loopback and `dmesg` rules carry the stop.

## Block B: before a person, without one

Most of what a person would test can first be estimated with the night captures and the agent's test directory ([voice-assistant.md](voice-assistant.md#measuring-runs)), so the attended block only confirms.

- B1: the synthetic Czech commands are mixed into the pass 3 echo captures at NER −12, −6 and 0 dB and run through `aec-replay` (`balanced` and `near`). Each output becomes an `input.raw` with the `sox` command of [voice-assistant.md](voice-assistant.md#measuring-runs): raw `S32_LE`, 16 kHz, 4 channels, the speech on channel 2, lowered by the panel's Microphone gain (12 dB by default), 0.1 s of lead-in. It is copied into `/run/wallview/voice-test/` under another name and renamed to `input.raw`. The agent reads it in Button only mode with echo cancellation off for the file, which already holds the canceller output, and sends it to Home Assistant. Word error rate per NER and preset against the same commands without echo, from `stt_text` in the run's JSON.
- B2: the same mixes through `wake-replay`, the offline tool of microWakeWord in the agent ([#185](https://github.com/bzumik1/wallview/issues/185), once merged): detection rate per NER and preset. openWakeWord in Home Assistant cannot be scored this way, because the wake word capture never reads `input.raw`.

These have no pass criterion. They decide which preset and NER the attended block tests, the `Master` 200 case of C3 (estimated here instead of in the session), and whether the session is worth running yet.

## Block C: one attended session, 15 min

**Source.** A second loudspeaker (a phone or a Bluetooth speaker) plays one pre-rendered track per position. Its level is 65 dB SPL A-weighted at 1 m, normal speech; it is set once before the session with a sound level meter or a phone meter app, and the uncertainty (about ±2 dB for an app) is reported. A person (Jakub) places the speaker, starts the track by hand and leaves the room within its 20 s lead-in of silence, so nobody is in the room during a capture. Moving the source between positions needs that person; nothing else in the session does.

Driving the speech from a speaker that Home Assistant controls, so that nobody needs to enter the room, is **pending Jakub**: the #164 handoff ([issuecomment-7450010447](https://github.com/bzumik1/wallview/issues/164#issuecomment-7450010447)) says Home Assistant speakers are not allowed, and the coordinator is asking him. Until he answers, only the phone or Bluetooth speaker is planned.

**Captures.** The panel runner records the microphones and the loopback raw (the night test's capture, agent voice off) for the whole track, starting when the person says the track is playing (±2 s). Each position's track: 20 s of silence, a 5 s sweep for alignment, part 1 with the panel silent (10 commands and 30 wake word clips, about 105 s), 10 s of silence, part 2 with the same material while the panel plays TTS and music at `Master` 220 (the runner starts the panel's playback 5 s before part 2 and stops it 5 s after), 10 s of silence: about 4.5 min. All presets (`off`, `balanced`, `near`), the wake word rate (B2's `wake-replay`) and the word error rate (B1's `input.raw` path) are scored afterwards from these captures, without a person.

**Schedule.**

| Time | Position | What |
|---|---|---|
| 0–1 min | 1 m | place the speaker, start the track |
| 1–5.5 min | 1 m | full track: C1, C2, C3 |
| 5.5–6.5 min | 3 m | move the speaker, start the track |
| 6.5–11 min | 3 m | full track: C1, C2, C3 |
| 11–12 min | 0.3 m | move the speaker, start the short track (20 s silence, sweep, 10 commands, panel silent, about 1 min) |
| 12–13 min | 0.3 m | short track: C2 clipping |
| 13–15 min | | reserve for one repeated start; no position is repeated beyond it |

The panel's own sweep for C1 is recorded in A3 and needs nobody.

| Step | Trials | Question | Proposed pass criterion |
|---|---|---|---|
| C1 microphone | Part 1 at 1 m and 3 m: the sweep and the 10 commands, both microphones; the panel's own sweep at `Master` 220 from A3 | Microphone 2 hears the panel's speaker 2–4 dB louder than microphone 3 ([aec.md](aec.md#measured-facts)), so it may be closer to the speaker and worse for a talker | Choose the microphone with the higher external-speech-to-echo ratio; change the default only if it is better by at least 2 dB at both distances. Report the phase difference between them to 4 kHz (a sum of both only if it stays within 30°) |
| C2 gain | The 10 commands of part 1 at 1 m and 3 m, and the short track at 0.3 m | The Microphone gain | With the gain applied, the active speech level of the commands at 1 m, from a source at 65 dB SPL at 1 m, is −22 ± 2 dBFS; at 3 m at least −34 dBFS; no clipped sample at 0.3 m |
| C3 double talk | Part 2 at 1 m and 3 m: 30 wake word clips and 10 commands each while the panel plays at `Master` 220; part 1 is the panel-silent reference | Whether the canceller makes the wake word and speech-to-text work during playback | With the preset chosen in B: wake word detected in at least 26 of 30 clips at 1 m and 21 of 30 at 3 m; word error rate at most 10 points above the panel-silent rate of the same position; near-end attenuation reported as STOI against part 1 |
| C4 false wakes | Not in the session: 1 h of panel playback (synthetic TTS and music) with nobody in the room, voice mode Wake word in Home Assistant (openWakeWord) with the preset chosen in B | False wakes caused by the echo residue | 0 false wakes |

C4 needs nobody and can run on its own, as Block A does. Echo cancellation on by default and barge-in during voice answers both wait for C3 and C4.

## What this does not cover

A real person's voice and the room's own noise: both are left out on purpose (synthetic speech only). The plan accepts that synthetic speech from a loudspeaker is not a talker's mouth (directivity, level, the Lombard effect).
