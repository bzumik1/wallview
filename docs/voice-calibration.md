# Voice calibration and room tests (#334)

A procedure for measuring how well a panel hears the wake word, ends a command and senses sound in a real room, with a calibrated talker (a Mac) and no person in the room. It is the method behind the 2026-12-13 results in [test-log.md](test-log.md#2026-12-13--panel-2-voice-in-a-room-with-a-calibrated-talker-334). The scripts are in [`tools/voice-room/`](../tools/voice-room/). Background: [voice-assistant.md](voice-assistant.md) (wake word, Microphone gain, measuring runs), [aec.md](aec.md) and [aec-night-test.md](aec-night-test.md) (echo canceller, `aec-replay`), [home-assistant.md](home-assistant.md#sound-sensor) (Sound sensor).

What it answers:

- **Wake word:** how many of a fixed set of "Okay Nabu" phrases the panel's own detector hears per distance, in a quiet room and over noise, and how many wakes happen without a phrase.
- **End of speech:** when Home Assistant's segmenter stops a command, quiet and with a TV-like sound.
- **Latency:** the stage line of a run, from the end of speech to the first sound of the answer.
- **Sound level:** the floor of the room, the level of speech at each distance and of a TV, against the Sound threshold.
- **Echo cancellation:** how far the canceller's output (and its linear stage) lifts the wake word over the panel's own music.

## Requirements

- A Mac with `say`, `afplay` and `osascript`, a Python 3 environment with `numpy`, `scipy` and `soundfile`, and `pymicro-vad` for the end-of-speech script only. The macOS voices the scripts use are listed in section 1; any others work if you name them.
- The panel, reachable over ssh as `root@PANEL`. The address comes from the environment, never from a file in the repository: `export WALLVIEW_PANEL=root@PANEL`.
- `wake-replay` (and for the echo canceller `aec-replay`) built from `agent/src/bin` on Linux, as in [aec-night-test.md](aec-night-test.md#agent-replay-aec-replay) (the agent crate builds only on Linux; on a Mac use the build VM). The scripts take them as commands: `export WAKE_REPLAY="limactl shell VM -- /path/to/wake-replay"`, `export AEC_REPLAY="…"`. Every path handed to a replay tool must be visible where the tool runs: a VM that mounts only the repository checkout cannot read `/var/folders` or a relative path. The scripts resolve paths to absolute, and `--out` must be a directory the VM sees.
- The wake word models: `tools/voice/fetch-wake-words.sh DIR`, then `python3 tools/voice-room/make-cutoffs.py --models DIR 0.69 0.56 0.50 0.40 0.30 0.20 0.10` writes `okay_nabu_NNN.json` next to the model (the manifest with another `probability_cutoff`; 0.85 is the original `okay_nabu.json`). The detector truncates `cutoff × 255`, so the manifests 0.69 and 0.56 give 175 and 142 of 255, one step under the 176 and 143 that **Wake word sensitivity** uses on the panel; the tables below were scored with these manifests, so they sit a hair on the low side of the panel's Moderately and Very.

Every script has a `--help`. The scoring scripts take `--rec`, `--signals`, `--models` and `--out` with the defaults `rec`, `signals`, `models` and `score` in the working directory.

## Rules for the room and the panel

- Loud playback (the Mac, and the panel's music at `Master` 240) only between 09:00 and 22:00.
- A quiet, empty home: nobody speaks or moves near the panel for the whole block. Check Home Assistant's `zone.home` (nobody home, or an equivalent) before each block.
- If someone comes home during a block: stop at once (`Ctrl-C` in `block.sh` stops the recordings and every sound it started), stop the panel's music, delete that recording (it may hold a person's speech) and check the home again before continuing.
- The panel is shared. Every block records over ssh and changes the panel's state (Voice assistant mode, volume, media), so it runs under the panel lock: `tools/panel-lock.sh root@PANEL acquire "<agent> · voice room test"`, `release` with the same text at the end. Announce `Start` and `Done` on #7 with the way back.
- Nothing is installed. The stock agent keeps running with **Voice assistant** Off (the microphone is closed, so the PDM card is free, and a clip from the Mac wakes nothing), **Sound sensor** Off (with it on the agent keeps the microphone open and `arecord` on the PDM card fails as busy), **Echo cancellation** off (the codec's loopback card is free for a second capture). Note the settings you change and put them back (below).
- The Mac's volume is part of the calibration. Read it (`osascript -e 'get volume settings'`), do not touch it between calibration and the blocks, and restore it afterwards (`osascript -e 'set volume output volume N'`). Play only with `afplay`, and kill only a process you started, by its PID (`block.sh` writes it next to each recording).
- No audio is committed. The clips and signals are generated; recordings stay under `out/`.

## 1. Clips and signals

macOS voices say the wake phrase, so no recorded or copyrighted audio is needed and anybody can regenerate the set:

```sh
python3 tools/voice-room/make-wake-clips.py --out clips
python3 tools/voice-room/make-cutoffs.py --models models 0.69 0.56 0.50 0.40 0.30 0.20 0.10
```

`make-wake-clips.py` renders "Okay Nabu" with every voice of `wake-voices.txt` at the default rate and at 150 words per minute (20 voices, 40 clips of 16 kHz WAV, named `p_<Name>_<locale>_r0|r150.wav`). A voice missing on your Mac stops the script with a hint (`say -v '?'`); edit the list to what you have (`--voices FILE`). The 2026-12-13 set was these 40 clips plus 6 synthesized by Piper, so a set of 40 gives 40 phrases per distance, not 46, and its counts are not comparable one to one with the table below.

The other scripts use these voices, each an argument: `make-signals.py` says the commands with `Zuzana cs_CZ` (`--command-voice`) and the babble with `Zuzana cs_CZ`, `Laura sk_SK`, `Daniel en_GB` and `Samantha en_US` (`--babble-voices`); the babble reads the lines of `speech-texts.txt` (`--texts`) in those voices, and `make-music.py` says the speech over its music with the voices that file names, `Zuzana cs_CZ`, `Daniel en_GB`, `Reed en_US` and `Flo en_US`. Download missing ones in System Settings under Spoken Content.

The signals are built for the talker's calibration, in two steps, because their digital level depends on the room and the Mac volume:

1. **Calibration signal** (no `--gain`): `python3 tools/voice-room/make-signals.py --clips clips --out signals` writes `cal.wav` and `cal.json`: a 1.5 kHz beep, then clips at −20 dBFS digital (active RMS), spaced by gaps of silence.
2. **Test signals** (after the calibration gives `gain_db`, next section): `python3 tools/voice-room/make-signals.py --clips clips --out signals --gain G [--bed AUDIO.wav] [--bed-level -50.5]` writes these, each with a JSON schedule of its events relative to the beep at its start:

| File | Content | Length |
|---|---|---|
| `seq_music.wav` | the phrases at 0.3, 1 and 3 m, 2.6 s apart, in rounds | 5.4 min (6 with 46 clips) |
| `seq_full.wav` | the same at 0.3, 1, 3 and 5 m | 7.2 min (8) |
| `seq_noise.wav` | the phrases at 1, 3 and 5 m (for blocks with noise) | 5.4 min (6) |
| `commands.wav` | 8 Czech commands (Zuzana) at 1 m, 6 s apart; a Czech voice on purpose, as the panel's users' commands are | 1 min |
| `babble.wav` | 4 voices reading `speech-texts.txt` at −55 dBFS at the microphone (7 min) | 7 min |
| `bed.wav` | with `--bed`: a TV-like background made from an audio file of yours (for example `music.wav` from `make-music.py`), set to `--bed-level` at the microphone | as the source |

The distances are modelled as the talker's active RMS at the panel's microphones: 0.3 m −48, 1 m −58, 3 m −68 and 5 m −74 dBFS (speech at 1 m measured on the panel, [voice-assistant.md](voice-assistant.md#measured-facts-pdm-card-164)). The digital level of a clip is that figure minus `gain_db`; a clip whose peak would exceed 0.98 aborts the script (raise the Mac's volume and calibrate again: the digital level is the distance's level minus `gain_db`, so a higher `gain_db` lowers it). `speech-texts.txt` has lines `Name locale|text`; the texts are news-style sentences written for this, in Czech and English.

For music from the panel's own media player, `make-music.py --out music --repeat 3` generates 180 s of synthetic music (60 s of music, 60 s of music at half level with speech over it, 60 s of speech) and the same clip three times in a row (`music-x3.wav`, 9 min, peak −1 dBFS), so it needs no licence either. A TV with real programme sound was not available on 2026-12-13; the TV-like `bed.wav` is a substitute whose sound at the panel holds almost nothing above 1 kHz (open item below). Its default level, −50.5 dBFS active RMS at the microphone, is the level the 2026-12-13 run chose for a TV at normal volume, an assumption, not a measurement of a TV: the Sound level results for it say what that level does, not what a TV does.

## 2. Calibrating the talker

The talker (a Mac speaker next to the panel) is calibrated, not guessed: `gain_db` is how many dB the microphone level is above the digital level of what the Mac plays, at the Mac's volume and place.

1. Put the Mac where the person would speak from the panel's point of view (the 2026-12-13 test used a spot next to the panel at the same height; all distances are simulated by level, not by moving). Set its volume to a fixed value, for example 90, and note it.
2. Record the calibration signal under the panel lock:

   ```sh
   tools/voice-room/block.sh cal 28 3 cal.wav
   ```

   The arguments are NAME, the recording's seconds, the delay in seconds before the Mac starts playing, and the files to play. The recording must be longer than DELAY plus the signal (22 s). It writes `rec/cal.pdm.raw` (the microphones: `S32_LE`, 16 kHz, 4 channels, channels 2 and 3 are the microphones), `rec/cal.t0` and `rec/cal.play` (the Mac's clock when the recording and each file started).
3. Score it:

   ```sh
   python3 tools/voice-room/calib.py rec/cal.pdm.raw signals/cal.json
   ```

   It finds the beep, takes the level of each clip (active RMS of the mean of channels 2 and 3: 10 ms frames within 30 dB of the loudest) and prints `clip_levels`, the room's `floor_dbfs` and **`gain_db`**, the median of microphone level minus digital level. The 2026-12-13 value was −28.4 dB at the Mac's volume 90. Run it twice (two volumes, such as 90 and 100) if you are unsure which setting gets your loudest distance under the peak limit.
4. Check how dull the talker is, then build the test signals with `--gain` (section 1):

   ```sh
   python3 tools/voice-room/spectrum.py rec/cal.pdm.raw signals/cal.json
   ```

**A dull talker.** A laptop speaker has no high end. On 2026-12-13 the Mac was 7 / 10 / 16 dB weaker at 1–2 / 2–4 / 4–6 kHz than the source clips (relative to 200–500 Hz), and at 4–6 kHz it was only about 6 dB above the microphone's floor. The wake word loses much of the speech that sets it apart exactly there. `spectrum.py` prints the bands and the floor so this is checked in each room.

**Two biases in opposite directions.** The dull talker makes the hit rates pessimistic. A distance simulated by level from a speaker next to the panel has no room reverberation and no off-axis talker, which makes the far distances optimistic: in the reverberant room of [voice-assistant.md](voice-assistant.md#audio-on-the-panel) 3 m fell from 27 to 13 of 46 at cutoff 0.85 and +12 dB. So these numbers are only for comparing builds and settings on the same talker and room, never absolute rates.

## 3. The blocks

A block is one recording with the Mac playing the signals; the panel may play music at the same time. Time and levels are in the file names and schedules, so scoring is offline and repeatable on the same recordings.

| Block | What | Command (after setup) | Records |
|---|---|---|---|
| `cal` | talker calibration | `block.sh cal 28 3 cal.wav` | 28 s |
| `b1` | panel music at `Master` 220 | `block.sh --pro b1 420 30 seq_music.wav` | 7 min, microphones and loopback |
| `b2` | panel music at `Master` 240 | `block.sh --pro b2 420 30 seq_music.wav` | 7 min, microphones and loopback |
| `b3` | quiet room | `block.sh b3 500 3 seq_full.wav` | 8 min 20 s |
| `b4` | TV-like background (`bed.wav`) from 2 s, the phrases from 62 s, then the commands | `block.sh --loop bed.wav --loop-lead 60 b4 500 2 seq_noise.wav commands.wav` | 8 min 20 s |
| `b5` | babble from 2 s, the phrases from 32 s | `block.sh --loop babble.wav --loop-lead 30 b5 420 2 seq_noise.wav` | 7 min |
| `b6` | the commands in a quiet room | `block.sh b6 70 2 commands.wav` | 70 s |

`--loop FILE` plays a file over and over, starting DELAY seconds into the recording, and stops it when the last of the following files has finished; `--loop-lead S` waits S seconds after starting it before the first file, so the noise-only stretch before the phrases is S seconds long (`mix.py` and `levels.py` use it as the noise of the block: `b4` seconds 3–58, `b5` 3–30). `Ctrl-C` or a `TERM` stops the Mac's sounds and the recordings at once, and `block.sh` refuses to start when a named file is missing. `--pro` records the codec loopback (`hw:CARD=Pro,DEV=0`, 16-bit, 48 kHz, 2 channels, channel 0 is the echo reference) next to the microphones, for the echo canceller. `block.sh` prints the sizes of the recordings; a recording shorter than SECONDS means a lost ssh connection (or an `arecord` that could not open the card, see its `.err` file), so the block is repeated.

**Panel music (b1, b2)** comes from the panel's own media player, so the speaker tuning applies: serve the file from the Mac (`python3 -m http.server 8339 --bind <mac-ip> --directory serve-dir`, save its PID) and start it in Home Assistant with `media_player.play_media` on the panel's Speaker, with `http://<mac-ip>:8339/music-x3.wav`. In the 2026-12-13 test the panel's volume number 85 was `Master` 220 and 100 was 240 (the loudest the panel plays). Start the music a few seconds before the block, and stop it and the server afterwards.

**Setup and restore, in short** (put the values you read first into the Done comment): Voice assistant `Off`, Sound sensor off, Echo cancellation off; afterwards Voice assistant, Sound sensor, Echo cancellation and the panel's volume as before, media stopped, the Mac's volume restored, the server's PID killed, the lock released.

### Scoring the wake word

```sh
python3 tools/voice-room/score.py b3 b1 b2 --gains 12 24 --cutoffs 0.85 0.69 0.56 0.50 0.40
```

`score.py` runs the agent's wake chain on each recording (mean of channels 2 and 3, 120 Hz fourth-order high-pass, digital gain, a limiter with a 5 ms lookahead and ceiling −1 dBFS) and `wake-replay` with the manifest of each cutoff. A detection within [start of a phrase, end of the phrase + 1.5 s] is a hit for that distance, any other detection is a false wake. It writes `score/NAME.json` and prints hits per distance. The gain is a column of the result: `+12 dB` is what the stream to Home Assistant uses by default, `+24 dB` the wake detector since #339 ([voice-assistant.md](voice-assistant.md#audio-on-the-panel)).

`snr.py` adds the speech level, the noise just before each phrase and the signal-to-noise ratio in 200–4000 Hz per distance, which tells whether a miss is the level or the noise.

## 4. Main against a candidate

**A change in the wake chain, the detector or its thresholds** is scored offline: record once, build a second `wake-replay` (or a manifest) with the change, and run `score.py` on the same recordings with `WAKE_REPLAY` set to each in turn. The recordings are the control; the talker never needs to be replayed.

**A change in the agent that has to run on the panel** (Sound level, the end of speech, the latency line, the canceller's CPU) runs from RAM, with nothing installed:

1. Take the panel lock and post `Start` on #7 with the way back below. Read the stock agent's checksum: `md5sum /usr/bin/wallview-agent` on the panel, and write it down. The candidate writes `/data/wallview/*` (voice, sound and the other settings) and may migrate their formats, so check that `/tmp/wallview-data-before` does not exist (a left-over one would receive the copy inside it and step 5 would restore stale settings), then copy the directory: `cp -a /data/wallview /tmp/wallview-data-before` (RAM).
2. Build the candidate for the panel's architecture, copy it to `/tmp/wallview-agent-test` (RAM), `chmod +x`, and check its checksum on the panel against the build's.
3. Bind-mount it over the stock agent and restart: `mount --bind /tmp/wallview-agent-test /usr/bin/wallview-agent`, then kill the running agent by the PID you read from `ps`; the `S60wallview-agent` loop starts the test binary. Check with `md5sum /proc/$(pidof wallview-agent)/exe` that the test binary runs, and that exactly one agent runs: **never two agents at once** (two would both open the microphone).
4. Measure.
5. Way back: stop the agent and its loop together, because `/etc/init.d/S60wallview-agent stop` only kills the agent and the loop starts it again 5 s later, and `start` does nothing while the loop lives. Kill the loop by the PID in `/run/wallview-agent-loop.pid` first, then the test agent by the PID from `pidof wallview-agent`. With the Thread radio on, also wait until `otbr-agent` (PID in `/run/wallview/otbr-agent.pid`) has exited, because it writes `/data/wallview/thread`. Check with `ps` that none of them runs (the health supervisor does not restart the loop while the panel lock is held). Then `umount -l /usr/bin/wallview-agent` and check that `md5sum /usr/bin/wallview-agent` equals the stock checksum; a repeated step 3 stacks the mounts and needs one `umount` each. Put the copy back without a moment in which only RAM holds the panel's settings (Wi-Fi, tokens), after checking that neither `/data/wallview.restore` nor `/data/wallview.candidate` is left from an aborted run: `cp -a /tmp/wallview-data-before /data/wallview.restore && sync`, then `mv /data/wallview /data/wallview.candidate && mv /data/wallview.restore /data/wallview && sync`, then `rm -rf /data/wallview.candidate && sync`; this also removes files the candidate created. `diff -r /tmp/wallview-data-before /data/wallview` must print nothing but `health.log` and `network.log`, which the health supervisor and the network script append to during the test; their lines from the test window are lost with the restore, so copy them aside first when you need them. `/etc/init.d/S60wallview-agent start` starts a new loop, and the stock agent reads the restored files; after a few seconds (the loop waits up to 1 s for its log pipe) check that exactly one agent runs and that `md5sum /proc/$(pidof wallview-agent)/exe` equals the checksum you wrote down. Then `rm -rf /tmp/wallview-agent-test /tmp/wallview-data-before`, put the settings back, release the lock, post `Done`. A reboot also removes everything, because `/tmp` and the mount are RAM.

Whatever you change in a candidate that is not trivially undone (kernel, boot, OTA) is outside this procedure, and CLAUDE.md's review rules apply.

## 5. What to measure and how to read it

### Wake word: hit rate per distance and false wakes

Hits of the phrases per distance from `score.py`, each block and cutoff. The 2026-12-13 quiet room (`b3`, 46 phrases per distance, the +24 dB wake chain) as the worked example:

| cutoff | 0.3 m | 1 m | 3 m | 5 m |
|---|---|---|---|---|
| 0.69 (Moderately, default), +24 dB | 43 | 34 | 23 | 14 |
| 0.69, +12 dB (before #339) | 40 | 32 | 20 | 12 |
| 0.56 (Very), +24 dB | 44 | 40 | 29 | 19 |

- **Wake word sensitivity** moves the cutoff: Slightly, Moderately and Very are 0.85, 0.69 and 0.56 for `okay_nabu`. Lower finds more phrases at the far distances (0.69 → 0.56: +6 at 1 m, +6 at 3 m, +5 at 5 m) and, as Voice PE measured for these values, wakes more often without a phrase. The false rate is not in the hit table: a cutoff is never judged on hits alone.
- **Microphone gain** is the stream to Home Assistant, not the wake detector, which hears +24 dB since #339. The gain column compares them: +12 → +24 dB gives +3 / +2 / +3 / +2 hits at 0.69. A higher gain stops helping where the limiter starts to act on loud speech (at +30 dB it did at 0.3 m, [voice-assistant.md](voice-assistant.md#audio-on-the-panel)).
- **False wakes** are the detections outside a phrase window. The blocks are too short to give a rate: the 2026-12-13 quiet blocks, babble and TV-like blocks and 14 min of loud music woke nothing even at cutoff 0.10: none of these sounds reached 0.10 in about 45 min, which says nothing about a rate per day. The rate comes from the panel's own count mode: create `/run/wallview/voice-test/wake-count` (an empty file) and switch the mode on or change the wake word, and the agent counts detections of every installed model for as long as it runs, writing `wake-counts.json` every minute ([voice-assistant.md](voice-assistant.md#measuring-runs)). Count mode still answers and starts runs, so count only at night or with nobody home and stop when someone returns ([voice-assistant.md](voice-assistant.md#measuring-runs)); the 24 h count is #340.

### Wake word over TV-like sound and babble

On 2026-12-13 `b4` (TV-like) and `b5` (babble), each about 5 dB over the speech at 1 m in 200–4000 Hz, scored 0 of 46 at 1, 3 and 5 m at cutoff 0.69 for both +12 and +24 dB, and with the cutoff down to 0.40 the best was 1 of 46 at 1 m (`b4`, 0.50 and 0.40); no false wake. This is with a dull talker, which loses the high band the noise does not mask (so it would do better with a real voice), and a level-only talker, which has no reverberation. `mix.py` adds the noise of those blocks to the clean `b3` phrases at scaled levels and shows where the wake word recovers (hits at 0.69 for 0.3 / 1 / 3 / 5 m; the quiet room is 43 / 34 / 23 / 14), in dB relative to the noise as recorded:

| Noise offset | TV-like | Babble |
|---|---|---|
| 0 dB (as recorded) | 14 / 2 / 0 / 0 | 1 / 0 / 0 / 0 |
| −10 dB | 30 / 14 / 0 / 0 | 33 / 3 / 0 / 0 |
| −20 dB | 42 / 25 / 9 / 1 | 40 / 25 / 3 / 0 |
| −30 dB | 42 / 33 / 18 / 7 | 42 / 33 / 15 / 6 |

So the wake word needs the noise about 20–30 dB under the recording, which is 15–25 dB under the speech at 1 m, to get back most of the quiet-room hits at 1 m. The panel's own music is the same problem, section on echo cancellation below.

### End of speech

```sh
python3 tools/voice-room/eos.py --ha-vad PATH/assist_pipeline/vad.py --blocks b6 b4
```

It runs Home Assistant's `VoiceCommandSegmenter` with `pymicro-vad` (point `--ha-vad` at `homeassistant/components/assist_pipeline/vad.py` of the version you use, and put `pymicro-vad` on `PYTHONPATH`) over the commands of a block, with the panel's Microphone gain, and prints per command the seconds from the end of the words to the segmenter's stop (the Finished speaking Default is 0.7 s of silence). For a raw run input (the `input.raw` of the test hook) use `--raw FILE:SPEECH_END_S --high-pass`.

2026-12-13, 8 Czech commands at 1 m: quiet 1.11–1.37 s (median 1.32 s); with TV-like audio about 5 dB over the speech at 1 m (200–4000 Hz −52.5 against −56.9 dBFS; Sound level −50.5 against −55.4) 0.80–2.15 s, one stop 0.01 s early and one that did not come within 8 s. On the `input.raw` runs of the latency test, the panel's own stop matched the offline segmenter on the same files within a chunk or two; the recorded `b6` and `b4` were scored offline only.

### Latency: the stage line

Every run logs a line `voice: run timing id=… mode=… run_start=… cue=… speech_end=… stt_end=… intent_end=… tts_start=… tts_stream=… first_audio=… playback_end=… run_end=… result=…` (milliseconds on a run's own clock, [voice-assistant.md](voice-assistant.md#measuring-runs)). A run needs no person: in Button only mode with Sound sensor off, create `/run/wallview/voice-test/` (as root), copy the command (`S32_LE`, 16 kHz, 4 channels) there under another name and rename it to `input.raw` last, so the agent never reads half a file; it renames it to `input.used` at once. Then press Listen or start the run from Home Assistant. The agent sends 0.448 s of zeros before the file's first sample (until Home Assistant has started the run and the wake sound has finished), so `speech_end` lies that much later than the end of the words counted from the file's start: **subtract that lead from `speech_end` minus the end of the words**. 0.448 s is what one run measured, not a constant: the lead depends on Home Assistant's start latency, the wake sound and its set, and the on-screen indicator, so measure it again for every setup.

The stages of a short local command on 2026-12-13, in milliseconds, with the TTS cached in the last row:

| Said | Speech end → `speech_end` | STT | Intent | TTS → first audio | End of speech → first audio |
|---|---|---|---|---|---|
| "Kolik je hodin?" | 1318 | 412 | 59 | 1103 | 2892 |
| "Jaké je dnes datum?" | 1184 | 434 | 12 | 467 | 2097 |
| "Kolik je hodin?" | 1318 | 417 | 3 | 332 | 2070 |
| "Kolik je hodin?", TTS cached | 1190 | 350 | 8 | 2 | 1550 |

The end of speech is 46–77 % of it (0.7 s of silence plus the VAD lag); the agent's own contribution is the start of playback, about 12 ms after the first write since #345.

### The Sound level floor (#326)

```sh
python3 tools/voice-room/levels.py b3 --between-clips --thresholds -66 -60 -55
python3 tools/voice-room/levels.py b3 --phrases --threshold -60
python3 tools/voice-room/levels.py b4 --start 3 --end 58
```

`levels.py` computes the Sound level as the agent does (1.024 s windows of 32 blocks of 512 samples, a 100 Hz high-pass, the mean of both microphones, dBFS; the first 0.25 s dropped) and prints p50, p95, p99, max and how many windows reach each threshold, for a stretch of a block, for the gaps between clips, or per phrase (the loudest window touching each phrase of a distance). The Sound threshold default is −60 dBFS and the hold 120 s.

2026-12-13, measured with the Mac next to the panel:

| Source | p50 | max | Windows at or above −60 |
|---|---|---|---|
| room between clips (`b3`) | −67.0 | −65.2 | 0 of 123 |
| TV-like sound (`bed.wav`) | −50.5 | −49.8 | all of 55 |
| babble (4 voices) | −52.7 | −51.5 | all of 26 |
| night, people asleep (`night.py` on the four 11 s `pdm_silence` captures of the nights of 2026-12-07 and 12-12, 44 s around 02:00) | −69.3 | −68.2 | 0 |
| a phrase at 0.3 m | −49.2 | −44.7 | 100 % |
| a phrase at 1 m | −55.4 | −51.9 | 100 % |
| a phrase at 3 m | −62.8 | −60.3 | 4 % |
| a phrase at 5 m | −65.4 | −64.1 | 0 % |

(The phrase rows are the median of the loudest window per phrase and the extremes over the phrases of the distance; the night row is p50, p95 −68.6 and max of sliding windows, so it is only 44 s around 02:00 with people asleep, not an empty home, from a 48 kHz capture decimated to 16 kHz. It is 2.3 dB under the daytime −67.0 and about 9 dB under the threshold; a longer floor stays an open item.) With a level-only talker, the default threshold of −60 dBFS holds speech at 1 m and nearer and, by this measure, does not hold speech from 3 m; a room with reverberation would raise the far levels, so treat 3 m as the border, not as a fact. A capture of 20 min on the same day, 11:23:10–11:43:40, had the washer only until 11:33:27 and then the washer and a vacuum together: the loudest window was −60.2 dBFS (washer only; the agent rounds to whole dB before comparing, so −60.2 counts as −60 and reached the threshold once in 602 windows) and −61.6 dBFS with the vacuum. That is why PR #348 proposes that presence turns on only after two loud windows within 5 s; without it one loud window turns presence on.

**A TV counts as presence.** The TV-like sound was 10 dB above the threshold and continuous, so no hold or pair rule filters it. No real TV was measured: −50.5 dBFS is the level the Mac's TV-like audio was set to (its `--bed-level` default) as a normal TV, so the 10 dB is that assumption, not a finding, and the only recording with the real TV (15 s, `tvcheck`) read −68 dBFS, nothing reached the panel. If a real TV at normal volume reaches the panel at −60 dBFS or more is an open item; a TV on in an empty home counts as presence with the defaults. This is accepted: sound alone cannot tell a TV from people, and a running TV is a strong sign that someone is home. Excluding it through Home Assistant's media player state would be an optional switch for a user whose TV runs without them; it is not implemented.

### Echo cancellation over the panel's own music

For `b1` and `b2` the codec loopback is the echo reference, recorded next to the microphones. The canceller is run offline with `aec-replay`, so nothing changes on the panel.

1. **Align.** The reference starts at an unknown offset from the microphone recording (two `arecord` processes, an ssh start, and the speaker-to-microphone delay of about 50 ms). A looped music reference aliases a plain cross-correlation, so use coherence between the loopback (decimated by 3) and the microphone:

   ```sh
   python3 tools/voice-room/coherence.py b1 b2 --at 8 --length 4
   ```

   It prints, per block, the coherence over 300–4000 Hz, the reference offset in seconds and the linear canceller's ERLE bound per band (10·log10(1/(1 − coherence)) in 300–1000, 1000–2000, 2000–4000 and 4000–7000 Hz). The `aec-replay` start value is `-offset - 0.05` (the 50 ms is the speaker-to-microphone delay): `aec-replay --reference PRO.raw START_S` takes the reference's start relative to the microphone's start.
2. **Score** the raw microphone, the canceller's linear output (the MDF error before the residual suppressor) and its full output:

   ```sh
   python3 tools/voice-room/aecwake.py --blocks b1:START_S b2:START_S --preset balanced --cutoffs 0.69 0.50 0.30 --streams raw linear output
   ```

   `--reuse` scores the canceller's files in `--out` without running it again, which is how the cutoffs are swept afterwards; `--preset near|strong` are the canceller's other presets.

   **The linear stream needs a locally patched `aec-replay`.** The upstream tool has no `--linear` option; the 2026-12-13 numbers come from a build with one local patch that writes the MDF error, as 16 kHz mono little-endian `f32`, to the file given. Without it `aecwake.py` stops with a clear message; `--streams raw output` runs without the patch. The patch is not in the repository because it changes the canceller's replay tool, not the agent; build it from the same source commit as the agent being judged.
3. Read the result: the canceller must lift hits over music, never lower the hits in a quiet room, and add no false wake. `mix.py` adds the same noise to the clean block's phrases offline (for example a stretch of `b1` with only music, at levels relative to the recording: `--clean b3 --noise music=b1:START_S:END_S --offsets -40 -34 -28`) to find the level at which the wake word is masked, without a second talker run.

2026-12-13, music from the panel at `Master` 220 and 240, hits of 46 at 0.3 m / 1 m / 3 m:

| Wake input | `Master` 220 | `Master` 240 |
|---|---|---|
| microphone, as it is today, cutoff 0.69 | 1 / 0 / 0 | 0 / 0 / 0 |
| microphone, cutoff 0.10 | 9 / 1 / 0 | 1 / 0 / 0 |
| canceller's linear output, 0.69 | 18 / 6 / 1 | 8 / 3 / 0 |
| canceller's linear output, 0.50 | 25 / 9 / 1 | 14 / 7 / 0 |
| canceller's linear output, 0.30 | 29 / 16 / 4 | 21 / 11 / 0 |
| canceller's full output (after the residual suppressor), 0.69 | 15 / 8 / 0 | 3 / 2 / 0 |
| canceller's full output, 0.50 | 20 / 11 / 1 | 12 / 3 / 0 |

Reading: a lower cutoff on the microphone does little (the music masks the phrase, there is no near miss to catch), the linear output is the only large gain, and it beats the full output in total. Music at the microphone was −51 dBFS (220) and −43.6 dBFS (240) in 200–4000 Hz against speech at −57 dBFS at 1 m, so the detector saw −6 and −13 dB. The canceller took off 8.8 and 11.4 dB. The coherence between loopback and microphone was 0.84–0.87, which caps a linear canceller at about 8–10 dB (300–1000 Hz), 5–6 dB (1–2 kHz), 12 dB (2–4 kHz) and 24 dB (4–7 kHz); the panel's music is loudest at the microphone at 4–6 kHz, where the canceller can do most.

To catch the false-wake cost of a lower cutoff on the linear output, add `--cutoffs 0.30 0.20 0.10 --streams raw linear --reuse`: on 2026-12-13 none of about 14 min of loud music reached 0.10.

## 6. Reading the results into settings

| Result | Setting | What to do | Basis |
|---|---|---|---|
| hits at 3 and 5 m rise a lot from 0.69 to 0.56 and no false wakes in the blocks | **Wake word sensitivity** | Very finds more far phrases; confirm with the 24 h count (#340) before it is the default | measured, with a dull, level-only talker and blocks too short for a false-wake rate |
| hits stop rising above +24 dB and the limiter acts at 0.3 m | wake detector gain (fixed +24 dB since #339); **Microphone gain** is the stream to Home Assistant | the wake path was scored; the stream's gain (+12 default) was not tested in this run, only against the end of speech in #334 | measured for the wake path, Microphone gain not tested here |
| speech at 1 m is within 3 dB of the threshold | **Sound sensor threshold** | −60 dBFS holds 1 m and nearer in this room | measured for 1 m and nearer; 3 m depends on the room |
| a bigger or noisier room | Sound sensor threshold | raise it in a noisy home, lower it in a big room | reasoned, not measured |
| the floor of your room is within 5 dB of the threshold | Sound sensor **hold** | measure the floor with the appliances running; a hold of 120 s ends presence two minutes after the last loud second | the floor is measured, the advice is reasoned |
| hits over music rise with the linear output | echo cancellation for the wake detector | not a setting yet; see the PRs of #334 | measured offline, not on the panel |

## 7. Way back

- The panel: bind mount removed, stock agent running (checksum equal), `/data/wallview` restored by step 5 of [section 4](#4-main-against-a-candidate) if a candidate ran (never delete it before the copy is back on the flash), `/tmp/wallview-agent-test`, `/tmp/wallview-data-before` and `/run/wallview/voice-test/` removed, Voice assistant, Sound sensor, Echo cancellation, the panel's volume and any media as before, lock released.
- The Mac: the HTTP server's PID killed, the volume as before, `out/` kept or deleted as you like.
- The home: any TV or media player you switched on is off again.

## Open items

Not covered by the 2026-12-13 test, so none of the numbers above says anything about them:

- **A real voice, in a real room.** The Mac is a dull talker (pessimistic) and a level-only talker next to the panel has no reverberation or off-axis speech (optimistic at far distances). A person, or a speaker aimed at the panel with a flat response, standing at the distances turns the ranking into rates.
- **A real TV.** Home Assistant could not stream to the TVs there, so the Mac played TV-like audio, which holds almost nothing above 1 kHz at the panel. Real programme sound could change both the end of speech and the Sound level.
- **A robot vacuum passing near the panel** (#326): its level at the Sound sensor and whether the pair rule suppresses it.
- **A longer quiet, empty-home floor** than the 2026-12-13 blocks, which covered minutes, and the 44 s of night with people asleep, not a night of an empty home.
- **#340, the 24 h wake count**, only at night or with nobody home, starts after the next install; it decides the default of the wake word sensitivity.
- **The canceller's CPU on the PX30**, which `aec-replay` on a Mac does not give. The linear output for the wake detector needs the canceller to run while the panel plays; the CPU test needs a free panel and an empty home.

## Files

| File | Use |
|---|---|
| `block.sh` | records the panel's microphones (and loopback) while the Mac plays signals |
| `make-wake-clips.py`, `wake-voices.txt` | the wake phrase clips from macOS voices |
| `make-signals.py`, `speech-texts.txt` | the calibration and test signals |
| `make-music.py` | music for the panel's own media player |
| `make-cutoffs.py` | wake word manifests with other cutoffs |
| `calib.py`, `spectrum.py` | the talker's gain and dullness |
| `score.py`, `mix.py`, `snr.py` | wake word scoring, offline noise mixes, speech-to-noise |
| `levels.py` | the Sound level of a recording |
| `night.py` | the Sound level of silence captures of the PDM card (WAV, 48 kHz), as in the night row above |
| `eos.py`, `vad.py` | Home Assistant's end of speech, offline |
| `coherence.py`, `aecwake.py` | the loopback's offset and bound, and the wake word through the canceller |
| `room.py`, `voices.py` | modules the others share |
