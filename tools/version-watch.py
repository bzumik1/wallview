#!/usr/bin/env python3
import argparse
import hashlib
import http.client
import json
import lzma
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
USER_AGENT = "wallview-version-watch"
BOT = "github-actions[bot]"
MARKER = "<!-- version-watch: {} -->"
MARKER_PATTERN = re.compile(r"<!-- version-watch: ([a-z0-9-]+) -->")
HOLD = "<!-- version-watch-hold: {} -->"
HOLD_PATTERN = re.compile(r"<!-- version-watch-hold: ([0-9a-f]{16}) -->")
SAFE_VERSION = re.compile(r"[\w.+~:-]+", re.ASCII)
NETWORK_ERRORS = (OSError, http.client.HTTPException)
NOTIFY_ONLY = "**Notify only.** A new {} is used only after it is proven on the development panel."
FOOTER = "Nothing is upgraded automatically. Update the pin in a pull request and build and test it like any other change."
NOTIFY_ONLY_FOOTER = "Nothing is upgraded automatically. Do not move this pin until the new {} is proven on the development panel."

KERNEL_ORG = "https://cdn.kernel.org/pub/linux/kernel"
LINUX_FIRMWARE_GIT = "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git"
BUILDROOT_GIT = "https://gitlab.com/buildroot.org/buildroot.git"
UBOOT_GIT = "https://source.denx.de/u-boot/u-boot.git"
TFA_GIT = "https://github.com/TrustedFirmware-A/trusted-firmware-a.git"
CONAN = "https://conan.silabs.net/v2/conans"
SDK_NOTES = "https://docs.silabs.com/sisdk-release-notes/{}/sisdk-release-notes-overview/"
RKBIN_FILES = (("bin/rk33", r"px30_[\w.+-]+"), ("RKBOOT", r"PX30MINIALL\.ini"), ("tools", r"boot_merger"))


@dataclass
class Pin:
    path: str
    name: str
    value: str


@dataclass
class Result:
    key: str
    name: str
    pinned: str
    newest: str
    behind: bool
    pins: list
    links: list
    notes: list = field(default_factory=list)
    notify_only: str = ""
    tracks_head: bool = False
    hold: str = ""
    close_comment: str = ""

    @property
    def title(self):
        return f"{self.name}: {self.pinned} → {self.newest}"

    @property
    def hold_id(self):
        return hashlib.sha256((self.hold or self.title).encode()).hexdigest()[:16]


@dataclass
class Action:
    kind: str
    key: str
    number: int = 0
    title: str = ""
    body: str = ""
    comment: str = ""
    reason: str = "completed"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def numeric(version):
    return tuple(int(part) for part in re.findall(r"\d+", version))


def newest_matching(candidates, pattern):
    matches = [candidate for candidate in candidates if re.fullmatch(pattern, candidate)]
    if not matches:
        raise LookupError(f"no upstream version matches {pattern}")
    return max(matches, key=numeric)


def _dpkg_order(text, index):
    if index >= len(text):
        return 0
    char = text[index]
    if char == "~":
        return -1
    if char.isdigit():
        return 0
    if char.isalpha():
        return ord(char)
    return ord(char) + 256


def _dpkg_part_compare(a, b):
    i = j = 0
    while i < len(a) or j < len(b):
        while (i < len(a) and not a[i].isdigit()) or (j < len(b) and not b[j].isdigit()):
            order_a, order_b = _dpkg_order(a, i), _dpkg_order(b, j)
            if order_a != order_b:
                return order_a - order_b
            i += 1
            j += 1
        while i < len(a) and a[i] == "0":
            i += 1
        while j < len(b) and b[j] == "0":
            j += 1
        first_difference = 0
        while i < len(a) and a[i].isdigit() and j < len(b) and b[j].isdigit():
            if not first_difference:
                first_difference = ord(a[i]) - ord(b[j])
            i += 1
            j += 1
        if i < len(a) and a[i].isdigit():
            return 1
        if j < len(b) and b[j].isdigit():
            return -1
        if first_difference:
            return first_difference
    return 0


def debian_compare(a, b):
    def split(version):
        epoch, _, rest = version.partition(":") if ":" in version else ("0", "", version)
        upstream, _, revision = rest.rpartition("-") if "-" in rest else (rest, "", "")
        return int(epoch), upstream, revision

    epoch_a, upstream_a, revision_a = split(a)
    epoch_b, upstream_b, revision_b = split(b)
    if epoch_a != epoch_b:
        return epoch_a - epoch_b
    return _dpkg_part_compare(upstream_a, upstream_b) or _dpkg_part_compare(revision_a, revision_b)


