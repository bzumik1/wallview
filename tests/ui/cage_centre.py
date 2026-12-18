import os
import shutil
import signal
import struct
import sys
import time
import zlib

import cage_ui
from cage_ui import KIOSK_UID, UI_UID, WAYLAND_GID, Agent, Probe, Rig, check, heartbeat, log_count, screen_is, spawn, wait

SWITCH = "data/wallview/control-centre"
OUTPUT = "480x480"
CLOSE = (240, 447)
CYCLES = 50
WIFI_GRACE = 20
OFFLINE_AFTER = 24
MAPPING_LIMIT = 4

VOICE_LISTENING = b'{"type":"voice","mode":"button","muted":false,"microphone":"speech","run":12,"follow_up":false,"phase":"listening","outcome":null}\n'
VOICE_IDLE = b'{"type":"voice","mode":"button","muted":false,"microphone":null,"run":0,"follow_up":false,"phase":"idle","outcome":null}\n'


def parse_dump(text):
    views = []
    for line in text.splitlines():
        words = line.split()
        if words[0] == "view":
            views.append({"name": words[1], "ui": words[3] == "1", "at": (int(words[5]), int(words[6])), "surfaces": {}})
        elif words[0] == "surface":
            views[-1]["surfaces"][words[1]] = {
                "mapped": words[3] == "1",
                "buffer": words[5] == "1",
                "size": (int(words[7]), int(words[8])),
                "input": tuple(int(value) for value in words[10:14]),
            }
    return views


def png(path, ppm):
    with open(ppm, "rb") as file:
        header = file.read(64).split(b"\n", 3)
        file.seek(len(b"\n".join(header[:3])) + 1)
        width, height = (int(value) for value in header[1].split())
        pixels = file.read(width * height * 3)
    rows = b"".join(b"\0" + pixels[y * width * 3:(y + 1) * width * 3] for y in range(height))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    with open(path, "wb") as file:
        file.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def frames(probe):
    return [int(event.split()[1]) for event in probe.events() if event.startswith("frame ")]


def frames_in(probe, start, end):
    return sum(1 for at in frames(probe) if start <= at <= end)


def quiet_frames(probe, seconds):
    start = time.monotonic_ns()
    time.sleep(seconds)
    return frames_in(probe, start, time.monotonic_ns())


def touches(probe):
    return sum(probe.count(kind) for kind in ("touch-down", "touch-motion", "touch-up", "touch-cancel"))


def resources(process):
    pid = process.pid
    with open(f"/proc/{pid}/maps") as file:
        mappings = sum(1 for line in file if "memfd:" in line)
    return {"fds": len(os.listdir(f"/proc/{pid}/fd")), "mappings": mappings}


