import http.server
import os
import re
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.parse

KIOSK, TREE, POLICIES, WORK = sys.argv[1:5]
CAGE = os.path.join(WORK, "cage")
PRELOAD = os.path.join(WORK, "kiosk-preload.so")
UI = os.path.join(WORK, "wallview-ui")
UI_UID = 1104
KIOSK_UID = 1100
WAYLAND_GID = 1101
COMPOSITOR_UID = 1102
SEAT_GID = 1103
TIME_ZONE = "CET-1CEST,M3.5.0,M10.5.0/3"
CAGE_ENVIRONMENT = ["WLR_BACKENDS=headless", "WLR_RENDERER=pixman", "WLR_HEADLESS_OUTPUTS=1", "WLR_LIBINPUT_NO_DEVICES=1"]
PAGE = b"""<!doctype html><title>kiosk run</title><p>ok</p><script>
const winter = new Date(2026, 0, 15).getTimezoneOffset();
const summer = new Date(2026, 6, 15).getTimezoneOffset();
fetch("/report?winter=" + winter + "&summer=" + summer + "&zone=" + encodeURIComponent(Intl.DateTimeFormat().resolvedOptions().timeZone));
requestAnimationFrame(() => history.replaceState(null, "", location.pathname + location.search + "#wallview-ready"));
</script>"""
HIGH_MEMORY = "MemTotal: 2000000 kB\nMemAvailable: 1000000 kB\n"
LOW_MEMORY = "MemTotal: 2000000 kB\nMemAvailable: 50000 kB\n"
WIFI = "ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid=74657374\n\tpsk=00ff\n}\n"


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.server.stall:
            time.sleep(120)
            return
        path = urllib.parse.urlsplit(self.path)
        with self.server.lock:
            if path.path == "/report":
                self.server.reports.append(dict(urllib.parse.parse_qsl(path.query)))
            else:
                self.server.loads += 1
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_):
        pass


def serve():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
    server.lock = threading.Lock()
    server.reports = []
    server.loads = 0
    server.stall = False
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class Failure(Exception):
    pass


def check(condition, message):
    if not condition:
        raise Failure(message)
    print(f"ok   {message}")


def wait(condition, timeout, step=0.2):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = condition()
        if value:
            return value
        time.sleep(step)
    return condition()


def write(path, text, mode=0o644):
    with open(path, "w") as file:
        file.write(text)
    os.chmod(path, mode)


def status(pid, key):
    try:
        with open(f"/proc/{pid}/status") as file:
            for line in file:
                if line.startswith(key + ":"):
                    return line.split(":", 1)[1].split()
    except FileNotFoundError:
        return None
    return None


def alive(pid):
    state = status(pid, "State")
    return state is not None and state[0] != "Z"


def children():
    table = {}
    for name in os.listdir("/proc"):
        if name.isdigit():
            try:
                with open(f"/proc/{name}/stat") as file:
                    table.setdefault(int(file.read().rsplit(")", 1)[1].split()[1]), []).append(int(name))
            except (FileNotFoundError, ProcessLookupError):
                pass
    return table


def descendants(root):
    table, found, queue = children(), [], [root]
    while queue:
        pid = queue.pop()
        for child in table.get(pid, []):
            found.append(child)
            queue.append(child)
    return found


def comm(pid):
    try:
        with open(f"/proc/{pid}/comm") as file:
            return file.read().strip()
    except FileNotFoundError:
        return ""


def environ(pid):
    try:
        with open(f"/proc/{pid}/environ", "rb") as file:
            return [entry.decode(errors="replace") for entry in file.read().split(b"\0") if entry]
    except FileNotFoundError:
        return []


def socket_inodes(pid):
    inodes = set()
    try:
        for fd in os.listdir(f"/proc/{pid}/fd"):
            try:
                target = os.readlink(f"/proc/{pid}/fd/{fd}")
            except FileNotFoundError:
                continue
            if target.startswith("socket:["):
                inodes.add(target[8:-1])
    except FileNotFoundError:
        pass
    return inodes


def wayland_clients(socket_path):
    output = subprocess.run(["ss", "-xan"], capture_output=True, text=True).stdout
    peers = set()
    for line in output.splitlines():
        fields = line.split()
        if len(fields) >= 8 and fields[1] == "ESTAB" and fields[4] == socket_path:
            peers.add(fields[7])
    return peers


