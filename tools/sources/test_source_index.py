import hashlib
import io
import json
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

from source_index import ITEAD, JOBS, PINS, RSCE, archive_report, digest, radio_pins, validate

IDENTITY = {"version": "2026.1.1.dev1", "profile": "dev-without-radio-firmware",
            "commit": "a" * 40}
WARNING = "WARNING: missing upstream source"
METADATA = dict(package="fixture", license="MIT", source="wallview.tar.zst",
                notices="NOTICES.txt", patches="none", config="test", scripts="test",
                sha256="1" * 64)


BOOT = (f"{RSCE}  vendor.dtb\n" + "1" * 64 + "  px30-itead-nspanel-pro.dtb\n"
        + "1" * 64 + "  recovery-wallview.img\n" + "2" * 64 + "  Image\n"
        + "3" * 64 + "  initramfs.cpio.gz")
STAMP = "2026-01-01T10:20:30+01:00"
INPUTS = {name: name for name in (
    "agent/build.rs", "agent/Cargo.lock", "agent/Cargo.toml", "ui/Cargo.lock", "ui/Cargo.toml",
    "agent/proto/LICENSE", "agent/proto/README.md", "agent/proto/api.proto",
    "agent/proto/api_options.proto", "agent/notices/VOICE.md", "agent/notices/KISS-FFT.txt",
    "agent/notices/SpeexDSP.txt", "agent/notices/TensorFlow-LICENSE.txt")}
INPUTS[str(PINS)] = (Path(__file__).resolve().parents[2] / PINS).read_text().rstrip()


def archive(path, image="rootfs.tar", link=None, extra=None):
    entries = {"fixture": "data"}
    if path.name == "wallview.tar.zst":
        entries["revision"] = IDENTITY["commit"] + " " + STAMP
        entries.update({f"wallview/{name}": value for name, value in INPUTS.items()})
    if path.name == "cargo.tar.zst":
        entries["wallview.commit"] = IDENTITY["commit"]
        entries.update({f"inputs/{name}": value for name, value in INPUTS.items()})
    if path.name == "linux.tar.zst":
        entries.update({"boot.sha256": BOOT, "commit": IDENTITY["commit"]})
    if path.name.startswith(("rootfs-", "initramfs-")):
        entries.update({"legal-info/README": WARNING, "wallview.commit": IDENTITY["commit"],
                        "image.sha256": "1" * 64 + "  " + image, "buildroot.commit": "b" * 40})
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w") as tar:
        for name, value in (entries | (extra or {})).items():
            if value is None:
                continue
            info = tarfile.TarInfo(name)
            content = (value + "\n").encode()
            info.size = len(content)
            tar.addfile(info, io.BytesIO(content))
        if link:
            info = tarfile.TarInfo("sub/link")
            info.type, info.linkname = tarfile.SYMTYPE, link
            tar.addfile(info)
    path.write_bytes(subprocess.check_output(["zstd", "-qc"], input=data.getvalue()))