class Scene:
    def __init__(self, target, probe, ui_binary, fonts, switch):
        self.target = target
        self.switch_path = os.path.join(target, SWITCH)
        self.made = []
        self.rig = None
        try:
            self.create(switch)
            self.rig = Rig(target, probe, output=OUTPUT)
            work = self.rig.work
            self.work = work
            self.inside = self.rig.inside
            shutil.copy(ui_binary, os.path.join(work, "wallview-ui"))
            shutil.copytree(fonts, os.path.join(work, "fonts"))
            self.ui_directory = os.path.join(work, "ui")
            os.mkdir(self.ui_directory, 0o755)
            os.chown(self.ui_directory, UI_UID, UI_UID)
            self.alive = os.path.join(self.ui_directory, "ui.alive")
            self.agent = Agent(os.path.join(work, "ui.sock"))
            self.agent.log = []
            self.ui = None
            self.ui_log = None
            self.browser = None
        except BaseException:
            self.close()
            raise

    def create(self, switch):
        directory = os.path.dirname(self.switch_path)
        missing = []
        probe_directory = directory
        while not os.path.isdir(probe_directory):
            missing.append(probe_directory)
            probe_directory = os.path.dirname(probe_directory)
        if os.path.exists(self.switch_path):
            raise SystemExit(f"{self.switch_path} exists: refusing to overwrite it")
        for path in reversed(missing):
            os.mkdir(path)
            os.chmod(path, 0o755)
            self.made.append(path)
        if switch is not None:
            with open(self.switch_path, "w") as file:
                file.write(f"{switch}\n")
            os.chmod(self.switch_path, 0o644)
            self.made.append(self.switch_path)

    def start_ui(self, log="ui.log"):
        if os.path.exists(self.alive):
            os.unlink(self.alive)
        environment = [f"XDG_RUNTIME_DIR={self.inside}/ui", f"WAYLAND_DISPLAY={self.inside}/compositor/wayland-0", "PATH=/usr/bin:/bin"]
        command = [f"{self.inside}/wallview-ui", "run", f"{self.inside}/fonts", f"{self.inside}/ui.sock", f"{self.inside}/ui/ui.alive", "cs"]
        self.ui = spawn(self.target, self.work, self.rig.processes, UI_UID, str(WAYLAND_GID), command, environment, log)
        self.ui_log = os.path.join(self.work, log)
        return self.agent.accept()

    def start_browser(self, name="browser"):
        self.browser = Probe(self.rig, name, KIOSK_UID, 480, 480)
        mapped = wait(self.browser.mapped, 10)
        self.browser.send("animate")
        return mapped

    def stop_browser(self):
        self.browser.process.kill()
        self.browser.process.wait()
        self.rig.probes.remove(self.browser)

    def stop_ui(self):
        self.ui.send_signal(signal.SIGKILL)
        self.ui.wait()

    def count(self, text):
        return log_count(self.ui_log, text)

    def total(self, text):
        return sum(log_count(os.path.join(self.work, name), text) for name in ("ui.log", "ui2.log") if os.path.exists(os.path.join(self.work, name)))

    def drain(self):
        while True:
            lines = self.agent.messages(0.05)
            if not lines:
                return
            self.agent.log.extend(lines)

    def screens(self):
        self.drain()
        names = [message["name"] for message in self.agent.log if message.get("type") == "screen"]
        return [name for index, name in enumerate(names) if index == 0 or names[index - 1] != name]

    def send(self, page, **facts):
        self.agent.send(page, **facts)

    def raw(self, line):
        self.agent.client.sendall(line)

    def dump(self):
        host = os.path.join(self.work, "compositor", "dump")
        if os.path.exists(host):
            os.unlink(host)
        self.rig.inject(f"dump {self.inside}/compositor/dump")

        def complete():
            try:
                with open(host) as file:
                    text = file.read()
            except OSError:
                return None
            return text if text.endswith("end\n") else None

        text = wait(complete, 3)
        return parse_dump(text) if text else None

    def ui_view(self):
        views = self.dump() or []
        return next((view for view in views if view["ui"]), None)

    def root(self):
        view = self.ui_view()
        return view["surfaces"][view["name"]] if view else None

    def layers(self):
        view = self.ui_view()
        return [surface for name, surface in view["surfaces"].items() if name != view["name"]] if view else []

    def strip_back(self, timeout=3):
        def back():
            root = self.root()
            return root is not None and root["size"] == (480, 12) and root["input"] == (0, 0, 480, 12)

        return wait(back, timeout)

    def covering(self, timeout=3):
        def covers():
            root = self.root()
            return root is not None and root["size"] == (480, 480) and root["input"] == (0, 0, 480, 480)

        return wait(covers, timeout)

    def down(self, finger, x, y):
        self.rig.inject(f"touch down {finger} {x} {y}", "touch frame")

    def move(self, finger, x, y):
        self.rig.inject(f"touch motion {finger} {x} {y}", "touch frame")

    def up(self, finger=0):
        self.rig.inject(f"touch up {finger}", "touch frame")

    def cancel(self, finger=0):
        self.rig.inject(f"touch cancel {finger}", "touch frame")

    def drag(self, x, y0, y1, step, interval=0.016, finger=0):
        self.down(finger, x, y0)
        y = y0
        while y != y1:
            y = min(y + step, y1) if y1 > y0 else max(y - step, y1)
            time.sleep(interval)
            self.move(finger, x, y)

    def pull(self, to=300, step=13):
        self.drag(240, 3, to, step)
        time.sleep(0.12)
        self.up()

    def tap(self, x, y, finger=0):
        self.down(finger, x, y)
        time.sleep(0.05)
        self.up(finger)

    def swipe_up(self, start=CLOSE[1], to=330, step=9):
        self.drag(CLOSE[0], start, to, step)
        time.sleep(0.12)
        self.up()

    def open(self):
        before = self.count("control-centre: opened")
        self.pull()
        return wait(lambda: self.count("control-centre: opened") > before, 3) and wait(lambda: self.covering(0.1), 3)

    def close_by_tap(self):
        before = self.count("control-centre: closed,")
        time.sleep(0.15)
        self.tap(*CLOSE)
        return wait(lambda: self.count("control-centre: closed,") > before, 3)

    def close_by_swipe(self):
        before = self.count("control-centre: closed,")
        time.sleep(0.15)
        self.swipe_up()
        return wait(lambda: self.count("control-centre: closed,") > before, 3)

    def close(self):
        agent = getattr(self, "agent", None)
        if agent is not None:
            for sock in (agent.client, agent.listener):
                if sock is not None:
                    sock.close()
        if self.rig is not None:
            self.rig.close()
        for path in reversed(self.made):
            if os.path.isdir(path):
                os.rmdir(path)
            elif os.path.exists(path):
                os.unlink(path)


