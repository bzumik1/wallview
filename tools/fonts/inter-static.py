#!/usr/bin/env python3
import argparse
import pathlib

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

WEIGHTS = {"Light": 300, "Regular": 400, "Medium": 500, "SemiBold": 600}

DIGIT_INSTANCES = {"ExtraLightDigits": (200, 32.0)}
DIGITS = range(0x30, 0x3A)

UNICODES = [
    *range(0x20, 0x7F),
    *range(0xA0, 0x180),
    0x2013, 0x2014, 0x2018, 0x2019, 0x201A, 0x201C, 0x201D, 0x201E,
    0x2022, 0x2026, 0x2039, 0x203A, 0x2192, 0x2212,
]

FEATURES = ["kern", "liga", "calt", "ccmp", "locl", "mark", "mkmk", "tnum", "case"]


def instance(source, weight, optical_size, unicodes, features):
    font = instantiateVariableFont(
        TTFont(source), {"wght": weight, "opsz": optical_size}, inplace=False
    )
    font.flavor = None
    options = Options()
    options.layout_features = features
    options.name_IDs = ["*"]
    options.notdef_outline = True
    subsetter = Subsetter(options)
    subsetter.populate(unicodes=unicodes)
    subsetter.subset(font)
    return font


def build(source, output, optical_size):
    output.mkdir(parents=True, exist_ok=True)
    for name, weight in WEIGHTS.items():
        instance(source, weight, optical_size, UNICODES, FEATURES).save(
            output / f"Inter-{name}.ttf"
        )
    for name, (weight, size) in DIGIT_INSTANCES.items():
        instance(source, weight, size, DIGITS, []).save(output / f"Inter-{name}.ttf")


def main():
    parser = argparse.ArgumentParser(
        description="Static, subset Inter instances for wallview-ui"
    )
    parser.add_argument("source", type=pathlib.Path)
    parser.add_argument("output", type=pathlib.Path)
    parser.add_argument("--optical-size", type=float, default=14.0)
    arguments = parser.parse_args()
    build(arguments.source, arguments.output, arguments.optical_size)


if __name__ == "__main__":
    main()
