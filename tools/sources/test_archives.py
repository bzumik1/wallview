import gzip
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from archives import BOARD, DTS, ROOT, buildroot, check_boot, digest, git, revision, verify_record


def write(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)


class Archives(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.commit = git(ROOT, "rev-parse", "HEAD").decode().strip()

    def test_device_trees(self):
        boot = self.work
        linux = boot / "linux"
        write(boot / "commit", self.commit)
        for src, dst in [(".config", "kernel.config"), ("arch/arm64/boot/Image", "Image"),
                         (DTS / f"{BOARD}.dtb", f"{BOARD}.dtb")]:
            write(linux / src, dst)
            write(boot / dst, dst)
        write(boot / "boot/wallview.dtb", f"{BOARD}.dtb")
        write(boot / "cmdline", "test")
        write(boot / "vendor.dtb", "resource")
        ramdisk = subprocess.check_output(["cpio", "-o", "-H", "newc"], cwd=boot,
                                          input=b"./boot/wallview.dtb\n")
        (boot / "initramfs.cpio.gz").write_bytes(gzip.compress(ramdisk))
        subprocess.run([sys.executable, "-I", ROOT / "tools/mkbootimg.py", "--kernel", "Image",
                        "--ramdisk", "initramfs.cpio.gz", "--dtb", "vendor.dtb", "--cmdline",
                        "test", "--output", "recovery-wallview.img"], cwd=boot, check=True)
        check_boot(boot, linux, self.commit)
        write(boot / "vendor.dtb", "changed")
        with self.assertRaisesRegex(ValueError, "RSCE"):
            check_boot(boot, linux, self.commit)
        write(boot / f"{BOARD}.dtb", "changed")
        write(linux / DTS / f"{BOARD}.dtb", "changed")
        with self.assertRaisesRegex(ValueError, "ramdisk"):
            check_boot(boot, linux, self.commit)

    def test_records(self):
        repo = self.work / "br"
        repo.mkdir()
        git(repo, "init", "-q")
        write(repo / "source/file", "test")
        (repo / "absolute").symlink_to("/etc/example")
        (repo / "relative").symlink_to("source/")
        git(repo, "add", ".")
        git(repo, "-c", "user.name=test", "-c", "user.email=test@example.invalid",
            "commit", "--no-gpg-sign", "-qm", "fixture")
        br = revision(repo)
        for job, image in (("initramfs", "rootfs.tar"), ("rootfs", "rootfs.erofs")):
            out = self.work / job
            record = out / f"{job}-sources"
            legal = record / "legal-info"
            write(out / "images" / image, job)
            write(record / "image.sha256", f"{digest(out / 'images' / image)}  {image}\n")
            write(record / "buildroot.commit", br + "\n")
            write(record / "wallview.commit", self.commit + "\n")
            for path in (record / "busybox.config", out / "build/busybox-1/.config"):
                write(path, "busybox")
            for path in (out / ".config", legal / "buildroot.config"):
                write(path, "# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set\n")
            config = (ROOT / "buildroot/configs/wallview_defconfig").read_text()
            write(out / "wallview-no-radio_defconfig",
                  config.replace("BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE=y",
                                 "# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set"))
            for name in ("README", "manifest.csv", "host-manifest.csv", "sources/series",
                         "host-sources/archive", "licenses/COPYING", "host-licenses/COPYING"):
                write(legal / name, name)
            write(legal / "legal-info.sha256", "".join(
                f"{digest(p)}  {p.relative_to(legal)}\n" for p in legal.rglob("*") if p.is_file()))
            write(record / "SHA256SUMS", "".join(f"{digest(record / n)}  {n}\n" for n in
                  ("./buildroot.commit", "./wallview.commit", "image.sha256",
                   "busybox.config", "legal-info/legal-info.sha256")))
            buildroot(self.work, job, out, repo, self.commit)
            path = self.work / f"{job}-buildroot.tar.zst"
            links = subprocess.check_output(["bsdtar", "-xOf", path, "buildroot-absolute-links.json"])
            self.assertEqual(json.loads(links), {"absolute": "/etc/example"})
            write(legal / "sources/series", "different patch order")
            with self.assertRaisesRegex(ValueError, "legal-info"):
                verify_record(record, out, job, self.commit, br)
            write(out / "images" / image, "replaced")
            with self.assertRaisesRegex(ValueError, "image mismatch"):
                verify_record(record, out, job, self.commit, br)


if __name__ == "__main__":
    unittest.main()
