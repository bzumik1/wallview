# AEC panel test plan (daytime and attended, not run)

The night recording ([aec-night-test.md](aec-night-test.md)) measures the canceller on the panel's own quiet playback in an empty room. It cannot answer what decides whether echo cancellation can be on by default and barge-in unlocked ([aec.md](aec.md#open-risks), [#165](https://github.com/bzumik1/wallview/issues/165)): the CPU on the PX30, the `Pro` card's sample rate when playback and the loopback run together, loud playback, which microphone hears a person better, and what the wake word and speech-to-text do during playback. This page plans those runs. None of them has run.

## Rules

- Each block runs only after a go from the coordinator, under the panel lock, with `Start` and `Done` in [#7](https://github.com/bzumik1/wallview/issues/7), and after a reviewer has read its procedure. Every block names its way back in its `Start`.
- The pass criteria below are proposals. They are posted unchanged or corrected on #165 before the block's first capture exists, and scored only after that.
- Synthetic speech only: Czech commands rendered by a TTS engine on the Mac (Piper or macOS `say`), and the synthetic signals of the night test. No person's voice and no household sound is recorded; the attended block runs in an empty room. Recordings stay on the Mac, git-ignored, next to the night captures; only numbers go to GitHub.
- No codec register is written. `ACLASSD_CFG2` (0x41) is only read; its write test is the separate reviewed run in [speaker-acoustics.md](speaker-acoustics.md#hardware-observations).
- Way back for every block: `echo-cancellation=off` in `/data/wallview/voice` and an agent restart; the mixer saved before the block and restored after it (`alsactl store` to a file, `alsactl restore` from it); test files only in `/tmp` on the panel.

## Block A: daytime, empty house, unattended

Daytime, because the levels are loud; empty, because the panel plays at up to `Master` 247 and records the room.

| Step | What runs | Question | Proposed pass criterion |
|---|---|---|---|
| A1 CPU | `aec-replay` built for aarch64, run on the panel on the night's pass 3 captures, with the dashboard on screen; then the live agent with `echo-cancellation=balanced` for 10 min of playback against 10 min with `off`, CPU from `/proc/<pid>/stat` | What the canceller costs on the PX30; the 43 µs per block in [aec.md](aec.md#cpu) is from the Lima VM | Below 1.2 ms per 8 ms block (15 % of one core) in `aec-replay`; the live agent's extra CPU below 20 % of one core; no `overrun` in the agent log |
| A2 rates | The live agent with `balanced`, in both orders: a 16 kHz voice sound or 44.1 kHz media starts first and the microphone opens after it, and the microphone with the loopback opens first and playback at 16, 22.05 and 44.1 kHz starts after it. Each time `/proc/asound/card*/pcm0p/sub0/hw_params` and `pcm0c` are read and the loopback is captured | The I2S1 playback and capture share one rate ([#164](https://github.com/bzumik1/wallview/issues/164)). If a 16 kHz stream opens `Pro` first, the 48 kHz `hw:` loopback cannot open and the agent runs without the canceller; if the loopback opens first, `plughw:` playback is resampled by ALSA's linear converter | Report the hardware rate and whether the loopback opened in every order. Pass when the canceller runs in every order, or every refusal is logged; imaging above 8 kHz in the loopback reported. A fail opens an issue for resampling all `Pro` playback to 48 kHz in the agent |
| A3 loud speaker | Pre-rendered WAVs through `aplay` with the agent's voice off: synthetic Czech TTS at −1 dBFS and the two-tone of [speaker-acoustics.md](speaker-acoustics.md), each with the makeup on `main` (+4 dB), the #172 R2m chain (+6.3 dB) and R2m with +2.5 dB, at `Master` 220, 240 and 247; 0x41 read before and after | Limiter share and compression at real loud levels, H6–H15, whether 247 is safe; all earlier speaker runs were at `Master` 168–220 with sources at −24 to −30 dBFS | The rule of [speaker-acoustics.md](speaker-acoustics.md#open-items-and-panel-runs-not-yet-run) for 240 against 247; per chain: limiter gain reduction p95 and share of time limited, compression below 1 dB at 240 for the chain that #172 keeps; 0x41 unchanged |
| A4 loud echo | The night test's pass 3 capture procedure at `Master` 220 and 240 with the synthetic TTS of A3 and a 30 s music excerpt rendered from synthetic tones, scored by `night-signals.py agent-score` with `aec-replay` | ERLE when the speaker distorts more; the night run stays at most −33 dB re DAC full scale at the peak (`Master` 168 and 200, the 200 files 12 dB down) | Per band and in 300–7000 Hz: converged output ERLE at least 15 dB at 220 and 12 dB at 240; never amplifies by more than 1 dB where the microphone is at least 6 dB above its floor; the canceller keeps adapting through the 30 s excerpt |

A3 and A4 are louder than any earlier run (the loudest, in #162, peaked at −29.1 dB re DAC full scale), so their procedures set their own level limits, start at `Master` 220 and stop on a clipped loopback sample or a changed 0x41.

Order: A1 and A2 first (they gate the rest), then A3, then A4 with the chain A3 keeps. About 1.5 h of panel time with the lock.

## Block B: before a person, without one

Most of what a person would test can first be estimated with the night captures and the agent's test directory ([voice-assistant.md](voice-assistant.md#measuring-runs)), so the attended block only confirms.

- B1: the synthetic Czech commands are mixed into the pass 3 echo captures at NER −12, −6 and 0 dB, run through `aec-replay` (`balanced` and `near`), and sent to Home Assistant as `input.raw` in Button only mode (echo cancellation is off for a file, so the file already holds the canceller output). Word error rate per NER and preset against the same commands without echo, from `stt_text` in the run's JSON.
- B2: the same mixes through `wake-replay` (the offline tool of the wake word engine, [#185](https://github.com/bzumik1/wallview/issues/185), once merged): detection rate per NER and preset.

These have no pass criterion. They decide which preset and NER the attended block tests and whether it is worth running yet.

## Block C: one attended session, 15 min

A second loudspeaker (a phone or a Bluetooth speaker) plays the synthetic speech at about 65 dB SPL at 1 m, in an empty room; a person only places it, or a smart speaker driven by Home Assistant plays it and nobody is in the room. Everything is rehearsed before, so it runs once.

| Step | What runs | Question | Proposed pass criterion |
|---|---|---|---|
| C1 microphone | Panel silent; external sweep and the 10 commands at 1 m and 3 m, both microphones recorded; then the panel's own sweep at `Master` 220 | Microphone 2 hears the panel's speaker 2–4 dB louder than microphone 3 ([aec.md](aec.md#measured-facts)), so it may be closer to the speaker and worse for a talker | Choose the microphone with the higher external-speech-to-echo ratio; change the default only if it is better by at least 2 dB at both distances. Report the phase difference between them to 4 kHz (a sum of both only if it stays within 30°) |
| C2 gain | The commands at 0.3, 1 and 3 m | The microphone gain after the canceller | −22 dBFS RMS of speech at 1–3 m, no clipped sample at 0.3 m |
| C3 double talk | The commands and wake word clips from the external speaker while the panel plays TTS and music at `Master` 200 and 220, with `off`, `balanced` and `near` | Whether the canceller makes the wake word and speech-to-text work during playback | Wake word detected at least 85 % at 1 m and 70 % at 3 m at `Master` 220 with the preset chosen in B; word error rate at most 10 points above the panel-silent rate; near-end attenuation reported as STOI against the panel-silent capture |
| C4 false wakes | 1 h of panel playback (synthetic TTS and music) with nobody in the room and the wake word on | False wakes caused by the echo residue | 0 false wakes |

C4 needs nobody and can run on its own (as Block A). Echo cancellation on by default and barge-in during voice answers both wait for C3 and C4.

## What this does not cover

A real person's voice and the room's own noise: both are left out on purpose (synthetic speech only). The plan accepts that synthetic speech from a loudspeaker is not a talker's mouth (directivity, level, the Lombard effect).