class Environment:
    def __init__(self, name, development=True):
        self.root = os.path.join(WORK, name)
        self.run = os.path.join(self.root, "run")
        self.data = os.path.join(self.root, "data")
        self.userdata = os.path.join(self.root, "userdata")
        self.os_release = os.path.join(self.root, "os-release")
        self.resolv = os.path.join(self.root, "resolv.conf")
        self.cage_runtime = os.path.join(self.run, "compositor")
        self.events = os.path.join(self.root, "events")
        self.agent_socket = os.path.join(self.root, "agent.sock")
        self.meminfo = os.path.join(self.root, "meminfo")
        self.event_stub = os.path.join(self.root, "wallview-event")
        for directory in (self.root, self.run, self.data, self.userdata):
            os.makedirs(directory, mode=0o755)
        write(self.event_stub, f"#!/bin/sh\necho \"$*\" >> {self.events}\n", 0o755)
        write(self.os_release, "NAME=WallView\nWALLVIEW_VARIANT=%s\n" % ("dev" if development else "release"))
        write(self.meminfo, HIGH_MEMORY)
        write(os.path.join(self.data, "wpa_supplicant.conf"), WIFI, 0o600)

    def allow(self):
        result = subprocess.run([KIOSK, "allow-browser", "--data", self.data, "--os-release", self.os_release, "--builtin-wifi", "/nonexistent"], capture_output=True, text=True, timeout=10)
        check(result.returncode == 0, f"allow-browser writes browser-allowed ({result.stderr.strip()})")

    def ready(self, userdata="userdata-ready"):
        write(os.path.join(self.run, "boot-complete"), "")
        write(os.path.join(self.run, userdata), "")

    def command(self, tree=TREE):
        command = [KIOSK, "run", "--run", self.run, "--data", self.data, "--userdata", self.userdata, "--os-release", self.os_release,
                   "--resolv", self.resolv, "--policies", POLICIES, "--cage", CAGE, "--cage-runtime", self.cage_runtime, "--event", self.event_stub, "--no-display",
                   "--agent-socket", self.agent_socket, "--meminfo", self.meminfo, "--builtin-wifi", "/nonexistent", "--preload", PRELOAD, "--ui", UI]
        if tree:
            command += ["--tree", tree]
        for variable in CAGE_ENVIRONMENT:
            command += ["--cage-env", variable]
        return command

    def unavailable(self, message, expected, reason, tree=TREE):
        result = subprocess.run(self.command(tree), capture_output=True, text=True, timeout=30)
        check(result.returncode == 3 and expected in result.stderr, f"{message}: exit 3 ({result.returncode}, {result.stderr.strip()[-200:]})")
        check(not os.path.exists(os.path.join(self.run, "kiosk.pid")), f"{message}: kiosk.pid is removed")
        written = read_text(os.path.join(self.run, "kiosk-webkit"))
        check(written == f"{reason}\n", f"{message}: kiosk-webkit says {reason} ({written!r})")


def check_unavailable():
    environment = Environment("failed")
    environment.ready("userdata-failed")
    environment.unavailable("userdata-failed", "userdata failed", "userdata")

    environment = Environment("no-tree")
    environment.ready()
    empty = os.path.join(environment.root, "empty-tree")
    os.makedirs(empty)
    environment.unavailable("a tree without Chromium", "no Chromium tree", "tree", tree=empty)

    environment = Environment("override-user")
    environment.ready()
    override = os.path.join(environment.userdata, "chromium.erofs")
    write(override, "not an image")
    os.chown(override, KIOSK_UID, KIOSK_UID)
    environment.unavailable("an override not owned by root", "not a root-owned file", "override", tree=None)

    environment = Environment("override-writable")
    environment.ready()
    override = os.path.join(environment.userdata, "chromium.erofs")
    write(override, "not an image", 0o666)
    environment.unavailable("an override writable by others", "not a root-owned file", "override", tree=None)

    environment = Environment("override-mount")
    environment.ready()
    write(os.path.join(environment.userdata, "chromium.erofs"), "not an image")
    environment.unavailable("an override that does not mount", "Chromium tree: mount ", "tree", tree=None)

    environment = Environment("override-release", development=False)
    environment.ready()
    write(os.path.join(environment.userdata, "chromium.erofs"), "not an image")
    environment.unavailable("an override in a release image", "no Chromium tree", "tree", tree=None)

    environment = Environment("browser-owner")
    environment.ready()
    os.makedirs(os.path.join(environment.userdata, "browser"))
    os.chown(os.path.join(environment.userdata, "browser"), KIOSK_UID, KIOSK_UID)
    environment.unavailable("a browser directory not owned by root", "not a directory owned by uid 0", "profile")


