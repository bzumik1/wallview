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

    def accept(self):
        try:
            self.client, _ = self.listener.accept()
            return True
        except socket.timeout:
            return False

    def send(self, browser_page, signed_in=None, api_key=True, **browser):
        state = dict(STATE, browser={"connected": browser_page is not None, "page": browser_page, **browser})
        state["home_assistant"] = dict(STATE["home_assistant"], signed_in=signed_in, api_key=api_key)
        self.client.sendall((json.dumps(state) + "\n").encode())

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
            for name in ("cage.log", "ui.log"):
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
