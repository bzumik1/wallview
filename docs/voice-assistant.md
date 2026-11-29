# Voice assistant (Home Assistant Assist)

Study of 2026-11-29: can the panel be a voice satellite of Home Assistant Assist, and how. Short answer: yes. The audio hardware already works on mainline (see [test log, 2026-11-25](test-log.md)), and the agent already speaks the ESPHome native API, which is how Home Assistant talks to its own voice satellites. What is missing is the voice part of the agent and an acoustic check of the microphone.

## Hardware

| Part | What we know | Source |
|---|---|---|
| Codec | RK809 PMIC with the RK817 codec block, I2C0 0x20, audio on I2S1 (2 channels), MCLK from `SCLK_I2S1_OUT` | vendor DTS, [phase 0](phase0-findings.md) |
| Microphone | one analog microphone, differential into MICL (`rockchip,mic-in-differential` in the vendor DTS); no microphone array, no DSP, no hardware echo cancellation | vendor DTS, test log |
| Speaker | small speaker on the codec's class-D output `SPKO` (1 W class), no external amplifier and no amplifier enable GPIO | vendor DTS, test log |
| Kernel | `CONFIG_SND_SOC_ROCKCHIP_I2S`, `CONFIG_SND_SOC_RK817`, `simple-audio-card` "NSPanel Pro" in our DTS; card 0 with `Master`, `Mic Capture Gain`, `Playback Mux` (HP/SPK) | `kernel/`, test log |
| User space | `alsa-utils` in the rootfs, no sound server; `S20wallview-devices` selects SPK and sets `Master` 220 | `buildroot/` |

What the 2026-11-25 test proved and what it did not:

- Capture works: 16 kHz, channel 0 is the microphone, 14 LSB RMS noise in a quiet room after 0.5 s of ADC settling.
- Playback works and sounds clean up to `Master` 240.
- **Not proved:** that the microphone hears the room. The 1 kHz tone showed up in the recording at a suspiciously constant level, so it may have been an internal codec loopback. No speech has been recorded yet. This is the first thing to test (Plan, step 1).

Expectations, as in the [project plan](plan/plan.md) (phase 8): one microphone in a wall box without beamforming. Good in a quiet room up to a few metres, much worse across a room with the TV on. Answers and chimes are fine on the speaker; music is not.

## How Home Assistant talks to a voice satellite

Home Assistant's ESPHome integration turns any device that announces the voice assistant capability into an `assist_satellite` entity (plus selects for the pipeline, the wake word and "Finished speaking detection"; a mute switch is an entity the device itself offers). The device side is a handful of messages of the ESPHome native API, all already in `agent/proto/api.proto`:

| Message | Direction | Purpose |
|---|---|---|
| `DeviceInfoResponse.voice_assistant_feature_flags` / `DeviceCapabilitiesResponse.voice_assistant` | panel → HA | bitmask: voice assistant, speaker, API audio, timers, announce, start conversation |
| `SubscribeVoiceAssistantRequest` (89) | HA → panel | HA is ready to run pipelines; flag `API_AUDIO` means audio goes over the same API connection (no UDP) |
| `VoiceAssistantRequest` (90) | panel → HA | start a run; `USE_WAKE_WORD` flag starts at the wake word stage in HA, otherwise at speech-to-text (wake word detected on the panel) |
| `VoiceAssistantAudio` (106) | both | 16 kHz, 16-bit, mono PCM from the panel; TTS audio back to the panel when the speaker feature is set |
| `VoiceAssistantEventResponse` (92) | HA → panel | run start/end, VAD start/end, STT/intent/TTS start/end (TTS end carries a URL) |
| `VoiceAssistantTimerEventResponse` (115) | HA → panel | timers started, updated, finished: shown on the display, chime when done |
| `VoiceAssistantAnnounceRequest` / `Finished` (119/120) | HA → panel | `assist_satellite.announce` and `start_conversation` |
| `VoiceAssistantConfigurationRequest` / `Response` / `SetConfiguration` (121–123) | both | which wake words the panel offers and which are active |

Speech-to-text, intents and text-to-speech run in Home Assistant (locally with Whisper or Speech-to-Phrase and Piper, or Home Assistant Cloud). The panel only captures, optionally detects the wake word, and plays the answer. Czech pipelines exist; how well the chosen STT handles Czech is a Home Assistant question, not a panel one.

## Options compared