class Agent:
    def __init__(self, path):
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(path)
        self.listener.listen(4)
        self.lock = threading.Lock()
        self.lines = []
        self.connection = None
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                connection, _ = self.listener.accept()
            except OSError:
                return
            with self.lock:
                self.connection = connection
            threading.Thread(target=self.read, args=(connection,), daemon=True).start()

    def read(self, connection):
        buffer = b""
        while True:
            try:
                data = connection.recv(4096)
            except OSError:
                return
            if not data:
                return
            buffer += data
            while b"\n" in buffer:
                line, buffer = buffer.split(b"\n", 1)
                with self.lock:
                    self.lines.append(line.decode())

    def send(self, line):
        with self.lock:
            self.connection.sendall(line.encode() + b"\n")

    def drop(self):
        with self.lock:
            self.connection.shutdown(socket.SHUT_RDWR)
            self.connection.close()
            self.connection = None

    def seen(self, line, after=0):
        with self.lock:
            return line in self.lines[after:]

    def mark(self):
        with self.lock:
            return len(self.lines)


class Supervisor:
    def __init__(self, environment):
        self.log_path = os.path.join(environment.root, "supervisor.log")
        self.log = open(self.log_path, "w")
        self.process = subprocess.Popen(environment.command(), stdout=self.log, stderr=subprocess.STDOUT)

    def text(self):
        with open(self.log_path, errors="replace") as file:
            return file.read()

    def pids(self, what):
        return [int(pid) for pid in re.findall(rf"wallview-kiosk: {what} (\d+) started", self.text())]

    def latest(self, what, after=()):
        return wait(lambda: next((pid for pid in reversed(self.pids(what)) if pid not in after), None), 30)

    def tail(self):
        return self.text()[-4000:]


def check_cage(environment, cage):
    check(status(cage, "Uid") == [str(COMPOSITOR_UID)] * 4, "cage runs as compositor")
    check(status(cage, "Gid") == [str(WAYLAND_GID)] * 4, "cage's primary group is wayland")
    video = subprocess.run(["getent", "group", "video"], capture_output=True, text=True).stdout.split(":")[2]
    check(sorted(status(cage, "Groups")) == sorted([str(SEAT_GID), video]), "cage's groups are seat and video")
    check(int(status(cage, "CapBnd")[0], 16) == 0, "cage's bounding set is empty")
    check(status(cage, "Umask") == ["0007"], "cage runs with umask 007")
    runtime = os.stat(environment.cage_runtime)
    check((runtime.st_mode & 0o7777, runtime.st_uid, runtime.st_gid) == (0o750, COMPOSITOR_UID, WAYLAND_GID), "the runtime directory is 0750 compositor:wayland")
    socket = os.stat(os.path.join(environment.cage_runtime, "wayland-0"))
    check((socket.st_mode & 0o777, socket.st_uid, socket.st_gid) == (0o770, COMPOSITOR_UID, WAYLAND_GID), "the Wayland socket is 0770 compositor:wayland")
    check(any(variable == "LIBSEAT_BACKEND=seatd" for variable in environ(cage)), "cage gets LIBSEAT_BACKEND=seatd")


