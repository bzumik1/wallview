import asyncio
import base64
import errno
import fcntl
import hashlib
import json
import os
import select
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import threading
import time
import tty
import urllib.error
import urllib.request
import zlib

from aioesphomeapi import APIClient

from pairing import confirm_setup, setup

AGENT = sys.argv[1]
OTBR = sys.argv[2] if len(sys.argv) > 2 else ""
RCP = sys.argv[3] if len(sys.argv) > 3 else ""
WORK = sys.argv[4] if len(sys.argv) > 4 else ""
IMAGES = os.path.join(WORK, "radio")
SERIAL = os.path.join(WORK, "radio-tty")
AGENT_LOG = os.path.join(WORK, "agent.log")
TOOLS = os.path.join(WORK, "bin")
BOOT_LOG = os.path.join(WORK, "wallview-boot.log")
NO_REBOOT = "/run/wallview/no-reboot"
MODE_FILE = "/data/wallview/radio-mode"
FLASH_FILE = "/data/wallview/radio-flash"
PREVIEW_FILE = "/data/wallview/radio-thread-preview"
THREAD_DATA = "/data/wallview/thread"
REST_PORT = 8081
SOCKET_DIRECTORY = "/run/wallview/otbr-rest"
SOCKET = SOCKET_DIRECTORY + "/rest.sock"
REST = f"http://127.0.0.1:{REST_PORT}"
CLIENT_FILE = "/data/wallview/thread-rest-client"
STRANGER_ADDRESS = "127.0.0.2"
SECOND_CLIENT = "192.0.2.2"
PIDFILE = "/run/wallview/otbr-agent.pid"
IPV6_CONF = "/proc/sys/net/ipv6/conf"
STRANGER = "An otbr-agent that WallView did not start is running; stop it first"
KEY = base64.b64encode(os.urandom(32)).decode()
KEY_FILE = "/data/wallview/api.key"
results = []


def check(name, ok, detail=""):
    results.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f": {detail}"), flush=True)


def read(path):
    try:
        with open(path) as file:
            return file.read().strip()
    except FileNotFoundError:
        return None


def gbl_tag(identifier, value):
    return struct.pack("<II", identifier, len(value)) + value


def build_image(metadata):
    code = bytearray(b"\xa5" * 4000)
    code[0:8] = struct.pack("<II", 0x20001000, 0x4E9D)
    data = gbl_tag(0x03A617EB, struct.pack("<II", 0x03000000, 0))
    data += gbl_tag(0xF40A0AF4, bytes(28))
    data += gbl_tag(0xF60808F6, json.dumps(metadata).encode())
    data += gbl_tag(0xFE0101FE, struct.pack("<I", 0x4000) + bytes(code))
    data += struct.pack("<II", 0xFC0404FC, 4)
    return data + struct.pack("<I", zlib.crc32(data))


def write_tool(name, body):
    path = os.path.join(TOOLS, name)
    with open(path, "w") as file:
        file.write("#!/bin/sh\n" + body)
    os.chmod(path, 0o755)


def test_images():
    return [
        (name, build_image(metadata))
        for name, metadata in [
            ("nspanel_pro_zigbee_ncp_test.gbl", {"metadata_version": 1, "fw_type": "zigbee_ncp", "ezsp_version": "9.1.1.2", "baudrate": 115200}),
            ("nspanel_pro_openthread_rcp_test.gbl", {"metadata_version": 1, "fw_type": "openthread_rcp", "ot_rcp_version": "SL-OPENTHREAD/3.1.1.0", "baudrate": 115200}),
        ]
    ]


