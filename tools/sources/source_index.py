import argparse
import configparser
import hashlib
import json
import re
import stat
import subprocess
import tarfile
from datetime import datetime
from pathlib import Path, PurePosixPath

JOBS = {
    "boot": {"wallview.tar.zst", "linux.tar.zst", "itead-rsce.tar.zst"},
    "initramfs": {"initramfs-buildroot.tar.zst", "initramfs-legal-info.tar.zst"},
    "rootfs": {"rootfs-buildroot.tar.zst", "rootfs-legal-info.tar.zst"},
    "runtime": {"runtime-sources.tar.zst", "relink.tar.zst"},
    "application": {"cargo.tar.zst", "assets.tar.zst"},
    "chromium": {"chromium-sources.json"},
    "notices": {"LICENSES.tar.zst", "NOTICES.txt"},
    "bundle": {"BUILD-INFO.json", "manifest.raucm", "rauc-info.json", "os-release",
               "BUILD.md", "INSTALL.md"},
}
GENERATED = {"SOURCE-INDEX.json", "SHA256SUMS"}
SHA256 = r"[0-9a-f]{64}"
ITEAD = "7da873a2a40b54383cd5966dcee1d08fad90cb7d"
RSCE = "8ed6b1b15a281806569155cd85a4e192daa2741c20180aded255b743cfdfabe2"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate key")
    return result


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def regular(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size,
            f"expected a nonempty independent file: {path}")
    return info.st_size


PACKAGE = Path("buildroot/package/wallview-radio-firmware")
PINS = PACKAGE / "wallview-radio-firmware.hash"
REPORTS = {"revision", "commit", "boot.sha256", "legal-info/README", "image.sha256", "wallview.commit", "buildroot.commit",
           "buildroot.config", "legal-info/buildroot.config", "kernel.config", "busybox.config",
           "wallview-no-radio_defconfig", "cmdline", f"wallview/{PINS}"}
LEDGERS = {"legal-info/legal-info.sha256", "SHA256SUMS"}
CARGO_FILES = {"agent/Cargo.lock", "agent/Cargo.toml", "ui/Cargo.lock", "ui/Cargo.toml",
               "agent/build.rs", str(PINS)}
REQUIRED_INPUTS = CARGO_FILES | {
    "agent/proto/LICENSE", "agent/proto/api.proto", "agent/proto/api_options.proto",
    "agent/notices/VOICE.md", "agent/notices/KISS-FFT.txt", "agent/notices/SpeexDSP.txt",
    "agent/notices/TensorFlow-LICENSE.txt"}
BOOT_FILES = {"Image", "initramfs.cpio.gz", "vendor.dtb", "px30-itead-nspanel-pro.dtb",
              "recovery-wallview.img"}


def check_revision(record, commit):
    match = re.fullmatch(r"([0-9a-f]{40}) ([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:"
                         r"[0-9]{2}[+-][0-9]{2}:[0-5][0-9])\n", record)
    require(match and match[1] == commit, "missing or wrong project revision")
    try:
        datetime.fromisoformat(match[2])
    except ValueError as error:
        raise ValueError("invalid project revision timestamp") from error


def boot_hashes(record):
    hashes = {}
    for line in record.splitlines(keepends=True):
        match = re.fullmatch(rf"({SHA256})  ([a-zA-Z0-9.-]+)\n", line)
        require(match and match[2] not in hashes, "invalid or duplicate boot record")
        hashes[match[2]] = match[1]
    require(hashes.keys() == BOOT_FILES, "incomplete or unexpected boot record")
    return hashes


def radio_pins(text, recipe):
    names = re.findall(r"^\s*(?:WALLVIEW_RADIO_FIRMWARE_SOURCE = )?([\w.-]+\.gbl)$", recipe, re.M)
    pins = {}
    for line in text.splitlines():
        match = re.fullmatch(rf"sha256 +({SHA256}) +([\w.-]+\.gbl)", line)
        require(match and match[2] not in pins, "invalid or duplicate radio pin")
        pins[match[2]] = match[1]
    require(len(names) == len(set(pins.values())) == 2 and set(names) == pins.keys(),
            "need distinct pins for both radio images")
    return pins