def check_ui(environment, supervisor, cage):
    check(f"CAGE_UI_UID={UI_UID}" in environ(cage), "cage always gets CAGE_UI_UID of wallview-ui")
    ui = supervisor.latest("wallview-ui")
    check(ui, "wallview-ui started")
    check(wait(lambda: status(ui, "Uid") == [str(UI_UID)] * 4, 5), "wallview-ui runs as its own uid")
    check(status(ui, "Gid") == [str(UI_UID)] * 4, "wallview-ui's primary group is its own")
    check(status(ui, "Groups") == [str(WAYLAND_GID)], "wallview-ui's only other group is wayland")
    check(int(status(ui, "CapBnd")[0], 16) == 0, "wallview-ui's bounding set is empty")
    variables = environ(ui)
    check(f"WAYLAND_DISPLAY={os.path.join(environment.cage_runtime, 'wayland-0')}" in variables, "wallview-ui gets cage's socket")
    with open(f"/proc/{ui}/cmdline", "rb") as file:
        arguments = [argument.decode() for argument in file.read().split(b"\0") if argument]
    expected = ["run", "/usr/share/wallview/ui/fonts", os.path.join(environment.run, "ui.sock"), os.path.join(environment.run, "ui", "ui.alive"), "cs"]
    check(arguments[-5:] == expected, f"wallview-ui gets its fonts, socket, heartbeat and language ({arguments[-5:]})")
    directory = os.stat(os.path.join(environment.run, "ui"))
    check((directory.st_mode & 0o7777, directory.st_uid, directory.st_gid) == (0o755, UI_UID, UI_UID), "run/ui is 0755 wallview-ui")
    os.kill(ui, signal.SIGKILL)
    restarted = supervisor.latest("wallview-ui", after=[ui])
    check(restarted and alive(cage), "a wallview-ui exit restarts it and leaves cage running")
    return restarted


def check_ui_watchdog(environment, supervisor, cage, ui):
    path = os.path.join(environment.run, "ui", "ui.alive")

    def stop(region, pid):
        temporary = path + ".tmp"
        write(temporary, f"{int(time.clock_gettime(time.CLOCK_BOOTTIME))} {pid} dashboard software 1 - {region}\n")
        os.chown(temporary, UI_UID, UI_UID)
        os.replace(temporary, path)
        os.kill(pid, signal.SIGSTOP)
        check(wait(lambda: (status(pid, "State") or [""])[0] == "T", 1), f"the {region} UI is stopped")

    previous = supervisor.pids("wallview-ui")
    start = time.monotonic()
    stop("full", ui)
    check(wait(lambda: not alive(ui), 7 - (time.monotonic() - start), 0.02), "a stopped full UI is killed within 7 seconds")
    elapsed = time.monotonic() - start
    check(elapsed >= 5 and f"wallview-ui {ui} stopped responding with full input" in supervisor.text(), f"the input watchdog killed only the stale child ({elapsed:.2f} s)")
    replacement = supervisor.latest("wallview-ui", after=previous)
    check(replacement and alive(cage) and not os.path.exists(path), "the UI restarts normally with a clean heartbeat and the same cage")
    stop("strip", replacement)
    try:
        check(not wait(lambda: not alive(replacement), 15), "a stopped strip-only UI survives 15 seconds")
    finally:
        if alive(replacement):
            os.kill(replacement, signal.SIGCONT)
    return replacement


def chromium_processes(init):
    return [pid for pid in descendants(init) if comm(pid) == "chromium"]


def check_browser(environment, server, init, loads_before):
    check(wait(lambda: server.loads > loads_before, 60), "Chromium loaded the dashboard")
    browsers = wait(lambda: chromium_processes(init), 10)
    check(browsers, "Chromium runs inside the namespace")
    socket_path = os.path.join(environment.cage_runtime, "wayland-0")
    connected = wait(lambda: any(wayland_clients(socket_path) & socket_inodes(pid) for pid in chromium_processes(init)), 30)
    check(connected, "Chromium is a client of cage's Wayland socket")
    return browsers


def check_preload(init):
    browsers = chromium_processes(init)
    mapped = [pid for pid in browsers if "/run/wallview-preload.so" in read_text(f"/proc/{pid}/maps")]
    check(renderers(init) and mapped == browsers, f"every Chromium process maps the preload shim ({len(mapped)} of {len(browsers)})")
    entries = [line.split() for line in read_text(f"/proc/{init}/mountinfo").splitlines() if line.split()[4:5] == ["/run/wallview-preload.so"]]
    options = set(entries[-1][5].split(",")) if entries else set()
    check({"ro", "nosuid", "nodev"} <= options and "noexec" not in options, f"the shim is bound ro,nosuid,nodev without noexec ({sorted(options)})")