def prepare():
    os.makedirs(TOOLS)
    write_tool("wallview-boot", f"""echo "$*" >> {BOOT_LOG}
case "$1" in
hold) mkdir -p /run/wallview; echo $(($(cut -d. -f1 /proc/uptime) + $2)) > {NO_REBOOT} ;;
release) rm -f {NO_REBOOT} ;;
esac
""")
    write_tool("reboot", "exit 0\n")
    write_tool("wallview-log", "exit 0\n")
    os.makedirs(IMAGES)
    sums = []
    for name, image in test_images():
        with open(os.path.join(IMAGES, name), "wb") as file:
            file.write(image)
        sums.append(f"{hashlib.sha256(image).hexdigest()}  {name}\n")
    with open(os.path.join(IMAGES, "SHA256SUMS"), "w") as file:
        file.writelines(sums)
    with open(MODE_FILE, "w") as file:
        file.write("thread\n")
    open(PREVIEW_FILE, "w").close()
    with open(KEY_FILE, "w") as file:
        file.write(KEY + "\n")


class SimulatedRcp:
    def __init__(self):
        self.master, self.slave = os.openpty()
        tty.setraw(self.slave)
        os.symlink(os.ttyname(self.slave), SERIAL)
        self.process = None
        self.starts = 0
        self.running = True
        self.lock = threading.Lock()
        self.spawn()
        threading.Thread(target=self.to_rcp, daemon=True).start()
        threading.Thread(target=self.from_rcp, daemon=True).start()

    def spawn(self):
        with self.lock:
            self.process = subprocess.Popen([RCP, "1"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
            self.starts += 1

    def alive(self):
        with self.lock:
            return self.process

    def to_rcp(self):
        while self.running:
            ready, _, _ = select.select([self.master], [], [], 0.2)
            if not ready:
                continue
            try:
                data = os.read(self.master, 4096)
            except OSError as error:
                if error.errno == errno.EIO:
                    time.sleep(0.05)
                    continue
                raise
            try:
                self.alive().stdin.write(data)
            except (BrokenPipeError, OSError):
                pass

    def from_rcp(self):
        while self.running:
            process = self.alive()
            data = process.stdout.read1(4096) if hasattr(process.stdout, "read1") else os.read(process.stdout.fileno(), 4096)
            if not data:
                process.wait()
                if self.running:
                    self.spawn()
                continue
            os.write(self.master, data)

    def stop(self):
        self.running = False
        process = self.alive()
        process.kill()
        process.wait()


def children(parent, name):
    found = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat") as file:
                stat = file.read()
        except OSError:
            continue
        comm = stat[stat.index("(") + 1 : stat.rindex(")")]
        fields = stat[stat.rindex(")") + 2 :].split()
        if comm == name and fields[0] != "Z" and (parent is None or int(fields[1]) == parent):
            found.append(int(entry))
    return found


def otbr_processes():
    return children(None, "otbr-agent")


def rest(method, path, body=None, accept="application/json"):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(REST + path, data=data, method=method, headers={"Accept": accept, "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, response.read().decode()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()
    except OSError:
        return None, ""


def rest_headers(method, path, headers):
    request = urllib.request.Request(REST + path, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, dict(response.headers)
    except urllib.error.HTTPError as error:
        return error.code, dict(error.headers)
    except OSError:
        return None, {}


def exchange(source, port=REST_PORT):
    connection = socket.socket()
    connection.settimeout(5)
    try:
        connection.bind((source, 0))
        connection.connect(("127.0.0.1", port))
    except OSError:
        connection.close()
        return None
    data = b""
    try:
        connection.sendall(b"GET /node/state HTTP/1.0\r\nAccept: application/json\r\n\r\n")
        while True:
            chunk = connection.recv(4096)
            if not chunk:
                break
            data += chunk
    except ConnectionError:
        pass
    except OSError:
        return None
    finally:
        connection.close()
    return data


def proxy_refuses(source):
    return exchange(source) == b""


def node_state():
    status, body = rest("GET", "/node/state")
    if status != 200:
        return None
    try:
        return json.loads(body)
    except ValueError:
        return body.strip()


def uart_locked():
    descriptor = os.open(SERIAL, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        fcntl.flock(descriptor, fcntl.LOCK_UN)
        return False
    except BlockingIOError:
        return True
    finally:
        os.close(descriptor)


def listens_on_ipv6_loopback(port):
    try:
        socket.create_connection(("::1", port), timeout=1).close()
        return True
    except OSError:
        return False


def tcp_reachable(address, port):
    try:
        socket.create_connection((address, port), timeout=1).close()
        return True
    except OSError:
        return False


def private(path, kind):
    status = os.lstat(path)
    return kind(status.st_mode) and status.st_uid == 0 and status.st_mode & 0o077 == 0


def ipv6(setting):
    return read(f"{IPV6_CONF}/{setting}")


def log_text():
    return read(AGENT_LOG) or ""


class HomeAssistant:
    def __init__(self, api, entities):
        self.api = api
        self.entities = {entity.object_id: entity for entity in entities}
        self.keys = {entity.object_id: entity.key for entity in entities}
        self.states = {}
        api.subscribe_states(self.received)

    def received(self, state):
        self.states[state.key] = state

    def value(self, object_id):
        state = self.states.get(self.keys[object_id])
        return None if state is None else state.state

    def summary(self):
        names = ["radio_mode", "radio_status", "radio_running_firmware", "radio_last_error"]
        return "; ".join(f"{name}={self.value(name)!r}" for name in names)


async def until(name, condition, timeout=10.0, detail=lambda: ""):
    deadline = time.monotonic() + timeout
    while not condition() and time.monotonic() < deadline:
        await asyncio.sleep(0.1)
    check(name, condition(), detail())


async def connect(psk=KEY, host="127.0.0.1"):
    api = APIClient(host, 6053, None, noise_psk=psk)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    return api, HomeAssistant(api, entities)


def start_agent():
    environment = dict(
        os.environ,
        WALLVIEW_RADIO_SERIAL=SERIAL,
        WALLVIEW_RADIO_IMAGES=IMAGES,
        WALLVIEW_OTBR_AGENT=OTBR,
        PATH=TOOLS + os.pathsep + os.environ.get("PATH", ""),
    )
    with open(AGENT_LOG, "a") as log:
        agent = subprocess.Popen([AGENT], env=environment, stdout=log, stderr=subprocess.STDOUT)
    confirm_setup()
    for _ in range(50):
        time.sleep(0.2)
        try:
            socket.create_connection(("127.0.0.1", 6053), timeout=1).close()
            break
        except OSError:
            pass
    return agent


async def first_run(agent):
    api, home_assistant = await connect()
    options = home_assistant.entities["radio_mode"].options
    check("the select offers Thread with the preview file, otbr-agent and the RCP image", options == ["Off", "Zigbee coordinator", "Thread"], options)
    await until("the probe finds the OpenThread RCP", lambda: "OpenThread RCP" in (home_assistant.value("radio_running_firmware") or ""), 20, home_assistant.summary)
    await until("the agent starts otbr-agent as its child in Thread mode", lambda: len(children(agent.pid, "otbr-agent")) == 1, 20, otbr_processes)
    await until("Radio status says Ready while otbr-agent runs", lambda: home_assistant.value("radio_status") == "Ready", 10, home_assistant.summary)
    await until("the REST API answers on port 8081 through the proxy", lambda: node_state() is not None, 30, lambda: rest("GET", "/node/state"))
    check("otbr-agent listens on a private Unix socket in a private directory owned by root", private(SOCKET_DIRECTORY, stat.S_ISDIR) and private(SOCKET, stat.S_ISSOCK), (oct(os.lstat(SOCKET_DIRECTORY).st_mode), oct(os.lstat(SOCKET).st_mode)))
    check("otbr-agent opens no TCP port of its own for the REST API", not tcp_reachable("127.0.0.1", 8082), tcp_reachable("127.0.0.1", 8082))
    check("the proxy closes a connection from any other address at once", proxy_refuses(STRANGER_ADDRESS), exchange(STRANGER_ADDRESS))
    check("the agent logs the refused address", f"the Thread REST API refused {STRANGER_ADDRESS}" in log_text(), log_text()[-400:])
    answer = exchange("127.0.0.1") or b""
    check("the proxy forwards the address of the Home Assistant that holds the encrypted API", answer.startswith((b"HTTP/1.0 200", b"HTTP/1.1 200")), answer[:80])
    check("the Home Assistant address is stored privately", read(CLIENT_FILE) == "127.0.0.1" and oct(os.stat(CLIENT_FILE).st_mode & 0o777) == "0o600", (read(CLIENT_FILE), oct(os.stat(CLIENT_FILE).st_mode)))
    status, headers = rest_headers("GET", "/node/state", {"Origin": "http://evil.example", "Accept": "application/json"})
    check("a response grants no foreign origin", status == 200 and headers.get("Access-Control-Allow-Origin") == "http://localhost", (status, headers))
    status, headers = rest_headers("OPTIONS", "/node", {"Origin": "http://evil.example", "Access-Control-Request-Method": "DELETE"})
    check("a preflight grants no foreign origin", headers.get("Access-Control-Allow-Origin") == "http://localhost", (status, headers))
    check("IPv6 is enabled with forwarding while Thread runs", ipv6("all/disable_ipv6") == "0" and ipv6("all/forwarding") == "1", (ipv6("all/disable_ipv6"), ipv6("all/forwarding")))
    check("the backbone accepts router advertisements while forwarding", ipv6("wlan0/accept_ra") == "2" and ipv6("wlan0/accept_ra_rt_info_max_plen") == "64", (ipv6("wlan0/accept_ra"), ipv6("wlan0/accept_ra_rt_info_max_plen")))
    check("otbr-agent holds the exclusive lock on the radio UART", uart_locked())
    check("the agent records the pid of otbr-agent", read(PIDFILE) == str(children(agent.pid, "otbr-agent")[0]), (read(PIDFILE), otbr_processes()))
    check("the REST API and the proxy listen on IPv4 only", not listens_on_ipv6_loopback(REST_PORT))
    check("the Thread data directory is private", oct(os.stat(THREAD_DATA).st_mode & 0o777) == "0o700", oct(os.stat(THREAD_DATA).st_mode))

    status, _ = rest("GET", "/node/dataset/active", accept="text/plain")
    check("a new border router has no active dataset", status == 204, status)
    status, body = rest("PUT", "/node/dataset/active", {"NetworkName": "ha-thread-e2e", "Channel": 15})
    check("Home Assistant's OTBR flow can create the active dataset", status in (200, 201), (status, body))
    status, body = rest("PUT", "/node/state", "enable")
    check("Home Assistant's OTBR flow can enable Thread", status in (200, 204), (status, body))
    await until("the border router forms the network and becomes leader", lambda: node_state() == "leader", 60, node_state)
    await until("otbr-agent stores its settings in the Thread data directory", lambda: any(os.path.getsize(os.path.join(THREAD_DATA, name)) > 0 for name in os.listdir(THREAD_DATA)), 10, lambda: os.listdir(THREAD_DATA))
    status, dataset = rest("GET", "/node/dataset/active", accept="text/plain")
    check("the active dataset reads back as TLVs", status == 200 and len(dataset.strip()) > 40, (status, dataset))
    status, border_agent = rest("GET", "/node/ba-id")
    check("the border agent id reads back", status == 200 and len(json.loads(border_agent)) == 32, (status, border_agent))

    log_mark = len(log_text())
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await until("selecting Zigbee coordinator only marks it pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"), 10, home_assistant.summary)
    check("otbr-agent keeps running while the mode is only pending", len(otbr_processes()) == 1, otbr_processes())
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await until("Apply stops otbr-agent", lambda: not otbr_processes(), 15, otbr_processes)
    await until("the flash attempt ends with an error from the simulated RCP", lambda: bool(home_assistant.value("radio_last_error")), 120, home_assistant.summary)
    after = log_text()[log_mark:]
    stopped = after.find("otbr-agent stopped")
    flashing = min([index for index in (after.find("Starting the radio bootloader"), after.find("radio: installing"), after.find("radio: running")) if index >= 0], default=-1)
    check("otbr-agent had exited before the agent touched the radio", stopped >= 0 and flashing > stopped, (stopped, flashing))
    check("the mode stays Thread and no marker is left after the refused flash", read(MODE_FILE) == "thread" and not os.path.exists(FLASH_FILE), (read(MODE_FILE), os.path.exists(FLASH_FILE)))
    await until("otbr-agent starts again after the job", lambda: len(children(agent.pid, "otbr-agent")) == 1, 30, otbr_processes)
    await until("the network comes back from the stored settings", lambda: node_state() == "leader", 60, node_state)
    check("the active dataset is the same after the restart", rest("GET", "/node/dataset/active", accept="text/plain")[1] == dataset)
    await api.disconnect()
    return dataset


async def second_run(agent, dataset):
    await until("the REST API answers after an agent restart before Home Assistant has reconnected", lambda: node_state() is not None, 60, lambda: rest("GET", "/node/state"))
    api, home_assistant = await connect()
    await until("after an agent restart otbr-agent runs again", lambda: len(children(agent.pid, "otbr-agent")) == 1, 30, otbr_processes)
    await until("the network comes back after an agent restart", lambda: node_state() == "leader", 60, node_state)
    check("the dataset survives an agent restart", rest("GET", "/node/dataset/active", accept="text/plain")[1] == dataset)

    api.select_command(home_assistant.keys["radio_mode"], "Off")
    await until("Off stops otbr-agent", lambda: not otbr_processes(), 15, otbr_processes)
    await until("Off is stored", lambda: read(MODE_FILE) == "off", 5, lambda: read(MODE_FILE))
    await until("IPv6 is disabled again without Thread", lambda: ipv6("all/disable_ipv6") == "1" and ipv6("default/disable_ipv6") == "1" and ipv6("all/forwarding") == "0", 5, lambda: (ipv6("all/disable_ipv6"), ipv6("default/disable_ipv6"), ipv6("all/forwarding")))
    check("the radio UART is free without Thread", not uart_locked())

    api.select_command(home_assistant.keys["radio_mode"], "Thread")
    await until("selecting Thread with the RCP running applies at once", lambda: read(MODE_FILE) == "thread", 5, lambda: read(MODE_FILE))
    await until("otbr-agent starts again", lambda: len(children(agent.pid, "otbr-agent")) == 1, 30, otbr_processes)
    await until("the network comes back", lambda: node_state() == "leader", 60, node_state)
    await api.disconnect()


async def third_run(agent, leftover):
    await until("without a stored address the proxy answers nobody", lambda: proxy_refuses("127.0.0.1"), 60, lambda: exchange("127.0.0.1"))
    check("the agent logs why nobody is forwarded", "no Home Assistant address is known yet" in log_text())
    confirm_setup()
    keyless = await setup()
    await asyncio.sleep(1)
    check("a keyless session never sets the address", proxy_refuses("127.0.0.1") and not os.path.exists(CLIENT_FILE), (exchange("127.0.0.1"), os.path.exists(CLIENT_FILE)))
    check("the keyless session can provision the key", await keyless.noise_encryption_set_key(KEY.encode()) is True)
    api, home_assistant = await connect()
    await until("a Home Assistant that completes the encrypted handshake is forwarded again", lambda: node_state() is not None, 30, lambda: exchange("127.0.0.1"))
    check("the address is stored again", read(CLIENT_FILE) == "127.0.0.1", read(CLIENT_FILE))
    second, _ = await connect(KEY, SECOND_CLIENT)
    check("another keyed client takes over the stored address", read(CLIENT_FILE) == SECOND_CLIENT, read(CLIENT_FILE))
    check("the first Home Assistant stays allowed while its session is open", (exchange("127.0.0.1") or b"").startswith((b"HTTP/1.0 200", b"HTTP/1.1 200")), exchange("127.0.0.1"))
    check("the second client is allowed", (exchange(SECOND_CLIENT) or b"").startswith((b"HTTP/1.0 200", b"HTTP/1.1 200")), exchange(SECOND_CLIENT))
    await api.disconnect()
    await until("a closed session is no longer allowed unless it is the stored one", lambda: proxy_refuses("127.0.0.1"), 15, lambda: exchange("127.0.0.1"))
    check("the stored address stays allowed after its session ends", (exchange(SECOND_CLIENT) or b"").startswith((b"HTTP/1.0 200", b"HTTP/1.1 200")), exchange(SECOND_CLIENT))
    await second.disconnect()
    api, home_assistant = await connect()
    await until("a new agent stops a leftover otbr-agent", lambda: leftover not in otbr_processes(), 30, otbr_processes)
    check("the agent logs the leftover it stopped", f"otbr-agent {leftover} left over" in log_text())
    await until("after the leftover otbr-agent runs again as the agent's child", lambda: len(children(agent.pid, "otbr-agent")) == 1, 30, otbr_processes)
    await until("the network comes back after the leftover", lambda: node_state() == "leader", 60, node_state)
    check("the proxy forwards the Home Assistant before the key is cleared", (exchange("127.0.0.1") or b"").startswith((b"HTTP/1.0 200", b"HTTP/1.1 200")), exchange("127.0.0.1"))
    check("clearing the API key succeeds", await api.noise_encryption_set_key(b"") is True)
    await until("clearing the API key removes the stored address", lambda: not os.path.exists(CLIENT_FILE), 10, lambda: read(CLIENT_FILE))
    await until("clearing the API key stops the proxy from forwarding anybody", lambda: proxy_refuses("127.0.0.1"), 10, lambda: exchange("127.0.0.1"))
    check("the agent logs that nobody is forwarded after the key was cleared", "answers nobody until Home Assistant connects over the encrypted API again" in log_text())
    await api.disconnect()
    confirm_setup()
    keyless = await setup()
    check("the key can be provisioned again after it was cleared", await keyless.noise_encryption_set_key(KEY.encode()) is True)
    await keyless.disconnect()


def recreate_wifi(gap):
    subprocess.run(["ip", "link", "del", "wlan0"], check=True)
    time.sleep(gap)
    subprocess.run(["ip", "link", "add", "wlan0", "type", "dummy"], check=True)
    time.sleep(1.5)
    subprocess.run(["ip", "link", "set", "wlan0", "up"], check=True)


def interface_index():
    return read("/sys/class/net/wlan0/ifindex")


async def fourth_run(agent):
    api, home_assistant = await connect()
    await until("before the Wi-Fi change otbr-agent runs as the agent's child", lambda: len(children(agent.pid, "otbr-agent")) == 1, 30, otbr_processes)
    before = children(agent.pid, "otbr-agent")[0]
    index = interface_index()
    recreate_wifi(8)
    check("the re-created Wi-Fi interface has a new index", interface_index() != index, (index, interface_index()))
    await until("otbr-agent is restarted on the new Wi-Fi interface", lambda: len(children(agent.pid, "otbr-agent")) == 1 and children(agent.pid, "otbr-agent")[0] != before, 40, otbr_processes)
    check("the agent logs the restart for the Wi-Fi interface", "the Wi-Fi interface changed, restarting otbr-agent" in log_text())
    await until("the REST API answers again after the Wi-Fi change", lambda: node_state() is not None, 60, lambda: rest("GET", "/node/state"))
    await until("the network comes back after the Wi-Fi change", lambda: node_state() == "leader", 60, node_state)
    check("IPv6 is set up again on the new Wi-Fi interface", ipv6("wlan0/accept_ra") == "2" and ipv6("wlan0/accept_ra_rt_info_max_plen") == "64", (ipv6("wlan0/accept_ra"), ipv6("wlan0/accept_ra_rt_info_max_plen")))
    await until("Radio status says Ready again", lambda: home_assistant.value("radio_status") == "Ready", 20, home_assistant.summary)

    waiting_pid = children(agent.pid, "otbr-agent")[0]
    subprocess.run(["ip", "link", "del", "wlan0"], check=True)
    await until("without Wi-Fi no otbr-agent of the agent runs", lambda: not children(agent.pid, "otbr-agent"), 20, otbr_processes)
    await until("Radio status says the border router waits for Wi-Fi", lambda: home_assistant.value("radio_status") == "The Thread border router waits for Wi-Fi", 30, home_assistant.summary)
    time.sleep(3)
    check("the agent does not restart otbr-agent in a loop while Wi-Fi is absent", not children(agent.pid, "otbr-agent"), otbr_processes())
    subprocess.run(["ip", "link", "add", "wlan0", "type", "dummy"], check=True)
    time.sleep(1.5)
    subprocess.run(["ip", "link", "set", "wlan0", "up"], check=True)
    await until("otbr-agent starts when Wi-Fi comes back", lambda: len(children(agent.pid, "otbr-agent")) == 1 and children(agent.pid, "otbr-agent")[0] != waiting_pid, 40, otbr_processes)
    await until("the network comes back after Wi-Fi was gone", lambda: node_state() == "leader", 60, node_state)

    stranger_directory = os.path.join(WORK, "stranger")
    os.makedirs(stranger_directory)
    stranger_program = os.path.join(stranger_directory, "otbr-agent")
    shutil.copy(shutil.which("sleep"), stranger_program)
    stranger = subprocess.Popen([stranger_program, "600"])
    try:
        time.sleep(1)
        api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
        await until("selecting Zigbee coordinator only marks it pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"), 10, home_assistant.summary)
        api.button_command(home_assistant.keys["apply_radio_mode"])
        await until("Apply refuses beside an otbr-agent the agent did not start", lambda: home_assistant.value("radio_last_error") == STRANGER, 60, home_assistant.summary)
        check("the refused Apply leaves the mode and no flash marker", read(MODE_FILE) == "thread" and not os.path.exists(FLASH_FILE), (read(MODE_FILE), os.path.exists(FLASH_FILE)))
        check("the agent did not stop the other otbr-agent", stranger.poll() is None)
        await until("Radio status names the other otbr-agent", lambda: home_assistant.value("radio_status") == STRANGER, 30, home_assistant.summary)
        check("the agent starts no otbr-agent beside the other one", not children(agent.pid, "otbr-agent"), otbr_processes())
    finally:
        stranger.kill()
        stranger.wait()
    await until("otbr-agent of the agent starts once the other one is gone", lambda: len(children(agent.pid, "otbr-agent")) == 1, 60, otbr_processes)
    await until("the network comes back after the other otbr-agent", lambda: node_state() == "leader", 60, node_state)
    await api.disconnect()


def main():
    if sys.argv[1:] == ["--pins"]:
        print(" ".join(f"{hashlib.sha256(image).hexdigest()}:{name}" for name, image in test_images()))
        return
    prepare()
    rcp = SimulatedRcp()
    try:
        agent = start_agent()
        try:
            dataset = asyncio.run(first_run(agent))
        finally:
            agent.send_signal(signal.SIGKILL)
            agent.wait(10)
        deadline = time.monotonic() + 15
        while otbr_processes() and time.monotonic() < deadline:
            time.sleep(0.1)
        check("otbr-agent stops when the agent is killed", not otbr_processes(), otbr_processes())
        for pid in otbr_processes():
            os.kill(pid, signal.SIGKILL)

        agent = start_agent()
        try:
            asyncio.run(second_run(agent, dataset))
            leftover = children(agent.pid, "otbr-agent")[0]
            os.kill(leftover, signal.SIGSTOP)
        finally:
            agent.send_signal(signal.SIGKILL)
            agent.wait(10)
        time.sleep(1)
        check("a stopped otbr-agent outlives the killed agent and keeps the UART", leftover in otbr_processes() and uart_locked(), otbr_processes())

        os.remove(CLIENT_FILE)
        os.remove(KEY_FILE)
        agent = start_agent()
        try:
            asyncio.run(third_run(agent, leftover))
            asyncio.run(fourth_run(agent))
        finally:
            agent.terminate()
            agent.wait(20)
        deadline = time.monotonic() + 15
        while otbr_processes() and time.monotonic() < deadline:
            time.sleep(0.1)
        check("otbr-agent stops with the agent", not otbr_processes(), otbr_processes())
        for pid in otbr_processes():
            os.kill(pid, signal.SIGKILL)
    finally:
        rcp.stop()
    sys.exit(0 if results and all(results) else 1)


main()
