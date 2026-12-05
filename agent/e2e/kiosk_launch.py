import fcntl
import http.server
import json
import math
import os
import select
import subprocess
import sys
import threading
import time

KIOSK, TREE, POLICIES, WORK = sys.argv[1:5]
PROFILE = os.path.join(WORK, "userdata/browser/chromium")
OUTSIDE = os.path.join(WORK, "outside")
KIOSK_UID = 1100
WAYLAND_GID = 1101
ZOOM_LEVEL = math.log(1.5) / math.log(1.2)
PAGE = b"<!doctype html><title>kiosk launch</title><p>ok</p>"


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_):
        pass


def serve():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def high(fd):
    moved = fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, 20)
    os.close(fd)
    return moved


class Failure(Exception):
    pass


def check(condition, message):
    if not condition:
        raise Failure(message)
    print(f"ok   {message}")


class Browser:
    def __init__(self, url, log, extra=()):
        commands_read, self.commands = map(high, os.pipe())
        self.events, events_write = map(high, os.pipe())
        redirect = f'exec "$@" 3<&{commands_read} 4>&{events_write} {commands_read}<&- {events_write}>&-'
        command = ["bash", "-c", redirect, "bash", KIOSK, "launch", "--tree", TREE, "--profile", PROFILE, "--url", url,
                   "--headless", "--policies", POLICIES, "--language", "cs", "--extra", "--disable-gpu", "--extra", "--gpu-sandbox-failures-fatal=no", *extra]
        self.log = open(log, "w")
        self.process = subprocess.Popen(command, pass_fds=(commands_read, events_write), stdout=self.log, stderr=self.log)
        os.close(commands_read)
        os.close(events_write)
        self.buffer = b""
        self.next_id = 0

    def send(self, method, params=None, session=None, timeout=30):
        self.next_id += 1
        message = {"id": self.next_id, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        os.write(self.commands, json.dumps(message).encode() + b"\0")
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for reply in self.messages(deadline):
                if reply.get("id") == self.next_id:
                    if "error" in reply:
                        raise Failure(f"{method}: {reply['error']}")
                    return reply["result"]
        raise Failure(f"no answer to {method} within {timeout} s")

    def messages(self, deadline):
        ready, _, _ = select.select([self.events], [], [], max(0.0, deadline - time.monotonic()))
        if not ready:
            return []
        chunk = os.read(self.events, 65536)
        if not chunk:
            raise Failure("the DevTools pipe closed")
        self.buffer += chunk
        *complete, self.buffer = self.buffer.split(b"\0")
        return [json.loads(message) for message in complete if message]

    def page_state(self, timeout=60):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            pages = [target for target in self.send("Target.getTargets")["targetInfos"] if target["type"] == "page"]
            if pages:
                session = self.send("Target.attachToTarget", {"targetId": pages[0]["targetId"], "flatten": True})["sessionId"]
                expression = "JSON.stringify([document.title, devicePixelRatio, innerWidth])"
                while time.monotonic() < deadline:
                    result = self.send("Runtime.evaluate", {"expression": expression, "returnByValue": True}, session)
                    title, ratio, width = json.loads(result["result"]["value"])
                    if title == "kiosk launch":
                        self.session = session
                        return ratio, width
                    time.sleep(0.5)
            time.sleep(0.5)
        raise Failure("the page did not load")

    def navigation_error(self, url):
        return self.send("Page.navigate", {"url": url}, self.session).get("errorText")

    def close(self):
        try:
            self.send("Browser.close", timeout=10)
        except (Failure, OSError):
            pass
        try:
            code = self.process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = self.process.wait()
        os.close(self.commands)
        os.close(self.events)
        self.log.close()
        return code


def processes():
    table = {}
    for name in os.listdir("/proc"):
        if name.isdigit():
            try:
                with open(f"/proc/{name}/stat") as stat:
                    table[int(name)] = int(stat.read().rsplit(")", 1)[1].split()[1])
            except OSError:
                pass
    return table


def descendants(root):
    table = processes()
    found = []
    for pid in table:
        parent = table.get(pid)
        while parent and parent != root and parent > 1:
            parent = table.get(parent)
        if parent == root and pid != root:
            found.append(pid)
    return found


def cmdline(pid):
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as file:
            parts = [part.decode() for part in file.read().split(b"\0") if part]
    except OSError:
        return []
    return parts[0].split(" ") if len(parts) == 1 else parts


def status(pid, key):
    with open(f"/proc/{pid}/status") as file:
        for line in file:
            name, _, value = line.partition(":")
            if name == key:
                return value.strip()
    return None


def namespace(pid, kind):
    return os.readlink(f"/proc/{pid}/ns/{kind}")


def find_processes(kiosk):
    init = browser = renderer = None
    for pid in descendants(kiosk):
        arguments = cmdline(pid)
        if not arguments:
            continue
        if arguments[0] == "/usr/lib/chromium/chromium":
            types = [argument for argument in arguments if argument.startswith("--type=")]
            if not types:
                browser = pid
            elif types[0] == "--type=renderer" and status(pid, "Seccomp") == "2":
                renderer = pid
        elif arguments[0] == KIOSK and pid != kiosk:
            init = pid
    return init, browser, renderer


def mounts_of(pid):
    with open(f"/proc/{pid}/mountinfo") as file:
        return [line.split() for line in file]


def check_running(browser_process, server_port):
    kiosk = browser_process.process.pid
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        init, browser, renderer = find_processes(kiosk)
        if browser and renderer:
            break
        time.sleep(0.5)
    else:
        raise Failure("no browser and sandboxed renderer below the kiosk")
    check(init is not None and status(init, "Uid").split()[0] == "0", "the namespace init runs as root")
    check(namespace(init, "pid") != namespace(kiosk, "pid"), "the init has its own PID namespace")
    check(namespace(init, "mnt") != namespace(kiosk, "mnt"), "the init has its own mount namespace")
    check(namespace(init, "net") == namespace(kiosk, "net"), "the init shares the host network")
    check(status(init, "NSpid").split()[-1] == "1", "the init is PID 1 of its namespace")
    check(status(browser, "Uid").split() == [str(KIOSK_UID)] * 4, "the browser runs as kiosk")
    check(status(browser, "Gid").split() == [str(KIOSK_UID)] * 4, "the browser's group is kiosk")
    check(status(browser, "Groups") == str(WAYLAND_GID), "the browser's only supplementary group is wayland")
    check(status(browser, "NoNewPrivs") == "1", "the browser has no_new_privs")
    for capability in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
        check(int(status(browser, capability), 16) == 0, f"the browser's {capability} is empty")
    with open(f"/proc/{browser}/limits") as limits:
        nice = [line.split()[3:5] for line in limits if line.startswith("Max nice priority")]
    check(nice == [["30", "30"]], "RLIMIT_NICE is 30")
    arguments = cmdline(browser)
    for flag in ("--remote-debugging-pipe", "--gpu-sandbox-failures-fatal=yes", "--user-data-dir=/home", "--disable-field-trial-config"):
        check(flag in arguments, f"the browser has {flag}")
    check(not any(argument.startswith(("--no-sandbox", "--disable-gpu-sandbox")) for argument in arguments), "the sandbox is not disabled")
    check(status(renderer, "Seccomp") == "2", "the renderer has seccomp mode 2")
    check(int(status(renderer, "CapEff"), 16) == 0, "the renderer has no capabilities")
    for kind in ("user", "pid", "net"):
        check(namespace(renderer, kind) != namespace(browser, kind), f"the renderer has its own {kind} namespace")
    check(os.readlink(f"/proc/{renderer}/root") != "/", "the renderer's root is confined")
    root = f"/proc/{browser}/root"
    check(not os.path.exists(root + "/data"), "no /data in the namespace")
    check(sorted(os.listdir(root + "/dev")) == ["fd", "null", "random", "shm", "urandom", "zero"], "the minimal /dev")
    check(sorted(os.listdir(root + "/etc/chromium/policies/managed")) == ["dashboard.json", "wallview.json"], "the policy files")
    with open(root + "/etc/chromium/policies/managed/dashboard.json") as file:
        dashboard = json.load(file)
    check(dashboard["AutoplayAllowlist"] == [f"http://127.0.0.1:{server_port}"], "the generated policies carry the origin")
    check(dashboard.get("HttpAllowlist") == ["127.0.0.1"], "an http:// origin is allowlisted for HTTPS-first")
    mounts = {fields[4]: fields for fields in mounts_of(browser)}
    for point in ("/", "/sys", "/etc/chromium", "/etc/resolv.conf"):
        check(point in mounts and "ro" in mounts[point][5].split(","), f"{point} is read-only")
    for point in ("/home", "/tmp", "/dev/shm", "/run", "/run/user/1100"):
        check(point in mounts and {"nosuid", "nodev", "noexec"} <= set(mounts[point][5].split(",")), f"{point} is nosuid,nodev,noexec")
    check(not any("userdata" in fields[4] or fields[4].startswith(WORK) for fields in mounts.values()), "no host paths in the browser's mount table")
    with open(root + "/proc/1/cmdline", "rb") as file:
        check(file.read().split(b"\0")[0].decode() == KIOSK, "PID 1 inside is the kiosk init")
    return init


def check_profile_owned():
    for directory, names, files in os.walk(PROFILE):
        for name in names + files:
            path = os.path.join(directory, name)
            if os.lstat(path).st_uid != KIOSK_UID:
                raise Failure(f"{path} is not owned by kiosk")
    print("ok   everything in the profile belongs to kiosk")


def check_outside():
    with open(os.path.join(OUTSIDE, "canary")) as file:
        check(file.read() == "canary", "the canary outside the profile is untouched")
    with open(os.path.join(OUTSIDE, "secret")) as file:
        check(file.read() == "secret", "the root-only file outside the profile is untouched")
    check(sorted(os.listdir(OUTSIDE)) == ["canary", "secret"], "nothing was created outside the profile")


def plant(name, target):
    path = os.path.join(PROFILE, name)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    os.symlink(target, path)
    os.lchown(path, KIOSK_UID, KIOSK_UID)


def chown_profile():
    for directory, names, files in os.walk(PROFILE):
        for name in names + files:
            os.lchown(os.path.join(directory, name), KIOSK_UID, KIOSK_UID)


def run(server, log, extra=()):
    port = server.server_address[1]
    browser = Browser(f"http://127.0.0.1:{port}/wallview?panel=1", log, extra)
    try:
        ratio, width = browser.page_state()
        init = check_running(browser, port)
        check(abs(ratio - 1.5) < 1e-6, f"devicePixelRatio is 1.5 from the profile's zoom (inner width {width})")
        error = browser.navigation_error("file:///etc/os-release")
        check(error == "net::ERR_BLOCKED_BY_ADMINISTRATOR", f"the managed URLBlocklist blocks file:// (got {error})")
    except Exception:
        browser.close()
        with open(log) as file:
            print(file.read()[-4000:])
        raise
    code = browser.close()
    check(code == 0, f"the kiosk ends with Chromium's exit status (0, got {code})")
    check(not os.path.exists(f"/proc/{init}"), "the namespace has ended")
    with open(log) as file:
        return file.read()


def main():
    server = serve()
    os.makedirs(os.path.join(PROFILE, "Default"))
    plant("SingletonLock", "/etc/shadow")
    plant("SingletonSocket", os.path.join(OUTSIDE, "canary"))
    plant("SingletonCookie", "../../../outside/secret")
    plant("Default/Preferences", os.path.join(OUTSIDE, "secret"))
    chown_profile()
    log = run(server, os.path.join(WORK, "first.log"))
    check("fresh profile: Preferences" in log, "a planted Preferences link gives a fresh profile")
    check_outside()
    check_profile_owned()
    with open(os.path.join(PROFILE, "Default/Preferences")) as file:
        preferences = json.load(file)
    check(abs(preferences["partition"]["default_zoom_level"]["x"] - ZOOM_LEVEL) < 1e-9, "Chromium kept the zoom in its own Preferences")

    with open(os.path.join(PROFILE, "Last Version"), "w") as file:
        file.write("999.0.0.0")
    os.makedirs(os.path.join(PROFILE, "Default/Local Storage"), exist_ok=True)
    with open(os.path.join(PROFILE, "Default/Local Storage/marker"), "w") as file:
        file.write("old")
    plant("Default/Cache", OUTSIDE)
    locked = {"Default/Locked": 0o000, "Default/ReadOnly": 0o500}
    for name in locked:
        os.makedirs(os.path.join(PROFILE, name, "inner"))
    chown_profile()
    for name, mode in locked.items():
        os.chmod(os.path.join(PROFILE, name), mode)
    os.chmod(PROFILE, 0o500)
    log = run(server, os.path.join(WORK, "second.log"))
    check("fresh profile: profile of Chromium 999.0.0.0" in log, "a newer profile is replaced")
    check(not os.path.exists(os.path.join(PROFILE, "Default/Local Storage/marker")), "the newer profile's data is gone")
    check(not any(os.path.lexists(os.path.join(PROFILE, name)) for name in locked), "directories without write or search permission are emptied")
    check(os.stat(PROFILE).st_mode & 0o777 == 0o700, "a read-only profile directory is made 0700 again")
    check_outside()
    check_profile_owned()

    os.chmod(PROFILE, 0o755)
    os.chown(PROFILE, 0, 0)
    command = ["bash", "-c", 'exec "$@" 3</dev/null 4>/dev/null', "bash", KIOSK, "launch", "--tree", TREE, "--profile", PROFILE,
               "--url", "https://ha.example", "--headless", "--policies", POLICIES]
    result = subprocess.run(command, capture_output=True, text=True)
    check(result.returncode == 2 and "not a directory owned by kiosk" in result.stderr, "a profile not owned by kiosk is refused")
    print("kiosk launch: all checks passed")


try:
    main()
except Failure as failure:
    print(f"FAIL {failure}")
    sys.exit(1)