def start(scene, wait_for="dashboard"):
    check(scene.rig.ready, "cage with the test input makes its socket")
    check(scene.start_ui(), "wallview-ui connects to the agent socket")
    scene.send(None)
    check(wait(screen_is(scene.alive, "boot"), 10), "the UI shows boot")
    check(wait(lambda: "boot" in scene.screens(), 5), "the agent receives the boot screen before sending the dashboard")
    scene.send("dashboard")
    check(wait(screen_is(scene.alive, wait_for), 5), f"a loaded dashboard shows {wait_for}")
    check(scene.start_browser(), "the browser stand-in maps")
    check(wait(lambda: len(frames(scene.browser)) > 30, 10), "the browser stand-in draws on its frame callbacks")
    time.sleep(0.5)


def parity(scene, label):
    record = []
    start(scene)

    def snap(name):
        time.sleep(0.5)
        scene.drain()
        fields = heartbeat(scene.alive)
        record.append((name, tuple(fields[2:5])))

    snap("dashboard")
    check(any(not view["ui"] for view in scene.dump() or []), f"{label}: the compositor dump lists the browser stand-in")
    before = scene.browser.count("touch-down")
    scene.pull()
    time.sleep(0.5)
    check(scene.browser.count("touch-down") == before + 1 and "touch-down 0 240 3" in scene.browser.events(), f"{label}: a pull from the top edge reaches the browser stand-in")
    check(scene.browser.count("touch-motion") > 5 and scene.browser.count("touch-up") == 1, f"{label}: the whole pull reaches the browser stand-in")
    snap("after the pull")
    check(scene.count("control-centre") == 0, f"{label}: the UI says nothing about a control centre")
    scene.send("local", signed_in=False)
    check(wait(screen_is(scene.alive, "setup"), 5), f"{label}: setup appears")
    snap("setup")
    scene.send("dashboard", signed_in=True)
    check(wait(screen_is(scene.alive, "dashboard"), 5), f"{label}: setup disappears")
    snap("setup gone")
    scene.send("dashboard", display={"sleep": "clock"}, clock="UTC0")
    check(wait(screen_is(scene.alive, "screensaver"), 5), f"{label}: the clock appears")
    snap("clock")
    scene.send("dashboard", display={"sleep": "none"}, clock="UTC0")
    check(wait(screen_is(scene.alive, "dashboard"), 5), f"{label}: the clock disappears")
    check(wait(lambda: scene.ui_view() is None, 5), f"{label}: the UI's toplevel is gone after the clock")
    snap("clock gone")
    analog = {"sleep": "clock", "clock_style": "analog"}
    scene.send("dashboard", display=analog, clock="UTC0")
    check(wait(screen_is(scene.alive, "screensaver"), 5), f"{label}: the analog clock appears")
    check(wait(lambda: scene.count("analog clock") > 0, 5), f"{label}: the UI draws the analog clock")
    time.sleep(2.2)
    check(scene.ui.poll() is None and screen_is(scene.alive, "screensaver")(), f"{label}: the analog clock is still showing after a few seconds")
    snap("analog clock")
    scene.send("dashboard", display={"sleep": "none", "clock_style": "analog"}, clock="UTC0")
    check(wait(screen_is(scene.alive, "dashboard"), 5), f"{label}: the analog clock disappears")
    check(wait(lambda: scene.ui_view() is None, 5), f"{label}: the UI's toplevel is gone after the analog clock")
    snap("analog clock gone")
    scene.send("dashboard")
    scene.raw(VOICE_LISTENING)
    check(wait(screen_is(scene.alive, "voice"), 5), f"{label}: the voice screen appears")
    snap("voice")
    scene.raw(VOICE_IDLE)
    check(wait(screen_is(scene.alive, "dashboard"), 8), f"{label}: the voice screen disappears")
    check(wait(lambda: scene.ui_view() is None, 5), f"{label}: the UI's toplevel is gone after the voice screen")
    snap("voice gone")
    scene.send("dashboard", wifi_connected=False)
    check(wait(screen_is(scene.alive, "offline"), OFFLINE_AFTER), f"{label}: the offline screen appears")
    snap("offline")
    scene.send("dashboard")
    check(wait(screen_is(scene.alive, "dashboard"), 8), f"{label}: the offline screen disappears")
    check(wait(lambda: scene.ui_view() is None, 5), f"{label}: the UI's toplevel is gone after the offline screen")
    snap("offline gone")
    check(scene.ui.poll() is None, f"{label}: the UI is still running")
    return record, scene.screens()


