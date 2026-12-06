import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

APP = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(APP))

import build

CLANG = shutil.which("clang")
needs_clang = unittest.skipUnless(CLANG, "clang is not installed")
FLAGS = [f for f in build.CFLAGS if f not in ("-I", str(APP / "include"), "-c")]


def compile_snippet(source, extra=()):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "snippet.c"
        path.write_text(source)
        obj = Path(tmp) / "snippet.o"
        r = subprocess.run([CLANG, *FLAGS, *extra, "-c", str(path), "-o", str(obj)], capture_output=True, text=True)
        if r.returncode:
            raise AssertionError(r.stderr)
        return obj.read_bytes()