def newest_debian(versions):
    best = None
    for version in versions:
        if best is None or debian_compare(version, best) > 0:
            best = version
    if best is None:
        raise LookupError("package not found")
    return best


def wake_word_key(tag):
    match = re.fullmatch(r"[a-z_]+?_(\d{8})(?:\.(\d+))?", tag)
    return (int(match.group(1)), int(match.group(2) or 0)) if match else (0, 0)


def read(path):
    return (ROOT / path).read_text()


def pin_values(path, pattern, name):
    values = re.findall(pattern, read(path), re.M)
    if not values:
        raise LookupError(f"{name} not found in {path}")
    return [Pin(path, name, value) for value in values]


def workflow_env(path, name):
    return pin_values(path, rf'^\s+{name}:\s*"?([^"\s]+)"?\s*$', name)


def shell_var(path, name):
    return pin_values(path, rf"^{name}=(\S+)$", name)


def make_var(path, name):
    return pin_values(path, rf"^{name}\s*=\s*(\S+)$", name)


def single(pins):
    values = {pin.value for pin in pins}
    if len(values) != 1:
        raise ValueError(f"{pins[0].name} differs in {pins[0].path}: {', '.join(sorted(values))}")
    return pins[0].value


def oldest(pins, key=numeric):
    return min((pin.value for pin in pins), key=key)


def mismatch_note(pins):
    if len({pin.value for pin in pins}) > 1:
        return ["The pins below disagree; the oldest is shown in the title."]
    return []


class SameHostAuthorization(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        redirected = super().redirect_request(request, fp, code, msg, headers, newurl)
        if redirected is not None and urllib.parse.urlsplit(newurl).hostname != urllib.parse.urlsplit(request.full_url).hostname:
            redirected.remove_header("Authorization")
        return redirected


OPENER = urllib.request.build_opener(SameHostAuthorization)


def fetch(request, attempts=3):
    for attempt in range(attempts):
        try:
            with OPENER.open(request, timeout=60) as response:
                return response.read()
        except urllib.error.HTTPError as error:
            if (error.code < 500 and error.code != 429) or attempt == attempts - 1:
                raise
            error.close()
        except NETWORK_ERRORS:
            if attempt == attempts - 1:
                raise
        time.sleep(5 * (attempt + 1))


class Upstream:
    def __init__(self, token=""):
        self.token = token
        self.cache = {}

    def get(self, url, headers=None):
        if url not in self.cache:
            self.cache[url] = fetch(urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(headers or {})}))
        return self.cache[url]

    def text(self, url):
        return self.get(url).decode()

    def json(self, url):
        return json.loads(self.get(url))

    def github(self, path):
        headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        return json.loads(self.get(f"https://api.github.com/{path}", headers))

    def github_head(self, repo):
        branch = self.github(f"repos/{repo}")["default_branch"]
        sha = self.github(f"repos/{repo}/commits/{branch}")["sha"]
        if not re.fullmatch(r"[\w./-]+", branch) or not re.fullmatch(r"[0-9a-f]{40}", sha):
            raise ValueError("unexpected default branch name or head")
        return branch, sha

    def tags(self, url, attempts=2):
        key = ("tags", url)
        for attempt in range(attempts):
            if key in self.cache:
                break
            try:
                output = subprocess.run(
                    ["git", "ls-remote", "--tags", "--refs", url],
                    capture_output=True,
                    text=True,
                    timeout=120,
                    check=True,
                    env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
                ).stdout
                self.cache[key] = [line.split("refs/tags/", 1)[1] for line in output.splitlines() if "refs/tags/" in line]
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                if attempt == attempts - 1:
                    raise
                time.sleep(10)
        return self.cache[key]

    def debian_versions(self, base, suite, package):
        data = lzma.decompress(self.get(f"{base}/dists/{suite}/main/binary-arm64/Packages.xz")).decode()
        prefix = f"Package: {package}\n"
        versions = []
        for stanza in data.split("\n\n"):
            if stanza.startswith(prefix):
                match = re.search(r"^Version: (\S+)$", stanza, re.M)
                if match:
                    versions.append(match.group(1))
        return versions


