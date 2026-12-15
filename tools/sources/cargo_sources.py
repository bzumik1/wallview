import argparse
import hashlib
import json
import os
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path

from archives import ROOT, add, pack, put, revision, tree
from source_index import digest, require

PROJECTS = ("agent", "ui")
TARGET = "aarch64-unknown-linux-gnu"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def locked():
    crates = {}
    for project in PROJECTS:
        lock = tomllib.loads((ROOT / project / "Cargo.lock").read_text())
        for package in lock["package"]:
            if "source" not in package:
                require(package["name"] == f"wallview-{project}", "unexpected path package")
                continue
            require(package["source"] == REGISTRY, "unsupported dependency source")
            name = package["name"] + "-" + package["version"]
            checksum = package["checksum"]
            require(crates.setdefault(name, checksum) == checksum, f"conflicting lock: {name}")
    return crates


def verify(vendor, crates, cache):
    require({p.name for p in vendor.iterdir()} == crates.keys(), "vendor set differs from locks")
    for name, checksum in crates.items():
        path = vendor / name
        require(not path.is_symlink() and path.is_dir(), f"invalid crate: {name}")
        archives = cache.glob(f"index.crates.io-*/{name}.crate")
        source = next((p for p in archives if digest(p) == checksum), None)
        require(source, f"missing or incorrect cached package: {name}")
        expected = {}
        with tarfile.open(source, "r:gz") as archive:
            for entry in archive:
                if entry.isdir():
                    continue
                require(entry.isfile() and entry.name.startswith(name + "/"),
                        f"unexpected crate entry: {entry.name}")
                if Path(entry.name).name in {".gitignore", ".gitattributes"}:
                    continue
                expected[entry.name[len(name) + 1:]] = hashlib.file_digest(
                    archive.extractfile(entry), "sha256").hexdigest()
        actual = {}
        for file in path.rglob("*"):
            require(not file.is_symlink(), f"unexpected link: {file}")
            if not file.is_dir() and file != path / ".cargo-checksum.json":
                require(file.is_file(), f"unexpected file: {file}")
                actual[file.relative_to(path).as_posix()] = digest(file)
        record = json.loads((path / ".cargo-checksum.json").read_bytes())
        require(actual == expected and record["files"] == expected and record["package"] == checksum,
                f"crate contents differ from locked package: {name}")


def capture(destination):
    commit = revision(ROOT)
    crates = locked()
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    with tempfile.TemporaryDirectory(dir=destination.parent) as temp:
        work = Path(temp)
        config = work / ".cargo/config.toml"
        config.parent.mkdir()
        config.write_bytes(subprocess.check_output([
            "cargo", "vendor", "--frozen", "--versioned-dirs",
            "--manifest-path", ROOT / "agent/Cargo.toml",
            "--sync", ROOT / "ui/Cargo.toml", "vendor"], cwd=work))
        require(tomllib.loads(config.read_text()) == {"source": {
            "crates-io": {"replace-with": "vendored-sources"},
            "vendored-sources": {"directory": "vendor"}}}, "unexpected Cargo source replacement")
        verify(work / "vendor", crates, home / "registry/cache")
        env = {"PATH": os.environ["PATH"], "HOME": os.environ["HOME"],
               "CARGO_HOME": str(work / "empty"), "CARGO_NET_OFFLINE": "true"}
        archive = work / "cargo.tar.zst"
        with pack(archive) as tar:
            tree(tar, ROOT, commit, "inputs", "agent/proto", "agent/notices", "agent/build.rs",
                 "buildroot/package/wallview-radio-firmware/wallview-radio-firmware.hash",
                 *(f"{p}/Cargo.{ext}" for p in PROJECTS for ext in ("toml", "lock")))
            put(tar, "wallview.commit", (commit + "\n").encode())
            put(tar, "cargo-version", subprocess.check_output(["cargo", "--version"]))
            put(tar, "rustc-version", subprocess.check_output(["rustc", "-Vv"]))
            add(tar, ".cargo/config.toml", config)
            for project in PROJECTS:
                manifest = ROOT / project / "Cargo.toml"
                graph = subprocess.check_output([
                    "cargo", "tree", "--frozen", "--manifest-path", manifest,
                    "--target", TARGET, "--edges", "normal,build", "--prefix", "depth",
                    "--format", "{p} [{f}]"], cwd=work, env=env, text=True)
                graph = graph.replace(f" ({manifest.parent})", "")
                require(" (/" not in graph, "unexpected local dependency")
                put(tar, f"{project}-{TARGET}.txt", graph.encode())
            for path in sorted((work / "vendor").rglob("*")):
                if path.is_file():
                    add(tar, path.relative_to(work), path)
        require(revision(ROOT) == commit, "checkout changed")
        destination.mkdir()
        archive.rename(destination / archive.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("destination", type=Path)
    try:
        capture(parser.parse_args().destination)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"cargo-sources: {error}\n")
