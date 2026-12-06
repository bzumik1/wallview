# Acoustic echo cancellation

Plan for [#165](https://github.com/bzumik1/wallview/issues/165): the panel as the indoor station of a video doorbell, so the microphone must work while the speaker plays and the played sound must be removed from what the microphone sends. Status: offline design and test bench done on local recordings (2026-12-06); no agent code yet.

## Measured facts

From the speaker runs 3 and 4 of [#162](https://github.com/bzumik1/wallview/issues/162) (PDM microphones and codec loopback captured together at 48 kHz, analysed at 16 kHz). Levels are RMS re full scale as in [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164); ERLE is measured in 300–7000 Hz, because below 300 Hz the microphone floor is room rumble and the speaker radiates almost nothing.

- **Reference.** Codec card `Pro` capture channel 0 (inverted (L+R)/2 of the output). Its idle noise is about −84 dBFS in 300–7000 Hz and rises towards high frequencies, so at low playback levels it limits cancellation at 4–7 kHz to about 18 dB.
- **Delay.** The microphone lags the loopback by 4.2–9.5 ms with two `arecord` processes (start skew). A cross-correlation estimator finds it within 2 s of speech. Recordings of separate runs differ by fractions of a 16 kHz sample, so a filter learnt in one run only fits another after alignment at 48 kHz.
- **Impulse response.** A direct peak, then the energy falls by 20 dB within about 2–4 ms and by 30 dB within about 10 ms; the tail stays 30–35 dB down to 64 ms. Microphone 2 (channel 2) hears the speaker 2–4 dB louder than microphone 3.
- **Echo level.** Speech at `Master` 168: loopback −51 dBFS, microphone −62 dBFS, microphone floor −91 dBFS in 300–7000 Hz (echo 29 dB above the floor). Sweep at `Master` 220: loopback −43 dBFS, microphone −47 dBFS.
- **Linear limit.** The best fixed linear filter, fitted to the same file (512 taps), removes 13.4–15.6 dB of speech echo; by band 12–15 dB at 300–500 Hz, 20–21 dB at 0.5–1 kHz, **5.5–8.6 dB at 1–2 kHz**, 10–11 dB at 2–4 kHz, 17–18 dB at 4–7 kHz. The 1–2 kHz band holds the harmonics of the 500–1000 Hz drive, where the speaker distorts by 19–35 % ([speaker-acoustics.md](speaker-acoustics.md)). With a two-tone signal the microphone is dominated by distortion products and a linear filter removes 4–6 dB.
- **Nonlinear models.** A polynomial (Hammerstein) reference would add 2.5–4 dB in an offline fit, but an adaptive version gained nothing. After linear cancellation the residuals of the two microphones are coherent (one predicts the other to 9–10 dB, 14–16 dB at 1–2 kHz), but the filter that does this is close to unity below 1 kHz, so it would also cancel a talker in front of the panel (estimated 7–28 dB below 1 kHz). Not used until a person's speech has been recorded at 1 m.

## Algorithm

Partitioned-block frequency-domain adaptive filter (MDF) followed by a residual echo suppressor (RES), mono, on microphone 2 at 16 kHz.

1. **Delay.** Estimate the bulk delay by cross-correlation of loopback and microphone (300–7000 Hz) during the first seconds of far-end sound, and delay the reference so that the echo arrives 2 ms after it. Re-estimate after an xrun. Capturing both cards in one process would make the delay fixed.
2. **Linear filter.** Speex-style MDF: block 128 samples (8 ms), FFT 256, 6 partitions (48 ms, enough for the 2 ms margin, the tail and a later skew of up to about 30 ms), pre-emphasis 0.9, step control from the leak estimate and the residual-to-error ratio, proportional partition weighting, a foreground and a background filter (the background adapts, the foreground is replaced when the background is better and restored when it diverges), alternating gradient constraint. Step scale 0.5 of the Speex value: the echo path in a wall box does not change, so slower adaptation lowers misadjustment.
3. **RES.** 256-point frames, square-root Hann window, 50 % overlap. The residual echo power per bin is a non-negative combination, fitted per band (16 log-spaced bands) by recursive regression of the error power on the regressors during far-end activity, of the linear echo estimate |Ŷ(k)|² and its harmonics |Ŷ(k/2)|² + |Ŷ(k/3)|² (the nonlinear part), with a release of 0.6 per block. Gain: decision-directed Wiener rule (α 0.9) with overdrive 2, raised ×4 while the error is explained by the residual estimate (far-end single talk), floor −30 dB, comfort noise at the tracked noise floor.

Alternatives evaluated on the same data (Mac, black-box metric, the same mixes):

| engine | licence | single-talk ERLE mean / p10 | near-end level in double talk (NER −6/0/+6 dB) | cost |
|---|---|---|---|---|
| this design | own code | 24.1 / 14.3 dB | −1.5 / −0.9 / −0.6 dB | 1 FFT crate |
| `sonora` 0.3 (pure Rust port of WebRTC AEC3) | BSD-3-Clause | 25.7 / 17.5 dB | −7.5 / −5.0 / −3.9 dB | large, 2× Speex CPU |
| speexdsp MDF via `aec-rs` | BSD (speexdsp), MIT | 11.2 / 5.4 dB (linear only) | −0.2 dB | C, cmake and bindgen at build time |
| speexdsp MDF + preprocessor | as above | 17.8 / 12.1 dB (noise suppression on) | −2.3 / −1.6 / −1.2 dB | as above |

Other crates looked at: `aec3` (MIT or BSD-3, a second AEC3 port), `fdaf-aec` (MIT, plain FDAF, one release), `decibri-aec` (Apache-2.0), `rlx-aec` (GPL-3.0, excluded), `webrtc-audio-processing` (C++ build).

**Decision:** own pure-Rust implementation, ported 1:1 from the reference bench, with `realfft`/`rustfft` (MIT or Apache-2.0) or a fixed 256-point FFT written for it. It keeps the near-end best of all candidates at similar single-talk suppression to AEC3, needs no C or C++ toolchain, and models the speaker distortion explicitly. A "strong" setting (overdrive 4 and a broadband distortion regressor) reaches 26.3 dB with the near-end 1.2–3.3 dB lower in double talk.

## Latency budget

| stage | latency |
|---|---|
| capture chunk (agent, 512 samples) | 32 ms (block of 128 would allow 8 ms) |
| MDF block | 8 ms |
| RES overlap-add | 8 ms |
| total added by the canceller | 16 ms, plus the capture chunk |

## CPU

Per 8 ms block: about 10 real 256-point FFTs (reference, two filter outputs, error, output spectra, two constrained partitions), 2 × 6 × 129 complex multiply-accumulates for the two filters, 6 × 129 for the gradient, and 3 FFTs and per-bin work in the RES: about 65 kFLOP per block, 8 MFLOP/s. On a Cortex-A35 at 1.3 GHz that is about 2 % of one core at an effective 0.3 FLOP per cycle; scaling the measured Speex time on the Mac gives an upper estimate of about 8 %. To be measured on the panel.

## Results (offline, single microphone)

Speech of five captures concatenated (72 s, steady state after 15 s):

| metric | linear | linear + RES |
|---|---|---|
| ERLE mean / p10 | 12.6 / 6.9 dB | 24.1 / 14.6 dB |
| ERLE 300–500 / 500–1k / 1–2k / 2–4k / 4–7k Hz | 4.1 / 16.4 / 7.0 / 10.3 / 14.7 dB | 21.5 / 33.3 / 21.7 / 24.1 / 22.1 dB |
| residual echo above the output floor | 14.0 dB | 3.0 dB |
| convergence (within 3 dB of final, from the first far-end sound) | 2.25 s | |
| speaker tuning R2m against current (per capture, cold start) | +1.5 dB | +2.2 to +3.1 dB |
| double talk, segmental SNR in → out (NER −6 / 0 / +6 dB) | −4.3 / 0.4 / 5.8 → 7.8 / 11.6 / 16.6 dB | → 11.0 / 13.4 / 18.0 dB |
| near-end attenuation in double talk | 0 dB | 1.1 / 0.7 / 0.5 dB |
| echo delay jump of +5.3 ms | back within 3.5 s | |
| echo gain step of +6 dB | back within 0.5 s | |

## Metrics

- ERLE over time on 250 ms segments in 300–7000 Hz, only where the far end plays and the echo is at least 15 dB above the floor; mean as a power ratio and the 10th percentile, per band.
- Convergence time from the first far-end sound to within 3 dB of the final ERLE.
- Residual echo level above the output floor during far-end single talk.
- Double talk with an exactly known near-end: the canceller's gains are applied to the near-end alone and to the echo alone, giving near-end attenuation, near-end distortion (SDR) and segmental SNR in and out. Black-box engines are compared by fitting their output to the near-end with a 32-tap filter.
- CPU per block on the panel.

## Offline test plan

The bench (Python, numpy/scipy) is kept outside the repository with the recordings, which are private. It runs the reference implementation block by block with fixed-size float32-friendly arrays, so the Rust port can be checked sample by sample against it.

1. Single talk: every speech capture from a cold start, and the five concatenated after alignment for the steady state.
2. Double talk: a speech echo mixed with near-end speech from another capture at NER −6, 0 and +6 dB.
3. Echo path change: two captures with different delay spliced, and a +6 dB echo gain step.
4. Speaker tuning: current, R1 and R2m captures.
5. Tonal signals (sweeps, two-tone, chirps): the canceller must not amplify.
6. Baselines: the same signals through AEC3 (`sonora`) and speexdsp.

## Open risks

- Tonal sound (chimes, ring tones): the linear filter removes 0–6 dB and the RES lets chirp onsets through. A doorbell chime has to be recorded and tested.
- The double-talk near-end in the bench is speech replayed by the panel's own speaker. A person speaking at 1 m and 3 m is needed for a real double-talk test and to decide on the second microphone.
- Two `arecord` processes: the delay jumps after an xrun. Either re-estimate it, or capture both cards in one process.
- Louder playback (`Master` 220 and above) distorts more; all speech results are at `Master` 168.
- 300–500 Hz is cancelled by 4 dB against 12–15 dB possible.