def linux_kernel(upstream):
    pins = workflow_env(".github/workflows/boot-image.yml", "LINUX_VERSION")
    pinned = single(pins)
    branch = ".".join(pinned.split(".")[:2])
    releases = upstream.json("https://www.kernel.org/releases.json")["releases"]
    listed = [entry for entry in releases if entry["moniker"] in ("stable", "longterm")]
    same = [entry for entry in listed if entry["version"] == branch or entry["version"].startswith(branch + ".")]
    if not same:
        raise LookupError(f"branch {branch} is not listed on kernel.org")
    newest = max((entry["version"] for entry in same), key=numeric)
    notes = ["Update `LINUX_SHA256` in `.github/workflows/boot-image.yml` with the version."]
    if any(entry["iseol"] for entry in same):
        notes.append(f"kernel.org marks {branch} as end of life.")
    major = pinned.split(".")[0]
    links = [
        f"Changelog: {KERNEL_ORG}/v{major}.x/ChangeLog-{newest}",
        "Security: https://lore.kernel.org/linux-cve-announce/",
    ]
    return Result("linux", "Linux kernel", pinned, newest, numeric(newest) > numeric(pinned), pins, links, notes)


def linux_lts(upstream):
    pins = workflow_env(".github/workflows/boot-image.yml", "LINUX_VERSION")
    branch = ".".join(single(pins).split(".")[:2])
    releases = upstream.json("https://www.kernel.org/releases.json")["releases"]
    longterm = [entry for entry in releases if entry["moniker"] == "longterm" and not entry["iseol"]]
    if not longterm:
        raise LookupError("no longterm branch listed on kernel.org")
    best = max(longterm, key=lambda entry: numeric(entry["version"]))
    if not SAFE_VERSION.fullmatch(best["version"]):
        raise ValueError("unexpected version text")
    newest = ".".join(best["version"].split(".")[:2])
    notes = [f"Newest release on that branch: {best['version']}. Moving to a new LTS branch means rebasing the kernel patches in `kernel/patches/`."]
    links = ["Releases: https://www.kernel.org/category/releases.html"]
    return Result("linux-lts", "Linux kernel LTS branch", branch, newest, numeric(newest) > numeric(branch), pins, links, notes)


def linux_firmware(upstream):
    workflow = ".github/workflows/boot-image.yml"
    pins = workflow_env(workflow, "LINUX_FIRMWARE_TAG")
    pinned = single(pins)
    expected = single(workflow_env(workflow, "RTW8723D_FW_SHA256"))
    newest = newest_matching(upstream.tags(LINUX_FIRMWARE_GIT), r"\d{8}")
    behind = False
    hold = ""
    close_comment = ""
    notes = ["The pinned tag supplies only `rtw88/rtw8723d_fw.bin`, so this counts as behind only when that file differs in the newest tag. The Bluetooth firmware is pinned by commit in `tools/fetch-bluetooth-firmware.sh`."]
    if numeric(newest) > numeric(pinned):
        blob = upstream.get(f"{LINUX_FIRMWARE_GIT}/plain/rtw88/rtw8723d_fw.bin?h={newest}")
        if len(blob) < 1024 or blob.lstrip()[:1] == b"<":
            raise ValueError("the firmware download is not a firmware file")
        newest_digest = digest(blob)
        behind = newest_digest != expected
        hold = f"{pinned} {newest_digest}"
        if behind:
            notes.append("It differs in the newest tag; update `RTW8723D_FW_SHA256` with the tag.")
        else:
            close_comment = f"`rtw88/rtw8723d_fw.bin` in `{newest}` is the same as at the pin `{pinned}`; nothing to update. Closing."
    links = [
        f"Changes: {LINUX_FIRMWARE_GIT}/log/?h={newest}",
        f"Wi-Fi firmware history: {LINUX_FIRMWARE_GIT}/log/rtw88/rtw8723d_fw.bin",
    ]
    return Result("linux-firmware", "linux-firmware", pinned, newest, behind, pins, links, notes, hold=hold, close_comment=close_comment)


BUILDROOT_WORKFLOWS = (
    ".github/workflows/rootfs.yml",
    ".github/workflows/boot-image.yml",
    ".github/workflows/bundle.yml",
    ".github/workflows/rauc.yml",
)


def buildroot_pins():
    return [pin for path in BUILDROOT_WORKFLOWS for pin in workflow_env(path, "BUILDROOT_VERSION")]


