import argparse
import json
import logging

import numpy as np

import room
import vad


def block_delays(args, segmenter_type, name):
    x = room.mic(args.rec / f"{name}.pdm.raw")
    events, _ = room.events(args.rec, args.signals, name, x)
    stream = room.wake_chain(x, args.gain)
    rows = []
    for e in [e for e in events if e["kind"] == "command"]:
        a = int((e["start"] - 1.0) * room.RATE)
        _, stopped, timed_out = vad.run(segmenter_type, vad.to_pcm(stream[a: a + 8 * room.RATE]))
        rows.append(None if stopped is None else round(stopped - (e["end"] - e["start"] + 1.0), 2))
    return rows


def file_delay(args, segmenter_type, spec):
    path, speech_end = spec.rsplit(":", 1)
    x = room.mic(path)
    stream = room.wake_chain(x, args.gain) if args.high_pass else np.clip(x * 10 ** (args.gain / 20), -1, 1)
    _, stopped, _ = vad.run(segmenter_type, vad.to_pcm(stream))
    return None if stopped is None else round(stopped - float(speech_end), 3)


def main():
    parser = argparse.ArgumentParser(description="End of speech as Home Assistant's VoiceCommandSegmenter and pymicro-vad find it, offline, as seconds after the last word")
    room.add_paths(parser, out=False)
    parser.add_argument("--ha-vad", required=True, help="homeassistant/components/assist_pipeline/vad.py of the Home Assistant version in use")
    parser.add_argument("--gain", type=float, default=12, help="the panel's Microphone gain in dB")
    parser.add_argument("--blocks", nargs="*", default=[], help="recorded blocks with command events (commands.wav)")
    parser.add_argument("--raw", nargs="*", default=[], metavar="FILE:SPEECH_END_S", help="S32_LE 4 channel files as input.raw, with the second where the speech ends")
    parser.add_argument("--high-pass", action="store_true", help="apply the agent's 120 Hz high-pass and limiter to --raw files")
    args = parser.parse_args()
    logging.disable(logging.CRITICAL)
    segmenter_type = vad.segmenter_class(args.ha_vad)
    result = {name: block_delays(args, segmenter_type, name) for name in args.blocks}
    result.update({spec: file_delay(args, segmenter_type, spec) for spec in args.raw})
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
