import re
import subprocess
import sys
from pathlib import Path

LISTING = re.compile(r"^(.+?)\s+([a-z]{2}_[A-Z]{2})\s+#")


def resolve(spec):
    name, locale = spec.split()
    listing = subprocess.run(["say", "-v", "?"], capture_output=True, text=True, check=True).stdout
    for line in listing.splitlines():
        found = LISTING.match(line)
        if found and found.group(2) == locale and found.group(1).split(" (")[0] == name:
            return found.group(1)
    sys.exit(f"no macOS voice {name} for {locale}; see: say -v '?'")


def say(voice, text, path, rate=None):
    command = ["say", "-v", voice, "-o", str(path)]
    if rate:
        command += ["-r", str(rate)]
    subprocess.run([*command, text], check=True)


def read_texts(path):
    return [tuple(line.split("|", 1)) for line in Path(path).read_text().splitlines() if "|" in line]
