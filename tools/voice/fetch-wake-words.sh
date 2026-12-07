#!/bin/sh
set -eu
target=${1:?usage: fetch-wake-words.sh DIRECTORY}
models=https://raw.githubusercontent.com/esphome/micro-wake-word-models/40ff33f57f8fc6ad71a75ef085abbf742495b225/models/v2
release=https://github.com/kahrendt/microWakeWord/releases/download/okay_nabu_20241226.3
if command -v sha256sum >/dev/null 2>&1; then
    digest() { sha256sum "$1" | cut -d' ' -f1; }
else
    digest() { shasum -a 256 "$1" | cut -d' ' -f1; }
fi
mkdir -p "$target"
partial=$(mktemp -d)
trap 'rm -rf "$partial"' EXIT
trap 'exit 1' INT TERM
while read -r name url sha256; do
    curl -fsSL --retry 3 -o "$partial/$name" "$url"
    actual=$(digest "$partial/$name")
    if [ "$actual" != "$sha256" ]; then
        echo "fetch-wake-words: $name has SHA-256 $actual, expected $sha256" >&2
        exit 1
    fi
    mv "$partial/$name" "$target/$name"
done <<LIST
okay_nabu.json $release/okay_nabu.json f8026e2ce93a0855ca23483036fd2d74ee924a2588d9ea6a6c6c7478fbf4be57
okay_nabu.tflite $release/okay_nabu.tflite d89128c4d16a72de429119fb2254ce46649553c2a24f5dd840175c80d7b9d094
hey_jarvis.json $models/hey_jarvis.json b153867d818675d8abcc9dace474afe7f83551ae0d5a9b1d71a98681320185af
hey_jarvis.tflite $models/hey_jarvis.tflite 21a7976add39ee24ec96c63d96b7aaa18e24d1d9824b963e451da8feb4b78b77
hey_mycroft.json $models/hey_mycroft.json 57b2b06fe5fdbbe834a242fabc7af31e4194a550fc382b2c88636a6d62d0d57e
hey_mycroft.tflite $models/hey_mycroft.tflite c2a9b6ed51182db72e014781d5a4ece1929dc232a40b5b4be384f0295f0e1571
alexa.json $models/alexa.json 1d999798b35b1fe2606465b75ab840be51c1811d2909d5e620cefb6e96f8abd0
alexa.tflite $models/alexa.tflite 9011a8155b04de858c48038529235cbc0e42e9fca05a55bf588cb80a653a723b
LIST
echo "wake word models in $target"