def run_parity(target, probe, binary, fonts, switch, label):
    scene = Scene(target, probe, binary, fonts, switch)
    try:
        return parity(scene, label)
    finally:
        report(scene)
        scene.close()


def report(scene):
    if cage_ui.failures:
        for name in ("cage.log", "ui.log", "ui2.log"):
            try:
                with open(os.path.join(scene.work, name), errors="replace") as file:
                    print(f"--- {name}\n{file.read()[-2500:]}")
            except OSError:
                pass


def input_is(scene, region):
    fields = heartbeat(scene.alive)
    return len(fields) == 7 and fields[1] == str(scene.ui.pid) and fields[6] == region


def the_strip(scene):
    root = scene.root()
    check(root is not None and root["size"] == (480, 12) and root["input"] == (0, 0, 480, 12), f"the strip is mapped 480x12 with its input region ({root})")
    layers = scene.layers()
    check(len(layers) == 2 and all(layer["input"] == (0, 0, 0, 0) for layer in layers), f"the sheet and the scrim never take input ({layers})")


def no_harm(scene, label):
    check(scene.ui.poll() is None, f"{label}: the UI is running")
    check(scene.rig.cage.poll() is None, f"{label}: cage is running")
    check(scene.browser.count("keyboard-leave") == 0 and scene.browser.count("keyboard-enter") == 1, f"{label}: the browser never lost the keyboard focus")
    check(scene.browser.configures()[-1].endswith("activated"), f"{label}: the browser is still activated ({scene.browser.configures()[-1]})")


def browser_untouched(scene, label, touched):
    check(touches(scene.browser) == touched, f"{label}: the browser stand-in got no touches ({touches(scene.browser) - touched} extra)")