def buildroot(upstream):
    pins = buildroot_pins()
    pinned = oldest(pins)
    branch = ".".join(pinned.split(".")[:2])
    newest = newest_matching(upstream.tags(BUILDROOT_GIT), re.escape(branch) + r"(\.\d+)?")
    notes = mismatch_note(pins) + ["Update `BUILDROOT_COMMIT` in `.github/workflows/boot-image.yml` with the version."]
    links = [f"Changes: https://gitlab.com/buildroot.org/buildroot/-/blob/{newest}/CHANGES"]
    return Result("buildroot", "Buildroot", pinned, newest, numeric(newest) > numeric(pinned), pins, links, notes)


def buildroot_lts(upstream):
    pins = buildroot_pins()
    branch = ".".join(oldest(pins).split(".")[:2])
    latest = newest_matching(upstream.tags(BUILDROOT_GIT), r"\d{4}\.02(\.\d+)?")
    newest = ".".join(latest.split(".")[:2])
    notes = [f"Newest release on that branch: {latest}. Buildroot's long-term branches are the YYYY.02 releases."]
    if not branch.endswith(".02"):
        notes.append(f"The pinned branch {branch} is not a long-term branch.")
    links = [f"Changes: https://gitlab.com/buildroot.org/buildroot/-/blob/{latest}/CHANGES"]
    return Result("buildroot-lts", "Buildroot LTS branch", branch, newest, numeric(newest) > numeric(branch), pins, links, notes)


def chromium(upstream):
    pin_file = "buildroot/board/wallview/chromium/pin"
    pins = shell_var(pin_file, "SNAPSHOT")
    snapshot = single(pins)
    suite = single(shell_var("tools/build-chromium-root.sh", "SUITE"))
    sources = (("debian", suite), ("debian-security", f"{suite}-security"))
    pinned_versions = []
    newest_versions = []
    for archive, dist in sources:
        pinned_versions += upstream.debian_versions(f"https://snapshot.debian.org/archive/{archive}/{snapshot}", dist, "chromium")
        newest_versions += upstream.debian_versions(f"https://deb.debian.org/{archive}", dist, "chromium")
    pinned = newest_debian(pinned_versions)
    newest = newest_debian(newest_versions)
    notes = [
        f"`chromium` in {suite} and {suite}-security at snapshot `{snapshot}` against the archive today.",
        "The weekly `bump` job of the Chromium root workflow lists every newer package in the tree; follow its issue to update the pin (docs/chromium.md).",
    ]
    links = [
        "Security: https://security-tracker.debian.org/tracker/source-package/chromium",
        "Changelog: https://tracker.debian.org/pkg/chromium",
    ]
    return Result("chromium", "Chromium (Debian)", pinned, newest, debian_compare(newest, pinned) > 0, pins, links, notes)


def builder_sdks(upstream, ref):
    dockerfile = upstream.text(f"https://raw.githubusercontent.com/NabuCasa/silabs-firmware-builder/{ref}/Dockerfile")
    match = re.search(r'^ARG SDK_VERSIONS="([^"]+)"', dockerfile, re.M)
    return [version for version in match.group(1).split() if SAFE_VERSION.fullmatch(version)] if match else []


def stack_versions(upstream, sdk):
    try:
        page = upstream.text(SDK_NOTES.format(sdk))
    except NETWORK_ERRORS:
        return {}
    versions = {}
    for label, stack in (("Zigbee SDK", "EmberZNet"), ("OpenThread SDK", "OpenThread")):
        match = re.search(rf'"text":"{label}"[^}}]*?"docLeafVersion":"([^"]+)"', page)
        if match and SAFE_VERSION.fullmatch(match.group(1)):
            versions[stack] = match.group(1)
    return versions


def sdk_pins():
    manifests = sorted((ROOT / "radio-firmware/manifests").glob("*.yaml"))
    if not manifests:
        raise LookupError("no radio manifests")
    return [
        pin
        for manifest in manifests
        for pin in pin_values(str(manifest.relative_to(ROOT)), r'^sdk:\s*"simplicity_sdk:([^"]+)"', "sdk")
    ]