def reviewed_pins():
    root = Path(__file__).resolve().parents[2]
    return radio_pins((root / PINS).read_text(),
                      (root / PACKAGE / "wallview-radio-firmware.mk").read_text())


def check_paths(text):
    require(not re.search(r"/(?:Users|home|private|tmp|var/tmp|var/folders|root)/", text),
            "private build path")
    for path in re.findall(r'^BR2_(?:DEFCONFIG|DL_DIR|HOST_DIR|EXTERNAL[^=]*)="(/[^"]*)"', text, re.M):
        require(path.startswith("/build/") and ".." not in path.split("/"), "unexpected build path")


def scan_report(stream, ledger=False):
    checksum = hashlib.sha256()
    paths = set()
    tail = b""
    read = stream.readline if ledger else stream.read
    while block := read(65536):
        checksum.update(block)
        window = tail + block
        check_paths(window.decode("utf-8", errors="replace"))
        tail = window[-32:]
        if ledger:
            match = re.fullmatch(rb"[0-9a-f]{64}  (?:\./)?([^\r\n]+)\n", block)
            require(match and match[1] not in paths, "malformed or duplicate checksum path")
            paths.add(match[1])
    return checksum.hexdigest()


def generated_report(archive, name):
    return (name in LEDGERS or name in {"legal-info/manifest.csv", "legal-info/host-manifest.csv"}
            or name.endswith("-absolute-links.json")
            or (archive in {"runtime-sources.tar.zst", "relink.tar.zst"}
                and name.endswith((".map", ".map.txt"))))


def check_builds(builds):
    require(builds.keys() == {"initramfs", "rootfs"}, "missing build records")
    paths = []
    for build in builds.values():
        require(re.fullmatch(r"[a-f0-9]{40}", build["commit"])
                and build["restored"] is False, "invalid revision or restored build")
        for key in ("output", "downloads"):
            path = PurePosixPath(build[key])
            require(path.is_relative_to("/build") and ".." not in path.parts
                    and all(not path.is_relative_to(p) and not p.is_relative_to(path) for p in paths),
                    "expected separate build and download directories under /build")
            paths.append(path)


def archive_report(path, pins=None):
    if pins is None:
        pins = reviewed_pins()
    names = set()
    leaves = set()
    parents = set()
    report = {"inputs": {}}
    with subprocess.Popen(["zstd", "-qdc", "--", path], stdout=subprocess.PIPE) as proc:
        with proc.stdout as stream, tarfile.open(fileobj=stream, mode="r|") as archive:
            for entry in archive:
                name = entry.name
                parts = name.split("/")
                require(not {"", ".", ".."}.intersection(parts) and "\\" not in name
                        and name not in names, f"unsafe or duplicate member: {name}")
                require(not name.lower().endswith(".gbl"), "unexpected radio filename")
                prefix, _, relative = name.partition("/")
                shared = (path.name == "cargo.tar.zst" and prefix == "inputs") or (
                    path.name == "wallview.tar.zst" and prefix == "wallview" and
                    (relative in CARGO_FILES or relative.startswith(("agent/notices/", "agent/proto/"))))
                scan = generated_report(path.name, name)
                require(not entry.issym() or not (shared or name in REPORTS or scan),
                        f"expected regular input: {name}")
                names.add(name)
                parents.update("/".join(parts[:i]) for i in range(1, len(parts)))
                if entry.isdir():
                    continue
                leaves.add(name)
                if entry.issym():
                    target = entry.linkname.split("/")
                    up = 0
                    while target and target[0] == "..":
                        up += 1
                        target.pop(0)
                    require(up < len(parts) and target and "" not in target
                            and ".." not in target and "\\" not in entry.linkname,
                            f"unsafe link: {name}")
                else:
                    require(entry.isfile(), f"unexpected member type: {name}")
                    data = archive.extractfile(entry)
                    if name in REPORTS:
                        require(entry.size <= 4 * 1024 * 1024, "oversized report")
                        raw = data.read()
                        report[name] = raw.decode()
                        check_paths(report[name])
                        checksum = hashlib.sha256(raw).hexdigest()
                    elif scan:
                        checksum = scan_report(data, name in LEDGERS)
                    else:
                        checksum = hashlib.file_digest(data, "sha256").hexdigest()
                    if shared:
                        report["inputs"][relative] = checksum
                    require(checksum not in pins.values(), f"unexpected radio content: {name}")
            require(leaves and not parents.intersection(leaves), f"invalid tree: {path}")
            while block := archive.fileobj.read(65536):
                require(not block.strip(b"\0"), f"trailing archive data: {path}")
        require(proc.wait() == 0, f"invalid compressed archive: {path}")
    return report


