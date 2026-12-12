import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time

UI_UID = 1104
KIOSK_UID = 1100
COMPOSITOR_UID = 1102
WAYLAND_GID = 1101
ALLOWLIST = {"wl_compositor", "wl_subcompositor", "xdg_wm_base", "wp_viewporter", "wp_presentation", "zwp_linux_dmabuf_v1", "wl_seat", "wl_output", "wl_shm"}
STATE = {
    "type": "state",
    "panel": {"name": "WallView TEST", "node": "wallview-test", "version": "2026.12.1"},
    "wifi": {"configured": True, "connected": True, "network": "TestNet", "ssid": "TestNet", "signal_dbm": -50.0, "address": "192.0.2.10", "in_range": []},
    "home_assistant": {"origin": None, "api_key": True, "connected": True},
    "time": {"synchronized": False, "source": None, "boot_epoch": None, "zone": None},
    "display": {"on": True},
    "update": {"state": "idle"},
    "problems": {"temperature_sensor": False, "overheating": False, "storage": False},
    "browser": {"connected": False, "page": None},
}

HOLD_MS = 50
VM_MARGIN_MS = 30
failures = []


def check(condition, message):
    print(("ok   " if condition else "FAIL ") + message, flush=True)
    if not condition:
        failures.append(message)
    return condition


def wait(condition, timeout, step=0.1):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = condition()
        if value:
            return value
        time.sleep(step)
    return condition()


class Agent:
    def __init__(self, path):
        self.path = path
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(path)
        os.chown(path, 0, UI_UID)
        os.chmod(path, 0o660)
        self.listener.listen(4)
        self.listener.settimeout(15)
        self.client = None
        self.received = b""

    def accept(self):
        try:
            self.client, _ = self.listener.accept()
            self.received = b""
            return True
        except socket.timeout:
            return False

    def send(self, browser_page, signed_in=None, api_key=True, display=None, clock=None, **browser):
        state = dict(STATE, browser={"connected": browser_page is not None, "page": browser_page, **browser})
        state["home_assistant"] = dict(STATE["home_assistant"], signed_in=signed_in, api_key=api_key)
        if display:
            state["display"] = dict(STATE["display"], **display)
        if clock:
            state["time"] = dict(STATE["time"], synchronized=True, source="ntp", zone=clock)
        self.client.sendall((json.dumps(state) + "\n").encode())

    def messages(self, timeout):
        lines = []
        deadline = time.monotonic() + timeout
        while True:
            *complete, self.received = self.received.split(b"\n")
            lines.extend(json.loads(line) for line in complete if line)
            left = deadline - time.monotonic()
            if lines or left <= 0:
                return lines
            self.client.settimeout(left)
            try:
                chunk = self.client.recv(4096)
            except socket.timeout:
                chunk = b""
            finally:
                self.client.settimeout(None)
            if not chunk:
                return lines
            self.received += chunk

    def screen_reported(self, name, timeout=5):
        deadline = time.monotonic() + timeout
        last = None
        while time.monotonic() < deadline:
            for message in self.messages(deadline - time.monotonic()):
                if message.get("type") == "screen":
                    last = message.get("name")
            if last == name:
                return True
        return last == name

    def drop(self):
        self.client.close()
        self.client = None

    def close(self):
        if self.client:
            self.client.close()
        self.listener.close()
        os.unlink(self.path)


def stays(condition, duration, step=0.1):
    deadline = time.monotonic() + duration
    while time.monotonic() < deadline:
        if not condition():
            return False
        time.sleep(step)
    return bool(condition())


def heartbeat(path):
    try:
        with open(path) as file:
            return file.read().split()
    except OSError:
        return []


def screen_is(path, name):
    return lambda: (fields := heartbeat(path)) and len(fields) >= 6 and fields[2] == name and fields


def browser_frames(path):
    try:
        with open(path) as file:
            return [int(line.split()[0]) for line in file if line.split()[1:3] == ["browser", "frame"]]
    except OSError:
        return []