def simplicity_sdk(upstream):
    pins = sdk_pins()
    pinned = oldest(pins)
    results = upstream.json(f"{CONAN}/search?q=simplicity-sdk*")["results"]
    available = [entry.split("/")[1].split("@")[0] for entry in results if entry.startswith("simplicity-sdk/")]
    newest = newest_matching(available, r"\d{4}\.\d+\.\d+")
    behind = numeric(newest) > numeric(pinned)
    notes = mismatch_note(pins)
    old_stacks = stack_versions(upstream, pinned)
    new_stacks = stack_versions(upstream, newest) if behind else old_stacks
    for stack in ("EmberZNet", "OpenThread"):
        if stack in old_stacks and stack in new_stacks:
            notes.append(f"{stack}: {old_stacks[stack]} → {new_stacks[stack]}.")
    workflow = ".github/workflows/radio-firmware.yml"
    builder_ref = single(workflow_env(workflow, "BUILDER_REF"))
    _, head = upstream.github_head("NabuCasa/silabs-firmware-builder")
    pinned_sdks = builder_sdks(upstream, builder_ref)
    head_sdks = builder_sdks(upstream, head)
    notes.append(f"The pinned builder (`BUILDER_REF` {builder_ref[:12]}) installs SDK {', '.join(pinned_sdks) or 'unknown'}; its head ({head[:12]}) installs {', '.join(head_sdks) or 'unknown'}.")
    links = [f"Release notes: {SDK_NOTES.format(newest)}"]
    return Result("simplicity-sdk", "Simplicity SDK", pinned, newest, behind, pins, links, notes, "radio image")


def compare(upstream, repo, base, head):
    return upstream.github(f"repos/{repo}/compare/{base}...{head}")


def ahead_notes(branch, result):
    notes = [f"`{branch}` is {int(result['ahead_by'])} commits ahead of the pin."]
    if result["status"] not in ("ahead", "identical"):
        notes.append(f"The pin is not an ancestor of `{branch}`.")
    return notes


def silabs_firmware_builder(upstream):
    repo = "NabuCasa/silabs-firmware-builder"
    pins = workflow_env(".github/workflows/radio-firmware.yml", "BUILDER_REF")
    pinned = single(pins)
    branch, head = upstream.github_head(repo)
    result = compare(upstream, repo, pinned, head)
    behind = result["ahead_by"] > 0
    notes = ahead_notes(branch, result)
    links = [f"Changes: https://github.com/{repo}/compare/{pinned[:12]}...{head[:12]}"]
    return Result("silabs-firmware-builder", "silabs-firmware-builder", pinned[:12], head[:12], behind, pins, links, notes, "radio image", True, pinned)


def uboot(upstream):
    pins = shell_var("tools/build-bootloader.sh", "UBOOT_TAG")
    pinned = single(pins)
    newest = newest_matching(upstream.tags(UBOOT_GIT), r"v\d{4}\.\d{2}")
    links = [
        f"Changes: https://source.denx.de/u-boot/u-boot/-/compare/{pinned}...{newest}",
        "Release cycle: https://docs.u-boot.org/en/latest/develop/release_cycle.html",
    ]
    return Result("u-boot", "U-Boot", pinned, newest, numeric(newest) > numeric(pinned), pins, links, [], "boot loader")


def tfa(upstream):
    pins = shell_var("tools/build-bootloader.sh", "TFA_TAG")
    pinned = single(pins)
    newest = newest_matching(upstream.tags(TFA_GIT), r"v\d+\.\d+(\.\d+)?")
    links = [
        "Changelog: https://trustedfirmware-a.readthedocs.io/en/latest/change-log.html",
        "Security: https://trustedfirmware-a.readthedocs.io/en/latest/security_advisories/index.html",
    ]
    return Result("tf-a", "TF-A", pinned, newest, numeric(newest) > numeric(pinned), pins, links, [], "boot loader")


def rkbin_blobs(upstream, repo, ref):
    blobs = {}
    for directory, pattern in RKBIN_FILES:
        entries = upstream.github(f"repos/{repo}/contents/{directory}?ref={ref}")
        if len(entries) >= 1000:
            raise LookupError(f"{directory} lists 1000 entries or more; the contents API may have cut it")
        blobs.update({entry["path"]: entry["sha"] for entry in entries if re.fullmatch(pattern, entry["name"])})
    if not blobs:
        raise LookupError(f"no PX30 files in {repo} at {ref}")
    return blobs


def changed_files(old, new):
    return sorted(path for path in old.keys() | new.keys() if old.get(path) != new.get(path))