class SourceIndex(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.stage = Path(tmp.name) / "stage"
        self.stage.mkdir()
        self.receipt = self.stage.parent / "reviewed.json"
        self.index = {"identity": IDENTITY, "jobs": {}, "remedies": {}, "objects": {
            name: METADATA for name in ("boot", "ramdisk-dtb", "initramfs", "rootfs", "chromium", "slot")}}
        self.index["objects"]["rsce-dtb"] = dict(
            METADATA, source="itead-rsce.tar.zst", source_commit=ITEAD, sha256=RSCE)
        self.index["builds"] = {
            job: dict(commit="b" * 40, restored=False, output=f"/build/{job}/out",
                      downloads=f"/build/{job}/dl") for job in ("initramfs", "rootfs")}
        version, commit = IDENTITY["version"], IDENTITY["commit"]
        content = {
            "BUILD-INFO.json": json.dumps({"identity": IDENTITY, "builds": self.index["builds"]}),
            "rauc-info.json": json.dumps({"version": version, "compatible": "wallview-nspanel-pro-86"}),
            "os-release": f'ID=wallview\nVERSION_ID="{version}"\nWALLVIEW_VARIANT=dev',
            "manifest.raucm": f"[update]\nversion={version}\nbuild={commit}\n"
                              f"[meta.wallview]\nvariant=dev\ncommit={commit}",
        }
        for job, names in JOBS.items():
            files = {}
            self.index["jobs"][job] = {"identity": IDENTITY.copy(), "files": files}
            if job == "bundle":
                names = names | {f"wallview-{version}.raucb"}
            for name in names:
                path = self.stage / name
                if name.endswith(".tar.zst"):
                    archive(path, "rootfs.erofs" if job == "rootfs" else "rootfs.tar")
                else:
                    path.write_text(content.get(name, name))
                if name.endswith("-legal-info.tar.zst"):
                    self.index["remedies"][name] = {
                        WARNING: {"explanation": "provided separately", "file": f"{job}-buildroot.tar.zst"}}
                files[name] = dict(METADATA, bytes=path.stat().st_size, sha256=digest(path),
                                   url=f"https://example.org/{version}/{name}")

    def create(self):
        self.receipt.write_text(json.dumps(self.index))
        self.pin = digest(self.receipt)
        validate(self.stage, self.receipt, self.pin, True)

    def reject_archive(self, name, extra, reason):
        path = self.stage / name
        original = path.read_bytes()
        archive(path, "rootfs.erofs" if name.startswith("rootfs-") else "rootfs.tar", extra=extra)
        files = {n: m for job in self.index["jobs"].values() for n, m in job["files"].items()}
        files[name].update(bytes=path.stat().st_size, sha256=digest(path))
        self.receipt.write_text(json.dumps(self.index))
        pin = digest(self.receipt)
        with self.subTest(action="create"), self.assertRaisesRegex(ValueError, reason):
            validate(self.stage, self.receipt, pin, True)
        index = self.stage / "SOURCE-INDEX.json"
        sums = self.stage / "SHA256SUMS"
        index.write_text(json.dumps(self.index, indent=2, sort_keys=True) + "\n")
        names = sorted([*files, index.name])
        sums.write_text("".join(f"{digest(self.stage / n)}  {n}\n" for n in names))
        with self.subTest(action="check"), self.assertRaisesRegex(ValueError, reason):
            validate(self.stage, self.receipt, pin)
        index.unlink()
        sums.unlink()
        path.write_bytes(original)
        files[name].update(bytes=len(original), sha256=digest(path))

    def test_stale_cargo(self):
        self.reject_archive("cargo.tar.zst", {"wallview.commit": "c" * 40}, "Cargo checkout")

    def test_stale_project(self):
        self.reject_archive("wallview.tar.zst", {"revision": "c" * 40 + " " + STAMP}, "project revision")

    def test_malformed_duplicate(self):
        self.reject_archive("linux.tar.zst", {"boot.sha256": BOOT + "\nbad  vendor.dtb"}, "boot record")

    def test_manifest_privacy(self):
        self.reject_archive("rootfs-legal-info.tar.zst", {"legal-info/manifest.csv":
                            "fixture,/home/fixture/build"}, "private build path")

    def test_revision_format(self):
        for revision in (None, IDENTITY["commit"], IDENTITY["commit"] + " " + STAMP + " extra",
                         IDENTITY["commit"] + " 2026-02-30T12:00:00+00:00"):
            with self.subTest(revision=revision):
                self.reject_archive("wallview.tar.zst", {"revision": revision}, "project revision")
        self.reject_archive("cargo.tar.zst", {"wallview.commit": None}, "Cargo checkout")

    def test_cargo_copies(self):
        for name, value in (("agent/Cargo.lock", "other"), ("ui/Cargo.toml", None),
                            ("agent/notices/VOICE.md", "changed"), ("agent/proto/extra", "extra")):
            with self.subTest(name=name):
                self.reject_archive("cargo.tar.zst", {"inputs/" + name: value}, "Cargo inputs")

    def test_boot_inventory(self):
        for record in (None, BOOT.split("\n", 1)[1], BOOT.rsplit("\n", 1)[0],
                       BOOT.replace("  Image", "  other"), BOOT + "\n" + "4" * 64 + "  Image"):
            with self.subTest(record=record):
                self.reject_archive("linux.tar.zst", {"boot.sha256": record}, "boot record")

    def test_generated_paths(self):
        for name in ("legal-info/host-manifest.csv", "legal-info/legal-info.sha256", "SHA256SUMS"):
            with self.subTest(name=name):
                self.reject_archive("rootfs-legal-info.tar.zst",
                                    {name: "1" * 64 + "  /home/fixture/build"}, "private build path")
        self.reject_archive("rootfs-buildroot.tar.zst",
                            {"buildroot-absolute-links.json": '{"link":"/home/fixture/build"}'},
                            "private build path")
        self.reject_archive("relink.tar.zst", {"objects/link.map": "x" * 65534 + "/home/fixture/object"},
                            "private build path")

    def test_duplicate_ledger(self):
        line = "1" * 64 + "  file"
        self.reject_archive("rootfs-legal-info.tar.zst",
                            {"SHA256SUMS": line + "\n" + line}, "duplicate checksum path")

    def test_round_trip(self):
        self.create()
        validate(self.stage, self.receipt, self.pin)
        for name in ("SHA256SUMS", "SOURCE-INDEX.json", "wallview.tar.zst", "BUILD.md"):
            path = self.stage / name
            original = path.read_bytes()
            path.write_bytes(original + b"x")
            with self.assertRaises(ValueError):
                validate(self.stage, self.receipt, self.pin)
            path.write_bytes(original)
        self.receipt.write_text("{}")
        with self.assertRaisesRegex(ValueError, "unapproved"):
            validate(self.stage, self.receipt, self.pin)

    def test_missing(self):
        jobs = self.index["jobs"]
        for job in list(jobs):
            record = jobs.pop(job)
            with self.assertRaisesRegex(ValueError, "job"):
                self.create()
            jobs[job] = record
        del jobs["bundle"]["files"]["BUILD.md"]
        with self.assertRaisesRegex(ValueError, "required"):
            self.create()

    def test_unlisted_and_linked(self):
        path = self.stage / "extra"
        path.touch()
        with self.assertRaisesRegex(ValueError, "unexpected staging"):
            self.create()
        path.unlink()
        doc = self.stage / "INSTALL.md"
        doc.rename(path)
        doc.symlink_to(path)
        with self.assertRaisesRegex(ValueError, "independent"):
            self.create()

    def test_unsafe_archive(self):
        path = self.stage / "linux.tar.zst"
        archive(path, link="../../outside")
        self.index["jobs"]["boot"]["files"][path.name].update(
            bytes=path.stat().st_size, sha256=digest(path))
        with self.assertRaisesRegex(ValueError, "unsafe link"):
            self.create()

    def test_wrong_resource(self):
        resource = self.index["objects"]["rsce-dtb"]
        resource["source_commit"] = "0" * 40
        with self.assertRaisesRegex(ValueError, "resource"):
            self.create()
        resource["source_commit"] = ITEAD
        resource["sha256"] = self.index["objects"]["ramdisk-dtb"]["sha256"]
        with self.assertRaisesRegex(ValueError, "resource"):
            self.create()

    def test_boot_record(self):
        self.index["objects"]["ramdisk-dtb"] = dict(METADATA, sha256="2" * 64)
        with self.assertRaisesRegex(ValueError, "wrong boot input"):
            self.create()

    def test_isolation(self):
        builds = self.index["builds"]
        builds["rootfs"]["restored"] = True
        with self.assertRaisesRegex(ValueError, "restored"):
            self.create()
        builds["rootfs"]["restored"] = False
        builds["rootfs"]["downloads"] = builds["initramfs"]["downloads"]
        with self.assertRaisesRegex(ValueError, "separate"):
            self.create()

    def test_private_paths(self):
        path = self.stage / "rootfs-legal-info.tar.zst"
        archive(path, "rootfs.erofs", extra={"legal-info/buildroot.config":
                'BR2_DEFCONFIG="/home/fixture/defconfig"'})
        self.index["jobs"]["rootfs"]["files"][path.name].update(
            bytes=path.stat().st_size, sha256=digest(path))
        with self.assertRaisesRegex(ValueError, "private build path"):
            self.create()

    def test_pins(self):
        recipe = "WALLVIEW_RADIO_FIRMWARE_SOURCE = a.gbl\n b.gbl"
        first = "sha256  " + "1" * 64 + "  a.gbl\n"
        second = "sha256  " + "2" * 64 + "  b.gbl"
        self.assertEqual(len(radio_pins(first + second, recipe)), 2)
        for text in (first, first * 2, first + second[1:], first + second.replace("b.", "c.")):
            with self.assertRaises(ValueError):
                radio_pins(text, recipe)

    def test_renamed_payload(self):
        path = self.stage / "assets.tar.zst"
        pins = {"a.gbl": "a" * 64, "b.gbl": hashlib.sha256(b"payload\n").hexdigest()}
        for name in ("extra.GBL", "renamed", "escaped\nname"):
            archive(path, extra={name: "payload"})
            with self.assertRaisesRegex(ValueError, "unexpected radio"):
                archive_report(path, pins)

    def test_warning(self):
        self.index["remedies"]["rootfs-legal-info.tar.zst"].clear()
        with self.assertRaisesRegex(ValueError, "warning"):
            self.create()

    def test_mixed_jobs(self):
        self.index["jobs"]["rootfs"]["identity"]["commit"] = "b" * 40
        with self.assertRaisesRegex(ValueError, "wrong build"):
            self.create()

    def test_stale_image(self):
        self.index["objects"]["initramfs"] = dict(METADATA, sha256="2" * 64)
        with self.assertRaisesRegex(ValueError, "Buildroot"):
            self.create()


if __name__ == "__main__":
    unittest.main()
