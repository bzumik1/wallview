import sys
import types
from pathlib import Path

import numpy as np
from pymicro_vad import MicroVad

import room

CHUNK = 160


def segmenter_class(ha_vad):
    source = Path(ha_vad).read_text().replace("from .const import SAMPLE_CHANNELS, SAMPLE_RATE, SAMPLE_WIDTH", "SAMPLE_CHANNELS, SAMPLE_RATE, SAMPLE_WIDTH = 1, 16000, 2")
    module = types.ModuleType("ha_vad")
    sys.modules["ha_vad"] = module
    exec(compile("from __future__ import annotations\n" + source, str(ha_vad), "exec"), module.__dict__)
    return module.VoiceCommandSegmenter


def to_pcm(stream):
    return np.clip(np.round(stream * 32768), -32768, 32767).astype("<i2")


def run(segmenter_type, pcm):
    vad = MicroVad()
    segmenter = segmenter_type()
    started = None
    for index in range(len(pcm) // CHUNK):
        probability = vad.Process10ms(pcm[index * CHUNK:(index + 1) * CHUNK].tobytes())
        if segmenter.in_command and started is None:
            started = index * CHUNK / room.RATE
        if not segmenter.process(CHUNK / room.RATE, probability):
            return started, (index + 1) * CHUNK / room.RATE, segmenter.timed_out
    return started, None, False
