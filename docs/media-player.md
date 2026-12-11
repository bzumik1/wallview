# Media player (the panel as a speaker)

The agent announces one ESPHome media player, **Speaker**, on the panel's device (#41). Home Assistant can play a URL on it (`media_player.play_media`, the media browser, `tts.speak`, automations), pause, resume, stop, set the volume and mute. Code: `agent/src/media/`; the entity in `agent/src/esphome/entities.rs`.

## What to expect

- The speaker is a small 1 W class speaker on the codec's class-D output with no amplifier ([voice-assistant.md](voice-assistant.md#hardware)). It is fine for a doorbell, announcements and background radio, not for music listening: no bass, distortion near the top of the volume range.
- One stream at a time, no queue on the panel: whoever plays (Home Assistant, Music Assistant) keeps the queue and sends the next URL when the player reports idle.
- No synchronised multi-room (Music Assistant groups need Sendspin or AirPlay on the device).
- AirPlay is not on the panel. Music Assistant's AirPlay Receiver plugin receives AirPlay in Home Assistant and plays it on this player ([below](#airplay-through-music-assistant)). The AirCast add-on bridges only Google Cast devices and does not show this player.

## AirPlay through Music Assistant

Tested 2026-12-05 with the Music Assistant add-on 2.10.15, Home Assistant 2026.11.3 and a phone as the AirPlay sender: it played on the panel.

1. Install the Music Assistant add-on and its Home Assistant integration.
2. Add the player provider **Home Assistant MediaPlayers**, then open its settings and select the panel's Speaker. The provider starts with no player selected.
3. Add the plugin **AirPlay Receiver** and select the Speaker under **Connected players**. The phone then lists it as `<player name> | Music Assistant`.