def renderers(init):
    found = []
    for pid in descendants(init):
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as file:
                if b"--type=renderer" in file.read().replace(b"\0", b" ").split():
                    found.append(pid)
        except OSError:
            pass
    return found


def read_text(path):
    try:
        with open(path) as file:
            return file.read()
    except OSError:
        return ""


def kiosk_status(environment):
    return dict(line.split("=", 1) for line in read_text(os.path.join(environment.run, "kiosk-status")).splitlines() if "=" in line)


def check_devtools(environment, server, supervisor, init):
    heartbeat = os.path.join(environment.run, "browser.alive")
    check(wait(lambda: os.path.exists(heartbeat), 20), "the heartbeat is written")
    fields = read_text(heartbeat).split()
    check(len(fields) == 2 and fields[1] == str(supervisor.process.pid), f"the heartbeat carries the supervisor's PID ({fields})")
    first = int(fields[0])
    check(wait(lambda: int(read_text(heartbeat).split()[0] or 0) > first, 25), "the heartbeat is refreshed")
    check(wait(lambda: kiosk_status(environment).get("page") == "dashboard", 20), f"kiosk-status says dashboard ({kiosk_status(environment)})")
    check(wait(lambda: kiosk_status(environment).get("compositing") == "software", 45), f"without a render node compositing is reported as software ({kiosk_status(environment)})")
    status = kiosk_status(environment)
    check((status.get("engine"), status.get("state")) == ("chromium", "running") and "#" not in read_text(os.path.join(environment.run, "kiosk-status")), f"kiosk-status is engine=chromium state=running without a URL ({status})")

    loads = server.loads
    victims = wait(lambda: renderers(init), 10)
    check(victims, "the page has a renderer process")
    for pid in victims:
        os.kill(pid, signal.SIGKILL)
    check(wait(lambda: server.loads > loads, 10), "a killed renderer is reloaded within 10 s")
    check(alive(init) and supervisor.pids("browser namespace")[-1] == init, "a renderer crash keeps the browser")
    check(wait(lambda: "browser_recovery warning crash reload" in read_text(environment.events), 5), "a crash reload is reported through wallview-event")

    time.sleep(12)
    victims = wait(lambda: renderers(init), 10)
    for pid in victims:
        os.kill(pid, signal.SIGSTOP)
    loads = server.loads
    started = time.monotonic()
    check(wait(lambda: server.loads > loads, 70), "a hung renderer is killed and the page reloaded")
    elapsed = time.monotonic() - started
    check(elapsed < 55, f"the hung page is back in {elapsed:.0f} s")
    check("browser_recovery warning hang kill" in read_text(environment.events), "a hang kill is reported through wallview-event")
    check(alive(init) and supervisor.pids("browser namespace")[-1] == init, "a hang kill keeps the browser")


def check_time_zone(server):
    report = wait(lambda: server.reports[-1] if server.reports else None, 30)
    check(report is not None, "the page reported its time zone")
    check((report["winter"], report["summer"]) == ("-60", "-120"), f"V8 applies the POSIX TZ from /data/wallview/timezone ({report})")
    print(f"info the page's Intl time zone is {report['zone']}")