def gestures(scene, shot):
    start(scene)
    check(wait(lambda: scene.count("the control centre is on") == 1, 5), "the UI logs that the control centre is on")
    check(scene.strip_back(), "the dashboard has the strip")
    the_strip(scene)
    check(input_is(scene, "strip"), "the idle strip reports strip input")
    check(quiet_frames(scene.browser, 1) > 10, "the browser keeps its frame callbacks with the strip")
    touched = touches(scene.browser)
    no_harm(scene, "with the strip")

    scene.down(0, 240, 3)
    check(wait(lambda: input_is(scene, "full"), 0.5, 0.01), "touch-down reports full input before any pull")
    check(scene.covering(), "touch-down alone arms full input")
    scene.up()
    check(scene.strip_back() and wait(lambda: input_is(scene, "strip"), 0.5, 0.01), "a lift immediately restores the strip heartbeat")
    scene.drag(240, 3, 60, 3, 0.02)
    time.sleep(0.15)
    scene.up()
    check(scene.strip_back(), "a short pull returns to the strip")
    check(scene.count("control-centre: opened") == 0, "a short pull does not open the sheet")
    cancelled = scene.count("touch ended: cancel")
    scene.drag(240, 3, 80, 4, 0.02)
    scene.cancel()
    check(wait(lambda: scene.count("touch ended: cancel") > cancelled, 2), "the UI sees the touch cancel")
    check(scene.strip_back(), "a cancelled pull returns to the strip")
    check(input_is(scene, "strip"), "a cancelled pull restores the strip heartbeat")
    scene.up()
    browser_untouched(scene, "short and cancelled pulls", touched)
    scene.down(0, 100, 4)
    time.sleep(2.6)
    check(scene.strip_back(), "a touch in the strip that does not pull for 2.6 s leaves the strip alone")
    check(input_is(scene, "strip"), "the armed timeout returns to strip input")
    scene.up()
    browser_untouched(scene, "a resting touch in the strip", touched)
    scene.tap(300, 3)
    check(scene.strip_back() and touches(scene.browser) == touched, "a tap in the strip does nothing and is not passed on")

    check(scene.open(), "a pull opens the sheet")
    opened = time.monotonic_ns()
    check(input_is(scene, "full"), "the open sheet reports full input")
    layers = scene.layers()
    check(len(layers) == 2 and layers[1]["buffer"] and layers[1]["size"][0] == 480, f"the sheet is painted and 480 px wide ({layers})")
    time.sleep(0.4)
    count = frames_in(scene.browser, opened + 100_000_000, time.monotonic_ns())
    check(count == 0, f"the browser stand-in gets no frame callbacks while the sheet is open ({count})")
    check(quiet_frames(scene.browser, 1.5) == 0, "still none after 1.5 s")
    browser_untouched(scene, "the open sheet", touched)
    no_harm(scene, "with the sheet open")
    scene.rig.inject(f"screenshot {scene.inside}/compositor/shot.ppm")
    shot_path = os.path.join(scene.work, "compositor", "shot.ppm")
    saved = check(wait(lambda: os.path.exists(shot_path) and os.path.getsize(shot_path) > 480 * 480 * 3, 3), "the headless output was saved")
    if saved:
        with open(shot_path, "rb") as file:
            pixels = file.read()[-480 * 480 * 3:]
        colours = len({pixels[index:index + 3] for index in range(0, len(pixels), 3)})
        check(colours >= 8, f"the saved output shows the sheet, not one flat frame ({colours} colours)")
        if shot:
            png(shot, shot_path)
            print(f"screenshot {shot}")

    closed = scene.count("control-centre: closed,")
    scene.tap(240, 168)
    scene.tap(240, 20)
    time.sleep(0.3)
    check(scene.count("control-centre: closed,") == closed and scene.covering(0.5), "a tap beside the controls does not close the sheet")
    browser_untouched(scene, "taps on the sheet", touched)

    scene.down(0, *CLOSE)
    time.sleep(0.05)
    scene.down(1, 100, 300)
    time.sleep(0.05)
    scene.up(1)
    time.sleep(0.05)
    before = scene.count("control-centre: closed,")
    scene.up(0)
    check(wait(lambda: scene.count("control-centre: closed,") > before, 3), "a second finger beside a tap on Close does not stop it closing the sheet")
    check(scene.strip_back(), "the strip is back after Close")
    time.sleep(0.4)
    count = quiet_frames(scene.browser, 1)
    check(count > 10, f"the browser stand-in gets its frame callbacks again ({count} in 1 s)")
    browser_untouched(scene, "a second finger on the sheet", touched)

    check(scene.open(), "a second pull opens the sheet")
    closed = scene.count("control-centre: closed,")
    cancelled = scene.count("touch ended: cancel")
    scene.down(0, *CLOSE)
    time.sleep(0.1)
    scene.cancel()
    time.sleep(0.2)
    scene.up()
    time.sleep(0.3)
    check(scene.count("control-centre: closed,") == closed and scene.covering(0.5), "a cancel of a press on Close keeps the sheet open")
    check(scene.count("touch ended: cancel") == cancelled, "a cancel of a press on Close is not a pull ending")
    browser_untouched(scene, "a cancel on the sheet", touched)
    check(scene.close_by_swipe(), "an upward swipe from Close closes the sheet")
    check(scene.strip_back(), "the strip is back after the swipe")

    ended = scene.count("touch ended: second finger")
    scene.drag(240, 3, 90, 3, 0.02)
    scene.down(1, 100, 300)
    time.sleep(0.2)
    scene.up(1)
    scene.up(0)
    check(wait(lambda: scene.count("touch ended: second finger") > ended, 2), "a second finger during a pull is seen by the UI and ends it")
    check(scene.ui.poll() is None and scene.strip_back(), "the strip is back after a second finger during a pull")
    browser_untouched(scene, "a second finger during a pull", touched)

    check(scene.open(), "the sheet opens again")
    time.sleep(0.15)
    closed = scene.count("control-centre: closed,")
    cancelled = scene.count("touch ended: cancel")
    scene.drag(240, CLOSE[1], 395, 6)
    scene.cancel()
    time.sleep(0.2)
    scene.up()
    check(wait(lambda: scene.count("touch ended: cancel") > cancelled, 2), "the UI sees a cancel during a closing swipe")
    check(wait(lambda: scene.count("control-centre: closed,") > closed, 3) and scene.strip_back(), "a cancel during a closing swipe from Close, 35 dp up, closes the sheet")
    check(scene.ui.poll() is None, "the UI is running")
    browser_untouched(scene, "a cancel during a closing swipe", touched)
    scene.tap(240, 250)
    time.sleep(0.3)
    last = [event for event in scene.browser.events() if event.startswith("touch-")][-2:]
    check(touches(scene.browser) == touched + 2 and last == ["touch-down 0 240 250", "touch-up 0"], f"a tap on the dashboard after the sheet closed reaches the browser stand-in ({last})")
    touched = touches(scene.browser)
    no_harm(scene, "after the first gestures")


