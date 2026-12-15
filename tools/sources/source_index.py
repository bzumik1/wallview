import argparse
import configparser
import hashlib
import json
import re
import stat
import subprocess
import tarfile
from pathlib import Path

JOBS = {
    "boot": {"wallview.tar.zst", "linux.tar.zst"},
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


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON key")
    return result


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def regular(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size,
            f"expected a nonempty independent file: {path}")
    return info.st_size


def archive_report(path):
    names = set()
    leaves = set()
    parents = set()
    report = {}
    with subprocess.Popen(["zstd", "-qdc", "--", path], stdout=subprocess.PIPE) as proc:
        with proc.stdout as stream, tarfile.open(fileobj=stream, mode="r|") as archive:
            for entry in archive:
                name = entry.name
                parts = name.split("/")
                require(not {"", ".", ".."}.intersection(parts) and "\\" not in name
                        and name not in names, f"unsafe or duplicate member: {name}")
                names.add(name)
                parents.update("/".join(parts[:i]) for i in range(1, len(parts)))
                if entry.isdir():
                    continue
                leaves.add(name)
                if entry.issym():
                    target = entry.linkname.rstrip("/").split("/")
                    up = 0
                    while target and target[0] == "..":
                        up += 1
                        target.pop(0)
                    require(up < len(parts) and target and "" not in target
                            and ".." not in target and "\\" not in entry.linkname,
                            f"unsafe link: {name}")
                else:
                    require(entry.isfile(), f"unexpected member type: {name}")
                    if name in {"legal-info/README", "image.sha256", "wallview.commit"}:
                        require(entry.size <= 4 * 1024 * 1024, "oversized report")
                        report[name] = archive.extractfile(entry).read().decode()
            require(leaves and not parents.intersection(leaves), f"invalid tree: {path}")
            while block := archive.fileobj.read(65536):
                require(not block.strip(b"\0"), f"trailing archive data: {path}")
        require(proc.wait() == 0, f"invalid compressed archive: {path}")
    return report


def check_identity(directory, identity):
    for name in ("BUILD-INFO.json", "rauc-info.json"):
        data = json.loads((directory / name).read_bytes(), object_pairs_hook=unique)
        if name == "BUILD-INFO.json":
            require(data["identity"] == identity, "build identity mismatch")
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
    identity = index["identity"]
    version = identity["version"]
    require(re.fullmatch(r"[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)\.dev(0|[1-9][0-9]*)", version)
            and re.fullmatch(r"[a-f0-9]{40}", identity["commit"])
            and identity["profile"] == "dev-without-radio-firmware", "invalid identity")
    jobs = index["jobs"]
    require(set(jobs) == JOBS.keys(), "missing or unexpected job")
    objects = index["objects"]
    require({"boot", "initramfs", "rootfs", "chromium", "slot"} <= objects.keys(),
            "missing intermediate digest")
    files = {}
    warnings = {}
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
            path = directory / name
            require(regular(path) == metadata["bytes"] and digest(path) == metadata["sha256"],
                    f"size or digest mismatch: {name}")
            require(re.fullmatch(r"https://[^\s]+", metadata["url"]), "missing URL")
            files[name] = metadata
            if name.endswith(".tar.zst"):
                report = archive_report(path)
                if name.endswith("-legal-info.tar.zst"):
                    image = {"initramfs": "rootfs.tar", "rootfs": "rootfs.erofs"}[job]
                    require(report.get("wallview.commit") == identity["commit"] + "\n"
                            and report.get("image.sha256") == objects[job]["sha256"] + "  " + image + "\n",
                            f"mismatched Buildroot record: {job}")
                    readme = report.get("legal-info/README", "")
                    require(readme.strip(), f"missing report: {name}")
                    warnings[name] = {line for line in readme.splitlines()
                                      if line.startswith("WARNING:")}
    expected = files.keys() | (set() if create else GENERATED)
    require({p.name for p in directory.iterdir()} == expected, "unexpected staging contents")
    check_identity(directory, identity)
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