def check_run(server):
    environment = Environment("run")
    port = server.server_address[1]
    write(os.path.join(environment.data, "url"), f"http://127.0.0.1:{port}/wallview\n")
    write(os.path.join(environment.data, "timezone"), TIME_ZONE + "\n")
    write(os.path.join(environment.data, "language"), "cs\n")
    os.makedirs(os.path.join(environment.userdata, "browser"), mode=0o755)
    agent = Agent(environment.agent_socket)
    supervisor = Supervisor(environment)
    try:
        pidfile = os.path.join(environment.run, "kiosk.pid")
        check(wait(lambda: os.path.exists(pidfile), 5), "kiosk.pid exists")
        with open(pidfile) as file:
            check(file.read().strip() == str(supervisor.process.pid), "kiosk.pid holds the supervisor's PID")
        second = subprocess.run(environment.command(), capture_output=True, text=True, timeout=10)
        check(second.returncode == 2 and "another supervisor holds the lock" in second.stderr, "a second supervisor is refused by the lock")
        time.sleep(3)
        check(not supervisor.pids("cage") and supervisor.process.poll() is None, "the supervisor waits for boot-complete")
        write(os.path.join(environment.run, "boot-complete"), "")
        time.sleep(2)
        check(not supervisor.pids("cage") and supervisor.process.poll() is None, "the supervisor waits for userdata")
        write(os.path.join(environment.run, "userdata-ready"), "")

        cage = supervisor.latest("cage")
        check(cage, "cage started")
        check(wait(lambda: os.path.exists(os.path.join(environment.cage_runtime, "wayland-0")), 20), "cage made its socket")
        check_cage(environment, cage)
        ui = check_ui(environment, supervisor, cage)
        ui = check_ui_watchdog(environment, supervisor, cage, ui)
        browser = os.stat(os.path.join(environment.userdata, "browser"))
        check((browser.st_mode & 0o7777, browser.st_uid) == (0o700, 0), "browser/ is reset to 0700 root")
        profile = os.stat(os.path.join(environment.userdata, "browser/chromium"))
        check((profile.st_mode & 0o7777, profile.st_uid, profile.st_gid) == (0o700, KIOSK_UID, KIOSK_UID), "browser/chromium is 0700 kiosk")
        check(os.path.isfile(environment.resolv), "a missing resolv.conf is created")
        check_gate(environment, supervisor, agent)

        init = supervisor.latest("browser namespace")
        check(init, "the browser namespace started")
        check_browser(environment, server, init, 0)
        check_preload(init)
        check_time_zone(server)
        check_devtools(environment, server, supervisor, init)

        loads = server.loads
        previous_uis = supervisor.pids("wallview-ui")
        os.kill(cage, signal.SIGKILL)
        check(wait(lambda: not alive(init), 30), "a cage exit stops the browser")
        new_cage = supervisor.latest("cage", after=[cage])
        check(new_cage, "cage is restarted")
        check(wait(lambda: not alive(ui), 10), "a cage exit stops wallview-ui")
        new_ui = supervisor.latest("wallview-ui", after=previous_uis)
        check(new_ui, "wallview-ui is restarted with cage")
        new_init = supervisor.latest("browser namespace", after=[init])
        check(new_init, "the browser is restarted")
        check_browser(environment, server, new_init, loads)

        loads = server.loads
        os.kill(new_init, signal.SIGKILL)
        newest_init = supervisor.latest("browser namespace", after=[init, new_init])
        check(newest_init, "a browser exit restarts the browser")
        check(alive(new_cage) and supervisor.pids("cage")[-1] == new_cage, "a browser exit leaves cage running")
        check_browser(environment, server, newest_init, loads)

        newest_init = check_agent(environment, server, supervisor, agent, newest_init)

        leftover = [new_cage, newest_init, supervisor.pids("wallview-ui")[-1]] + chromium_processes(newest_init)
        started = time.monotonic()
        supervisor.process.send_signal(signal.SIGTERM)
        code = supervisor.process.wait(timeout=40)
        elapsed = time.monotonic() - started
        check(code == 0 and elapsed < 30, f"SIGTERM stops the supervisor with 0 in {elapsed:.1f} s (code {code})")
        check(not os.path.exists(pidfile), "kiosk.pid is removed")
        check(not any(os.path.exists(os.path.join(environment.run, name)) for name in ("browser.alive", "kiosk-status")), "the heartbeat and kiosk-status are removed")
        check(wait(lambda: not any(alive(pid) for pid in leftover), 5), "cage, wallview-ui and the browser are gone")
        log = supervisor.text()
        if "Fontconfig error" in log:
            print("info " + next(line for line in log.splitlines() if "Fontconfig error" in line))
        else:
            print("info no Fontconfig error in the log")
    except Exception:
        print(supervisor.tail())
        raise
    finally:
        if supervisor.process.poll() is None:
            supervisor.process.kill()
            supervisor.process.wait()