def frames_between(path, start, end):
    return sum(1 for at in browser_frames(path) if start <= at <= end)


def log_count(ui_log, text):
    with open(ui_log) as file:
        return file.read().count(text)


def sleep_and_wake(agent, alive, browser_log, ui_log, sleep, clock, screen, surface, label):
    drawn_before = log_count(ui_log, f"screen {screen}: {surface}")
    agent.send("dashboard", display={"sleep": sleep}, clock=clock)
    check(wait(screen_is(alive, screen), 5), f"sleep {label} shows {screen}")
    check(agent.screen_reported(screen), f"sleep {label} reports the screen {screen} to the agent")
    check(wait(lambda: log_count(ui_log, f"screen {screen}: {surface}") > drawn_before, 5), f"sleep {label} draws the {surface} surface")
    time.sleep(0.3)
    covered = time.monotonic_ns()
    time.sleep(2)
    count = frames_between(browser_log, covered, time.monotonic_ns())
    check(count == 0, f"the browser gets no frame callbacks under {label} ({count} in 2 s)")
    removed_before = log_count(ui_log, "surface removed")
    fading = "the clock" if surface == "clock" else "black"
    fades_before = log_count(ui_log, f"fades {fading} (woken by the agent)")

    def removed():
        return log_count(ui_log, "surface removed") > removed_before

    woken = time.monotonic_ns()
    agent.send("dashboard", display={"sleep": "none"}, clock=clock)
    time.sleep(max(0, woken / 1e9 + 0.8 - time.monotonic()))
    sampled = (time.monotonic_ns() - woken) // 1_000_000
    stayed = not removed()
    check(wait(screen_is(alive, "dashboard"), 5), f"sleep none after {label} shows the dashboard")
    check(agent.screen_reported("dashboard"), f"sleep none after {label} reports the dashboard")
    check(wait(lambda: log_count(ui_log, f"fades {fading} (woken by the agent)") > fades_before, 1), f"the hide after {label} fades {fading}")
    check(stayed, f"the clear surface stays for the touch guard after {label} (looked {sampled} ms after the wake)")
    check(wait(removed, 5), f"sleep none after {label} removes the surface")
    first = next((at for at in browser_frames(browser_log) if at >= woken), None)
    late = None if first is None else (first - woken) / 1e6
    check(late is not None and late <= HOLD_MS + VM_MARGIN_MS,
          f"the browser's first frame after {label} lands during the hold ({'none' if late is None else f'{late:.1f} ms'} after the wake, at most {HOLD_MS} ms hold + {VM_MARGIN_MS} ms VM margin)")
    time.sleep(0.5)
    after = time.monotonic_ns()
    time.sleep(1)
    count = frames_between(browser_log, after, time.monotonic_ns())
    check(count > 10, f"the browser draws again after {label} ({count} frames in 1 s)")