def check_identity(directory, identity, builds):
    for name in ("BUILD-INFO.json", "rauc-info.json"):
        data = json.loads((directory / name).read_bytes(), object_pairs_hook=unique)
        if name == "BUILD-INFO.json":
            require(data["identity"] == identity and data["builds"] == builds, "build identity mismatch")
        else:
            require(data["version"] == identity["version"]
                    and data["compatible"] == "wallview-nspanel-pro-86", "RAUC mismatch")
    manifest = configparser.ConfigParser(interpolation=None)
    manifest.read_string((directory / "manifest.raucm").read_text())
    require(manifest["update"]["version"] == identity["version"]
            and manifest["update"]["build"] == identity["commit"]
            and manifest["meta.wallview"]["commit"] == identity["commit"]
            and manifest["meta.wallview"]["variant"] == "dev", "manifest mismatch")
    os_release = (directory / "os-release").read_text()
    for key, value in {"ID": "wallview", "VERSION_ID": identity["version"],
                       "WALLVIEW_VARIANT": "dev"}.items():
        require(re.findall(rf"^{key}=(.*)$", os_release, re.M) in ([value], [f'"{value}"']),
                f"os-release mismatch: {key}")


def validate(directory, receipt, pin, create=False):
    require(not directory.is_symlink() and directory.is_dir(), "invalid staging directory")
    regular(receipt)
    raw = receipt.read_bytes()
    require(hashlib.sha256(raw).hexdigest() == pin, "unapproved receipt")
    index = json.loads(raw, object_pairs_hook=unique)
    check_paths(json.dumps(index))
    builds = index["builds"]
    check_builds(builds)
    pins = reviewed_pins()
    identity = index["identity"]
    version = identity["version"]
    require(re.fullmatch(r"[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)\.dev(0|[1-9][0-9]*)", version)
            and re.fullmatch(r"[a-f0-9]{40}", identity["commit"])
            and identity["profile"] == "dev-without-radio-firmware", "invalid identity")
    jobs = index["jobs"]
    require(set(jobs) == JOBS.keys(), "missing or unexpected job")
    objects = index["objects"]
    require({"boot", "ramdisk-dtb", "rsce-dtb", "initramfs", "rootfs", "chromium", "slot"} <= objects.keys(),
            "missing intermediate digest")
    resource = objects["rsce-dtb"]
    require(resource["source"] == "itead-rsce.tar.zst" and resource["source_commit"] == ITEAD
            and resource["sha256"] == RSCE and objects["ramdisk-dtb"]["sha256"] != RSCE,
            "wrong boot resource")
    files = {}
    warnings = {}
    inputs = {}
    for job, required in JOBS.items():
        record = jobs[job]
        require(record["identity"] == identity, f"wrong build: {job}")
        outputs = record["files"]
        if job == "bundle":
            required = required | {f"wallview-{version}.raucb"}
        require(required <= outputs.keys(), f"missing required file: {job}")
        for name, metadata in outputs.items():
            require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9+_.-]*", name)
                    and name not in files and name not in GENERATED, f"invalid file: {name}")
            require(not name.lower().endswith(".gbl") and metadata["sha256"] not in pins.values(),
                    "unexpected radio file")
            path = directory / name
            require(regular(path) == metadata["bytes"] and digest(path) == metadata["sha256"],
                    f"size or digest mismatch: {name}")
            require(re.fullmatch(r"https://[^\s]+", metadata["url"]), "missing URL")
            files[name] = metadata
            if name.endswith(".tar.zst"):
                report = archive_report(path, pins)
                if name in {"wallview.tar.zst", "cargo.tar.zst"}:
                    inputs[name] = report["inputs"]
                if name == "cargo.tar.zst":
                    require(report.get("wallview.commit") == identity["commit"] + "\n",
                            "missing or wrong Cargo checkout")
                if name == "wallview.tar.zst":
                    check_revision(report.get("revision", ""), identity["commit"])
                    require(report.get(f"wallview/{PINS}") ==
                            (Path(__file__).resolve().parents[2] / PINS).read_text(),
                            "project radio pins differ")
                if name == "linux.tar.zst":
                    require(report.get("commit") == identity["commit"] + "\n", "wrong kernel checkout")
                    hashes = boot_hashes(report.get("boot.sha256", ""))
                    for file, key in (("vendor.dtb", "rsce-dtb"),
                                      ("px30-itead-nspanel-pro.dtb", "ramdisk-dtb"),
                                      ("recovery-wallview.img", "boot")):
                        require(hashes.get(file) == objects[key]["sha256"], f"wrong boot input: {file}")
                if job in builds and name in JOBS[job]:
                    require(report.get("buildroot.commit") == builds[job]["commit"] + "\n"
                            and report.get("wallview.commit") == identity["commit"] + "\n",
                            f"unexpected checkout for {job}")
                if name.endswith("-legal-info.tar.zst"):
                    image = {"initramfs": "rootfs.tar", "rootfs": "rootfs.erofs"}[job]
                    require(report.get("wallview.commit") == identity["commit"] + "\n"
                            and report.get("image.sha256") == objects[job]["sha256"] + "  " + image + "\n",
                            f"mismatched Buildroot record: {job}")
                    readme = report.get("legal-info/README", "")
                    require(readme.strip(), f"missing report: {name}")
                    warnings[name] = {line for line in readme.splitlines()
                                      if line.startswith("WARNING:")}
    require(REQUIRED_INPUTS <= inputs["cargo.tar.zst"].keys()
            and inputs["cargo.tar.zst"] == inputs["wallview.tar.zst"],
            "missing or inconsistent Cargo inputs")
    expected = files.keys() | (set() if create else GENERATED)
    require({p.name for p in directory.iterdir()} == expected, "unexpected staging contents")
    check_identity(directory, identity, builds)
    for name in files:
        if name in JOBS["bundle"] or name.lower().endswith((".txt", ".json", ".csv", ".md", ".map", ".sha256")):
            with (directory / name).open("rb") as stream:
                scan_report(stream)
    for item in [*files.values(), *objects.values()]:
        require(re.fullmatch(SHA256, item["sha256"]), "invalid digest")
        for field in ("package", "license", "source", "notices", "patches", "config", "scripts"):
            require(isinstance(item[field], str) and item[field].strip(), f"missing {field}")
        for field in ("source", "notices"):
            require(item[field] in files, f"missing referenced {field}")
    require(index["remedies"].keys() == warnings.keys(), "wrong reports")
    for name, lines in warnings.items():
        remedies = index["remedies"][name]
        require(remedies.keys() == lines, f"unresolved or stale warning: {name}")
        for remedy in remedies.values():
            require(remedy["explanation"].strip() and remedy["file"] in files,
                    "missing remedy or evidence")
    content = (json.dumps(index, indent=2, sort_keys=True) + "\n").encode()
    sums = {name: data["sha256"] for name, data in files.items()}
    sums["SOURCE-INDEX.json"] = hashlib.sha256(content).hexdigest()
    checksums = "".join(f"{sums[name]}  {name}\n" for name in sorted(sums)).encode()
    for name, data in (("SOURCE-INDEX.json", content), ("SHA256SUMS", checksums)):
        path = directory / name
        if create:
            with path.open("xb") as stream:
                stream.write(data)
        else:
            regular(path)
            require(path.read_bytes() == data, f"invalid {name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["create", "check"])
    parser.add_argument("directory", type=Path)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("sha256")
    args = parser.parse_args()
    try:
        validate(args.directory, args.receipt, args.sha256, args.action == "create")
    except (OSError, ValueError, TypeError, KeyError, AttributeError, tarfile.TarError,
            configparser.Error) as error:
        parser.exit(1, f"source-index: {error}\n")