- A first start adds player providers on its own (AirPlay, Google Cast, DLNA, Sendspin, Sonos), which find TVs and other speakers, and the integration creates Home Assistant entities for them. Remove the providers that are not wanted.
- The sender's volume sets the panel's **Speaker volume**, which voice answers and timer chimes share, and it stays there after AirPlay ends.
- Music Assistant sends its own stream to an ESPHome player (it sets `bypass_proxy`, so Home Assistant's ffmpeg proxy below is not used) and offers the sample rates of all listed formats. While the announcement format was 16 kHz, the stream reached the panel as 16 kHz stereo, which cuts everything above 8 kHz and sounds muffled ([#157](https://github.com/bzumik1/wallview/issues/157)); both formats are now 48 kHz. The stream stays stereo; how the codec puts two channels on the mono speaker (mix or one channel) is not measured acoustically; the codec's loopback carries the (L+R)/2 mix (see [Speaker tuning](#speaker-tuning)).
- Music Assistant documents a delay of about 5 seconds and calls the plugin early-stage; the delay was not measured.

## In Home Assistant

| Entity | What it does |
|---|---|
| Speaker | media player; states `idle`, `playing`, `paused`; volume and mute |
| Speaker tuning | switch, config; the [speaker tuning](#speaker-tuning) for everything the panel plays (default on) |

- **Volume** is the **Speaker volume** number: one value for music, voice answers and timer chimes, stored in `/data/wallview/voice` and applied to the codec `Master` on the vendor Android's speaker volume curve ([voice-assistant.md](voice-assistant.md#in-home-assistant)). Setting either moves both. Volume up and down (`VOLUME_UP`, `VOLUME_DOWN`, which Home Assistant 2026.11 sends for this entity) step by 5 %.
- **Mute** silences only the media stream (the panel writes zeros), not voice answers or timer chimes, so a muted player cannot hide a timer. It is not stored; the agent starts unmuted.
- Supported features (`feature_flags`): pause, play, stop, play media, browse media, volume set, volume step, mute, announce. `supports_pause` is also set for older Home Assistant versions.

## Speaker tuning

The agent processes every sound before `aplay` (music, announcements, voice answers, chimes; `agent/src/media/tuning.rs`, [#162](https://github.com/bzumik1/wallview/issues/162)), because the small speaker reproduces little below about 500 Hz and the source's bass only moves the cone, adds distortion and eats headroom:

1. Mix to mono (the speaker is mono), the same signal on every channel of the stream.
2. High-pass 400 Hz, 4th-order Butterworth (24 dB per octave): 150 Hz −34 dB, 100 Hz −48 dB. No harmonic (virtual) bass.
3. Peak −2 dB at 700 Hz, Q 1.0.
4. +6.3 dB, then a peak limiter: ceiling −1 dBFS, 5 ms lookahead (the sound is delayed by 5 ms; at the natural end of a stream the last 5 ms are played out, while pause, stop and voice drop them as they drop `aplay`'s buffer), instant attack spread over the lookahead, 100 ms release; the output never exceeds the ceiling.

Coefficients are computed per stream for its sample rate (RBJ biquads, f64); a peak above 0.4 × the sample rate is dropped. Relative to 1 kHz the response is −1.2 dB at 450 Hz, +1.2 dB at 3 kHz and +1.3 dB at 5 kHz; the overall level is about 5 dB higher at 1 kHz, which matters for an A/B comparison. The limiter keeps the codec input at or below −1 dBFS, so at `Master` 240 (100 %) the DAC peak is at most −6.6 dB, below the vendor's −3 dB.

The **Speaker tuning** switch is stored in `/data/wallview/voice` (`speaker-tuning=on|off`). Off is the sound before #162: the stream unchanged, delayed by the same 5 ms. Switching while something plays crossfades over 20 ms, so it does not click. These frequencies and gains were chosen by measurement with the panel's own digital microphones ([#162](https://github.com/bzumik1/wallview/issues/162)). Against the first estimate (high-pass 300 Hz, +3 dB at 450 Hz, +2 dB at 3 kHz, +4 dB) the speaker's intermodulation distortion from a 300 Hz tone is 7–10 dB lower at the same level at 1 kHz, and the sound has less warmth: designed −7.3 dB at 300 Hz and −3.1 dB at 450 Hz, measured at the microphones as about −4.2 and −2.1 dB relative to 1 kHz. The measurement was made only at low playback levels and does not judge how pleasant the bass is.

A measurement with the panel's own microphone (2026-12-06; sweeps and tones played with `aplay` directly, without the agent and its tuning, at `Master` 220, recorded with `arecord` at 16 kHz) gave no acoustic data. While the speaker plays, capture channel 0 carries an electrical loopback of the playback: at −20 dBFS input it matches the input level within 0.5 dB, it is within 3 dB down to 50 Hz, and left-only and right-only are each 6 dB below both channels, so the loopback carries the (L+R)/2 mix. At −8 dBFS input the loopback is 3.4 dB short and distorted (22 % THD), not yet explained. Channel 1, taken then for the microphone (the microphones are on the PDM card, #164; −50 dBFS noise in the silent capture), is at −93 dBFS in every capture with playback; in the first one it falls when playback starts. The codec card's capture therefore cannot measure the speaker. The PDM microphones can (#164): they measured the speaker's THD at 13–37 % at 500–1000 Hz (see [#162](https://github.com/bzumik1/wallview/issues/162)).

The measurements behind these coefficients, the candidate chains and the open items are in [speaker-acoustics.md](speaker-acoustics.md).

## Formats and the stream

- The entity lists two formats: `wav`, 48 kHz, mono, 16-bit, once for music (purpose default) and once for announcements. Home Assistant (2024.10 or later) then does not pass the source URL to the panel but a URL of its own ffmpeg proxy (`/api/esphome/ffmpeg_proxy/…`) that transcodes any source (MP3, AAC, a radio stream) to that format. Music Assistant skips the proxy (above). 48 kHz mono 16-bit is 768 kbit/s.
- The URL is made absolute with Home Assistant's own URL (Settings › System › Network), so it can be `http://` or `https://`.
- `https://` URLs use TLS 1.2 or 1.3 (rustls with *ring*) and are verified against the panel's system trust store, `/etc/ssl/certs/ca-certificates.crt` (Buildroot `ca-certificates`, the Mozilla roots), including the host name. Verification cannot be turned off. A certificate the store does not trust (self-signed, a private CA) or one whose names do not include the URL's host (an IP address with a certificate for a domain) fails: the agent logs `media: stream ended: TLS handshake with <host>: invalid peer certificate: …` and the player stays idle; such a Home Assistant needs a plain `http://` local URL or a trusted certificate for the host it hands out. A redirect from `https` to `http` is refused.
- Certificate dates are checked against the panel's real time, not the bare system clock: the panel has no RTC, so before NTP has synchronised the agent uses the boot time it took from Home Assistant (`/run/wallview/time-ha`, [wallview-os.md](wallview-os.md)) plus the uptime. While neither is known (right after boot, before Home Assistant's connection has answered the time request) an `https` stream fails with `failed to get current time`; the next play command works once the time is known.
- Over TLS a body without `Content-Length` or chunked encoding must end with the server's `close_notify`; a bare TCP close ends the stream with an error (Home Assistant's ffmpeg proxy sends chunked bodies).
- The agent fetches the URL with a small HTTP/1.1 client (chunked transfer, `Content-Length` or read to close, up to 3 redirects; connect timeout 5 s, read timeout 10 s), reads the WAV header (16-bit PCM, 1 or 2 channels, any rate from 8 to 96 kHz; the streamed header's unknown sizes are ignored) and feeds the samples to `aplay -D plughw:0,0 -t raw`. Up to 48 chunks of 4 KB (about 2 s at 48 kHz mono) are read ahead to ride out Wi-Fi hiccups.
- A source that is not WAV, an HTTP error, a lost connection or a 10 s stall ends the stream: the player goes idle, or, for an announcement over music, the music continues.

## States and voice

- `playing` from the command until `aplay` has played the last sample, then `idle`.
- **Pause** closes `aplay` (so the speaker is free) and stops reading; the HTTP connection stays open and the proxy waits. **Play** continues from where the stream stopped (what `aplay` and the pipe had buffered, a fraction of a second, is lost). After 60 s paused the stream is dropped and the player is idle; a player that queues (Music Assistant) may then take the track as finished. The 60 s also count while voice holds the speaker (below), not while music waits behind an announcement.
- **Stop** drops the stream: `idle`.
- **Announcements** (`announce: true`): the music is held as if paused, the announcement plays, then the music continues. The agent reports an announcement as `playing`: Home Assistant 2026.11.3's ESPHome integration has no mapping for the API state `ANNOUNCING` and logs a `KeyError` in `esphome/media_player.py` on every update that carries it (seen on the panel 2026-12-05). A new non-announcement URL replaces everything.
- **Voice has priority.** The agent is the only ALSA user and `plughw` has no mixer, so music cannot be ducked. While a voice command is in progress (from the wake word or Listen until the answer has played) and while a wake sound, error tone or timer chime plays, the music is paused (the player reports `paused`) and continues afterwards. A voice sound that starts waits up to 1 s for the music to release the speaker. While music plays, the microphone hears it, so the wake word may be missed until echo cancellation exists ([voice-assistant.md](voice-assistant.md#plan)).

## Testing

`tools/voice/run-simulation.sh` runs `simulate-media-player.py` after the voice simulation: a local HTTP server serves streamed WAV files (chunked, with the unknown sizes ffmpeg writes to a pipe) and the script checks the entity and its formats and features, playing to the end and idle, every sample played at 48 kHz mono, the Speaker tuning switch (off plays every sample unchanged), a redirect, volume (both entities) and volume up, mute, pause freeing the speaker and resuming, a timer chime pausing and resuming the music, an announcement over the music, stop, a missing stream and an `https` URL with an untrusted self-signed certificate (refused, idle). `cargo test` covers TLS against a local server with a generated CA: a trusted certificate (chunked and read-to-close bodies), an untrusted issuer, a certificate for another name, and loading the PEM trust store.

Run it as root in a VM; to keep the VM's `/data/wallview` untouched: `sudo unshare -m sh -c 'mount -t tmpfs tmpfs /data/wallview && PYTHON=<venv>/bin/python sh tools/voice/run-simulation.sh <agent>'`.