def main():
    target, ui_binary, fonts = (os.path.realpath(path) for path in sys.argv[1:4])
    work = tempfile.mkdtemp(prefix="cage-ui-", dir=os.path.join(target, "tmp"))
    os.chmod(work, 0o755)
    inside = "/tmp/" + os.path.basename(work)
    processes = []
    agent = None
    try:
        shutil.copy(ui_binary, os.path.join(work, "wallview-ui"))
        shutil.copytree(fonts, os.path.join(work, "fonts"))
        runtime = os.path.join(work, "compositor")
        os.mkdir(runtime, 0o750)
        os.chown(runtime, COMPOSITOR_UID, WAYLAND_GID)
        ui_directory = os.path.join(work, "ui")
        os.mkdir(ui_directory, 0o755)
        os.chown(ui_directory, UI_UID, UI_UID)
        for name in ("proc", "dev", "sys"):
            subprocess.run(["mount", "--rbind", "/" + name, os.path.join(target, name)], check=True)

        def chroot(user, groups, command, environment, log):
            full = ["/usr/sbin/chroot", f"--userspec={user}:{user if user != COMPOSITOR_UID else WAYLAND_GID}", f"--groups={groups}", target, *command]
            variables = dict(variable.split("=", 1) for variable in environment)
            process = subprocess.Popen(full, env=variables, stdout=open(os.path.join(work, log), "w"), stderr=subprocess.STDOUT, preexec_fn=lambda: os.umask(0o007))
            processes.append(process)
            return process

        cage = chroot(COMPOSITOR_UID, str(WAYLAND_GID), ["/usr/bin/cage"], [
            f"XDG_RUNTIME_DIR={inside}/compositor", "WLR_BACKENDS=headless", "WLR_RENDERER=pixman", "WLR_HEADLESS_OUTPUTS=1",
            "WLR_LIBINPUT_NO_DEVICES=1", f"CAGE_UI_UID={UI_UID}", "PATH=/usr/bin:/bin"], "cage.log")
        if not check(wait(lambda: os.path.exists(os.path.join(runtime, "wayland-0")), 10), "cage makes its socket"):
            return
        os.chmod(runtime, 0o750)
        agent = Agent(os.path.join(work, "ui.sock"))
        ui_environment = [f"XDG_RUNTIME_DIR={inside}/ui", f"WAYLAND_DISPLAY={inside}/compositor/wayland-0", "PATH=/usr/bin:/bin"]
        ui = chroot(UI_UID, str(WAYLAND_GID), [f"{inside}/wallview-ui", "run", f"{inside}/fonts", f"{inside}/ui.sock", f"{inside}/ui/ui.alive", "cs"], ui_environment, "ui.log")
        alive = os.path.join(ui_directory, "ui.alive")
        check(agent.accept(), "wallview-ui connects to the agent socket")
        fields = wait(screen_is(alive, "boot"), 10)
        check(bool(fields) and fields[3:5] == ["software", "1"], f"the heartbeat shows boot, software presenter, Wayland connected ({fields})")
        agent.send(None)
        check(stays(screen_is(alive, "boot"), 3), "no page loaded keeps boot")
        agent.send("dashboard")
        check(wait(screen_is(alive, "dashboard"), 5), "a loaded dashboard removes the surface")
        browser = subprocess.run(["/usr/sbin/chroot", f"--userspec={KIOSK_UID}:{KIOSK_UID}", f"--groups={WAYLAND_GID}", target, f"{inside}/wallview-ui", "spike-browser", "-", "1"],
                                 env={"XDG_RUNTIME_DIR": f"{inside}/compositor", "WAYLAND_DISPLAY": f"{inside}/compositor/wayland-0"},
                                 capture_output=True, text=True, timeout=30)
        listed = next((line.split()[-1] for line in browser.stdout.splitlines() if " browser globals " in line), "")
        browser_globals = set(listed.split(",")) - {""}
        check(bool(browser_globals) and browser_globals <= ALLOWLIST, f"the browser uid sees only the allowlist ({sorted(browser_globals)})")
        check({"wl_compositor", "xdg_wm_base", "wl_shm"} <= browser_globals, "the browser uid still sees what it needs to draw")
        agent.send("authorize")
        check(stays(screen_is(alive, "dashboard"), 3), "the login page stays uncovered while the sign-in marker is unknown")
        agent.send("local", signed_in=False)
        check(wait(screen_is(alive, "setup"), 5), "setup step 3 covers the launcher")
        agent.send("authorize", signed_in=False)
        check(stays(screen_is(alive, "setup"), 3), "setup step 3 covers the login page")
        agent.send("authorize", signed_in=True)
        check(stays(screen_is(alive, "setup"), 3), "the first sign-in keeps setup on the login page")
        agent.send("hand-over", signed_in=True)
        check(stays(screen_is(alive, "setup"), 3), "the pair page of the first sign-in keeps setup")
        agent.send("dashboard", signed_in=True)
        check(wait(screen_is(alive, "dashboard"), 5), "the dashboard after the first sign-in removes setup")
        agent.send("authorize", signed_in=True)
        check(wait(screen_is(alive, "signed-out"), 5), "the login page after a sign-in shows signed out")
        agent.send("hand-over", signed_in=True)
        check(stays(screen_is(alive, "signed-out"), 3), "the pair page of a new sign-in keeps signed out")
        agent.send("dashboard", signed_in=True)
        check(wait(screen_is(alive, "dashboard"), 5), "the dashboard after a new sign-in removes signed out")
        agent.send("hand-over", signed_in=True)
        check(wait(screen_is(alive, "signed-out"), 5), "the pair page of a sign-in whose login page did not load shows signed out")
        agent.send("dashboard", signed_in=True)
        check(wait(screen_is(alive, "dashboard"), 5), "the dashboard after that sign-in removes signed out")
        agent.send("dashboard", signed_in=True, stalled=True, failing=True)
        check(stays(screen_is(alive, "dashboard"), 3), "a stalled or failing browser does not cover a page that shows")
        agent.send("error", signed_in=True)
        check(wait(screen_is(alive, "dashboard-problem"), 5), "an error page shows the dashboard problem")
        agent.send("authorize", api_key=False)
        check(wait(screen_is(alive, "setup"), 5), "setup step 2 covers the login page while the sign-in marker is unknown")
        agent.send("local", signed_in=True, api_key=False)
        check(stays(screen_is(alive, "setup"), 3), "setup step 2 covers the launcher while the marker is still set")
        agent.send(None, signed_in=False, stalled=True)
        check(stays(screen_is(alive, "setup"), 3), "setup ranks above a browser without a page, which waits for browser-allowed")
        agent.send("error", signed_in=False)
        check(wait(screen_is(alive, "dashboard-problem"), 5), "an error page during setup shows the dashboard problem, not the raw page")
        agent.send("dashboard", signed_in=False)
        check(wait(screen_is(alive, "dashboard"), 5), "a dashboard during setup removes the surface")
        agent.send("dashboard", signed_in=True)
        time.sleep(1.5)
        agent.send("hand-over", signed_in=True)
        check(wait(screen_is(alive, "setup"), 5), "a first sign-in written while a dashboard was still reported keeps setup on the pair page")
        agent.send("error", signed_in=False)
        check(wait(screen_is(alive, "dashboard-problem"), 5), "an error page with the marker removed shows the dashboard problem")
        agent.send(None, signed_in=True)
        check(wait(screen_is(alive, "setup"), 5), "the first sign-in after setup keeps setup while no page is loaded")
        agent.send("dashboard", signed_in=True)
        check(wait(screen_is(alive, "dashboard"), 5), "the dashboard ends the first sign-in")
        agent.send(None, signed_in=True)
        check(wait(screen_is(alive, "boot"), 5), "a browser without a page shows boot")
        agent.send(None, signed_in=True, stalled=True)
        check(wait(screen_is(alive, "dashboard-problem"), 5), "a stalled browser shows the dashboard problem")
        agent.send(None)
        check(wait(screen_is(alive, "boot"), 5), "a browser restart shows boot again")
        agent.drop()
        check(agent.accept(), "wallview-ui reconnects after the agent goes away")
        agent.send("dashboard")
        check(wait(screen_is(alive, "dashboard"), 5), "facts flow again after the reconnect")
        check(agent.screen_reported("dashboard"), "the screen is reported again after the reconnect")
        browser_log = os.path.join(work, "browser.log")
        stand_in = subprocess.Popen(["/usr/sbin/chroot", f"--userspec={KIOSK_UID}:{KIOSK_UID}", f"--groups={WAYLAND_GID}", target, f"{inside}/wallview-ui", "spike-browser", "-", "60"],
                                    env={"XDG_RUNTIME_DIR": f"{inside}/compositor", "WAYLAND_DISPLAY": f"{inside}/compositor/wayland-0"},
                                    stdout=open(browser_log, "w"), stderr=subprocess.STDOUT)
        processes.append(stand_in)
        check(wait(lambda: len(browser_frames(browser_log)) > 30, 10), "the stand-in browser draws on its frame callbacks")
        ui_log = os.path.join(work, "ui.log")
        sleep_and_wake(agent, alive, browser_log, ui_log, "clock", "UTC0", "screensaver", "clock", "clock")
        sleep_and_wake(agent, alive, browser_log, ui_log, "clock", None, "screensaver", "black", "clock without the time")
        sleep_and_wake(agent, alive, browser_log, ui_log, "black", None, "display-off", "black", "black")
        sleep_and_wake(agent, alive, browser_log, ui_log, "off", None, "display-off", "black", "off")
        agent.send("dashboard", display={"sleep": "clock"}, clock="UTC0")
        check(wait(screen_is(alive, "screensaver"), 5), "the clock shows again")
        agent.send("dashboard", display={"sleep": "off"}, clock="UTC0")
        check(wait(screen_is(alive, "display-off"), 5), "display off replaces the clock")
        time.sleep(0.3)
        covered = time.monotonic_ns()
        time.sleep(1)
        check(frames_between(browser_log, covered, time.monotonic_ns()) == 0, "the browser stays covered from the clock to display off")
        fading_before = log_count(ui_log, "uncovers the browser and fades")
        stopped_before = log_count(ui_log, "the hide stops in the fade")
        agent.send("dashboard", display={"sleep": "none"}, clock="UTC0")
        check(wait(lambda: log_count(ui_log, "uncovers the browser and fades") > fading_before, 1, 0.01), "the surface starts to fade")
        time.sleep(0.06)
        agent.send("dashboard", display={"sleep": "black"}, clock="UTC0")
        check(wait(lambda: log_count(ui_log, "the hide stops in the fade") > stopped_before, 1), "a sleep during the fade stops it")
        check(wait(screen_is(alive, "display-off"), 5), "a sleep during the fade covers the browser again")
        time.sleep(0.5)
        covered = time.monotonic_ns()
        time.sleep(1)
        check(frames_between(browser_log, covered, time.monotonic_ns()) == 0, "the browser is covered again after a fade was stopped")
        agent.send("dashboard", display={"sleep": "none"}, clock="UTC0")
        check(wait(screen_is(alive, "dashboard"), 5), "the dashboard is back")
        stand_in.terminate()
        stand_in.wait(timeout=10)
        check(ui.poll() is None, "wallview-ui is still running")
        cage.terminate()
        cage.wait(timeout=10)
        code = ui.wait(timeout=10) if wait(lambda: ui.poll() is not None, 10) else None
        check(code not in (None, 0), f"wallview-ui exits with an error when cage goes away ({code})")
        with open(os.path.join(work, "ui.log")) as file:
            log = file.read()
        check("presentation clock is not CLOCK_MONOTONIC" not in log, "the presentation clock is CLOCK_MONOTONIC")
        print(log[-1500:])
    finally:
        if failures:
            for name in ("cage.log", "ui.log", "browser.log"):
                try:
                    with open(os.path.join(work, name), errors="replace") as file:
                        print(f"--- {name}\n{file.read()[-1500:]}")
                except OSError:
                    pass
        for process in processes:
            if process.poll() is None:
                process.kill()
                process.wait()
        if agent:
            agent.close()
        for name in ("sys", "dev", "proc"):
            subprocess.run(["umount", "-R", os.path.join(target, name)], check=False)
        shutil.rmtree(work, ignore_errors=True)
    if failures:
        print(f"{len(failures)} failed")
        sys.exit(1)
    print("all passed")


if __name__ == "__main__":
    main()