def check_gate(environment, supervisor, agent):
    check(wait(lambda: agent.seen("hello chromium"), 10), "the supervisor says hello to the agent")
    time.sleep(3)
    check(not supervisor.pids("browser namespace"), "without browser-allowed the browser does not start")
    check(kiosk_status(environment).get("state") == "held", f"without browser-allowed kiosk-status says held ({kiosk_status(environment)})")
    check("waiting: browser-allowed is missing" in supervisor.text(), "the wait for browser-allowed is logged")
    check(agent.seen("held"), "without browser-allowed the agent hears held")
    write(os.path.join(environment.data, "browser-allowed"), "wallview-browser-allowed 1\n", 0o600)
    time.sleep(2)
    check(not supervisor.pids("browser namespace") and "waiting: browser-allowed is not valid" in supervisor.text(), "an invalid browser-allowed holds the browser")
    mark = agent.mark()
    environment.allow()
    check(wait(lambda: agent.seen("navigation-started", mark), 10), "the browser's start is reported as navigation-started")
    allowed = os.stat(os.path.join(environment.data, "browser-allowed"))
    check((allowed.st_mode & 0o7777, allowed.st_uid) == (0o600, 0), "browser-allowed is 0600 root")


def check_agent(environment, server, supervisor, agent, init):
    origin = f"http://127.0.0.1:{server.server_address[1]}"
    check(wait(lambda: agent.seen(f"page-loaded dashboard {origin}"), 20), "the agent hears page-loaded with class and origin")
    check(wait(lambda: agent.seen("dashboard-ready"), 20), "the agent hears dashboard-ready")
    check(agent.seen("navigation-started"), "the agent hears navigation-started")
    agent.send("ping 7")
    check(wait(lambda: agent.seen("pong 7"), 15), "the agent's ping is answered through the browser")
    loads = server.loads
    agent.send(f"navigate {origin}/elsewhere")
    check(wait(lambda: "navigate refused" in supervisor.text(), 5), "navigate to another path is refused")
    agent.send(f"navigate {origin}/wallview")
    check(wait(lambda: server.loads > loads, 10), "navigate to the dashboard loads it")
    loads = server.loads
    agent.send("reload")
    check(wait(lambda: server.loads > loads, 10), "reload loads the page again")

    time.sleep(2)
    loads = server.loads
    write(environment.meminfo, LOW_MEMORY)
    check(wait(lambda: "browser_recovery warning low memory reload" in read_text(environment.events), 25), "a low MemAvailable reload is reported")
    write(environment.meminfo, HIGH_MEMORY)
    check(wait(lambda: server.loads > loads, 10), "a low MemAvailable reloads the page")

    mark = agent.mark()
    agent.send("freeze")
    check(wait(lambda: agent.seen("frozen", mark), 10), "freeze is answered with frozen")
    check(kiosk_status(environment).get("state") == "frozen", f"kiosk-status says frozen ({kiosk_status(environment)})")
    if "freezing the browser (cgroup)" in supervisor.text():
        check("frozen 1" in read_text("/sys/fs/cgroup/wallview-browser/cgroup.events").splitlines(), "the browser's cgroup is frozen")
        check(all(pid in read_text("/sys/fs/cgroup/wallview-browser/cgroup.procs").split() for pid in map(str, [init] + chromium_processes(init))), "the namespace runs in the browser's cgroup")
    else:
        print("info no cgroup v2 freezer, SIGSTOP fallback")
    heartbeat = os.path.join(environment.run, "browser.alive")
    first = int(read_text(heartbeat).split()[0])
    check(wait(lambda: int(read_text(heartbeat).split()[0] or 0) > first, 15), "the heartbeat stays fresh while frozen")
    loads = server.loads
    agent.send("reload")
    time.sleep(3)
    check(server.loads == loads, "a frozen browser takes no reload")
    agent.send("thaw")
    check(wait(lambda: kiosk_status(environment).get("state") == "running", 5), "thaw runs the browser again")
    agent.send("ping 8")
    check(wait(lambda: agent.seen("pong 8"), 15), "a thawed browser answers the agent's ping")

    mark = agent.mark()
    agent.send("freeze")
    check(wait(lambda: agent.seen("frozen", mark), 10), "a second freeze is answered")
    agent.drop()
    check(wait(lambda: kiosk_status(environment).get("state") == "running", 5), "a lost agent connection thaws the browser")
    check(wait(lambda: agent.seen(f"hello chromium dashboard {origin}", mark), 15), "the supervisor reconnects and says hello with its page")

    cage = supervisor.pids("cage")[-1]
    mark = agent.mark()
    agent.send("stop-browser")
    check(wait(lambda: agent.seen("held", mark), 40), "stop-browser is answered with held")
    check(not alive(init) and alive(cage), "stop-browser ends the namespace and keeps cage")
    check(kiosk_status(environment).get("state") == "held", f"kiosk-status says held ({kiosk_status(environment)})")
    time.sleep(3)
    check(supervisor.pids("browser namespace")[-1] == init, "a held browser is not restarted")
    loads = server.loads
    agent.send("start-browser")
    started = supervisor.latest("browser namespace", after=[init])
    check(started, "start-browser starts the browser")
    check(wait(lambda: server.loads > loads, 60), "the started browser loads the dashboard")
    loads = server.loads
    before = len(supervisor.pids("browser namespace"))
    agent.send("restart-browser fresh")
    restarted = wait(lambda: supervisor.pids("browser namespace")[before:] and supervisor.pids("browser namespace")[-1], 45)
    check(restarted and "started with a fresh profile" in supervisor.text(), "restart-browser fresh restarts with a fresh profile")
    check(wait(lambda: server.loads > loads, 60), "the restarted browser loads the dashboard")
    ladder = read_text(os.path.join(environment.run, "kiosk-ladder"))
    check("consecutive 0" in ladder.splitlines() and "failed" in ladder.splitlines(), f"deliberate restarts are not failed starts ({ladder.splitlines()[:2]})")
    log = supervisor.text()
    check("elsewhere" not in log and "127.0.0.1" not in log, "no URL or host in the supervisor's log")
    return restarted


