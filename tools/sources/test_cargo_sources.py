import json
import tarfile
import tempfile
import unittest
from pathlib import Path

from cargo_sources import digest, put, verify


class Vendor(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.vendor = root / "vendor"
        self.crate = self.vendor / "sample-1.0.0"
        self.crate.mkdir(parents=True)
        self.cache = root / "cache"
        package = self.cache / "index.crates.io-test/sample-1.0.0.crate"
        package.parent.mkdir(parents=True)
        with tarfile.open(package, "w:gz") as tar:
            put(tar, "sample-1.0.0/lib.rs", b"fixture")
        self.lock = {self.crate.name: digest(package)}
        self.source = self.crate / "lib.rs"
        self.source.write_bytes(b"fixture")
        self.record = self.crate / ".cargo-checksum.json"
        self.checksum = {"files": {"lib.rs": digest(self.source)}, "package": digest(package)}
        self.record.write_text(json.dumps(self.checksum))

    def test_locked(self):
        verify(self.vendor, self.lock, self.cache)
        self.lock[self.crate.name] = "0" * 64
        with self.assertRaisesRegex(ValueError, "cached package"):
            verify(self.vendor, self.lock, self.cache)

    def test_altered_source_and_checksum(self):
        self.source.write_bytes(b"change")
        self.checksum["files"]["lib.rs"] = digest(self.source)
        self.record.write_text(json.dumps(self.checksum))
        with self.assertRaisesRegex(ValueError, "contents"):
            verify(self.vendor, self.lock, self.cache)

    def test_extra(self):
        (self.vendor / "unlocked").mkdir()
        with self.assertRaisesRegex(ValueError, "vendor set"):
            verify(self.vendor, self.lock, self.cache)


if __name__ == "__main__":
    unittest.main()
