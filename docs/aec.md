# Acoustic echo cancellation

Plan for [#165](https://github.com/bzumik1/wallview/issues/165): the panel as the indoor station of a video doorbell, so the microphone must work while the speaker plays and the played sound must be removed from what the microphone sends. Status: offline design and test bench done on local recordings, review rounds 1 and 2 fixed (2026-12-06); the agent has the canceller behind the `echo-cancellation` setting, off by default ([Agent integration](#agent-integration)). The night recordings ([aec-night-test.md](aec-night-test.md)) are the real held-out test: every bench number below counts as a claim only once the night recording confirms it, and the switch stays off by default until then.

## Measured facts

From the speaker runs 3 and 4 of [#162](https://github.com/bzumik1/wallview/issues/162) (PDM microphones and codec loopback captured together at 48 kHz, analysed at 16 kHz). Levels are RMS re full scale as in [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164); ERLE is measured in 300–7000 Hz, because below 300 Hz the microphone floor is room rumble and the speaker radiates almost nothing.

- **Reference.** Codec card `Pro` capture channel 0 (inverted (L+R)/2 of the output). Its idle noise is about −84 dBFS in 300–7000 Hz and rises towards high frequencies, so at low playback levels it limits cancellation at 4–7 kHz to about 18 dB.
- **Delay.** The microphone lags the loopback by 4.2–9.5 ms with two `arecord` processes (start skew). Recordings of separate runs differ by fractions of a 16 kHz sample, so a filter learnt in one run only fits another after alignment at 48 kHz.
- **Impulse response.** A direct peak, then the energy falls by 20 dB within about 2–4 ms and by 30 dB within about 10 ms; the tail stays 30–35 dB down to 64 ms. Microphone 2 (channel 2) hears the speaker 2–4 dB louder than microphone 3.
- **Echo level.** Speech at `Master` 168: loopback −51 dBFS, microphone −62 dBFS, microphone floor −91 dBFS in 300–7000 Hz (echo 29 dB above the floor). Sweep at `Master` 220: loopback −43 dBFS, microphone −47 dBFS.
- **Linear limit.** The best fixed linear filter, fitted to the same file (512 taps), removes 13.4–15.6 dB of speech echo; by band 12–15 dB at 300–500 Hz, 20–21 dB at 0.5–1 kHz, **5.5–8.6 dB at 1–2 kHz**, 10–11 dB at 2–4 kHz, 17–18 dB at 4–7 kHz. The 1–2 kHz band holds the harmonics of the 500–1000 Hz drive, where the speaker distorts by 19–35 % ([speaker-acoustics.md](speaker-acoustics.md)). With a two-tone signal the microphone is dominated by distortion products and a linear filter removes 0–8 dB.
- **Nonlinear models.** A polynomial (Hammerstein) reference would add 2.5–4 dB in an offline fit, but an adaptive version gained nothing. After linear cancellation the residuals of the two microphones are coherent (one predicts the other to 9–10 dB, 14–16 dB at 1–2 kHz), but the filter that does this is close to unity below 1 kHz, so it would also cancel a talker in front of the panel (estimated 7–28 dB below 1 kHz). Not used until a person's speech has been recorded at 1 m.

## Algorithm

Delay estimator, partitioned-block frequency-domain adaptive filter (MDF) and residual echo suppressor (RES), mono, on microphone 2 at 16 kHz, before the agent's gain stage. The exact specification for the port is in [Port specification](#port-specification).

1. **Delay.** A streaming GCC-PHAT estimator on 4 kHz signals (anti-alias low-pass before decimation, 128 ms windows, search 0–200 ms, coherence-weighted, peak and peak-to-sidelobe checks, peaks within 2 ms of either end of the range rejected, two consecutive estimates within 1 ms to confirm). The reference is delayed so that the echo arrives 2 ms after it; a confirmed lag within 1–3 ms of the current delay is kept, any other re-centres it. The first lock shifts the filter by the delay change, or restarts it when the echo lay beyond the old filter. On a later jump the best filter of the last 6 snapshots (one per 64 blocks, ranked by echo removed) is restored and shifted to the new delay, so a skew change after an xrun costs no reconvergence.
2. **Linear filter.** Speex-style MDF: block 128 samples (8 ms), FFT 256, 6 partitions (48 ms), pre-emphasis 0.9, step control from the leak estimate and the residual-to-error ratio computed on the background filter, proportional partition weighting, foreground and background filter with a crossfade when the foreground is replaced, alternating gradient constraint, step scale 0.5. All thresholds are relative to tracked signal floors, and the step normalisation has a broadband floor (0.3 of the mean reference power), so tones cannot drive the per-bin step to infinity.
3. **RES.** 256-point frames, square-root Hann window, 50 % overlap. The residual echo power per bin is a non-negative combination, fitted per band (16 log-spaced bands) by recursive regression, of the linear echo estimate |Ŷ(k)|² and its harmonic images |Ŷ(k/2)|² + … + |Ŷ(k/5)|², with a release of 0.6 per block. Gain: decision-directed Wiener rule (α 0.9) with overdrive 1.5, raised ×4 while the error is explained by the residual estimate (far-end single talk), floor −30 dB, deterministic comfort noise at the tracked noise floor.
4. **Never amplify.** In every RES band where the linear error has more power than the microphone, the microphone spectrum is used instead of the error, so the output can never be louder than the input because of the adaptive filter.

**Presets.** `BALANCED` (default): overdrive 1.5, single-talk threshold 1.5. `NEAR`: overdrive 1.0 (meets the 2 dB near-end loss target at −18 dB NER). `STRONG`: overdrive 2.0, threshold 2.0. Trade-off on the tuning set:

| preset | near-end loss in double talk, NER −18 / −12 / −6 / 0 dB | LONG ERLE mean / p10 |
|---|---|---|
| `NEAR` | 2.0 / 1.3 / 0.9 / 0.7 dB | 23.0 / 15.4 dB |
| `BALANCED` | 2.7 / 1.7 / 1.1 / 0.9 dB | 25.8 / 16.6 dB |
| `STRONG` | 3.6 / 2.2 / 1.4 / 1.1 dB | 28.2 / 18.9 dB |

## Alternatives

Same data and black-box metric for all engines (16-bit inputs at the agent's +12 dB scale; output fitted to the known near-end with a 32-tap filter; ΔSNR = segment SNR out minus in during double talk). Tuning pair shown; on the scoring pair every engine is 0–3 dB lower and the conclusions are the same.

| engine | licence | LONG ERLE mean / p10 | ΔSNR at NER −18 / −12 / −6 / 0 / +6 dB | near-end level at NER −18 / −6 / +6 dB | cost |
|---|---|---|---|---|---|
| this design, `BALANCED` | own code | 25.8 / 16.5 dB | 19.9 / 17.9 / 14.9 / 10.7 / 7.1 dB | −4.0 / −1.8 / −0.9 dB | 1 FFT crate |
| this design, linear only | own code | 13.6 / 8.1 dB | 14.0 / 13.6 / 12.6 / 10.6 / 10.9 dB | 0.0 dB | |
| `sonora` 0.3 (pure Rust port of WebRTC AEC3) | BSD-3-Clause | 26.2 / 18.2 dB | 12.8 / 10.8 / 7.5 / 4.5 / −0.1 dB | −11.5 / −7.6 / −4.0 dB | large, 2× Speex CPU |
| speexdsp MDF via `aec-rs` | BSD (speexdsp), MIT | 11.2 / 5.5 dB | 11.4 / 11.3 / 10.9 / 9.8 / 7.8 dB | −0.3 dB | C, cmake and bindgen at build time |
| speexdsp MDF + preprocessor | as above | 18.8 / 13.6 dB | 11.4 / 13.8 / 13.2 / 11.4 / 7.1 dB | −7.7 / −2.4 / −1.5 dB | as above |

This is a trade-off, not a ranking: AEC3 removes slightly more echo in single talk and costs the near-end 4–12 dB; Speex keeps the near-end and leaves 15 dB more echo. When the near-end is 6 dB louder than the echo, the linear filter alone gives the best ΔSNR (10.9 dB against 7.1 dB), because the suppressor then removes more near-end than echo; at −6 dB NER and below the suppressor wins by 2–6 dB, at 0 dB they are equal.

Other crates looked at: `aec3` (MIT or BSD-3, a second AEC3 port), `fdaf-aec` (MIT, plain FDAF, one release), `decibri-aec` (Apache-2.0), `rlx-aec` (GPL-3.0, excluded), `webrtc-audio-processing` (C++ build).

**Decision:** own pure-Rust implementation, ported from the reference bench with golden vectors, with its own radix-2 real FFT (`realfft` added 460–720 kB to the stripped binary, the own FFT and the whole canceller add 36 kB). It keeps the near-end best of the suppressing engines at single-talk suppression close to AEC3, needs no C or C++ toolchain, and models the speaker distortion explicitly.

## Latency budget

| stage | latency |
|---|---|
| capture period (both streams, `-F 32000`) | 32 ms; the agent sets `-F 32000` only with the canceller, without it `arecord`'s default period applies |
| MDF block | no wait of its own: a 512-sample chunk is four 128-sample blocks; when they run is the reference wait below |
| RES overlap-add | 8 ms (before the lock the microphone is delayed by the same block) |
| waiting for the reference | 64 ms expected live (32 ms only at the alignment read): the alignment skips 256 reference samples (16 ms) so that the reference leads the echo, and at each microphone read only the blocks whose paired reference samples (256 later, because of the margin) are already in the FIFO are processed. The canceller runs only at microphone reads and its output leaves in 512-sample (32 ms) chunks, so a reference shortfall at a read costs whole 32 ms steps. When the loopback starts together with or before the microphone, the shortfall is 22 ms (352 samples: the margin plus 6 ms, because the alignment read carries only the 96 samples left after the settle) and costs one step (32 ms). When it starts after the microphone, as expected live, its period of the same time arrives after that microphone read, the shortfall is 48 ms and costs two steps (64 ms) |
| total added by the canceller | against a plain path with the same 32 ms period: 72 ms on average expected live, 40 ms when the loopback starts together with or before the microphone, as in a replay tie; also before the delay lock. The RES block is cut into the same 512-sample chunks, so expected live three quarters of the samples leave 64 ms late and the quarter it pushes into the next chunk 96 ms late (32 or 64 ms on a tie). "Expected live": the agent spawns the loopback's `arecord` after the microphone's, so its periods should complete after the microphone's, and in the night recording of 2026-12-07, whose pass 3 starts the two `arecord` processes in the agent's order with its arguments, the loopback started 3.7–9.0 ms after the microphone in all six captures; a loopback that starts first would give 40 ms. This assumes the two cards share one clock, as #164 measured; with drift the reference's arrival phase would move and the wait would step by 32 ms |

Measured with `aec-replay`'s delivery schedule (each stream's period k delivered at its trigger time + (k + 1) periods) on a synthetic capture, counting the samples the canceller has released against the plain microphone path: with the two streams triggered together (the replay delivers the reference first on equal times) the canceller holds back 32 ms (mean 31.8 ms); with the loopback triggered 5, 10, 20 or 31 ms after the microphone, as expected live, 64 ms (32 ms only at the alignment read; mean 63.8 ms). With the 8 ms block, three quarters of the samples leave 64 ms late and a quarter 96 ms late: 72 ms on average expected live, 40 ms (32 or 64 ms) on a tie. The live agent's threads add their own scheduling jitter, which is not measured. For the voice assistant the delay only shifts the end of speech; for two-way talk (#165) it adds to the call's delay.

## CPU

Per 8 ms block: about 10 real 256-point FFTs in the MDF (reference, two filter outputs, error, output spectra, two constrained partitions), 2 × 6 × 129 complex multiply-accumulates for the two filters, 6 × 129 for the gradient, 4 FFTs and per-bin work in the RES: about 70 kFLOP per block, 9 MFLOP/s. The delay estimator adds two 2048-point FFTs per 128 ms (about 0.3 MFLOP/s). On a Cortex-A35 at 1.3 GHz that is about 2–3 % of one core at an effective 0.3 FLOP per cycle; scaling the measured Speex time on the Mac gives an upper estimate of about 8 %.

Measured (release build, `voice::aec::tests::time_per_block`, 2500 blocks of bursty noise including the estimator): 43 µs per block, 0.54 % of real time, in the aarch64 Lima VM on the Mac, not on the PX30. The PX30 is several times slower per clock and runs at a lower clock; the number on the panel comes from the night test.

## Results (offline, single microphone)

All numbers in this section come from the offline bench, which pushes every block to the MDF floors (see [Port specification](#port-specification), MDF floors). The port's floor gate leaves the golden results unchanged (output SNR 74.1 / 75.0 dB and the same ERLE); on continuous playback longer than the floors' 2 s memory it changes the results, which have not been re-measured with it.

**Data and split.** Speaker runs 3 and 4 play the same utterance set, sweeps and two-tone signals; run 4 and the first two-tone capture were used for tuning, run 3, the other two-tone captures and three #164 sweep captures only for scoring, with the parameters frozen first. The scoring set is therefore a second recording of the same material through the same speaker, not new material; the night recordings are the real held-out set. LONG is the three speech captures of one run aligned at 48 kHz and concatenated (tuning: run 4, scoring: run 3; steady state after 10 s). "Before" is the bench of 2026-12-05 (fixed delay from an offline estimate).

| set (captures) | linear ERLE mean / p10 | output ERLE mean / p10 | before: linear | before: output |
|---|---|---|---|---|
| speech, tuning (3, cold start) | 13.8 / 9.1 dB | 27.0 / 19.0 dB | 12.3 / 7.7 dB | 22.7 / 14.3 dB |
| speech, scoring (3, cold start) | 13.8 / 9.0 dB | 26.5 / 18.1 dB | 12.2 / 7.6 dB | 22.6 / 14.5 dB |
| LONG, tuning / scoring | 13.6 / 8.1, 13.6 / 8.1 dB | 25.8 / 16.6, 25.7 / 16.7 dB | 12.7 / 7.8 dB | 24.5 / 15.0 dB |
| sweeps, tuning (2) | 4.7 / 1.4 dB (worst p10 0.1) | 17.2 / 4.1 dB | −0.8 / −7.3 dB | 2.2 / 4.2 dB |
| sweeps, scoring (6) | 5.0 / −0.3 dB (worst p10 −4.8) | 16.2 / 5.1 dB (worst mean 9.7) | −5.0 / −12.0 dB | 6.3 / 3.2 dB |
| two-tone, tuning (1) | 4.6 / 3.9 dB | 12.4 / 4.3 dB | 0.4 / 2.2 dB | 1.8 / 4.6 dB |
| two-tone, scoring (8) | 4.0 / 5.0 dB (worst p10 1.3) | 12.0 / 10.5 dB (worst mean 0.5) | 0.2 / 3.6 dB | 2.6 / 7.0 dB |

- LONG by band, output: 19.7 / 33.5 / 20.5 / 25.1 / 25.4 dB at 300–500 / 500–1k / 1–2k / 2–4k / 4–7k Hz; residual echo 4.1 dB above the output floor; convergence 2.25 s from the first far-end sound, including the delay estimate.
- **Never amplify:** no 250 ms segment on any capture has more output than microphone power (before: up to +8.7 dB, 23–24 segments above 1 dB per speech set).
- **Tonal gate:** linear p10 ≥ 0 dB and output ERLE ≥ 10 dB each hold on 13 of 17 tonal captures. The linear failures are #164 probe sweeps at `Master` 200/220 (300–500 Hz) and two run 3 sweeps at −0.1/−0.2 dB; the output failures are three run 3 two-tone captures, where the microphone is dominated by intermodulation products that the harmonic regressor does not model (output 0.5–1.8 dB, never above the input), and one probe sweep at 9.7 dB.
- **Level independence:** the canceller works on the pre-gain signal (f32, ±1.0) and all thresholds are relative; inputs scaled by 0, +6 and +18 dB, the microphone alone by +18 dB and the reference alone by −12 dB give identical ERLE (to 0.01 dB) on five captures.
- **Regression tests:** in silence the output equals the microphone (0.00 dB); near-end only, with the reference zero or idle, is not attenuated (0.00 dB); a silent prefix changes the later ERLE by at most 0.2 dB.

**Double talk, white box** (gains and band selections applied exactly to the near-end and to the echo; tuning pair, scoring pair in brackets):

| NER | −18 dB | −12 dB | −6 dB | 0 dB | +6 dB |
|---|---|---|---|---|---|
| segment SNR in → out | −9.7 → 0.6 (−8.9 → −0.4) | −8.6 → 5.6 (−7.7 → 5.0) | −5.5 → 9.8 (−4.3 → 10.5) | −1.2 → 13.3 (0.2 → 13.9) | 4.1 → 17.4 (5.5 → 17.3) |
| near-end attenuation | 2.7 (2.4) dB | 1.7 (1.7) dB | 1.1 (1.2) dB | 0.9 (0.9) dB | 0.6 (0.7) dB |
| before | 3.0 dB | 1.8 dB | 1.1 dB | 0.7 dB | 0.5 dB |

The near-end loss target of 2 dB at −18 dB NER is met by `NEAR` (2.0 dB), not by `BALANCED` (2.7 dB); see the presets table for what it costs.

**Delay estimator** (spliced captures, tuning / scoring): a cold start with the echo 150 ms late locks after 2.18 / 2.05 s and converges after 2.50 / 2.25 s; a −3 ms jump is detected after 1.17 / 1.04 s, with a dip of 1.6 / 1.2 dB and recovery after 1.50 / 1.25 s; a +40 ms jump is detected after 1.04 / 0.91 s, with a dip of 2.9 / 2.1 dB and recovery after 1.25 / 1.50 s. On unspliced captures it re-locked twice by 20 samples without ERLE loss; faster settings (64 ms window) locked falsely on two-tone signals.

**Estimator anti-alias filter and lower edge** (review round 2; the tables above are from before it, the numbers here compare the bench with both changes against the same bench without them). Speech, LONG, speech double talk, the regression and the level tests change by less than 0.3 dB. Changes above 0.3 dB: sweeps, scoring, output mean 16.2 → 17.7 dB; two-tone, tuning, output 12.4 → 13.4 dB; two-tone, scoring, linear mean 4.0 → 3.4 dB (one capture re-locks); one sweep scoring capture output 12.4 → 11.9 dB and one p10 16.5 → 14.1 dB; sweep double talk at 0 dB NER 5.3 → 11.1 dB and at −6 dB 9.9 → 8.8 dB. The −3 ms jump is detected 0.13 s later, and recovery on the scoring capture takes 2.00 s instead of 1.25 s. A synthetic #164 case with a true lag of 1.25 ms no longer locks, because the lag is now below the 2 ms edge; on the panel the alignment margin keeps the lag above 16 ms ([Agent integration](#agent-integration)).

**Front end.** The bench reads 48 kHz captures decimated to 16 kHz by scipy (`resample_poly`); the agent opens the loopback at 48 kHz and decimates it with its own filter, and opens the PDM card at 16 kHz, decimated by the PDM controller. The bench numbers therefore come from a different front end, and the night recording must validate the production one: either record through the agent's capture path, or check that the agent's decimator matches scipy's on the night captures.

**Precision.** All bench numbers in this document were computed in f64 (the bench's `BALANCED` default). The adaptive filter in f32 with the RES in f64 ("mixed", the precision of the port and the golden vectors) matches the f64 bench to 0.01 dB ERLE on all captures (output SNR 56–125 dB). An all-f32 RES differs systematically by up to 40 dB SNR on the synthetic vector, so the RES stays in f64.

## Port specification

The Rust port (`agent/src/voice/aec/`) reproduces the bench's `mixed` precision mode; `agent/tests/data/aec/` holds two golden vectors (generator kept with the bench, outside the repository; synthetic signals only).

**Signal path.** The canceller takes 128-sample blocks of reference and microphone, f32 at 16 kHz in ±1.0, and returns a 128-sample output block that lags the microphone by 128 samples. How the agent feeds it is in [Agent integration](#agent-integration). The sign of the reference does not matter.

**Arithmetic.** FFT size 256, forward `rfft(x)/256`, inverse `irfft(X)·256` with the imaginary parts of bins 0 and 128 set to zero. The port's own real FFT (`aec/fft.rs`) computes the forward transform unnormalised and the inverse unnormalised (`inverse(forward(x)) = N·x`), so the MDF scales the forward by 1/256 and uses the inverse as it is, and the RES and the estimator apply the same convention. MDF filter state, spectra and time signals in f32; block energies (dot products), the leak and two-path statistics, the RES (spectra, regression, gains, noise) and the delay estimator in f64. EPS = 1e-20.

**Min tracker** `MinTracker(window, count)`: the minimum over `window` pushes is appended to a ring of `count` window minima; the floor is the minimum of the ring, or the running minimum before the first window completes, or 0 before any push.

**Delay estimator** (every 128 ms):
- Reference and microphone pass a 129-tap Kaiser windowed-sinc low-pass (cutoff 1900 Hz at 16 kHz, β 6, taps normalised to a DC gain of 1; −1.5 dB at 1.8 kHz, −16 dB at 2 kHz, ≤ −65 dB from 2.2 kHz) with a 128-sample history starting at zero, and every 4th filter output is kept, starting with the one at the 4th input sample.
- Reference history is 512 + 800 samples at 4 kHz, the microphone window is the last 512 samples, FFT size 2048.
- Activity: reference window energy > 10 × floor and microphone window energy > 2 × floor, both `MinTracker(8, 8)` over window energies.
- On activity, smooth the cross-spectrum conj(M)·R and both auto-spectra with 0.75; the first update replaces them.
- From the 6th update on, weight each bin by `band · max(coh − 0.2, 0)/0.8`, where band is 250–1800 Hz and coh is the magnitude-squared coherence. Take the PHAT-weighted inverse transform, keep lags 0–800 in reverse order and divide by 2Σweight/2048.
- Accept the peak if it is ≥ 0.15, ≥ 1.4 × the largest value outside ±8 lags, and not within 8 lags of either end of the range (lags 8–792 only).
- A lag within 4 of the current one is ignored. A new lag must appear twice in a row (within 4) before it is returned, × 4, as the lag at 16 kHz.

**Delay policy:**
- A returned lag L is kept if L − delay is within 16–48 samples; otherwise the new delay is clamp(L − 32, 0, 3200).
- First lock: shift both filters by new − old. If the lag was more than the filter length (768 taps) behind the old delay, the old filter never held the echo, so instead of the shift it is restarted: both filters empty; adapted, Σrate, Pey, Pyy, leak, the error and echo histories, the stored error spectrum and the two-path statistics as at the start. Of the adaptive state only the smoothed reference power and the floors carry over; the proportional weights follow the empty filter in the next block, and the old step multiplies only the zeroed error. Without the restart the empty filter would converge with the adapted step of the filter it replaced. The estimator reports lags in steps of 4 samples, so the restart starts at 772: a true lag of 766 or 767 is usually reported as 768, and the filter that already holds its direct path is kept (restarting there costs 36–44 dB of output ERLE in the first 0.25 s; keeping it at true lags of 768–770 costs at most 9 dB in the first 0.25 s and 5 dB in 0.25–0.75 s). Otherwise the boundary has no margin: on synthetic rooms (3 seeds), restarting at true lags of 704–764 would cost 0.6–4.1 dB of linear ERLE in 0.25–0.75 s after the lock, and keeping the filter at 772–880 costs 1.5–3.1 dB. The estimator's error on real captures decides whether a margin is worth it. This is a deliberate change from the bench; neither golden vector takes this path.
- Later change: restore the snapshot with the highest quality into both filters and shift them by (its L − its delay) − (L − new delay).
- Shifting means converting the partitions to 768 taps (first half of each partition's inverse), moving them by the given number of samples with zero fill, transforming back, and resetting the two-path statistics.
- After a change, the reference spectra are rebuilt from the history at the new delay.
- Snapshots: every 64 blocks, if the reference was active in that period, store (Σmic²/Σerror² over active blocks, foreground filter, L − delay); keep 6.

**MDF** (per block; Speex `mdf.c` of speexdsp 1.2 with these values):
- Initial state: filters, spectra, error and echo histories, smoothed power, two-path statistics and pre-emphasis memories zero; proportional weights 0.99/6 each; Pey = Pyy = 0; leak 0; block count 0; reference not active.
- Pre-emphasis 0.9 on reference and microphone, de-emphasis on the outputs.
- Floors: reference floor and microphone floor are `MinTracker(64, 4)` on the block energies of the pre-emphasised signals, behind a gate. Each window of 64 pushes has a lower bound, 0.5 × the floor when the window starts (while the bound is 0, it is set again before every push); a block below the bound is pushed as the bound. While the gate holds and the floor is above 0, a block is pushed only if its energy is at least the bound and below the floor; otherwise every block is pushed. The gate holds when the reference was active in the previous block, unless one of the two releases below applies. The 64-block windows count pushed blocks, so the floors' memory stands still while the gate holds. Without the gate, continuous playback would become its own floor after about 2 s (the reference would no longer count as active and the microphone floor would follow the echo). The bound keeps quiet blocks (a dropout in the playback, digital zero, or one quiet idle block) from pulling the floor down at once: the floor falls to at most half per window of 64 pushes, idle loopback blocks on the panel lie at about 1–2.5 × the floor and the reference is active above 10 × it, so idle noise can count as active after the playback only once quiet blocks have reached three successive windows (from the last push of one window to the end of the third, 129 pushes, about 1 s). A real fall of the idle noise is followed by at most 3 dB per window instead of at once. The bound used to be relative to the current floor and applied only while the reference was active; the first quiet block of a dropout ended that, so a dropout of two whole blocks or one quiet idle block was enough to keep the reference active through the idle after it (#225 review; `keeps_adapting_through_continuous_music` covers these cases).
- Gate releases: a quiet stretch that pulls the floor down far enough (a digital-zero dropout of about 1.1 s or more, idle noise 10 dB lower for 2 s, a first block with few non-zero samples after digital zero) leaves the idle noise after it above 10 × the floor, and without a release the gate would then hold for good, since no idle block is below the floor (#225 review). The gate lets go (1) while the last 64 reference blocks look like idle noise: all within 4 × of each other and all below 100 × the reference floor, and (2) after 600 s (75 000 blocks) of continuous activity, until the reference is inactive. On the 2026-12-07 night captures the idle loopback's 64-block spread is about 2.2 × (median) and at most 2.9 ×, and every 64-block window that holds the agent material (`agent_168`, `agent_200`, `agent_step`, `agent_restart`: speech-shaped sound, music, chime, DTMF) spreads at least 5.7 ×, although at `Master` 168 about two thirds of its active blocks lie below 100 × the floor. Steady sound cannot be told from idle noise by its spread: pink noise and the sweep of the bench pass reach 1.3–1.6 ×. Only the level limit keeps it held (the loud pink noise and the synthetic chords of `keeps_adapting_through_continuous_music`); steady sound within 20 dB of the idle floor (the quiet pink noise, at most 19.9 dB over it) is released after 0.5 s. Release 1 ends a hold on idle noise within about 3 s after a dip of up to 2 s at any depth, a digital-zero dropout of up to about 2.4 s, or a sparse first block after digital zero, and the canceller's 6 snapshots can all hold idle periods by then (`the_floor_gate_lets_go_of_idle_noise`, `mdf::tests`). Release 2 bounds every other hold, for example after a digital-zero dropout of 2.5 s or more, or a dip deeper than about 18 dB that lasts 3 s or more, or a first block holding a single LSB (measured: 600.5 s); until then the reference counts as active on idle noise, the snapshots hold idle periods and the microphone floor stays where it was. The reference is active when Sxx > 10 · ref floor + 128 · EPS, with the floor after this block's push. See floor = mic floor + 128 · EPS. The offline bench pushes every block. Both golden references hold digital-zero blocks from the start, so their reference floor and its bound stay 0 and every block is pushed, as in the bench; the microphone floor of `step_input.wav` differs from the bench's, too little to change its golden result. Not covered: a canceller started while playback is already running, or a reference that starts with digital zero, takes the playback as its floor until a pause, as before; playback that continues for more than 600 s without the reference falling inactive, or a steady passage below 100 × the floor for more than 0.5 s, is pushed as without the gate and becomes its own floor after about 2 s more; and while the reference is active the microphone floor falls by at most 3 dB per 64 admitted blocks, so near-end sound that held it up for the 2 s before the playback keeps it up during the playback.
- Weights: proportional weights √(EPS + Σ|W_j|²) + 0.1 · max (EPS where Speex adds 1, so the weights do not depend on the signal scale), normalised to sum 0.99.
- Update: the gradient update uses the previous block's error spectrum. The constraint is applied to partition 0 every block and to partition j when count mod 5 = j − 1.
- Two-path: Dbf = |y_bg − y_fg|² + 1e-3 · see floor and Δ = Sff − See. Smoothed statistics, all starting at 0: Davg1 = 0.6 Davg1 + 0.4 Δ, Davg2 = 0.85 Davg2 + 0.15 Δ, Dvar1 = 0.36 Dvar1 + 0.16 Sff · Dbf, Dvar2 = 0.7225 Dvar2 + 0.0225 Sff · Dbf (0.6/0.85 and 0.36/0.7225 are smoothing constants). Copy the background to the foreground when Δ|Δ| > 1 · Sff · Dbf or Davg1|Davg1| > 0.5 · Dvar1 or Davg2|Davg2| > 0.25 · Dvar2, and reset the statistics. Otherwise reset the background to the foreground when −Δ|Δ| > 4 · Sff · Dbf or −Davg1|Davg1| > 4 · Dvar1 or −Davg2|Davg2| > 4 · Dvar2 (backtrack factor 4), and reset the statistics.
  - Foreground copy: output crossfaded over the block from foreground to background with fade_in(i) = 0.5 − 0.5 cos(π(i + 0.5)/128).
  - Background reset: the foreground error and output are used for the step control of that block.
- Step control on the background error and output: power smoothing 0.35/6, spectrum histories smoothed with 128/16000.
- Leak: Pey = Σ ΔE · ΔY / (√Σ ΔY² + 1e-300), Pyy = √Σ ΔY², where ΔE and ΔY are the block's error and echo power spectra minus their histories. α = min(β0 · Syy, β_max · See)/See with β0 = 2 · 128/16000 and β_max = 0.5 · 128/16000. Pey ← (1 − α) Pey + α · Pey_block, Pyy ← max((1 − α) Pyy + α · Pyy_block, 1e-300) (Speex floors Pyy at 1, which depends on the signal scale), then Pey is clamped to [0.005 · Pyy, Pyy] and leak = min(Pey/Pyy, 1).
- RER = max((1e-3 · See + 3 · leak · Syy)/See, Sey²/(See · Syy)), capped at 0.5, with See ≥ see floor.
- Regularisation reg = 0.3 · mean(power) + EPS.
- Adapted: power_1 = 0.5 · r/(e · (power + reg)), with e = |E|² + see floor/(4 · 128²) and r = 0.7 · min(leak · |Y|², 0.5e) + 0.3 · RER · e.
- Before adaptation: power_1 = 0.25/(power + reg) while the reference is active, else 0. Adapted once Σrate > 6 and leak > 0.03.

**RES** (per block, 256-sample frames of the last two blocks, window √(0.5 − 0.5 cos(2π(i + 0.5)/256))):
- Initial state: frames and the overlap-add buffer zero, coefficients (0.1, 0) per band, means and covariances zero, previous residual and previous clean power zero, single-talk ratio 1e9, noise estimate zero with no minimum window yet, comfort noise generator at the seed.
- Spectra: E (error), Y (echo estimate) and D (microphone).
- Bands: edges unique(round(geomspace(2, 129, 17))), first edge 0, last band to bin 128.
- Guard: in a band where Σ|E|² > Σ|D|², E and |E|² are replaced by D.
- Regressors: |Y(k)|² and h(k) = Σ_{q=2..5} |Y(⌊k/q⌋)|², with h(0..3) = 0.
- Regression: in bands with regressor power > 1e-3 of the largest band, update means and covariances with 0.02. Solve the 2×2 system standardised by the diagonal with a 1e-3 ridge. If a coefficient is negative, use the single regressor with the lower cost (ties to the first). Clip to [0, 2], first coefficient ≥ 0.003.
- Residual: res(k) = max(Σ coef · regressor, 0.6 · previous res). Noise: per bin minimum over the current and the previous 100-frame window × 1.5; the noise estimate rises with 0.1 and falls halfway.
- Single-talk boost: r = 1.5 · res + 1e-30. ratio = Σ|E|²/Σ(r + noise) over bins 5–112, smoothed with 0.5, starting at 1e9. If ratio < 1.5, r × 4.
- Gain: g = prio/(1 + prio), prio = 0.9 · prev/r + 0.1 · max(|E|²/r − 1, 0), clipped to [10^(−1.5), 1]; prev = g²|E|².
- Comfort noise: Z(k) = g E(k) + √(max(0, 1 − g²) · noise(k) · 1.5) · (u_2k + j u_2k+1). u comes from xorshift32 (x ^= x << 13; x ^= x >> 17; x ^= x << 5; seed 0x2545F491), 258 values per block in bin order, u = (x >> 8) · 2/2^24 − 1.
- Output: inverse, window, overlap-add.

**Golden vectors** (`agent/tests/data/aec/`, 192 kB and 336 kB; the tests in `agent/src/voice/aec/mod.rs` check both):
- `input.wav`: 2 s stereo i16 (reference, microphone), synthetic: shaped noise with syllable envelope, a 700 Hz tone, 10 ms delay, 16 ms decaying response, cubic distortion and a near-end burst from 1.75 s. `expected.json`: lock at block 144 with lag 160, ERLE 30.2 dB output and 17.6 dB linear in 1.35–1.75 s.
- `step_input.wav`: 3.5 s, the same signal with the echo delay stepping from 10 ms to 7 ms at 1.8 s (spliced) and the near-end burst from 3.3 s. `step_expected.json`: locks at block 144 (lag 164) and block 304 (lag 116), ERLE 25.9 / 41.2 dB output and 17.4 / 17.9 dB linear in 1.35–1.75 s and 3.0–3.3 s.
- `expected.wav`, `step_expected.wav`: output, i16 normalised by `scale_out`; quantisation alone limits the comparison to 74–76 dB SNR.
- Pass: output SNR against the expected ≥ 50 dB, ERLE within 0.2 dB, the same lock blocks and lags. The port reaches 74.1 and 75.0 dB SNR and matches every ERLE to 0.02 dB.

## Agent integration

**Switch.** `echo-cancellation=off|balanced|near|strong` in `/data/wallview/voice`, default `off`, persisted with the other voice settings; an unknown value is `off`. With `off` the capture path is byte for byte the one without the canceller (a test checks it). Each microphone open builds a new canceller from the current setting, so enabling it or changing the preset starts cold (no state kept between opens or presets); the setting is read when the agent starts. There is no Home Assistant entity yet.

**Streams.** The microphone is the PDM card at 16 kHz (`S32_LE`, 4 channels, microphone 2), as without the canceller. The reference is `hw:CARD=Pro,DEV=0` at 48 kHz `S16_LE` stereo, channel 0, through `hw:` so no ALSA plug resamples it; media plays at 48 kHz. The agent decimates it by 3 with a 121-tap Kaiser windowed-sinc filter (cutoff 7600 Hz, β 7). Both streams pass the agent's 100 Hz high-pass and drop the first 250 ms. Both `arecord` processes run with a 32 ms period and a 256 ms buffer (`-F 32000 -B 256000`), and their stderr is watched for `overrun`. The microphone reaches the canceller before the gain stage as f32 (the high-passed sample scaled to the i16 range, unrounded, / 32768), the reference as i16 / 32768, and the agent's gain applies to the canceller output with the same rounding as before.

**Alignment.** A reader thread pushes decimated reference samples into a FIFO shared with the capture thread, which runs the canceller. Until the first reference sample has arrived and the microphone delivers its first sample after its own 250 ms settle, the microphone passes through unchanged. At that moment the reference FIFO is cleared and the next 256 reference samples (16 ms) are skipped, so the reference leads and the echo lag lands at about 17–90 ms, inside the estimator range. Then, whenever both FIFOs hold 128 samples, one block is processed.

**Overrun and drift.** On an `overrun` from either stream, or when a FIFO exceeds 4096 samples (256 ms) beyond the margin, the held block and the queued microphone samples are passed through unprocessed in their order, both streams are realigned as at the start (the first block processed after it, which repeats the held one, is not sent), and a notice is logged with the count. The reader thread keeps the reference FIFO at most 8704 samples (twice 4096 + 256), dropping the oldest, and a drop realigns at the next microphone read, so a stalled microphone cannot grow it without bound. The canceller is not reset: the estimator re-locks to the new lag and the snapshots restore the filter. If the reference stream ends, the held block and the queued microphone samples go out unprocessed, the warning is logged and the microphone goes on without the canceller until it reopens. If the loopback cannot be opened, the microphone opens without the canceller.

**Before the lock.** Until the estimator's first lock the output is the microphone delayed by one block (128 samples), so the latency does not change at the lock; at the lock the output crossfades from the delayed microphone to the canceller output over one block (raised cosine). Each lag change is logged.

## Metrics

- ERLE over time on 250 ms segments in 300–7000 Hz, only where the far end plays and the echo is at least 15 dB above the floor; mean as a power ratio and the 10th percentile, per band.
- Convergence time from the first far-end sound to within 3 dB of the final ERLE, including the delay estimate.
- Residual echo level above the output floor during far-end single talk.
- Never amplify: the largest output-minus-microphone power over 250 ms segments, in total and per band.
- Double talk with an exactly known near-end, white box: the canceller's gains and band selections are applied to the near-end alone and to the echo alone, giving near-end attenuation, near-end distortion (SDR) and segmental SNR in and out. Black box: the output is fitted to the near-end with a 32-tap filter, for comparison with other engines.
- CPU per block on the panel.

## Offline test plan

The bench (Python, numpy/scipy) is kept outside the repository with the recordings, which are private.

1. Single talk: every speech, sweep and two-tone capture from a cold start, the five speech captures concatenated for the steady state.
2. Double talk: a speech echo mixed with near-end speech from another capture at NER −18, −12, −6, 0 and +6 dB, and a sweep echo at −6 and 0 dB.
3. Echo path change: delay jumps of −3 ms and +40 ms spliced into a capture, and a cold start with the echo 150 ms late.
4. Level: inputs at 0, +6 and +18 dB, and the microphone and the reference scaled separately.
5. Regression: silence, near-end only, silent prefix.
6. Baselines: the same signals through AEC3 (`sonora`) and speexdsp.

## Night recording additions

Material for the night test, recorded in its agent pass through the agent's capture path and scored by `aec-replay` ([aec-night-test.md](aec-night-test.md#agent-replay-aec-replay)):
- doorbell-chime-like tones;
- DTMF and ring-like tones;
- a short music-like synthetic clip;
- new synthetic speech-shaped material, not the utterance set of runs 3 and 4;
- `Master` 168 and 200 only;
- an `arecord` restart in the middle of playback, killed by its captured PID;
- a `Master` step during playback;
- silences before, between and after.

Pass criteria, `BALANCED`, per capture after the delay lock:
- no 250 ms segment with output more than 1 dB above the microphone, in total or in any band;
- linear ERLE p10 ≥ 0 dB on tonal material (when the night run plays it; without Jakub's OK for that night it runs with `--no-tonal`);
- speech output ERLE mean ≥ 20 dB and p10 ≥ 12 dB at `Master` 168;
- near-end loss ≤ 3 dB at −18 dB NER and ≤ 1 dB at 0 dB NER (bench double talk on the new material);
- after the `arecord` restart the second loopback stream realigns the streams, and the delay estimator re-locks (reports a lag change) within 1.5 s of the realign, or, if it reports none because the new lag is within its 4-sample dead band of the old one, the output ERLE over 0.5–1.5 s after the realign is at least 12 dB;
- no false lock in silence.

## Open risks

- Two-tone and chime-like sounds with strong intermodulation: the linear filter removes 0–8 dB and the RES does not model intermodulation products, so three captures stay at 0.5–1.8 dB output ERLE (never amplified). In v1 a doorbell chime or a two-tone signal is therefore reduced by only about 0.5–2 dB in the worst cases. A broadband distortion regressor would help them and costs 1–3 dB of near-end in double talk. Turning the switch on by default waits for the night recording.
- Held-out data are a second recording of the same utterances (run 3 is the material of run 4); the night recordings are the first new material, and no bench number counts as a result before them.
- The production front end (48 kHz loopback through the agent's decimator, two `arecord` streams with their own start skew) differs from the bench's scipy-decimated captures; the night recording's agent pass validates it offline with the agent's own code (`aec-replay`), but not the live threads, the agent's CPU load on the panel or a real `overrun`.
- Whether the `Pro` card accepts a 48 kHz capture while playback runs at another rate is not tested on the panel; if it fails, the agent logs it and runs without the canceller.
- The double-talk near-end in the bench is speech replayed by the panel's own speaker. A person speaking at 1 m and 3 m is needed for a real double-talk test and to decide on the second microphone.
- The estimator needs one quiet window to learn its floors; a canceller started in the middle of continuous playback without pauses would not lock until a pause.
- Louder playback (`Master` 220) distorts more; the probe sweeps at 200/220 have linear p10 down to −4.8 dB at 300–500 Hz.
- 300–500 Hz is cancelled by about 11 dB linear against 12–15 dB possible.
