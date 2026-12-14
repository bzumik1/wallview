"""Turn one synthesized phrase into the audio the panel stores."""

from array import array
import io
import math
from typing import Final
import wave

TRIM_VERSION: Final = 1
RATE: Final = 16000
MIN_BYTES: Final = 6400
MAX_BYTES: Final = 48000
FULL_SCALE: Final = 32768

FRAME: Final = RATE // 100
KEEP_BEFORE: Final = FRAME
KEEP_AFTER: Final = 4 * FRAME
FADE_IN: Final = RATE * 5 // 1000
FADE_OUT: Final = RATE * 15 // 1000
SILENCE_FLOOR: Final = FULL_SCALE * 10 ** (-45 / 20)
BELOW_LOUDEST: Final = 10 ** (-40 / 20)
PEAK_LIMIT: Final = math.floor(FULL_SCALE * 10 ** (-1 / 20))


class RejectedAudioError(ValueError):
    """A synthesized phrase the panel cannot use."""


def _samples(data: bytes) -> array[int]:
    """Return the samples of a 16 kHz mono 16-bit PCM WAV file."""
    try:
        with wave.open(io.BytesIO(data)) as file:
            shape = (file.getnchannels(), file.getframerate(), file.getsampwidth())
            frames = file.readframes(file.getnframes())
    except (wave.Error, EOFError) as error:
        raise RejectedAudioError("not a PCM WAV file") from error
    if shape != (1, RATE, 2):
        raise RejectedAudioError("not 16 kHz mono 16-bit")
    samples = array("h")
    samples.frombytes(frames[: len(frames) // 2 * 2])
    return samples


def _trim(samples: array[int]) -> array[int]:
    """Cut the silence before and after the phrase, relative to its loudness."""
    levels = [
        math.sqrt(sum(value * value for value in frame) / len(frame))
        for frame in (
            samples[start : start + FRAME] for start in range(0, len(samples), FRAME)
        )
    ]
    threshold = max(SILENCE_FLOOR, max(levels, default=0.0) * BELOW_LOUDEST)
    loud = [index for index, level in enumerate(levels) if level > threshold]
    if not loud:
        raise RejectedAudioError("silence")
    start = max(loud[0] * FRAME - KEEP_BEFORE, 0)
    end = min((loud[-1] + 1) * FRAME + KEEP_AFTER, len(samples))
    return samples[start:end]


def _fade(samples: array[int]) -> None:
    """Fade the first and the last samples with a raised cosine."""
    for index in range(FADE_IN):
        gain = 0.5 - 0.5 * math.cos(math.pi * index / FADE_IN)
        samples[index] = round(samples[index] * gain)
    for index in range(FADE_OUT):
        gain = 0.5 + 0.5 * math.cos(math.pi * index / FADE_OUT)
        position = len(samples) - FADE_OUT + index
        samples[position] = round(samples[position] * gain)


def prepare(data: bytes) -> bytes:
    """Return a synthesized WAV file as trimmed raw samples.

    Raise `RejectedAudioError` when the format, silence or length make it unusable.
    """
    samples = _trim(_samples(data))
    if not MIN_BYTES <= len(samples) * 2 <= MAX_BYTES:
        raise RejectedAudioError(f"{len(samples) / RATE:.2f} s long")
    _fade(samples)
    peak = max(abs(value) for value in samples)
    if peak > PEAK_LIMIT:
        samples = array("h", (round(value * PEAK_LIMIT / peak) for value in samples))
    return samples.tobytes()