| | A: voice in `wallview-agent` (Rust) | B: [linux-voice-assistant](https://github.com/OHF-Voice/linux-voice-assistant) next to the kiosk | C: microphone in the browser (HA frontend Assist dialog) |
|---|---|---|---|
| HA device | the existing panel device gains an Assist satellite | a **second** ESPHome device (own API server on its own port) | none; only the dashboard's Assist button |
| Wake word | in HA first, on the panel later | on the panel (microWakeWord / openWakeWord) | none, button only |
| Rootfs | a few hundred KB of Rust; later TFLite for the wake word | Python 3.11+, numpy, soundcard, pymicro-wakeword, pyopen-wakeword: tens of MB in a 256 MiB slot that is at 171 MiB | WebRTC/getUserMedia in WPE (GStreamer), HTTPS to HA required |
| CPU next to WebKit | low, one process we already run | Python interpreter plus audio loop beside a WebProcess that already uses 91 % of a core while scrolling | in the WebProcess itself |
| Fits the project rules | yes: one ESPHome-style device, everything from HA | breaks "the panel stays a single ESPHome device" | needs page changes or HA HTTPS; no hands-free use |

**Recommendation: A.** The agent already has the API server, encryption, mDNS and entity handling, so the voice satellite is one more module (`agent/src/voice/`), not a new stack. linux-voice-assistant remains the reference implementation of the same protocol: we follow its message flow and feature flags, and it can be run once by hand from `/tmp` on the panel to compare (it would appear as a second device for that test only).

## Design of option A

- **Audio I/O:** ALSA directly from the agent (`hw:0`), 16 kHz, 16-bit; capture stereo and keep channel 0 (the codec delivers two channels; check whether MICL lands on 0 or 1 in the acoustic test). No PulseAudio or PipeWire: the agent is the only audio user. If the kiosk ever plays sound, an ALSA `dmix`/`dsnoop` configuration goes into `/etc/asound.conf`.
- **Pipeline:** feature flags voice assistant + speaker + API audio (+ timers + announce in step 3). Audio goes over the existing encrypted API connection, so no extra ports.
- **Half duplex first:** while TTS plays, capture is ignored. Without echo cancellation the speaker would trigger the wake word and VAD. Barge-in needs AEC (step 4).
- **Playback:** TTS audio arrives as PCM over the API (speaker feature); announcements arrive as a media URL, which HA can serve as WAV or FLAC when the device declares those formats (`MediaPlayerSupportedFormat`), so the panel needs no MP3 decoder.
- **Display:** on a wake word or a run start the agent wakes the backlight (same path as the Display light) and the dashboard can show the satellite's state (`listening`, `processing`, `responding`) from the `assist_satellite` entity, without injecting anything into the page.
- **Mute:** a "Microphone" switch in HA stops capture entirely; the capture device is closed, not just ignored.
- **Privacy:** audio leaves the panel only to the paired Home Assistant over the encrypted API, and only during a run or, in step 2, while the wake word runs in HA.

## Plan

1. **Acoustic microphone check (panel, under the lock, Jakub speaks):** record 10 s with `arecord -D hw:0 -r 16000 -c 2 -f S16_LE` while speaking at 1 m and 3 m and in silence; compute RMS and SNR per channel; sweep `Mic Capture Gain`. Then a tone with `Playback Mux` = HP (speaker off) to tell the internal loopback from the acoustic path. Nothing is installed; way back: `S20wallview-devices` restores the mixer. Result goes into the test log.
2. **Push-to-talk and wake word in HA:** agent module with the messages above, feature flags voice assistant + speaker + API audio. Wake word stage in Home Assistant (openWakeWord add-on), so the panel streams 32 KB/s to HA while idle; good enough to judge recognition quality. A "Start listening" button entity for tests without a wake word.
3. **Timers, announcements, display feedback:** timer events with a chime and backlight on, `announce` / `start_conversation`, WAV/FLAC playback from a URL.
4. **Wake word on the panel:** microWakeWord models (streaming TFLite, the ones HA's voice devices use, e.g. "Okay Nabu", "Hey Jarvis") through TensorFlow Lite (Buildroot `tensorflow-lite`) linked into the agent, offered through `VoiceAssistantConfigurationResponse`; measure its CPU next to the dashboard. Then no audio leaves the panel until the wake word.
5. **Echo cancellation and noise suppression:** `webrtc-audio-processing` (in Buildroot) with the agent's own playback as the far-end reference, for barge-in and wake word during playback; tune gain and noise suppression with the `VoiceAssistantAudioSettings` HA sends.

Steps 2–5 touch only the agent and the rootfs (no kernel, firmware or boot change), so a bad build is undone by reinstalling the previous slot image.

## Open questions

- Does the microphone hear the room at all, and how far (step 1)?
- Which channel carries MICL, and what `Mic Capture Gain` is right for 1–3 m?
- Is the speaker loud enough for answers across a room at `Master` ≤ 240 without distortion?
- CPU cost of streaming plus (later) the wake word while the dashboard scrolls: measured in step 2 and 4 against [performance](performance.md).