def rkbin(upstream):
    repo = "rockchip-linux/rkbin"
    pins = workflow_env(".github/workflows/bootloader.yml", "RKBIN_COMMIT")
    pinned = single(pins)
    branch, head = upstream.github_head(repo)
    result = compare(upstream, repo, pinned, head)
    head_blobs = rkbin_blobs(upstream, repo, head)
    changed = changed_files(rkbin_blobs(upstream, repo, pinned), head_blobs)
    hold = " ".join([pinned] + [f"{path}={head_blobs.get(path, '')}" for path in changed])
    notes = ahead_notes(branch, result)
    if changed:
        notes.append("Files the bootloader build takes that differ: " + ", ".join(f"`{name}`" for name in changed) + ".")
    elif result["ahead_by"]:
        notes.append("None of the files the bootloader build takes (PX30 blobs, `PX30MINIALL.ini`, `boot_merger`) changed.")
    links = [f"Changes: https://github.com/{repo}/compare/{pinned[:12]}...{head[:12]}"]
    return Result("rkbin", "rkbin", pinned[:12], head[:12], bool(changed), pins, links, notes, "boot loader", True, hold)


def rust_pins():
    return (
        pin_values(".github/workflows/rootfs.yml", r"--default-toolchain\s+(\S+)", "--default-toolchain")
        + pin_values(".github/workflows/rauc.yml", r"--default-toolchain\s+(\S+)", "--default-toolchain")
        + workflow_env(".github/workflows/agent.yml", "RUST_TOOLCHAIN")
    )


def rust(upstream):
    pins = rust_pins()
    pinned = oldest(pins)
    manifest = upstream.text("https://static.rust-lang.org/dist/channel-rust-stable.toml")
    match = re.search(r'^\[pkg\.rust\]\nversion = "(\d+\.\d+\.\d+)', manifest, re.M)
    if not match:
        raise LookupError("no rust version in the stable channel manifest")
    newest = match.group(1)
    links = [
        f"Release notes: https://github.com/rust-lang/rust/releases/tag/{newest}",
        "Security: https://blog.rust-lang.org/",
    ]
    return Result("rust", "Rust toolchain", pinned, newest, numeric(newest) > numeric(pinned), pins, links, mismatch_note(pins))


def inter(upstream):
    pins = workflow_env(".github/workflows/panel-ui.yml", "INTER_VERSION")
    pinned = single(pins)
    newest = upstream.github("repos/rsms/inter/releases/latest")["tag_name"].lstrip("v")
    notes = ["The image ships `InterVariable.woff2` from `buildroot/board/wallview/rootfs-overlay/usr/share/wallview/fonts/`; update it with the version."]
    links = [f"Release notes: https://github.com/rsms/inter/releases/tag/v{newest}"]
    return Result("inter", "Inter font", pinned, newest, numeric(newest) > numeric(pinned), pins, links, notes)


def wake_word_pins():
    pins = make_var("buildroot/package/wallview-wake-words/wallview-wake-words.mk", "WALLVIEW_WAKE_WORDS_VERSION")
    return pins + pin_values("tools/voice/fetch-wake-words.sh", r"^release=https://github\.com/kahrendt/microWakeWord/releases/download/(\S+)$", "release")


def wake_words(upstream):
    pins = wake_word_pins()
    pinned = min((pin.value for pin in pins), key=wake_word_key)
    prefix = re.match(r"([a-z_]+?_)\d{8}", pinned).group(1)
    releases = upstream.github("repos/kahrendt/microWakeWord/releases?per_page=100")
    tags = [release["tag_name"] for release in releases if release["tag_name"].startswith(prefix) and not release["draft"]]
    if not tags:
        raise LookupError(f"no {prefix}* release")
    newest = max(tags, key=wake_word_key)
    links = [f"Release: https://github.com/kahrendt/microWakeWord/releases/tag/{newest}"]
    return Result("wake-words", "Wake word model okay_nabu", pinned, newest, wake_word_key(newest) > wake_word_key(pinned), pins, links, mismatch_note(pins))


COMPONENTS = {
    "linux": linux_kernel,
    "linux-lts": linux_lts,
    "linux-firmware": linux_firmware,
    "buildroot": buildroot,
    "buildroot-lts": buildroot_lts,
    "chromium": chromium,
    "simplicity-sdk": simplicity_sdk,
    "silabs-firmware-builder": silabs_firmware_builder,
    "u-boot": uboot,
    "tf-a": tfa,
    "rkbin": rkbin,
    "rust": rust,
    "inter": inter,
    "wake-words": wake_words,
}


