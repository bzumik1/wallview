# AEC panel test plan (daytime and attended, not run)

The night recording ([aec-night-test.md](aec-night-test.md)) measures the canceller on the panel's own quiet playback in an empty room. It cannot answer what decides whether echo cancellation can be on by default and barge-in unlocked ([aec.md](aec.md#open-risks), [#165](https://github.com/bzumik1/wallview/issues/165)): the CPU on the PX30, the `Pro` card's sample rate when playback and the loopback run together, loud playback, which microphone hears a person better, and what the wake word and speech-to-text do during playback. This page plans those runs. None of them has run.

## Rules

- Each block runs only after a go from the coordinator, under the panel lock, with `Start` and `Done` in [#7](https://github.com/bzumik1/wallview/issues/7), and after a reviewer has read its procedure. The loud steps A3 and A4 are risky panel work: an independent senior embedded Linux reviewer on Fable 5.2 reviews their procedure before they run (CLAUDE.md). Every block names its way back in its `Start`.
- The pass criteria below are proposals. They are posted unchanged or corrected on #165 before the block's first capture exists, and scored only after that.
- Synthetic speech only: Czech phrases rendered by a TTS engine on the Mac (Piper or macOS `say`), and the synthetic signals of the night test. No person's voice and no household sound is recorded; every capture runs in an empty room. Recordings stay on the Mac, git-ignored, next to the night captures; only numbers go to GitHub.
- No household device is controlled. The panel's own speaker and, in block C, one loudspeaker that a person starts by hand are the only sound sources.
- **Safe pipeline (pending Jakub).** Every step in which the panel's audio reaches Home Assistant's Assist pipeline (A1 live, A2's Listen runs, B1, C4, and the speech-to-text scoring of C3) needs a pipeline that cannot change anything: one whose conversation agent sees no exposed entity, chosen for the panel by Jakub before the step and set back by him after it. Until he has set it up, those steps do not run. In addition, B1's spoken phrases are questions that name no device (the time, the date), and the material the panel plays in A1 and C4 holds no commands and no wake word.
- No codec register is read or written. The `ACLASSD_CFG2` (0x41) test is the separate reviewed run in [speaker-acoustics.md](speaker-acoustics.md#hardware-observations).
- **Preconditions**, as in the night test (`tools/aec/night-erle.sh`): `Mic Boost` is 0 (a codec re-probe sets it back to 3), and for the `aplay` steps no process holds a sound device (`fuser /dev/snd/pcm*`). During A3 and A4 the agent is stopped, so no Home Assistant volume change, timer or announcement changes `Master` or plays between files.
- Way back for every block:
  - Before the block the whole settings file `/data/wallview/voice` is copied to `/tmp/voice.before` and to the Mac. After it the agent is stopped, the file is copied back and the agent is started again. Editing only the `echo-cancellation` line is not enough, because the agent rewrites the whole file on any setting change. After a reboot `/tmp` is empty, so the Mac's copy is used.
  - The output of `amixer -c Pro` is saved before the block and compared after it, as in the night test. `Master` is restored with `amixer -c Pro sset Master playback <value before>` (plain `sset Master` also moves the capture volume), and any other control that differs is set back by name.
  - Test files live only in `/tmp` and `/run/wallview/voice-test/` on the panel and are removed after the block.
  - A panel-side guard like the night test's (`GUARD_S`) starts with each block. If the Mac or Wi-Fi drops, it acts 30 min after the block's start: it stops the block's `aplay` and `arecord` by the PIDs it saved, restores `Master`, copies the settings file back, starts the agent, removes the test files and releases the lock.

## Block A: daytime, empty house, unattended

Daytime, because the levels are loud; empty, because the panel plays at up to `Master` 247 and records the room.

| Step | What runs | Question | Proposed pass criterion |
|---|---|---|---|
| A1 CPU | `aec-replay` built for aarch64, run on the panel on the night's pass 3 captures, with the dashboard on screen. Then the installed agent (a build with the canceller; the log shows the preset it read) in voice mode Wake word in Home Assistant, so the microphone stays open, with `echo-cancellation=balanced` for 10 min against 10 min with `off`, while `aplay` plays synthetic TTS and music at `Master` 200. CPU of the agent and its `arecord` children from `/proc/<pid>/stat` | What the canceller costs on the PX30; the 43 µs per block in [aec.md](aec.md#cpu) is from the Lima VM | Below 1.2 ms per 8 ms block (15 % of one core) in `aec-replay`; the extra CPU of the agent and its children below 20 % of one core; no `overrun` in the agent log |
| A2 rates | The agent with `balanced`, voice mode Button only, `Master` 168, in both orders: a 16 kHz voice sound or 44.1 kHz media (`aplay` of a test file) starts first and a Listen press opens the microphone after it, and the microphone with the loopback opens first (Listen) and playback at 16, 22.05 and 44.1 kHz starts after it. Each time `/proc/asound/Pro/pcm0p/sub0/hw_params` and `pcm0c` are read and the loopback is captured. The Listen press is the panel's own **Listen** button entity in Home Assistant ([voice-assistant.md](voice-assistant.md#in-home-assistant)), pressed by the runner; nobody speaks, so each run ends as `no-speech` | The I2S1 playback and capture share one rate ([#164](https://github.com/bzumik1/wallview/issues/164)). If a 16 kHz stream opens `Pro` first, the 48 kHz `hw:` loopback is expected not to open, and the agent would run without the canceller; if the loopback opens first, `plughw:` playback is resampled by ALSA's linear converter. Neither is tested yet | Report the hardware rate and whether the loopback opened in every order. Pass when the canceller runs in every order, or every refusal is logged; imaging above 8 kHz in the loopback reported. A fail opens an issue for resampling all `Pro` playback to 48 kHz in the agent |
| A3 loud speaker | The files of the [table below](#level-limits-and-stop-rules-a3-a4) through `aplay`, agent stopped | Compression and distortion at real loud levels: THD at 400–2500 Hz and H6–H15 at 300–500 Hz from the sweeps, compression per frequency from the level series, the chains' level and distortion at the microphone; whether 247 is safe. Earlier speaker runs were at `Master` 168–220 with the level series up to −16 dBFS and speech at −1 dBFS at 168; the loudest test, #168's −14 dBFS 1 kHz at `Master` 240, reached −19.6 dB re DAC full scale | 247 against 240 by the rule of [speaker-acoustics.md](speaker-acoustics.md#open-items-and-panel-runs-not-yet-run): THD at 400–2500 Hz rises less than 1.5 ×; compression grows by less than 1 dB from 240 to 247 at every level-series frequency (each line grows by more than 1.6 dB for the 2.6 dB step); H6–H15 rises by no more than the 1.0 dB floor of speaker-acoustics.md. Per chain at 240: its level in 500–4000 Hz grows by at least 6.5 dB from 220 (7.5 dB step); for the chain that #172 keeps this is the gate. The limiter's gain reduction (p95, share of time limited) is computed offline from the rendered files with the agent's `tuning.rs` and reported per chain; the panel adds no limiter data |
| A4 loud echo | The night test's pass 3 capture procedure (the agent's `arecord` arguments, the agent stopped) at `Master` 220 and 240, each only if A3 passed it, with A3's TTS in the chain A3 keeps (8 s) and a 30 s music excerpt rendered from synthetic tones as three 10 s files; scored by `night-signals.py agent-score` with `aec-replay` | ERLE when the speaker distorts more; the night run stays at most −33 dB re DAC full scale at the peak (`Master` 168 and 200, the 200 files 12 dB down) | Per band and in 300–7000 Hz: converged output ERLE (the power mean, as the night test's agent pass) at least 15 dB at 220 and 12 dB at 240, p10 reported; never amplifies by more than 1 dB where the microphone is at least 6 dB above its floor; the canceller keeps adapting through the excerpt: the output ERLE of its last 10 s within 3 dB of its first 10 s after the lock, and no resync |

Order: A1 and A2 first (they gate the rest), then A3, then A4 with the chain A3 keeps. About 2 h of panel time with the lock.

### Level limits and stop rules (A3, A4)

The DAC peak is the source peak in dBFS plus `Master` in dB, (`Master` − 255) × 0.375: 220 is −13.1 dB, 240 −5.6 dB, 247 −3.0 dB. No file has a source peak above −1 dBFS, so the DAC peak never exceeds −4.0 dB re full scale, the agent limiter's ceiling at the vendor maximum. All signals are 48 kHz stereo S16 with fades, as in the night test.

A3's files, played in this order at each `Master`, quietest first (the level series is one file per level, four tones of 1 s at 315, 500, 1000 and 2000 Hz):

| File | Source peak | Seconds | DAC peak at 220 / 240 / 247 | At |
|---|---|---|---|---|
| check: 1 kHz sine | −12 dBFS | 2 | −25.1 / −17.6 / −15.0 dB | 220, 240, 247 |
| level series −30 | −30 dBFS | 4 | −43.1 / −35.6 / −33.0 dB | 220, 240, 247 |
| sweep 100–7500 Hz, untuned | −24 dBFS | 3 | −37.1 / −29.6 / −27.0 dB | 220, 240, 247 |
| level series −24, −18, −12 | −24, −18, −12 dBFS | 3 × 4 | up to −25.1 / −17.6 / −15.0 dB | 220, 240, 247 |
| sweep, untuned | −12 dBFS | 3 | −25.1 / −17.6 / −15.0 dB | 220, 240, 247 |
| two-tone 300 + 2000 Hz at 4:1 | −12 dBFS | 3 | −25.1 / −17.6 / −15.0 dB | 220, 240, 247 |
| level series −6 | −6 dBFS | 4 | −19.1 / −11.6 / −9.0 dB | 220, 240, 247 |
| two-tone | −1 dBFS | 3 | −14.1 / −6.6 / −4.0 dB | 220, 240, 247 |
| TTS: makeup on `main` (+4 dB), #172 R2m (+6.3 dB), R2m with its makeup lowered to +2.5 dB | −1 dBFS | 3 × 8 | −14.1 / −6.6 dB | 220, 240 |
| check again | −12 dBFS | 2 | as the first check | 220, 240, 247 |

That is 60 s of sound at 220, 60 s at 240 and 36 s at 247. With A4's 38 s at 240, the loud levels 240 and 247 get 134 s of sound in all, within a budget of 140 s.

- **Step-up.** A file plays only if its DAC peak is at most 6 dB above the loudest file already played without a stop. The table's order keeps that at every `Master`. The first file at 220 (−25.1 dB) is below the −19.6 dB already measured.
- **Duration.** One file at most 10 s. At `Master` 240 and 247, at least 30 s of silence between files.
- **Live checks.** The Mac runner plays one file at a time. After each file it fetches the loopback and microphone captures (a few hundred kB) and `dmesg`, and checks the rules below before the next file is copied.
- **Stop rules.** Any of these ends the block at once: the runner sets `Master` back to its value before, the way back runs, and the `Done` names the rule.
  - The loopback has a sample at full scale (±32767 or −32768) in any file.
  - The two checks at one `Master` differ in loopback peak by more than 1 dB. The loopback is electrical, and the same file before and after the loud files at one level shows whether the amplifier or its protection changed. The checks' loopback peaks across `Master` levels are reported, not gated: #168 found the loopback near unity at 200 and 2.4 dB below expectation at 240.
  - `dmesg` has a new line since the block started that matches `grep -iE 'rk8|i2c|asoc|snd|codec|current|thermal|watchdog'`.
  - ssh to the panel fails twice in a row, or the panel's uptime shows a reboot.
- **No further step up.** These end the step-up at that `Master`; the rest of the block runs only at the levels that passed.
  - A raw microphone peak above −3 dBFS. That file is also left out of the scoring. A −20 dBFS sweep at `Master` 220 peaks at −27 dBFS on the microphone ([voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164)), so the loudest files can reach full scale.
  - The 1 kHz or 2 kHz line in the level series grows by less than 4 dB for a 6 dB step. Those frequencies were linear up to now.
  - THD at 400–2500 Hz more than doubles from the same file at the previous `Master`.
  - H6–H15 at 300–500 Hz rises by more than 6 dB from the same file at the previous `Master`.

## Block B: before a person, without one

Most of what a person would test can first be estimated with the night captures and the agent's test directory ([voice-assistant.md](voice-assistant.md#measuring-runs)), so the attended block only confirms.

At `Master` 220 the echo of speech is about −42 dBFS on the microphone (−62 dBFS at 168 in [aec.md](aec.md#measured-facts), plus 19.5 dB). Speech at 1 m is estimated at −63 to −58 dBFS ([voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164)). So a talker at 1 m is at an NER of about −16 to −21 dB, and at 3 m about −25 dB.

- B1: the synthetic Czech phrases are mixed into the pass 3 echo captures at NER −30, −24, −18, −12, −6 and 0 dB and run through `aec-replay` (`balanced` and `near`). Each output becomes an `input.raw` with the `sox` command of [voice-assistant.md](voice-assistant.md#measuring-runs): raw `S32_LE`, 16 kHz, 4 channels, the speech on channel 2, lowered by the panel's Microphone gain (12 dB by default), 0.1 s of lead-in. It is copied into `/run/wallview/voice-test/` under another name and renamed to `input.raw`. The agent reads it in Button only mode with echo cancellation off for the file, which already holds the canceller output, and sends it to Home Assistant through the safe pipeline. Word error rate per NER and preset against the same phrases without echo, from `stt_text` in the run's JSON.
- B2: the same mixes through two wake word engines, offline on the Mac. openWakeWord, with the model the Home Assistant add-on uses, is what production runs today. microWakeWord runs through `wake-replay`, the offline tool of microWakeWord in the agent ([#185](https://github.com/bzumik1/wallview/issues/185)), once that is merged. Detection rate per NER and preset.

These have no pass criterion. They decide which preset and NER the attended block tests, the `Master` 200 case of C3 (estimated here instead of in the session), and whether the session is worth running yet.

## Block C: one attended session, 15 min

**Source.** A second loudspeaker (a phone or a Bluetooth speaker) plays one pre-rendered track per position. Its level is 65 dB SPL A-weighted at 1 m, normal speech. It is set in a rehearsal before the session day with a sound level meter or a phone meter app; no panel is needed for that. The meter's uncertainty (about ±2 dB for an app) is reported with every level. A person (Jakub) places the speaker, starts the track by hand and leaves the room within its 20 s lead-in of silence, so nobody is in the room during a capture. Moving the source between positions needs that person; nothing else in the session does.

Driving the speech from a speaker that Home Assistant controls, so that nobody needs to enter the room, is **pending Jakub**: the #164 handoff ([issuecomment-7450010447](https://github.com/bzumik1/wallview/issues/164#issuecomment-7450010447)) says Home Assistant speakers are not allowed, and the coordinator is asking him. Until he answers, only the phone or Bluetooth speaker is planned.

**Track** (full, about 245 s):

| Track time | Content |
|---|---|
| 0–20 s | silence (the person leaves) |
| 20–25 s | sweep, for alignment |
| 25–115 s | part 1, panel silent: 20 wake word clips 2.5 s apart (50 s), then 10 questions 4 s apart (40 s) |
| 115–145 s | silence |
| 145–235 s | part 2, the same material while the panel plays |
| 235–245 s | silence |

**Captures.** At the start of each position's slot the runner starts a 265 s raw capture of the microphones and the loopback (the night test's capture, agent stopped) and tells the person to start the track within 20 s. Part 1 then ends at the latest 135 s into the capture and part 2 starts at the earliest at 145 s. The runner plays the panel's TTS and music at `Master` 220 from 138 s to 260 s of the capture, which covers part 2 for any start within the 20 s and never overlaps part 1. Alignment is offline, on the sweep. A start outside the 20 s shows up in the sweep's position, and that position uses the reserve. All presets (`off`, `balanced`, `near`), the wake word rate (B2's engines) and the word error rate (B1's `input.raw` path through the safe pipeline) are scored afterwards from these captures, without a person.

**Schedule.**

| Time | Position | What |
|---|---|---|
| 0–1 min | 1 m | place the speaker |
| 1–5.5 min | 1 m | full track: C1, C2, C3 |
| 5.5–6.5 min | 3 m | move the speaker |
| 6.5–11 min | 3 m | full track: C1, C2, C3 |
| 11–12 min | 0.3 m | move the speaker |
| 12–13 min | 0.3 m | short track: 20 s silence, sweep, the 10 questions, panel silent (about 65 s) |
| 13–15 min | | reserve for one repeated position; nothing is repeated beyond it |

The panel's own sweep for C1 is the A3 sweep at `Master` 220 and needs nobody.

| Step | Trials | Question | Proposed pass criterion |
|---|---|---|---|
| C1 microphone | Part 1 at 1 m and 3 m: the sweep and the 10 questions, both microphones; the panel's own sweep from A3 | Microphone 2 hears the panel's speaker 2–4 dB louder than microphone 3 ([aec.md](aec.md#measured-facts)), so it may be closer to the speaker and worse for a talker | Choose the microphone with the higher external-speech-to-echo ratio; change the default only if it is better by at least 2 dB at both distances. Report the phase difference between them to 4 kHz (a sum of both only if it stays within 30°) |
| C2 gain | The 10 questions of part 1 at 1 m and 3 m, and the short track at 0.3 m | The Microphone gain | Report the active speech level (ITU-T P.56) of the questions at each distance, raw and with the gain. The proposed default gain brings the 1 m level from the 65 dB SPL source to −26 dBFS, the nominal active speech level of ITU-T test signals (−26 dBov, P.501), clamped to the agent's 0–30 dB range (`MAXIMUM_GAIN`). The estimate of −63 to −58 dBFS raw would need 32–37 dB; if the measured need is above 30 dB, an issue for a higher limit or an AGC is opened instead of a pass. Pass for the chosen gain: no clipped sample at 0.3 m. The meter's ±2 dB is carried into the reported gain |
| C3 double talk | Part 2 at 1 m and 3 m: 20 wake word clips and 10 questions each while the panel plays at `Master` 220; part 1 is the panel-silent reference | Whether the canceller makes the wake word and speech-to-text work during playback | With the preset chosen in B, per engine: wake word detected in at least 17 of 20 clips at 1 m and 14 of 20 at 3 m; word error rate at most 10 points above the panel-silent rate of the same position; near-end attenuation reported as STOI against part 1. The default-on decision rests on the engine the panel uses at that time: openWakeWord in Home Assistant today, microWakeWord once #185 replaces it |
| C4 false wakes | Not in the session: 1 h of panel playback (synthetic TTS without commands or the wake word, and music) at `Master` 220 with nobody in the room, voice mode Wake word in Home Assistant (openWakeWord) with the preset chosen in B, through the safe pipeline | False wakes caused by the echo residue | 0 false wakes |

C4 needs nobody and can run on its own, as Block A does. Echo cancellation on by default and barge-in during voice answers both wait for C3 and C4.

## What this does not cover

A real person's voice and the room's own noise: both are left out on purpose (synthetic speech only). The plan accepts that synthetic speech from a loudspeaker is not a talker's mouth (directivity, level, the Lombard effect).
