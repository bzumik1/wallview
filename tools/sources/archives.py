import argparse
import io
import json
import re
import subprocess
import sys
import tarfile
import tempfile
from contextlib import contextmanager
from pathlib import Path

from source_index import archive_report, digest, require

ROOT = Path(__file__).resolve().parents[2]
LOADER = "402160a2c3bcef488cae00e50ee26ca9b9680865"
BOARD = "px30-itead-nspanel-pro"
DTS = Path("arch/arm64/boot/dts/rockchip")
LOGO = Path("drivers/video/logo/logo_linux_clut224.ppm")
PROJECT = ["agent", "ui", "kernel", "initramfs", "buildroot", "tools", "LICENSE",
           "VERSION", "MIN_VERSION", "docs/design/tokens.json", ".github/workflows"]


def git(repo, *args):
    return subprocess.check_output(["git", "-C", repo, *args])


def revision(repo):
    require(not git(repo, "status", "--porcelain", "--untracked-files=all"),
            f"dirty checkout: {repo}")
    return git(repo, "rev-parse", "HEAD").decode().strip()


def put(tar, name, data):
    entry = tarfile.TarInfo(name)
    entry.size = len(data)
    tar.addfile(entry, io.BytesIO(data))


def add(tar, name, path):
    require(path.is_file() and not path.is_symlink(), f"expected file: {path}")
    entry = tarfile.TarInfo(str(name))
    entry.size = path.stat().st_size
    entry.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
    with path.open("rb") as stream:
        tar.addfile(entry, stream)


@contextmanager
def pack(path):
    with path.open("xb") as output, subprocess.Popen(
            ["zstd", "-q", "-T1", "-c"], stdin=subprocess.PIPE, stdout=output) as proc:
        with proc.stdin, tarfile.open(fileobj=proc.stdin, mode="w|") as tar:
            yield tar
        require(proc.wait() == 0, "compression failed")
    archive_report(path)


def tree(tar, repo, commit, prefix, *paths):
    cmd = ["git", "-C", repo, "archive", "--format=tar", commit, "--", *paths]
    links = {}
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
        with proc.stdout, tarfile.open(fileobj=proc.stdout, mode="r|") as source:
            for entry in source:
                if entry.isdir():
                    continue
                require(entry.isfile() or entry.issym(), f"unexpected type: {entry.name}")
                if entry.issym() and entry.linkname.startswith("/"):
                    links[entry.name] = entry.linkname
                    continue
                data = source.extractfile(entry) if entry.isfile() else None
                entry.name = f"{prefix}/{entry.name}"
                entry.pax_headers = {}
                tar.addfile(entry, data)
            proc.stdout.read()
        require(proc.wait() == 0, f"cannot archive {commit}")
    if links:
        put(tar, f"{prefix}-absolute-links.json", json.dumps(links, sort_keys=True).encode())


def check_boot(boot, linux, commit):
    require((boot / "commit").read_text().strip() == commit, "wrong boot checkout")
    for name in ("Image", "cmdline", "kernel.config", "vendor.dtb", f"{BOARD}.dtb"):
        require((boot / name).stat().st_size, f"empty {name}")
    for source, output in [(".config", "kernel.config"), ("arch/arm64/boot/Image", "Image"),
                           (DTS / f"{BOARD}.dtb", f"{BOARD}.dtb")]:
        require(digest(linux / source) == digest(boot / output), f"stale {output}")
    ramdisk = boot / "initramfs.cpio.gz"
    dtb = subprocess.check_output(["bsdtar", "-xOf", ramdisk, "boot/wallview.dtb"])
    require(dtb == (boot / f"{BOARD}.dtb").read_bytes(), "ramdisk DTB mismatch")
    with tempfile.TemporaryDirectory() as work:
        image = Path(work) / "boot.img"
        subprocess.run([sys.executable, "-I", ROOT / "tools/mkbootimg.py", "--kernel",
                        boot / "Image", "--ramdisk", ramdisk, "--dtb", boot / "vendor.dtb",
                        "--cmdline", (boot / "cmdline").read_text(), "--output", image],
                       check=True, stdout=subprocess.DEVNULL)
        require(digest(image) == digest(boot / "recovery-wallview.img"), "boot or RSCE mismatch")


def kernel(tar, linux, upstream, boot, commit):
    check_boot(boot, linux, commit)
    workflow = (ROOT / ".github/workflows/boot-image.yml").read_text()
    pin = re.search(r"^  LINUX_SHA256: ([0-9a-f]{64})$", workflow, re.M)
    require(pin and digest(upstream) == pin[1], "wrong upstream Linux archive")
    add(tar, "linux.tar.xz", upstream)
    for name in ("cmdline", "kernel.config", "commit"):
        add(tar, name, boot / name)
    names = ("Image", "initramfs.cpio.gz", f"{BOARD}.dtb", "vendor.dtb", "recovery-wallview.img")
    put(tar, "boot.sha256", "".join(f"{digest(boot / n)}  {n}\n" for n in names).encode())
    patches = sorted((ROOT / "kernel/patches").glob("*.patch"))
    require(patches, "missing kernel patches")
    put(tar, "patches/series", "".join(p.name + "\n" for p in patches).encode())
    put(tar, "changes", git(ROOT, "log", "--format=%H %cI", "--", "kernel", "tools/build-recovery.sh"))
    changed = {DTS / "Makefile", DTS / f"{BOARD}.dts", LOGO}
    for patch in patches:
        add(tar, f"patches/{patch.name}", patch)
        paths = re.findall(r"^\+\+\+ b/([^\t\n]+)", patch.read_text(), re.M)
        require(paths, f"unsupported patch: {patch}")
        changed.update(map(Path, paths))
    require(digest(linux / LOGO) == digest(ROOT / "kernel/logo/logo_wallview_clut224.ppm")
            and digest(linux / DTS / f"{BOARD}.dts") == digest(ROOT / f"kernel/dts/{BOARD}.dts")
            and f"{BOARD}.dtb" in (linux / DTS / "Makefile").read_text(), "kernel edits missing")
    for path in sorted(changed):
        require(not path.is_absolute() and ".." not in path.parts, "invalid kernel path")
        add(tar, Path("applied") / path, linux / path)


