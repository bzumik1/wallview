# Voice assistant (Home Assistant Assist)

Study of 2026-11-29: can the panel be a voice satellite of Home Assistant Assist, and how. Short answer: yes. The audio hardware already works on mainline (see [test log, 2026-11-25](test-log.md)), and the agent already speaks the ESPHome native API, which is how Home Assistant talks to its own voice satellites. The voice part of the agent is implemented (below); what is still missing is a test on the panel, starting with an acoustic check of the microphone.

## Hardware

| Part | What we know | Source |
|---|---|---|
| Codec | RK809 PMIC with the RK817 codec block, I2C0 0x20, audio on I2S1 (2 channels), MCLK from `SCLK_I2S1_OUT` | vendor DTS, [phase 0](phase0-findings.md) |
| Microphone | two PDM MEMS microphones about 2 cm apart on the PX30 PDM controller, channels 2 and 3 of the PDM card; not on the codec, whose ADC (MICL, differential) carries an electrical copy of the speaker signal, the echo reference the vendor calls `adc-for-loopback`. No DSP, no hardware echo cancellation ([measured facts](#measured-facts-pdm-card-164)) | vendor DTS, [#164](https://github.com/bzumik1/wallview/issues/164) |
| Speaker | small speaker on the codec's class-D output `SPKO` (1 W class), no external amplifier and no amplifier enable GPIO | vendor DTS, test log |
| Kernel | `CONFIG_SND_SOC_ROCKCHIP_I2S`, `CONFIG_SND_SOC_RK817`, `simple-audio-card` "NSPanel Pro" (ALSA id `Pro`) in our DTS with `Master`, `Mic Capture Gain`, `Mic Boost` (kernel patch `0010`), `Playback Mux` (HP/SPK). Since #164 also `CONFIG_SND_SOC_ROCKCHIP_PDM` and card "NSPanel Pro PDM" (ALSA id `PDM`, 8 channels, lanes sdi1-3) | `kernel/`, test log |
| User space | `alsa-utils` in the rootfs, no sound server; `S20wallview-devices` selects SPK, sets `Master` 220 and `Mic Boost` 0 | `buildroot/` |

What the 2026-11-25 test proved and what it did not:

- Capture works: 16 kHz, 14 LSB RMS noise in a quiet room after 0.5 s of ADC settling. Channel 0 was taken for the microphone; #164 showed that it is not (below).
- Playback works and sounds clean up to `Master` 240.
- **Not proved:** that the microphone hears the room. The 1 kHz tone showed up in the recording at a suspiciously constant level, so it may have been an internal codec loopback. No speech has been recorded yet. This is the first thing to test (Plan, step 1).

What #164 found (2026-12-06, dev40): on the NSPanel Pro card, channel 0 follows the speaker signal electrically (inverted (L+R)/2, flat within 0.5 dB from 120 Hz to 2 kHz, high-pass near 45 Hz, no acoustic delay), and channel 1 hears a tone from the panel's own speaker 73 dB below channel 0, which no microphone in the same front plate would. Neither channel of that card is a microphone. The vendor DT runs I2S1 for playback only and captures over the PDM controller, with the codec ADC as the loopback. The microphones are therefore expected on the PDM card, and a capture there found them (below).

### Measured facts: PDM card (#164)

Measured on the panel (dev43, 2026-12-06) with `arecord -D hw:CARD=PDM,DEV=0 -c 8 -f S32_LE` (24-bit data in 32-bit samples) and sweeps from the speaker:

- The microphones are channels 2 and 3, two separate MEMS microphones about 2 cm apart. Channels 0, 1 and 4–7 are zero. Channel 2 is 3–5 dB more sensitive below 1 kHz, so it is the one to use for a single microphone.
- Every stream starts with near-full-scale garbage, about 45–90 ms at 48 kHz and up to 0.36 s raw at 16 kHz (with a DC ramp); after the agent's 100 Hz high-pass it is gone by 180 ms, so the agent drops the first 0.25 s.
- The controller's high-pass is on (DC about −110 dBFS). The room adds rumble at 40–160 Hz and there is a hump near 19.6 kHz, so high-pass at 100–120 Hz and low-pass at about 7 kHz (8 kHz is the Nyquist frequency of a 16 kHz stream). The agent does not resample: it captures at 16 kHz and the PDM controller decimates. The controller's decimation filter is enough: the hump (broad, 17–24 kHz, about −63 dBFS integrated) does not fold into the 16 kHz stream (2–5 kHz bands match the 48 kHz recording within 0.5 dB), and a 12 kHz tone that reaches the microphone at −70 dBFS leaves no alias at 4 kHz above the −115 dBFS floor (rejection more than 45 dB, limited by the quiet test tone). No low-pass in the agent.
- Levels are low: a −20 dBFS sweep at `Master` 220 (the default) peaks at −27 dBFS, the noise floor is about −92 dBFS (300 Hz–4 kHz), speech at 1 m is estimated at −60 to −55 dBFS RMS. There is no hardware gain; about +20 dB of software gain belongs after echo cancellation (or an AGC).
- Codec card `Pro`, capture channel 0 is an electrical loopback of the speaker output, flat within ±1.7 dB from 125 Hz to 4 kHz: the echo reference. Channel 1 is empty. There is no microphone on the codec.
- The microphones lag the loopback by 9–11 ms, depending on how far apart the two streams start. The clock drift between the two cards is not measured yet.
- `amixer sset Master N` without `playback` also moves the codec capture volume (the loopback); always use `amixer sset Master playback N`.

The loopback clipped at loud playback (±7196 counts, 16 bit) because mainline `rk817_codec` forced the left microphone boost to maximum whenever capture ran (`AMIC_CFG0` = 0x8c). The vendor BSP, with `adc-for-loopback`, sets no boost, PGA 0 dB and ADC volume 0 dB. Kernel patch `0010` turns the boost into the mixer control `Mic Boost` (0–3, left and right; dB per step unknown) and keeps maximum as the default for other boards; on a normal boot `S20wallview-devices` sets it to 0 (the initramfs `configure_devices` does so only when `switch_root` did not happen), so `AMIC_CFG0` should read 0x80 during capture (not yet checked on the panel). A codec re-probe (card unbind and bind) runs the driver's init again and sets the boost back to 3 until the next boot, like `Master` and `Playback Mux` ([upstream register](upstream.md)).

Expectations, as in the [project plan](plan/plan.md) (phase 8): two microphones in a wall box without beamforming. Good in a quiet room up to a few metres, much worse across a room with the TV on. Answers and chimes are fine on the speaker; music is not.

## How Home Assistant talks to a voice satellite

Home Assistant's ESPHome integration turns any device that announces the voice assistant capability into an `assist_satellite` entity (plus selects for the pipeline, the on-device wake word and "Finished speaking detection"). The device side is a handful of messages of the ESPHome native API, all already in `agent/proto/api.proto`:

| Message | Direction | Purpose |
|---|---|---|
| `DeviceInfoResponse.voice_assistant_feature_flags` / `DeviceCapabilitiesResponse.voice_assistant` | panel → HA | bitmask: voice assistant, speaker, API audio, timers, announce, start conversation |
| `SubscribeVoiceAssistantRequest` (89) | HA → panel | HA is ready to run pipelines; flag `API_AUDIO` means audio goes over the same API connection (no UDP) |
| `VoiceAssistantRequest` (90) | panel → HA | start a run; `USE_WAKE_WORD` flag starts at the wake word stage in HA, otherwise at speech-to-text (wake word detected on the panel) |
| `VoiceAssistantAudio` (106) | both | 16 kHz, 16-bit, mono PCM from the panel; TTS audio back to the panel when the speaker feature is set |
| `VoiceAssistantEventResponse` (92) | HA → panel | run start/end, VAD start/end, STT/intent/TTS start/end (TTS end carries a URL) |
| `VoiceAssistantTimerEventResponse` (115) | HA → panel | timers started, updated, finished (the panel rings when one finishes) |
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

## Implementation (agent 0.5.0)

Option A is implemented in `agent/src/voice/` (steps 2 and the timer part of step 3 of the plan below). It has been tested against a simulated Home Assistant (`tools/voice/`), not yet on the panel.

### In Home Assistant

The panel always announces the voice assistant, so Home Assistant always creates the satellite; the **Voice assistant** select decides whether it listens.

| Entity | Type | What it does |
|---|---|---|
| Voice assistant | select, config | `/data/wallview/voice`: **Off** (default), **Wake word in Home Assistant**, **Button only** |
| Listen | button | starts a run at speech-to-text without a wake word, also in wake word mode; ignored (and logged) while Off, while a run is already starting, hearing a command or waiting for Home Assistant, and while an answer is expected or playing; a press while Home Assistant has not subscribed (Voice status "Not used by Home Assistant") is dropped |
| Wake sound | switch, config | a short rising two-tone cue when the panel starts listening (default on) |
| Speaker tuning | switch, config | high-pass, presence and limiter for everything the panel plays ([media-player.md](media-player.md#speaker-tuning), default on) |
| Speaker volume | number, % | set through `amixer` on codec `Master` (0.375 dB steps, 255 = 0 dB) on the vendor Android's speaker music curve (`audio_policy_volumes_drc.xml`, `speaker_drc_enabled`): relative to 100 %: 1 % −46.5 dB, 33 % −26.5 dB, 86 % −7 dB, linear in dB between, with 100 % at `Master` 240 (−5.6 dB, the loudest level the 2026-11-25 test heard clean); the vendor's fixed DAC level is −3 dB (`spk-volume = <0x08>`, `Master` 247), not used until full-scale music has been tested there; 0 % is `Master` 0. Until #157 it was linear in `Master` 0–240, which put 26 % at −72 dB. Default 85 % (`Master` 220, the level `S20wallview-devices` sets at boot), applied at agent start and on change; also the volume of the Speaker media player ([media-player.md](media-player.md)); no entity category, so it shows on generated dashboards |
| Microphone gain | number, dB, config | digital gain 0–30 dB on the microphone signal (default +12; the PDM levels suggest about +20 dB after echo cancellation, see [measured facts](#measured-facts-pdm-card-164)) |
| Voice status | text sensor, diagnostic | what the panel is doing in the words a user needs: Off, Listening for the wake word, Waiting for the Listen button, In conversation, Wake word not working in Home Assistant (two wake word starts in a row that Home Assistant did not answer, or two failed wake word runs in a row, as when the openWakeWord add-on stops; cleared by a detected wake word, 30 s of streaming or a mode change), Microphone unavailable (until the microphone opens again or the mode changes; in Button only the next Listen press tries again), Not used by Home Assistant (no Assist subscription) |
| Assist satellite; Assistant, Assistant 2; Finished speaking detection; Wake word, Wake word 2 | created by the ESPHome integration | only **Assistant** matters: it picks the pipeline, and with it the wake word engine. Assistant 2 is used only when the device reports which of two on-device wake words it heard, which this panel never does. The two Wake word selects are for wake words on the device and show "Unavailable", which is expected. **Do not disable them**: Home Assistant 2026.2 looks for them at the start of every run and loops forever on a disabled one (`esphome/assist_satellite.py`, `handle_pipeline_start`), which hangs Home Assistant at the next wake word run or Listen press |

- **Off** closes the microphone and starts no run; the satellite stays in Home Assistant and stays idle. Changing the mode needs no reconnect, and the entities are always the same, so names, areas and automations survive.
- Home Assistant creates the pipeline selects when it first sets up the device's select platform. A panel added before agent 0.5.0 announced no voice assistant then, so after the update reload it once: Settings › Devices & services › ESPHome › ⋮ on the panel's entry › Reload (or restart Home Assistant). Until then the satellite uses the preferred pipeline.
- **Wake word in Home Assistant**, step by step:
  1. Install a wake word engine: the openWakeWord add-on (or another Wyoming wake word service) and its Wyoming integration.
  2. Set up an Assist pipeline with speech-to-text and text-to-speech (Settings › Voice assistants).
  3. Optionally choose the wake word in the pipeline's "Streaming wake word engine" section (shown with Advanced mode on in the user profile). Without a choice Home Assistant uses the first wake word engine it finds and its default word.
  4. On the panel's device page pick that pipeline in **Assistant**, and set **Voice assistant** to Wake word in Home Assistant.
  5. Say the wake word: the display turns on, the wake sound plays and the satellite shows "listening".

  If nothing answers (no wake word engine, no speech-to-text, a deleted pipeline), Home Assistant starts no run and tells the device nothing; the panel notices that no `RUN_START` came within 5 s, stops and retries after 2, 4, 8 … s up to 5 minutes, and **Voice status** says "Wake word not working in Home Assistant". The backoff starts again from the beginning when the mode changes or a wake word stream has run for 30 s; Listen runs that time out do not count. This also happens at every Home Assistant restart until the wake word engine is up, and while the "set up a voice assistant" wizard waits for a wake word on another device. The **Listen** button still works if speech-to-text is set up. In this mode openWakeWord in Home Assistant listens to the panel continuously.
- **Button only** keeps the microphone closed except during a run. The button can be put on a dashboard or pressed from an automation (`button.press`).
- Timers set by voice ("set a timer for 5 minutes") ring on the panel when they finish: the display turns on and a chime plays three times (about 3 s; it stops by itself and has no stop control). They ring in every mode, Off included, since the timer was set earlier. The chime replaces a wake sound or error tone that is playing, and a Listen press stops a ringing chime with the wake sound; the wake word is not heard while the panel plays a sound, since the microphone then sends silence. A timer that finishes during an answer turns the display on at once and rings after the answer; a chime that is ringing when an answer starts stops and rings again in full after it. If the answer asked a follow-up question, its wake sound waits until that chime has ended. Running timers are not shown on the display.
- When a command fails (nothing recognised, a speech-to-text or text-to-speech error, a Listen run Home Assistant never starts or whose result never comes, a microphone that cannot open), a short falling error tone plays (unless another sound is playing), so a command does not end in silence. Errors while waiting for the wake word stay silent.

### Feature flags and message flow

The panel announces `VOICE_ASSISTANT | SPEAKER | API_AUDIO | TIMERS` (15) in `DeviceInfoResponse.voice_assistant_feature_flags` (API 1.10, as the agent reports; from 1.15 Home Assistant would read `DeviceCapabilitiesResponse`). One run:

1. The panel sends `VoiceAssistantRequest` with `start` and, in wake word mode, `USE_WAKE_WORD`; Home Assistant answers `VoiceAssistantResponse` (port 0: audio over the API). An error answer or no `RUN_START` within 5 s of the request counts as a failed start: the panel sends `VoiceAssistantRequest` without `start` and backs off. `RUN_START` alone starts the stream. The answer usually comes first, but `RUN_START` may come before it, because Home Assistant starts the pipeline task eagerly and sends the answer from its done callback, and an `ERROR` and `RUN_END` of a run that fails at once can follow it before the answer.
2. Until this run's `RUN_START`, the panel ignores every other event. That drops the `RUN_END` of a run it just aborted (Home Assistant cancels it, and a cancelled run still ends with `RUN_END`), which would otherwise end the new run, for example when Listen interrupts a wake word run.
3. The panel streams `VoiceAssistantAudio`: 512 samples (32 ms, 1024 bytes) of 16 kHz 16-bit mono per message over the existing encrypted connection, 32 KB/s.
4. `WAKE_WORD_END`, and the start of a Listen run, turn the display on and play the wake sound; while the panel plays anything, the samples it sends are zeros, so the cue and chimes do not reach speech recognition. `STT_VAD_END` or `STT_END` (or 30 s of speech) stops the stream with an audio message with `end` set. Speech end detection runs in Home Assistant.
5. The answer comes as `TTS_STREAM_START`, raw PCM in `VoiceAssistantAudio` (Home Assistant asks the TTS engine for 16 kHz mono WAV because of the speaker flag and paces it at 0.9 × real time) and `TTS_STREAM_END`; the panel plays it through `aplay`. Home Assistant sends `TTS_STREAM_START` before `TTS_END` and `RUN_END`, then waits for the whole synthesis before the first audio, which can take several seconds with a language model; the panel starts no run meanwhile. If a `TTS_END` with a URL comes without a stream, the panel waits up to 5 s for one. An answer with no audio for 60 s (synthesis included) is ended, and a playback that has not finished 5 s after its queued audio should have ended (counted from when each chunk arrived) is killed.
6. After the answer has played, at `RUN_END` of a run without one, or when an expected answer never streamed within those 5 s, the panel sends `VoiceAssistantAnnounceFinished`, which puts the satellite back to idle if it is still "responding". The next wake word run starts 200 ms later. If `INTENT_END` said `continue_conversation`, the next run starts at speech-to-text instead, in both modes (Home Assistant keeps the conversation itself; the `conversation_id` the panel sends back is not used by Home Assistant 2026.2).
7. A run that gets no event from Home Assistant for 120 s after the stream ended is aborted with the error tone (the wait restarts at each event Home Assistant sends: speech-to-text end, intent start, intent end and so on; a language model gets 120 s from the intent start to its answer, since Home Assistant forwards at most one of its progress events to an ESPHome device); it does not count toward the wake word backoff. While the panel streams for the wake word, `no_wake_word` means Home Assistant's wake word engine stopped (Wyoming reports a lost or refused connection as no detection), so it counts as a failed run and backs off like a run that never starts; every other wake word error counts too, except `duplicate_wake_up_detected` and `wake_word_detection_aborted` (Home Assistant aborts running wake word streams when a pipeline is saved; the panel just starts again). A wake word run still starting when the mode changes is stopped at once.

`VoiceAssistantConfigurationRequest` is answered with no wake words (they run in Home Assistant), and a `VoiceAssistantAnnounceRequest` (the announce feature is not announced, so Home Assistant does not send one) is answered at once with `success: false`. `aioesphomeapi` sends `SubscribeVoiceAssistantRequest.flags` = 4 for API audio, while `api.proto` defines `VOICE_ASSISTANT_SUBSCRIBE_API_AUDIO` = 1; the agent therefore ignores the flags and always uses API audio, which is what Home Assistant chooses for a device with the `API_AUDIO` feature.

### Audio on the panel

- Capture: `arecord -D hw:CARD=PDM,DEV=0` (`hw`, not `plughw`: if the controller refuses the format, the capture fails loudly instead of the ALSA plug layer resampling without an anti-alias filter), 16 kHz, 4 channels (they read lanes 0–1; the microphones are lane 1, channels 2 and 3; 4 instead of 8 halves the pipe traffic), `S32_LE`, channel 2 kept (the more sensitive microphone, #164). The first 0.25 s after opening are dropped (the PDM start-up garbage: after the high-pass it lasted at most 180 ms in the 2026-12-06 runs), a second-order Butterworth high-pass at 100 Hz (the same biquad code as the speaker tuning, state kept across reads) removes room rumble, then the gain is applied and the sample is rounded to 16 bits with clipping. There is no low-pass in the agent: it captures at 16 kHz and the PDM controller's decimation filter is the low-pass, measured sufficient in #164. The codec loopback is not captured yet; it is the reference for echo cancellation (Plan, step 5).
- In wake word mode the microphone stays open, so a run starts without settling; in button mode it is opened per run, and the wake sound waits until the 0.25 s of settling are over, so speech that starts at the cue is not lost. If `arecord` cannot open or exits by itself, the panel logs it, **Voice status** says "Microphone unavailable", a Listen run ends at once with the error tone instead of sending Home Assistant silence; in wake word mode the panel tries again after 5 s, in Button only at the next press; closing it on purpose does not count. The microphone queue holds 64 chunks (2 s); when the connection stalls, newer chunks are dropped instead of piling up, and every API write gives up after 10 s.
- Playback: `aplay -D plughw:CARD=Pro,DEV=0`, 16 kHz mono; a playback that is replaced or interrupted is killed, not drained. Voice sounds have priority over the Speaker media player: music pauses during a voice command and while a sound plays ([media-player.md](media-player.md#states-and-voice)).
- Threads: the API connection hands voice messages to one voice thread; the capture and playback threads report back without ever blocking on its queue once it closes them, so closing never waits on a full queue. If the voice thread cannot write to Home Assistant, it closes the connection, so Home Assistant reconnects instead of keeping a satellite that hears nothing. The settings file is written to a temporary file, synced, renamed and the directory synced.
- The default gain is +12 dB: at unity the microphone noise (about −92 dBFS) is below one 16-bit step, and +20 dB would clip the speaker's own echo (peaks −27 dBFS at `Master` 220, about +0.5 dBFS at `Master` 240) before echo cancellation exists. The agent writes every setting into `/data/wallview/voice` on any change, so panels that saved a setting before #167 hold `gain=0`, the old default. Since then the file starts with `version=2`; a file without it that holds `gain=0` loads as +12 dB, and the next save writes `version=2`. Any other saved gain is kept, and 0 dB chosen after the change stays 0, unless an older agent (after a rollback) saves the file again, which drops the `version` line.
- The agent is the only audio user, so no sound server and no `asound.conf`. `alsa-utils` (`aplay`, `arecord`, `amixer`) is already in the rootfs.
- `VoiceAssistantAudioSettings` is sent with no noise suppression, no auto gain and multiplier 1. Home Assistant 2026.2 does not use these values; its pipeline applies its own audio processing.
- Privacy: audio goes only to the paired Home Assistant over the encrypted API; in wake word mode it goes there continuously while the mode is on, which ends with step 4 of the plan.

### Testing without a panel

`tools/voice/run-simulation.sh [agent binary]` starts the agent on a Linux machine with fake `arecord` (4 channels of `S32_LE`, a 440 Hz tone with a DC offset on channel 2) and `aplay` (writes to a file) and runs `simulate-home-assistant.py`, an `aioesphomeapi` client that plays Home Assistant's side: feature flags and entities, the volume at start, Voice status, a wake word run with the wake sound and VAD end, an answer in Home Assistant's order (`TTS_STREAM_START`, `TTS_END`, `RUN_END`) whose audio comes 7 s later and plays completely, the next run only after playback, the answer-finished message, Listen interrupting a wake word run followed by the aborted run's late `RUN_END`, an error with the error tone and the finished message, a run Home Assistant never starts (stop after 5 s, retry), a wake word engine that stops at once (backoff and Voice status), a finished timer with silence sent meanwhile, the configuration request, the settings, Off (run stopped, microphone closed, connection and satellite kept, Listen ignored), Button only (microphone closed while idle, the wake sound after settling, the microphone closed after speech and opened again at once for the next press) and a disconnect. It writes `/data/wallview/voice`, so run it as root in a VM or container. Last run (2026-11-30): all checks passed with `aioesphomeapi` 43.14.0, the version Home Assistant 2026.2.3 pins, and with 46.31.

## Plan

1. **Microphone check (#164), done:** the microphones are PDM channels 2 and 3 ([measured facts](#measured-facts-pdm-card-164)). How it was found: with the PDM card, capture `arecord -D hw:CARD=PDM,DEV=0 -c 8 -r 16000 -f S32_LE` in silence and while the panel plays a quiet sweep, then with `Playback Mux` = HP (speaker off); a channel that follows the sweep only with the speaker on is a microphone. Use 8 channels: channels 0/1 come from PDM lane 0, which our DT leaves unmuxed (the vendor muxes it to GPIO2_C5 and sends the codec ADC over it with `pdmdata-out-enable`; here that pin stays the I2S data input that carries the loopback), so a capture of 2 channels or fewer reads only that lane. Speech at 1 m and 3 m stays for a person. Result goes into the test log.
2. **Done (not yet on the panel):** voice in the agent, wake word in Home Assistant, Listen button, Voice assistant select, wake sound, speaker volume.
3. **Timers: done. Announcements:** `announce` / `start_conversation` need playback of a media URL; Home Assistant converts to WAV or FLAC when the device has a media player that declares those formats, so this comes with a media player entity.
4. **Wake word on the panel:** microWakeWord models (streaming TFLite, the ones HA's voice devices use, e.g. "Okay Nabu", "Hey Jarvis") through TensorFlow Lite (Buildroot `tensorflow-lite`) linked into the agent, offered through `VoiceAssistantConfigurationResponse`; measure its CPU next to the dashboard. Then no audio leaves the panel until the wake word.
5. **Echo cancellation and noise suppression:** `webrtc-audio-processing` (in Buildroot) with the agent's own playback as the far-end reference, for barge-in and wake word during playback.

Steps 2–5 touch only the agent and the rootfs (no kernel, firmware or boot change), so a bad build is undone by reinstalling the previous slot image, and switching Voice assistant to Off closes the microphone and starts no run.

## Open questions

- How far does the microphone hear speech, and what gain is right for 1–3 m (step 1)?
- How far do the PDM and codec clocks drift apart (matters for echo cancellation with the loopback as reference)?
- Is the speaker loud enough for answers across a room at `Master` ≤ 240 without distortion?
- CPU cost of streaming plus (later) the wake word while the dashboard scrolls: measured in step 2 and 4 against [performance](performance.md).