def restarts(scene):
    check(scene.open(), "the sheet is open before the browser restarts")
    scene.stop_browser()
    check(scene.start_browser("browser2"), "a new browser stand-in maps while the sheet is open")
    time.sleep(0.5)
    check(scene.covering(1) and scene.ui.poll() is None, "the sheet stays open across the browser restart")
    scene.tap(240, 168)
    time.sleep(0.2)
    check(quiet_frames(scene.browser, 1) == 0 and touches(scene.browser) == 0, "the new browser stand-in gets no frame callbacks and no touches under the open sheet")
    check(scene.browser.count("keyboard-enter") == 1 and scene.browser.count("keyboard-leave") == 0, "the new browser stand-in has the keyboard focus")
    check(scene.close_by_tap(), "Close closes the sheet after the browser restart")
    time.sleep(0.4)
    check(quiet_frames(scene.browser, 1) > 10, "the new browser stand-in gets its frame callbacks after the close")
    no_harm(scene, "after the browser restart")

    check(scene.open(), "the sheet is open before the UI restarts")
    scene.stop_ui()
    time.sleep(0.5)
    check(scene.rig.cage.poll() is None and scene.ui_view() is None, "cage runs on and the UI's toplevel is gone after the UI was killed under the open sheet")
    check(wait(lambda: len(frames(scene.browser)) > 0 and quiet_frames(scene.browser, 1) > 10, 5), "the browser stand-in gets frame callbacks while the UI is away")
    check(scene.start_ui("ui2.log"), "a new UI connects")
    scene.send("dashboard")
    check(wait(screen_is(scene.alive, "dashboard"), 10), "the new UI shows the dashboard")
    check(scene.strip_back(), "the new UI maps the strip")
    check(scene.open(), "the new UI opens the sheet")
    check(scene.close_by_tap(), "and closes it")
    no_harm(scene, "after the UI restart")