def verify_record(record, output, job, commit, br_commit):
    legal = record / "legal-info"
    image = "rootfs.tar" if job == "initramfs" else "rootfs.erofs"
    for path in (record, *record.rglob("*")):
        require(not path.is_symlink() and (path.is_dir() or path.is_file())
                and path.suffix.lower() != ".gbl", f"unexpected record entry: {path}")
    required = ["buildroot.commit", "wallview.commit", "image.sha256", "busybox.config",
                "legal-info/legal-info.sha256"]
    require({p.name for p in record.iterdir()} ==
            {*required[:4], "legal-info", "SHA256SUMS"}, "unexpected record contents")
    checks = {f"{digest(record / n)}  {('./' if n.endswith('.commit') else '')}{n}"
              for n in required}
    require(checks == set((record / "SHA256SUMS").read_text().splitlines()), "record changed")
    require((record / "buildroot.commit").read_text() == br_commit + "\n"
            and (record / "wallview.commit").read_text() == commit + "\n", "checkout mismatch")
    require((record / "image.sha256").read_text() ==
            f"{digest(output / 'images' / image)}  {image}\n", "image mismatch")
    config = (legal / "buildroot.config").read_bytes()
    busybox, = (output / "build").glob("busybox-*/.config")
    require(config == (output / ".config").read_bytes()
            and b"# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set" in config.splitlines()
            and digest(record / "busybox.config") == digest(busybox), "config mismatch")
    for name in ("README", "manifest.csv", "host-manifest.csv"):
        require((legal / name).stat().st_size, f"empty {name}")
    files = [p for p in legal.rglob("*") if p.is_file() and p != legal / "legal-info.sha256"]
    for folder in ("sources", "licenses", "host-sources", "host-licenses"):
        require(any(legal / folder in p.parents and p.stat().st_size for p in files),
                f"empty {folder}")
    actual = {f"{digest(p)}  {p.relative_to(legal)}" for p in files}
    require(actual == set((legal / "legal-info.sha256").read_text().splitlines()),
            "legal-info changed")
    return [record / n for n in [*required, "SHA256SUMS"]] + files


def buildroot(dest, job, output, repo, commit):
    br_commit = revision(repo)
    record = output / f"{job}-sources"
    files = verify_record(record, output, job, commit, br_commit)
    with pack(dest / f"{job}-legal-info.tar.zst") as tar:
        for path in sorted(files):
            add(tar, path.relative_to(record), path)
    with pack(dest / f"{job}-buildroot.tar.zst") as tar:
        tree(tar, repo, br_commit, "buildroot")
        tree(tar, ROOT, commit, "external", "buildroot")
        for name in ("buildroot.commit", "wallview.commit", "busybox.config"):
            add(tar, name, record / name)
        add(tar, "buildroot.config", record / "legal-info/buildroot.config")
        if job == "rootfs":
            name = "wallview-no-radio_defconfig"
            original = (ROOT / "buildroot/configs/wallview_defconfig").read_bytes()
            expected = original.replace(b"BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE=y\n",
                                        b"# BR2_PACKAGE_WALLVIEW_RADIO_FIRMWARE is not set\n")
            require(expected != original and (output / name).read_bytes() == expected,
                    "wrong generated defconfig")
            put(tar, name, expected)


def collect(args):
    commit = revision(ROOT)
    require(not (ROOT / "local").exists(), "unexpected local inputs")
    with tempfile.TemporaryDirectory(dir=args.dest.parent) as work:
        dest = Path(work)
        with pack(dest / "wallview.tar.zst") as tar:
            tree(tar, ROOT, commit, "wallview", *PROJECT)
            put(tar, "loader/init", git(ROOT, "show", f"{LOADER}:initramfs/init"))
            put(tar, "loader/commit", (LOADER + "\n").encode())
            put(tar, "revision", git(ROOT, "show", "-s", "--format=%H %cI", commit))
        with pack(dest / "linux.tar.zst") as tar:
            kernel(tar, args.linux, args.upstream, args.boot, commit)
        for job in ("initramfs", "rootfs"):
            buildroot(dest, job, getattr(args, job), getattr(args, job + "_br"), commit)
        require(not args.dest.exists(), "destination exists")
        dest.rename(args.dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for arg in ("linux", "upstream", "boot", "initramfs-br", "initramfs", "rootfs-br",
                "rootfs", "dest"):
        parser.add_argument("--" + arg, required=True, type=Path)
    try:
        collect(parser.parse_args())
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"archives: {error}\n")
