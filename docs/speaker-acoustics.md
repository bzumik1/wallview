# Speaker acoustics (measurements and tuning, #162)

What was measured on the panel's speaker, how, and what the tuning chain in the agent is based on. The chain itself and the **Speaker tuning** switch are described in [media-player.md](media-player.md#speaker-tuning); the microphones and the echo reference are in [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164). Work and decisions are tracked in [#162](https://github.com/bzumik1/wallview/issues/162). All measurements are from the development panel on 2026-12-06, at night, quiet, under the panel lock.

## Goal and why

The speaker is small (1 W class, class-D output, no amplifier). It reproduces little below about 500 Hz; the source's bass only moves the cone and eats headroom, and the speaker distorts heavily at 400–1000 Hz. The agent therefore filters everything it plays before `aplay`. The first coefficients were a priori (a phone recording and design rules). This work replaces them with measurements, without listening tests: a listening test is reduced to what only ears can decide.

## The chain

All variants: mono mix (the loopback carries (L+R)/2), 4th-order Butterworth high-pass, optional peaks, makeup gain, then the peak limiter (ceiling −1 dBFS, 5 ms lookahead, 100 ms release), unchanged in every variant. Master volume acts after the chain.

| | High-pass | Peaks | Makeup | Status |
|---|---|---|---|---|
| current (main) | 300 Hz | +3 dB at 450 Hz Q1, +2 dB at 3 kHz Q0.9 | +4 dB | installed default |
| R1 | 400 Hz | none | +5 dB | measured, not confirmed by the rule (below) |
| R2 | 400 Hz | −2 dB at 700 Hz Q1 | +5 dB | measured in run 2 only; R2m is R2 level-matched |
| R2m | 400 Hz | −2 dB at 700 Hz Q1 | +6.3033 dB | draft [PR #172](https://github.com/bzumik1/wallview/pull/172), **undecided, not merged** |

R2m is R2 with the makeup raised so that its gain at 1 kHz equals R1's (+5.0 dB). PR #172 is a draft because the sound gives up warmth and the project owner decides first; until it is merged and installed the panel plays the current defaults. Designed difference R2m − current at 48 kHz: 100 Hz −7.9 dB, 150 Hz −8.2, 200 Hz −8.4, 300 Hz −7.3, 450 Hz −3.1, 700 Hz −1.5, 1 kHz 0, 2 kHz +0.6, 3 kHz +0.1, 5 kHz +1.3 dB (recomputed for this page with the RBJ formulas of the agent).

Levels:

- Master in dB is (Master − 255) × 0.375: 168 is −32.6 dB, 220 −13.1 dB, 240 (volume 100 %) −5.6 dB and 247 (the vendor maximum) −3.0 dB.
- The limiter keeps the DAC peak at −6.6 dB (Master 240) and −4.0 dB (247) re full scale; the vendor allowed −3.0 dB.

The Rust implementation was compared with the WAVs played on the panel: R2m within 1 LSB (makeup 6.3033 against 6.30335 in the file), current bit-exact; the response at 16, 22.05, 44.1 and 48 kHz is within 0.05 dB of the design, and the peak is at most −1 dBFS at 16 and 22.05 kHz.

## Measurement method

- **Microphones.** The codec card has no microphone. The two PDM microphones (card `PDM`, channels 2 and 3, about 2 cm apart) record the speaker, `arecord -D hw:CARD=PDM,DEV=0 -c 8 -f S32_LE -r 48000`. The first 0.2 s of every PDM capture is garbage and is dropped.
- **Reference.** The codec loopback (card `Pro`, capture channel 0, `-c 2 -f S16_LE -r 48000`) is an electrical copy of the class-D output. Both captures start 1 s before `aplay -D plughw:CARD=Pro,DEV=0` and are aligned by sync pips at the start and end of every signal. The two cards share a clock (drift at most 0.11 ppm), so no resampling is needed.
- **Signals.** 48 kHz stereo S16, the same content on both channels, quiet: sweeps 100–7500 Hz (3 s, −24 dBFS), stepped tones, a level series (315 / 500 / 1000 / 2000 Hz from −46 to −16 dBFS in 6 dB steps), a two-tone 300 + 2000 Hz at 4:1 (peaks −30 and −24 dBFS) and three short phrases of speech (peak −1 dBFS). The speech is macOS `say` as a stand-in for the panel's TTS voice. Signals for each chain variant are rendered offline with the agent's own `tuning.rs` and played with `aplay` directly, so the run is quiet, reproducible and independent of the agent. Sweeps and the two-tone play at Master 220, speech at 168; at most 90 s of sound per run.
- **Loopback validity.** The loopback clipped in run 1. Rule for every later run: source peak + Master in dB ≤ −28 dB. The loopback ADC's own idle noise is about 4 LSB rms (analog path), which limits what the loopback can say about low distortion (see run 3).
- **Metrics.**
  - THD H2–H5 and H6–H15 from sweep deconvolution (Farina), input-referred (harmonic over the linear response at k × f, the figure for echo cancellation) and acoustic (as heard at the microphone). H6–H15 is the rub/buzz indicator, taken at 300–500 Hz.
  - IMD: two-tone 300 + 2000 Hz, the four sidebands 2000 ± 300 / ± 600 Hz relative to the 2 kHz carrier.
  - STOI (Taal 2011) and STI (speech-based, octaves 500 Hz–4 kHz, IEC male weights renormalised to four bands) of the microphone against the clean unprocessed source.
  - Loudness: the sweep level 0.5–4 kHz and the speech level at the microphone.
  - Loopback bound U: the four IMD sidebands of the loopback without noise subtraction, relative to its carrier; added to every verdict as the worst case.
  - Model check: the measured on/off change per band against a compression-aware prediction (designed response × the speaker's level-dependent compression).
- **Procedure.** Panel lock with a text naming the run, `Master` set only with `amixer -c Pro sset Master playback N` (plain `sset Master N` also moves the capture volume), the whole `Pro` mixer saved before and compared after (it must be identical), files copied to `/tmp`, removed afterwards. Never read debugfs regmaps: an unlocked loop over them likely caused a watchdog reset on 2026-12-06.

## Pre-registration

From run 3 on, the decision rule was written before any data of that run. For run 4 the rule file, the plan files, the run script and the analysis script were frozen by SHA-256 and checked before and after the run (rule `eca57941d44639eb73fe48ee6101e91af727d9ff97e1098e66e462aaa6702519`).

- A difference counts only if |delta| exceeds its margin: max(floor, spread between the two microphones + test-retest spread). The test-retest spread is the same files played in an earlier run (run 3 against run 4).
- Floors: STOI 0.01, STI 0.02, loudness 1.0 dB, THD, H6–H15 and IMD 1.0 dB of ratio (about 11 %); R2m over R1 needs THD or IMD at −24 dBFS lower by at least 20 %.
- Validity gates first (silence present, all captures present, loopback not clipped and peaking at −28 dBFS or lower, 2 kHz carrier at least 20 dB over noise, no alignment warnings), else no decision and the current chain stays.
- A candidate must pass the model check (within 1.0 dB of the prediction at 300–3000 Hz), lower the IMD at −24 dBFS and not raise it at −30 dBFS (nominal and with the loopback bound as worst case), and be worse on no other metric.
- Pick: R2m if R1 and R2m are each confirmed over current and R2m is confirmed over R1; else R1 if R1 is confirmed over current; else R2m if R2m is confirmed over current; else keep current.

## Runs 1–4

| Run | What it tested | Outcome |
|---|---|---|
| 1 | Baseline with tuning off (sweeps, tones, low tones, `Master` 220, one capture at 200), pre-rendered tuning-on captures, microphone and loopback behaviour | Speaker response, THD, compression and clock established (below). The analysis tool had bugs (noise reference taken from the start garbage, tone schedule, drift estimate) that were fixed. The +3 dB bass peak gives about 0 dB acoustically. R1 and R2 recommended by the model, not yet verified. |
| 2 | Level series, sweeps off / current / R1 / R2 (Master 220), speech off / current / R1 / R2 (Master 168) | On/off within 0.80–0.87 dB of the compression-aware prediction (300–3000 Hz). Variants barely differ in H2–H5 THD at 500–1000 Hz (current 27.1 %, R1 26.7 %, R2 25.5 %). H6–H15 at 300–500 Hz input-referred: current 3.58 %, R1 1.80 % (−6 dB). STOI equal (0.801). STI 500–4k: off 0.824, current 0.790, R1 0.814, R2 0.837, which follows the digital chain more than the speaker. |
| 3 | Two-tone IMD off / current / R1 / R2m, sweeps and speech current / R1 / R2m (75.5 s) | **Officially invalid, keep current.** The only failed gate was the loopback IMD below 0.1 %: 0.11–0.39 % in 4 of 8 cells, at the loopback ADC's noise floor, so the gate could never pass. A post-hoc run of the rule without that gate picked R1 (not a decision). A review found the gate could not change R1 against current and recommended a confirmatory run with an amended gate written before its data. |
| 4 | Same WAVs as run 3, counterbalanced order, IMD for current and R1 repeated (84.9 s) | Valid. **R2m confirmed over current.** R1 not confirmed: only STOI fails, −0.0104 against a margin of 0.0100 (a miss of 0.0004). R2m over R1 not confirmed: no 20 % lower THD or IMD, and with the loopback bound the −30 dBFS IMD counts as worse (+8.4 dB against a 1.4 dB margin; a limit known before the run). STOI favoured R2m by +0.010. Pick by the rule: R2m. |

The run 4 gate replaces the loopback IMD limit by the worst-case bound U (above): a verdict stands only if it also holds with the loopback's own distortion added against the candidate and subtracted from the base.

## Results

Run 4, difference to current, mean of both microphones (run 3 gave a similar picture: R1 − current IMD −8.2 / −10.6 dB, H6–H15 −4.9 dB, STI +0.023):

| Metric | R1 − current | R2m − current | Margin (R2m) | Verdict R2m |
|---|---|---|---|---|
| IMD at −24 dBFS (input-referred) | −8.5 dB | −7.2 dB | 1.0 | better |
| IMD at −30 dBFS | −10.8 dB | −10.0 dB | 1.6 | better |
| H6–H15 at 300–500 Hz | −5.2 dB | −4.6 dB | 1.2 | better |
| THD H2–H5 at 500–1000 Hz | +0.02 dB | +0.08 dB | 1.0 | same |
| STOI | −0.0104 | −0.000 | 0.010 | same (R1 worse) |
| STI 500 Hz–4 kHz | +0.024 | +0.032 | 0.020 | better (small) |
| Speech level at the microphone | −0.17 dB | +0.14 dB | 1.0 | same |
| Sweep level 0.5–4 kHz | −0.65 dB | +0.17 dB | 1.0 | same |

Absolute run 4 values (mean of both microphones): input-referred IMD at −24 / −30 dBFS current 4.36 / 2.26 %, R1 1.64 / 0.65 %, R2m 1.91 / 0.72 %; H6–H15 at 300–500 Hz current 2.80 %, R1 1.54 %, R2m 1.65 %; THD at 500–1000 Hz 24.9 / 25.0 / 25.1 %; STOI 0.808 / 0.798 / 0.808; STI 500 Hz–4 kHz 0.803 / 0.826 / 0.835. Model check against the compression-aware prediction: at most 0.19 dB (R1 − current), 0.62 (R2m − R1) and 0.78 dB (R2m − current).

The IMD gain follows the cut of the 300 Hz drive: at −24 dBFS the IMD relative to current matches the loopback 300 Hz level within 0.35 dB, at −30 dBFS it is about 2.6 dB lower than that (reported, not judged). THD at 500–1000 Hz is unchanged within the margin; the variants differ mainly below 450 Hz, in the drive that excites IMD and rub/buzz. Loopback bound U was 0.13–0.56 % (noise-subtracted loopback IMD 0.07–0.33 %).

## What the metrics do not judge

- **Bass quality.** R2m is 7–8.5 dB lower than current at 150–300 Hz and 3 dB lower at 450 Hz. STOI, STI and IMD do not rate warmth or fullness; at the microphone the cut at 300–450 Hz is shallower than designed (below). This is the trade-off behind the draft PR.
- **High playback level.** Everything was measured at Master 168–220 and source peaks of −24 dBFS and lower (speech −1 dBFS at 168). Nothing was measured at Master 240 or with a loud, near full-scale source; the compression below depends on level.
- **Master 240 against 247** (see open items).
- **Listener position.** The microphones sit in the same front plate in the near field, not at a listener. Nothing below 250 Hz is usable (with the speaker path muted through `Playback Mux` the microphones show the same level there: room noise). Absolute levels above 3 kHz (the +15 dB rise at 5 kHz is probably a microphone port resonance) and the depth of narrow features at 1–2 kHz are not trustworthy; the 250–1000 Hz shape, on/off differences and THD are.
- **Music, real TTS voice, other sample rates.** Speech is macOS `say`, not the panel's voice; no music was measured; all measured signals were 48 kHz.
- **Real noise.** Tests were made at night; the analysis was scored with the measured night noise only.

## Offline findings

From the analysis after runs 3 and 4 (no panel time; the official verdict is unchanged):

- **The speaker compresses its low end.** The measured 300–450 Hz cut is only 60–76 % of the designed one: the 300 Hz line grows only +3.8 to +4.7 dB per +6 dB of drive while the loopback grows +6.0, and the fraction is lower at −24 dBFS (61–69 %) than at −30 dBFS (70–76 %). Run 2's level series at 315 Hz shows −0.6, −1.9, −3.3, −5.6 and −8.0 dB of compression from −40 to −16 dBFS while 2 kHz stays linear. The effective cut is deeper when quiet and shallower when loud; bass drive costs distortion, not loudness. Run 1 had measured 2.3–3.1 dB of compression per +7.5 dB at 250–450 Hz, so +3 dB at 450 Hz gives about 0 dB acoustically. Codec, window leakage, reflections and noise were excluded.
- **The 1.25 kHz dip is microphone placement.** It differs by 4–6 dB between the two microphones, its centre moves between 1180 and 1240 Hz, it moved up to 1.9 dB between runs, and it is spatial interference. Do not fill it with EQ.
- **Differences are small.** R2m − current: STOI −0.001 (95 % interval −0.007 to +0.005), so no change in intelligibility; STI +0.031, whose interval includes 0 (three phrases) and about half of which is already in the digital signal (less limiting at 1 kHz). R2m − R1: STI +0.008 (+0.006 to +0.010), STOI +0.0075 (borderline). R1 − current: STOI −0.0085 (−0.016 to −0.001), an acoustic deficit.
- **Model search found no robust better candidate.** A Hammerstein model (linear plus |u|², u³, u⁵ branches) fitted on the six speech captures, held-out error 0.003–0.006 STOI, scored 147 variants around R2m. 27 of them beat R2m by more than the model's largest held-out error on STOI, STI and NCM in quiet-night noise, none by the STI floor (+0.02); the best sit at the grid edge (−6 dB at 700 Hz, outside the trained range), and the advantage reverses when the noise is raised by 20 dB (a rough daytime proxy). Keep R2m.
- **C1, the one candidate worth a run:** high-pass 375 Hz, −5 dB at 700 Hz Q1, makeup 6.89 dB, no other peaks (STOI +0.010, STI +0.012, GR p95 1.06 dB against R2m's 1.87). Testing it is optional (run P1 below).
- **Limiter on speech.** The limiter engages most of the time on speech at full scale in both chains, R2m less (p95 gain reduction 2.4–3.6 dB against 2.9–4.3 on TTS, same within 0.1 dB at 16, 22.05 and 48 kHz). On broadband material R2m limits slightly more (run 1 digital simulation, `res/expert_predict.txt`): pink noise p95 gain reduction 0.2 → 0.3 dB, max 0.7 → 1.5 dB; a mastered-pop proxy (pre-clipped pink) median 2.8 → 3.2, p95 4.0 → 4.4, max 5.4 → 6.2 dB. The later offline analysis gives pink noise at most about 2 dB and pre-clipped pink limited almost all the time in both chains; speech is limited less with R2m than with the current defaults (share 0.70–0.94 → 0.51–0.82). Master volume acts after the chain, so this happens at every user volume. A pop-like synth with its peaks in the bass never reaches the limiter, because the high-pass removes them.

## Hardware observations

- **Rub/buzz.** Through the microphones the speaker shows input-referred THD of 19–35 % at 500–1000 Hz and 5–17 % at 250–400 Hz at −33 dB re DAC full scale, below 0.6 % above 1.6 kHz, while the loopback is at most 0.4 %. Odd harmonics dominate, it grows only 1.2–1.9 × per +7.5 dB, it stops within a third of an octave above about 1.25 kHz and happens at only 0.1–0.7 mW electrical (assuming about 1.3 W at full scale). That is a hard, saturating nonlinearity (a loose or touching part, a mechanical stop), not a polynomial excursion. EQ cannot remove it, only lowering the drive below about 1.2 kHz helps, by roughly 10–20 % per 1.5–3 dB. The cause is not established.
- **Response.** f(−6 dB) is 617 Hz and f(−10 dB) 543 Hz re 1 kHz, about 12–13 dB per octave below 600 Hz.
- **22.05 kHz TTS path.** Responses are computed per stream rate and checked on the Rust render at 16, 22.05, 44.1 and 48 kHz, but nothing was measured acoustically at those rates, and the end-to-end agent path (stream, agent, `aplay`) was not measured at all; it needs a test build.
- **Master 240 against 247.** The vendor maximum 247 gives 2.6 dB more than 240, within the limiter's headroom. Whether the speaker takes it is open (below).
- **Codec registers.** `DDAC_MUTE_MIXCTL` (0x38) bit 7, the DAC high-pass, is irrelevant: the loopback is flat 100–200 Hz, far above its corner. `ACLASSD_CFG2` (0x41) holds the class-D over-current protection (OCPP bits 7–4, OCPN bits 3–0), reset 0x44, expected 0x77 with the speaker path up from DAPM. The 0x7f and 0xf7 values quoted earlier are unverified. A 0x41 test (the vendor kernel's value once decoded from its `rk817_codec.c`; tones at Master 200, compare level and THD) is planned, not done. It needs a reviewer first and runs under the lock, writing only that register through the codec's own regmap (the codec sits inside the RK809 PMIC; raw I2C can hit power rails). Way back: write the old value, or reboot (the driver re-initialises it).

## Why the sounds live above 1.5 kHz (#367)

The rub and buzz above reach 19–35 % THD at 500–1000 Hz and stop within a third of an octave above about 1.25 kHz, and the speaker is 6 dB down at 617 Hz and 10 dB down at 543 Hz. The panel's old sounds were sines at 330–990 Hz at 0.25 of full scale, which is exactly where the speaker rubs, so a cue or a chime was heard with its distortion. The sound sets of [voice-assistant.md](voice-assistant.md#sound-sets-367) therefore put no drive there: their partials lie between 1.5 and 6.5 kHz (or noise is band-passed around 1.7–3.8 kHz), and at most −33 dB of a sound's energy is below 1.25 kHz, tested in the agent. A low note is still heard as a low note through the missing fundamental: harmonics 2–6 of a C5 make a C5 without any energy at 523 Hz. The ear is also 3–6 dB more sensitive at 2–3 kHz than at 330–990 Hz while the speaker turns the old sounds down by 3–8 dB there, so the new sounds are level-matched about as loud as the old ones. This is design from the measurements above; no listening or acoustic measurement of the new sounds has been made yet.

## Open items and panel runs not yet run

- Decision on PR #172 (R2m defaults); no OTA is implied.
- Master 240 against 247 in daytime with the level series and H6–H15 (rule: accept 247 if THD at 400–2500 Hz rises less than 1.5 × and compression stays under 1 dB, and H6–H15 does not rise).
- The reviewed 0x41 codec test.
- Rendered WAVs against the agent's real path at 16, 22.05 and 48 kHz (test build).
- The real TTS voice and music instead of macOS speech.

Each run uses the lock and the procedure below; the pass criteria are frozen before it runs. None runs without a go from the coordinator.

| Run | Conditions | Question | Pass criterion |
|---|---|---|---|
| P2 level series | Quiet night; R2m speech and two-tone at Master 116 / 156 / 169 / 220 (volume 1, 25, 33, 85) | Does the compression change what the high-pass and cut do at real user volumes? | Report the 300 Hz line growth, the 1.25–4 kHz distortion-to-signal ratio and STOI per level. Keep R2m if its STOI and NCM are within 0.01 of current at every level; open a level-dependent EQ issue if worse by more than 0.01 at any level. |
| P3 daytime noise | Empty house, loud daytime background, R2m against current, 10 phrases each | Do the low-mid cuts lose their advantage in loud noise? | R2m stays if R2m − current STOI ≥ −0.01 and NCM ≥ −0.01, with the 95 % interval given. |
| P4 repeatability | Quiet night, R2m three times in a row | Run-to-run spread. | No pass/fail; sets the spread used in the other criteria. Cheap; runs with P2. |
| P1 confirmation of C1 | Quiet night, R2m and C1 interleaved three times, at least 10 phrases each, Master 168 | Does a deeper cut help at all? Likely outcome: no clear difference. | C1 replaces R2m only if the block-bootstrap 95 % lower bound of C1 − R2m is above 0 for STOI and NCM, mean STI ≥ +0.01 and GR p95 is no higher. Only if wanted. |
| P5 listener position | External measurement microphone at 1–2 m (none available) | Tonal balance, presence, the 1.25 kHz dip at the listener. | Only if a microphone appears; response at 2–4 kHz within ±3 dB of R2m's design target and the dip not confirmed. |

Suggested order: P2 and P4 on one quiet night, P3 in a daytime slot, P1 only if wanted.

## Repeating a run

The scripts and signals are private working files on the development Mac (`out/speaker-dsp-expert/`, relative to the repository working copy on the Mac, git-ignored), not in the repository; recordings are never committed. The sources of this page there are `res/run4/report.txt`, `res/run4/offline-analysis.md` and `res/expert_predict.txt`. A run is:

1. Check the rule, plan and script hashes (`shasum -a 256 -c`), that the panel is free and the running slot is marked good, and note the mixer (Master playback, `Mic Boost` 0).
2. Take the panel lock with a text naming the run, post `Start` in the coordination issue (#7), copy the staged WAVs, the plan files and `run-acoustic-N.sh` flat to a new directory in `/tmp`.
3. `cp plan-a.txt plan.txt && sh run-acoustic-N.sh`, move the captures and the before/after mixer files into `A/`; the same with `plan-b.txt` into `B/`. The script refuses a busy sound device, sets `Master` per file, records both cards, and restores and compares the mixer on exit.
4. Fetch the captures, compare the mixer, remove the `/tmp` directory, release the lock, write `Done`.
5. Analyse on the Mac (`analyse_run4.py A-dir --b-dir B-dir --out dir`), apply the frozen rule, have the result reviewed by an independent reviewer.

Candidates for a follow-up PR that makes the runs repeatable by others, without recordings: the signal generator and its definitions (`gen_signals.py`, `signals_def.py`), the chain reference (`reference.py`) and the offline render of `tuning.rs`, the run script and plan files, the PDM analysis library (alignment by pips, Farina separation, THD, IMD, STOI, STI: `analyse_pdm.py`, `expert_lib.py`, `analyse_run4.py`), and the rule files with their hashes.