def cycles(scene):
    check(scene.strip_back(), "the strip is there before the cycles")
    baseline = None
    failed = 0
    for index in range(CYCLES):
        opened = scene.open()
        closed = scene.close_by_tap() if index % 2 == 0 else scene.close_by_swipe()
        failed += not (opened and closed)
        if index == 4:
            time.sleep(0.5)
            baseline = (resources(scene.ui), resources(scene.rig.cage), resources(scene.browser.process))
        if index % 10 == 9:
            check(scene.strip_back(), f"cycle {index + 1}: the strip is back, not stuck full-size")
    check(failed == 0, f"{CYCLES} open and close cycles ({failed} failed)")
    check(scene.ui.poll() is None and scene.rig.cage.poll() is None, "the UI and cage survived the cycles")
    time.sleep(0.5)
    final = (resources(scene.ui), resources(scene.rig.cage), resources(scene.browser.process))
    for name, before, after in zip(("UI", "cage", "browser stand-in"), baseline, final):
        check(after["fds"] <= before["fds"], f"the {name} has no more file descriptors after the cycles ({before['fds']} after 5, {after['fds']} after {CYCLES})")
        check(after["mappings"] <= before["mappings"] + MAPPING_LIMIT, f"the {name} has no more shared buffers after the cycles ({before['mappings']} after 5, {after['mappings']} after {CYCLES})")
    check(scene.count("control-centre: opened") >= CYCLES and scene.total("no frame callback for commit") == 0, f"every open was logged and no frame callback timed out ({scene.total('no frame callback for commit')})")
    no_harm(scene, "after the cycles")