def render(result):
    lines = [f"**{result.name}** is pinned at `{result.pinned}`; the newest upstream release is `{result.newest}`.", ""]
    if result.notify_only:
        lines += [NOTIFY_ONLY.format(result.notify_only), ""]
    lines += ["Pinned in:"]
    lines += [f"- `{pin.path}`: `{pin.name}` = `{pin.value}`" for pin in result.pins]
    lines += ["", "Upstream:"] + [f"- {link}" for link in result.links]
    if result.notes:
        lines += ["", "Notes:"] + [f"- {note}" for note in result.notes]
    footer = NOTIFY_ONLY_FOOTER.format(result.notify_only) if result.notify_only else FOOTER
    lines += ["", footer, "", HOLD.format(result.hold_id), MARKER.format(result.key)]
    return "\n".join(lines) + "\n"


def normalized(body):
    return (body or "").replace("\r\n", "\n").rstrip()


def issue_key(issue):
    keys = MARKER_PATTERN.findall(issue.get("body") or "")
    return keys[-1] if keys else None


def stored_pin(issue):
    match = re.search(r"is pinned at `([^`]+)`", normalized(issue.get("body")).split("\n", 1)[0])
    return match.group(1) if match else None


def plan(results, issues, known=(), declined=()):
    by_key = {}
    actions = []
    for issue in sorted(issues, key=lambda issue: issue["number"]):
        key = issue_key(issue)
        if key is None:
            continue
        if key in by_key:
            comment = f"Duplicate of #{by_key[key]['number']}. Closing."
            actions.append(Action("close", key, issue["number"], comment=comment))
        elif known and key not in known:
            comment = "The version watch no longer checks this component. Closing."
            actions.append(Action("close", key, issue["number"], comment=comment))
        else:
            by_key[key] = issue
    for result in results:
        issue = by_key.get(result.key)
        if result.behind:
            body = render(result)
            if issue is None:
                if (result.key, result.hold_id) not in declined:
                    actions.append(Action("create", result.key, title=result.title, body=body))
            elif issue["title"] != result.title or normalized(issue.get("body")) != normalized(body):
                comment = ""
                moved = normalized(issue.get("body")).split("\n", 1)[0] != body.split("\n", 1)[0]
                if moved and (not result.tracks_head or stored_pin(issue) != result.pinned):
                    comment = f"Now `{result.pinned}` → `{result.newest}`."
                actions.append(Action("update", result.key, issue["number"], result.title, body, comment))
        elif issue is not None:
            comment = result.close_comment or f"The pin `{result.pinned}` is no longer behind upstream (newest `{result.newest}`). Closing."
            actions.append(Action("close", result.key, issue["number"], comment=comment))
    return actions


class Issues:
    def __init__(self, repo, token):
        self.repo = repo
        self.token = token

    def request(self, method, path, payload=None):
        data = json.dumps(payload).encode() if payload is not None else None
        request = urllib.request.Request(
            f"https://api.github.com/repos/{self.repo}/{path}",
            data=data,
            method=method,
            headers={
                "Accept": "application/vnd.github+json",
                "Authorization": f"Bearer {self.token}",
                "X-GitHub-Api-Version": "2022-11-28",
                "User-Agent": USER_AGENT,
            },
        )
        return json.loads(fetch(request, attempts=1 if method == "POST" else 3) or b"null")

    def watch_issues(self, state="open"):
        issues = []
        page = 1
        while True:
            batch = self.request("GET", f"issues?state={state}&creator={urllib.parse.quote(BOT)}&per_page=100&page={page}")
            issues += [issue for issue in batch if "pull_request" not in issue and issue["user"]["login"] == BOT]
            if len(batch) < 100:
                return issues
            page += 1

    def apply(self, action):
        if action.kind == "create":
            return self.request("POST", "issues", {"title": action.title, "body": action.body})["number"]
        if action.kind == "update":
            self.request("PATCH", f"issues/{action.number}", {"title": action.title, "body": action.body})
            if action.comment:
                self.request("POST", f"issues/{action.number}/comments", {"body": action.comment})
            return action.number
        self.request("PATCH", f"issues/{action.number}", {"state": "closed", "state_reason": action.reason})
        self.request("POST", f"issues/{action.number}/comments", {"body": action.comment})
        return action.number


def check(upstream, keys):
    results = []
    errors = []
    for key, component in COMPONENTS.items():
        if keys and key not in keys:
            continue
        try:
            result = component(upstream)
            if result.key != key:
                raise ValueError(f"returned the result of {result.key}")
            for value in (result.pinned, result.newest):
                if not SAFE_VERSION.fullmatch(value):
                    raise ValueError("unexpected version text")
            results.append(result)
        except Exception as error:
            errors.append((key, f"{type(error).__name__}: {error}"))
    return results, errors