def check_ladder():
    stalled = serve()
    stalled.stall = True
    environment = Environment("ladder")
    write(os.path.join(environment.data, "url"), f"http://127.0.0.1:{stalled.server_address[1]}/wallview\n")
    os.makedirs(os.path.join(environment.userdata, "browser"), mode=0o755)
    environment.ready()
    environment.allow()
    supervisor = Supervisor(environment)
    try:
        seen = []
        for attempt in range(1, 7):
            init = wait(lambda: next((pid for pid in reversed(supervisor.pids("browser namespace")) if pid not in seen), None), 70)
            check(init, f"failed start {attempt}: the browser starts again")
            seen.append(init)
            time.sleep(3)
            os.kill(init, signal.SIGKILL)
            if attempt == 3:
                check(wait(lambda: "3 failed starts, the next start uses a fresh profile" in supervisor.text(), 5), "three failed starts ask for a fresh profile")
            if attempt == 5:
                check(wait(lambda: "the slot is not validated (trial), so no WebKit fallback" in supervisor.text(), 5), "five failed starts on an unvalidated slot do not fall back")
                check(supervisor.process.poll() is None, "the supervisor keeps going on an unvalidated slot")
                os.makedirs(os.path.join(environment.run, "health"))
                write(os.path.join(environment.run, "health/validated"), "1\n")
        code = supervisor.process.wait(timeout=60)
        check(code == 3, f"a failed start after validation falls back to WebKit with exit 3 ({code})")
        written = read_text(os.path.join(environment.run, "kiosk-webkit"))
        check(written == "failing\n", f"the fallback writes kiosk-webkit failing ({written!r})")
        events = read_text(environment.events)
        check("browser_recovery warning fresh profile" in events and "browser_recovery critical Chromium failing, WebKit for this boot" in events, f"the fresh profile and the fallback are reported ({events.strip()})")
        check("started with a fresh profile" in supervisor.text(), "the fourth start uses a fresh profile")
        delays = [int(delay) for delay in re.findall(r"next browser start in (\d+) s", supervisor.text())]
        check(delays[:4] == [4, 8, 16, 32], f"failed starts back off ({delays})")
    except Exception:
        print(supervisor.tail())
        raise
    finally:
        if supervisor.process.poll() is None:
            supervisor.process.kill()
            supervisor.process.wait()


def main():
    write(UI, "#!/bin/sh\nwhile :; do sleep 1; done\n", 0o755)
    server = serve()
    check_unavailable()
    check_run(server)
    check_ladder()
    print("kiosk run: all checks passed")


try:
    main()
except Failure as failure:
    print(f"FAIL {failure}")
    sys.exit(1)