def native_screens(scene):
    check(scene.open(), "the sheet is open before the voice screen")
    scene.raw(VOICE_LISTENING)
    check(wait(screen_is(scene.alive, "voice"), 5), "the voice screen appears over the open sheet")
    check(wait(lambda: scene.count("closed at once on screen voice") > 0, 3), "the sheet is closed at once for it")
    check(scene.covering(1), "the UI covers the display with the voice screen")
    scene.raw(VOICE_IDLE)
    check(wait(screen_is(scene.alive, "dashboard"), 8), "the dashboard is back after the voice screen")
    check(scene.strip_back(8), "the strip is back after the voice screen")
    no_harm(scene, "after voice over the open sheet")

    scene.down(0, 240, 3)
    for y in range(16, 120, 13):
        scene.move(0, 240, y)
        time.sleep(0.016)
    scene.raw(VOICE_LISTENING)
    check(wait(screen_is(scene.alive, "voice"), 5), "the voice screen appears under a pull in progress")
    scene.up()
    scene.raw(VOICE_IDLE)
    check(wait(screen_is(scene.alive, "dashboard"), 8) and scene.strip_back(8), "the strip is back after voice under a pull")
    check(scene.open() and scene.close_by_tap(), "a pull still works after that, so the sheet buffers were not stuck busy")

    scene.send("dashboard", wifi_connected=False)
    time.sleep(WIFI_GRACE - 2.5)
    check(heartbeat(scene.alive)[2:3] == ["dashboard"], "the dashboard is still showing when the pull starts")
    pulls = scene.count("control-centre: pull after")
    scene.down(0, 240, 3)
    for y in range(6, 300, 3):
        scene.move(0, 240, y)
        time.sleep(0.02)
    check(wait(lambda: scene.count("control-centre: pull after") > pulls, 1), "the pull is under way when the offline screen falls due")
    check(wait(screen_is(scene.alive, "offline"), 5), "the offline screen is chosen while the sheet follows the finger")
    opened = scene.count("control-centre: opened")
    scene.up()
    check(wait(lambda: scene.count("control-centre: opened") > opened, 3) and scene.covering(2), "the sheet opens on top of the offline screen")
    check(scene.close_by_tap(), "Close closes the sheet over the offline screen")
    check(scene.covering(1), "the offline screen is showing")
    check(input_is(scene, "full"), "closing over Offline keeps full input")
    scene.send("dashboard")
    check(wait(screen_is(scene.alive, "dashboard"), 8), "the dashboard returns after the offline screen")
    check(scene.strip_back(8), "the strip is back after the offline screen")
    check(input_is(scene, "strip"), "returning to the dashboard releases full input")
    check(scene.open(), "the sheet is open before the offline screen")
    closed = scene.count("control-centre: closed,")
    scene.send("dashboard", wifi_connected=False)
    check(wait(screen_is(scene.alive, "offline"), OFFLINE_AFTER), "the offline screen is chosen under the open sheet")
    check(scene.covering(1) and scene.count("control-centre: closed,") == closed and scene.count("closed at once on screen offline") == 0, "the sheet stays open on top of it")
    check(scene.close_by_tap(), "Close closes the sheet over the offline screen")
    check(scene.covering(1), "the offline screen is showing")
    check(scene.open() and scene.close_by_swipe(), "the sheet opens and closes over the offline screen")
    scene.send("dashboard")
    check(wait(screen_is(scene.alive, "dashboard"), 8), "the dashboard returns after the offline screen")
    check(scene.strip_back(8), "the strip is back after the offline screen")
    check(scene.open() and scene.close_by_tap(), "a pull works again after the offline screen")
    no_harm(scene, "after the native screens")


def logs_clean(scene):
    for name in ("ui.log", "ui2.log", "cage.log"):
        path = os.path.join(scene.work, name)
        if not os.path.exists(path):
            continue
        with open(path, errors="replace") as file:
            bad = [line.strip() for line in file if "error" in line.lower() or "panicked" in line or "[ERROR]" in line]
        check(not bad, f"{name} has no protocol error, panic or error line ({bad[:3]})")


def run_on(target, probe, binary, fonts, shot):
    scene = Scene(target, probe, binary, fonts, "on")
    try:
        gestures(scene, shot)
        restarts(scene)
        cycles(scene)
        native_screens(scene)
        logs_clean(scene)
    finally:
        report(scene)
        scene.close()


def main():
    target, probe, ui_binary, fonts = (os.path.realpath(path) for path in sys.argv[2:6])
    main_binary = os.path.realpath(sys.argv[6]) if len(sys.argv) > 6 and sys.argv[6] else None
    shot = os.path.realpath(sys.argv[7]) if len(sys.argv) > 7 else None
    runs = {}
    if main_binary:
        runs["main"] = run_parity(target, probe, main_binary, fonts, None, "origin/main")
    runs["missing"] = run_parity(target, probe, ui_binary, fonts, None, "switch missing")
    runs["off"] = run_parity(target, probe, ui_binary, fonts, "off", "switch off")
    first = next(iter(runs.values()))
    for name, run in runs.items():
        check(run == first, f"{name}: the UI's heartbeat at every step and its screen messages are those of {next(iter(runs))}")
        if run != first:
            print(f"--- {name}\n{run}\n--- {next(iter(runs))}\n{first}")
    run_on(target, probe, ui_binary, fonts, shot)
    if cage_ui.failures:
        print(f"{len(cage_ui.failures)} failed")
        sys.exit(1)
    print("all passed")


if __name__ == "__main__":
    main()