def writes_allowed(environment):
    return (
        environment.get("GITHUB_ACTIONS") == "true"
        and environment.get("GITHUB_REF") == "refs/heads/main"
        and environment.get("GITHUB_EVENT_NAME") in ("schedule", "workflow_dispatch")
    )


def declined_holds(closed):
    declined = set()
    for issue in closed:
        holds = HOLD_PATTERN.findall(issue.get("body") or "")
        if issue.get("state_reason") == "not_planned" and issue_key(issue) and holds:
            declined.add((issue_key(issue), holds[-1]))
    return declined


def link_chromium_bump(results, issues):
    bump = [issue for issue in issues if issue["title"].startswith("Chromium root: newer Debian packages than pin")]
    for result in results:
        if result.key == "chromium" and bump:
            result.notes.append(f"The bump job's issue: #{bump[0]['number']}.")


def cell(text):
    return text.replace("|", "\\|").replace("\n", " ")


def report(results, errors, lines):
    rows = [(result.name, result.pinned, result.newest, "behind" if result.behind else "current") for result in results]
    rows += [(key, "", "", f"error: {message}") for key, message in errors]
    header = ("component", "pinned", "newest", "state")
    widths = [max(len(row[column]) for row in rows + [header]) for column in range(3)]
    print("\n".join(f"{a:<{widths[0]}}  {b:<{widths[1]}}  {c:<{widths[2]}}  {d}" for a, b, c, d in [header] + rows))
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as handle:
            handle.write("| Component | Pinned | Newest | State |\n|---|---|---|---|\n")
            handle.writelines(f"| {cell(a)} | `{cell(b)}` | `{cell(c)}` | {cell(d)} |\n" for a, b, c, d in rows)
            handle.write("\n" + "".join(f"- {line}\n" for line in lines))


def main():
    parser = argparse.ArgumentParser(description="Compare the upstream versions pinned in the WallView OS image with the newest releases.")
    parser.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""), help="owner/name whose issues to keep in step")
    parser.add_argument("--dry-run", action="store_true", help="print the issue changes instead of making them")
    parser.add_argument("--show-bodies", action="store_true", help="print the issue bodies in a dry run")
    parser.add_argument("components", nargs="*", help=f"check only these components: {', '.join(COMPONENTS)}")
    args = parser.parse_args()
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN") or ""
    unknown = set(args.components) - COMPONENTS.keys()
    if unknown:
        parser.error(f"unknown components: {', '.join(sorted(unknown))}")
    if not args.dry_run and not writes_allowed(os.environ):
        parser.error("only the workflow on main keeps the issues in step, as github-actions[bot]; use --dry-run here")
    if not args.dry_run and not (args.repo and token):
        parser.error("keeping issues in step needs --repo and GITHUB_TOKEN; use --dry-run to only print")
    results, errors = check(Upstream(token), set(args.components))
    issues = []
    declined = set()
    lines = [] if args.repo and token else ["no --repo or token: planned as if no watch issue were open"]
    listed = True
    if args.repo and token:
        try:
            issues = Issues(args.repo, token).watch_issues()
            declined = declined_holds(Issues(args.repo, token).watch_issues("closed"))
        except (*NETWORK_ERRORS, KeyError, ValueError) as error:
            errors.append(("issues", f"could not list the issues: {error}"))
            lines.append("issues: could not be listed; nothing changed")
            listed = False
    link_chromium_bump(results, issues)
    actions = plan(results, issues, COMPONENTS.keys(), declined) if listed else []
    if listed and not actions:
        lines.append("issues: nothing to change")
    for action in actions:
        target = f"#{action.number}" if action.number else "new issue"
        label = action.title or action.comment
        if args.dry_run:
            lines.append(f"would {action.kind} {target}: {label}")
            if args.show_bodies and action.body:
                lines[-1] += "\n    " + action.body.rstrip().replace("\n", "\n    ")
            continue
        try:
            number = Issues(args.repo, token).apply(action)
        except (*NETWORK_ERRORS, KeyError, ValueError) as error:
            errors.append((action.key, f"could not {action.kind} {target}: {error}"))
        else:
            lines.append(f"{action.kind}d #{number}: {label}")
    report(results, errors, [line.split("\n", 1)[0] for line in lines])
    print("\n" + "\n".join(lines))
    for key, message in errors:
        print(f"error: {key}: {message}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
