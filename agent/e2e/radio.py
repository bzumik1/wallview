import asyncio
import base64
import hashlib
import json
import os
import select
import socket
import struct
import subprocess
import sys
import termios
import threading
import time
import tty
import zlib

from aioesphomeapi import APIClient, EntityCategory, UpdateCommand

PINS_ONLY = sys.argv[1:] == ["--pins"]
if not PINS_ONLY and len(sys.argv) != 4:
    print("usage: radio.py AGENT WORK RELEASE_AGENT | --pins", file=sys.stderr)
    sys.exit(2)
AGENT, WORK, RELEASE_AGENT = ("", "", "") if PINS_ONLY else sys.argv[1:4]
IMAGES = os.path.join(WORK, "radio")
UNPINNED_IMAGES = os.path.join(WORK, "radio-unpinned")
SERIAL = os.path.join(WORK, "radio-tty")
AGENT_LOG = os.path.join(WORK, "agent.log")
EMPTY_IMAGES = os.path.join(WORK, "no-radio-images")
FALLBACK_IMAGES = os.path.join(WORK, "radio-with-fallback")
ROUTER_IMAGES = os.path.join(WORK, "radio-with-router")
TOOLS = os.path.join(WORK, "bin")
BOOT_LOG = os.path.join(WORK, "wallview-boot.log")
REBOOT_LOG = os.path.join(WORK, "reboot.log")
REBOOT_FAILS = os.path.join(WORK, "reboot-fails")
NO_REBOOT = "/run/wallview/no-reboot"
DO_NOT_POWER_OFF = "Do not restart or power off the panel."
MODE_FILE = "/data/wallview/radio-mode"
FLASH_FILE = "/data/wallview/radio-flash"
THREAD_PREVIEW_FILE = "/data/wallview/radio-thread-preview"
ROUTER_PREVIEW_FILE = "/data/wallview/radio-router-preview"
FLOW_CONTROL_FILE = "/data/wallview/radio-flow-control"
ZERO = base64.b64encode(bytes(32)).decode()
GUARD_LINE = "wallview-guard family=80 swcapa0=00000002 swcapa1=00000000"
ROUTER_GUARD_LINE = "wallview-guard family=80 swcapa0=00000002 swcapa1=00000001 boots=1"
STEERING_DELAY = 1.5
ROUTER_PROMPT = b"zigbee_router>"
MENU = b"\r\nGecko Bootloader v1.12.00\r\n1. upload gbl\r\n2. run\r\n3. ebl info\r\nBL > "
RCP_VERSION = "SL-OPENTHREAD/2.4.4.0_GitHub-7074a43e4; EFR32; Oct 21 2024 14:40:57"
NCP_VERSION = "9.1.1.2"
NCP_NAME = "skyconnect_zigbee_ncp_test.gbl"
RCP_NAME = "skyconnect_openthread_rcp_test.gbl"
ROUTER_NAME = "nspanel_pro_zigbee_router_test.gbl"
UNPINNED_NCP_VERSION = "9.1.1.3"
BLOCK = 128
BLOCK_WRITE = 0.09
XMODEM_TIMEOUT = 2.5
ASH_RESERVED = {0x7E, 0x7D, 0x11, 0x13, 0x18, 0x1A}
HDLC_RESERVED = {0x7E, 0x7D, 0x11, 0x13, 0xF8}
ASH_RESET = bytes([0x1A, 0xC0, 0x38, 0xBC, 0x7E])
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


def crc_ccitt(data, crc):
    for byte in data:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) if crc & 0x8000 else crc << 1
            crc &= 0xFFFF
    return crc


def fcs(data):
    value = 0xFFFF
    for byte in data:
        value ^= byte
        for _ in range(8):
            value = (value >> 1) ^ 0x8408 if value & 1 else value >> 1
    return value ^ 0xFFFF


def randomize(data):
    output = bytearray()
    random = 0x42
    for byte in data:
        output.append(byte ^ random)
        random = (random >> 1) ^ 0xB8 if random & 1 else random >> 1
    return bytes(output)


def escape(data, reserved):
    output = bytearray()
    for byte in data:
        output += bytes([0x7D, byte ^ 0x20]) if byte in reserved else bytes([byte])
    return bytes(output)


def ash_frame(body):
    return escape(body + struct.pack(">H", crc_ccitt(body, 0xFFFF)), ASH_RESERVED) + b"\x7e"


def hdlc_frame(payload):
    return b"\x7e" + escape(payload + struct.pack("<H", fcs(payload)), HDLC_RESERVED) + b"\x7e"


class Decoder:
    def __init__(self, valid):
        self.valid = valid
        self.buffer = bytearray()
        self.escaped = False

    def push(self, data):
        frames = []
        for byte in data:
            if byte == 0x7E:
                if len(self.buffer) >= 3 and self.valid(bytes(self.buffer)):
                    frames.append(bytes(self.buffer[:-2]))
                self.buffer.clear()
                self.escaped = False
            elif byte == 0x7D:
                self.escaped = True
            elif byte in (0x11, 0x13):
                continue
            elif byte == 0x1A and self.valid is ash_valid:
                self.buffer.clear()
                self.escaped = False
            else:
                self.buffer.append(byte ^ 0x20 if self.escaped else byte)
                self.escaped = False
        return frames


def ash_valid(buffer):
    return crc_ccitt(buffer[:-2], 0xFFFF) == struct.unpack(">H", buffer[-2:])[0]


def hdlc_valid(buffer):
    return fcs(buffer[:-2]) == struct.unpack("<H", buffer[-2:])[0]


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


class Chip:
    def __init__(self, image, rcp_image, router_image):
        self.master, self.slave = os.openpty()
        tty.setraw(self.slave)
        os.symlink(os.ttyname(self.slave), SERIAL)
        self.image = image
        self.rcp_image = rcp_image
        self.router_image = router_image
        self.network = "none"
        self.refuse_leave = False
        self.steering_due = None
        self.commands = []
        self.events = []
        self.cli = b""
        self.rejects = None
        self.state = "rcp"
        self.application = "rcp"
        self.flashed = None
        self.uploads = 0
        self.partial_started = False
        self.receiving = None
        self.packet = bytearray()
        self.last_byte = time.monotonic()
        self.ash = Decoder(ash_valid)
        self.hdlc = Decoder(hdlc_valid)
        self.resets = 0
        self.ncp_frame = 0
        self.flow_control = 0x01
        threading.Thread(target=self.serve, daemon=True).start()

    def emit(self, data):
        os.write(self.master, data)

    def serve(self):
        while True:
            ready, _, _ = select.select([self.master], [], [], 0.2)
            if not ready:
                self.time_out()
                continue
            try:
                data = os.read(self.master, 4096)
            except OSError:
                time.sleep(0.05)
                continue
            self.feed(data)

    def time_out(self):
        self.settle_steering()
        if self.receiving is None or time.monotonic() - self.last_byte < XMODEM_TIMEOUT:
            return
        if self.receiving:
            self.application = None
        self.receiving = None
        self.packet = bytearray()
        self.emit(b"\r\nSerial upload aborted\r\ntimeout\r\n" + MENU)

    def feed(self, data):
        self.last_byte = time.monotonic()
        while data:
            if self.state == "bootloader":
                self.bootloader_byte(data[0])
                data = data[1:]
            elif self.state == "rcp":
                for frame in self.hdlc.push(data):
                    self.rcp(frame)
                data = b""
            elif self.state == "ncp":
                for frame in self.ash.push(data):
                    self.ncp(frame)
                data = b""
            elif self.state == "router":
                self.router(data)
                data = b""
            else:
                data = b""

    def start_application(self):
        if self.application is None:
            self.partial_started = True
            self.state = "dead"
            return
        if self.application == self.rejects:
            self.emit(GUARD_LINE.encode() + b"\r\n" + MENU)
            return
        self.state = self.application
        self.ash = Decoder(ash_valid)
        self.hdlc = Decoder(hdlc_valid)
        self.ncp_frame = 0
        if self.application == "router":
            self.network = "none"
            self.cli = b""
            self.emit(ROUTER_GUARD_LINE.encode() + b"\r\n" + ROUTER_PROMPT)

    def rcp(self, frame):
        if frame == b"\x81\x02\x02":
            self.emit(hdlc_frame(b"\x81\x06\x02" + RCP_VERSION.encode() + b"\0"))
        elif frame == b"\x81\x01\x03":
            self.state = "bootloader"

    def settle_steering(self):
        if self.steering_due is None or time.monotonic() < self.steering_due:
            return
        self.steering_due = None
        self.network = "joined"
        self.emit(b"Network Steering Completed: Join Success (0x00)\r\n" + ROUTER_PROMPT)

    def router(self, data):
        self.cli += data
        while b"\r\n" in self.cli:
            line, self.cli = self.cli.split(b"\r\n", 1)
            command = line.decode(errors="replace")
            self.commands.append(command)
            if command == "version":
                self.emit(b"stack ver. [9.1.1.2 GA]\r\n" + ROUTER_PROMPT)
            elif command == "info":
                self.settle_steering()
                joined = self.network == "joined"
                channel, pan, node, node_type, state = (25, 0x1A2B, 0x3C4D, 1, 2) if joined else (0, 0xFFFF, 0xFFFF, 0, 1 if self.network == "joining" else 0)
                self.emit(
                    f"node [0000000000000000] chan [{channel}] pwr [3]\r\npanID [0x{pan:04X}] nodeID [0x{node:04X}] xpan [0x0000000000000000]\r\nnodeType [0x{node_type:02X}]\r\nnetwork state [{state:02X}]\r\n".encode() + ROUTER_PROMPT
                )
            elif command == "plugin network-steering start 0":
                self.network = "joining"
                self.steering_due = time.monotonic() + STEERING_DELAY
                self.emit(b"\r\n" + ROUTER_PROMPT)
            elif command == "network leave" and self.refuse_leave:
                self.emit(b"leave 0x70\r\n" + ROUTER_PROMPT)
            elif command == "network leave":
                self.network = "none"
                self.events.append("leave")
                self.emit(b"leave 0x00\r\n" + ROUTER_PROMPT)
            elif command == "bootloader reboot":
                self.state = "bootloader"
                self.emit(MENU)
            else:
                self.emit(b"\r\n" + ROUTER_PROMPT)

    def bootloader_byte(self, byte):
        if self.receiving is not None:
            self.xmodem(byte)
        elif byte == ord("1"):
            self.uploads += 1
            self.events.append("upload")
            self.receiving = bytearray()
            self.packet = bytearray()
            self.emit(b"\r\nbegin upload\r\nC")
        elif byte == ord("2"):
            self.start_application()
        elif byte == ord("3"):
            self.emit(MENU)

    def xmodem(self, byte):
        if not self.packet and byte == 0x04:
            received = bytes(self.receiving)
            self.receiving = None
            self.emit(b"\x06")
            application = None
            for name, image in (("ncp", self.image), ("rcp", self.rcp_image), ("router", self.router_image)):
                tail = received[len(image):]
                if received[: len(image)] == image and tail == b"\xff" * len(tail):
                    application = name
            if application:
                self.application = application
                self.flashed = received
                self.emit(b"\r\nSerial upload complete\r\n" + MENU)
            else:
                self.application = None
                self.emit(b"\r\nSerial upload aborted\r\nGBL parse error\r\n" + MENU)
            return
        if not self.packet and byte == 0x18:
            if self.receiving:
                self.application = None
            self.receiving = None
            self.emit(b"\r\nSerial upload aborted\r\ncancelled by host\r\n" + MENU)
            return
        self.packet.append(byte)
        if len(self.packet) < BLOCK + 5:
            return
        packet = bytes(self.packet)
        self.packet = bytearray()
        number = packet[1]
        payload = packet[3 : 3 + BLOCK]
        expected = (len(self.receiving) // BLOCK + 1) & 0xFF
        if packet[0] != 0x01 or packet[2] != 0xFF - number or crc_ccitt(payload, 0) != struct.unpack(">H", packet[-2:])[0]:
            self.emit(b"\x15")
            return
        if number == (expected - 1) & 0xFF and self.receiving:
            self.emit(b"\x06")
            return
        if number != expected:
            self.receiving = None
            self.application = None
            self.emit(b"\x18\x18\r\nSerial upload aborted\r\nout of sequence\r\n" + MENU)
            return
        self.receiving += payload
        self.application = None
        time.sleep(BLOCK_WRITE)
        self.emit(b"\x06")

    def ncp(self, frame):
        control = frame[0]
        if control == 0xC0:
            self.resets += 1
            self.ncp_frame = 0
            self.emit(ash_frame(bytes([0xC1, 0x02, 0x0B])))
            return
        if control & 0x80:
            return
        self.emit(ash_frame(bytes([0x80 | (((control >> 4) + 1) & 7)])))
        self.ezsp(randomize(frame[1:]))

    def ezsp(self, payload):
        sequence = payload[0]
        if len(payload) > 4 and payload[2] == 0x01:
            frame_id = payload[3] | payload[4] << 8
            response = bytes([sequence, 0x80, 0x01, payload[3], payload[4]])
        else:
            frame_id = payload[2]
            response = bytes([sequence, 0x80, payload[2]])
        parameters = payload[5:] if payload[2] == 0x01 else payload[3:]
        if frame_id == 0x0000:
            self.ncp_send(response + bytes([19, 2]) + struct.pack("<H", 0x9110))
        elif frame_id == 0x00AA and parameters == bytes([0x11]):
            self.ncp_send(response + bytes([0, 0, 0, 0, 7]) + struct.pack("<H", 0) + bytes([9, 1, 1, 2, 0xAA]))
        elif frame_id == 0x0047 and parameters == bytes([3, 0x00, 0x00, 0x00]):
            self.ncp_send(response + bytes([0, 0, 0, 0, 7, 0x00, 0x80, 0x00, 0x10, 0, 0, 0]))
        elif frame_id == 0x0047 and parameters == bytes([3, 0x04, 0x00, 0x00]):
            self.ncp_send(response + bytes([0, 0, 0, 0, 4, 0x04, 0x80, 0x00, self.flow_control]))
        elif frame_id == 0x0081:
            self.ncp_send(response + parameters)
        elif frame_id == 0x008F and parameters:
            self.ncp_send(response + bytes([0, 0, 0, 0]))
            self.state = "bootloader"

    def hardware_flow(self):
        return bool(termios.tcgetattr(self.master)[2] & termios.CRTSCTS)

    def ncp_send(self, payload):
        self.emit(ash_frame(bytes([(self.ncp_frame & 7) << 4]) + randomize(payload)))
        self.ncp_frame = (self.ncp_frame + 1) & 7


class HomeAssistant:
    def __init__(self, api, entities):
        self.api = api
        self.entities = {entity.object_id: entity for entity in entities}
        self.keys = {entity.object_id: entity.key for entity in entities}
        self.states = {}
        self.progress = []
        self.statuses = []
        self.networks = []
        api.subscribe_states(self.received)

    def received(self, state):
        self.states[state.key] = state
        if state.key == self.keys.get("radio_flash_progress") and not state.missing_state:
            self.progress.append(state.state)
        if state.key == self.keys.get("radio_status"):
            self.statuses.append(state.state)
        if state.key == self.keys.get("zigbee_network"):
            self.networks.append(state.state)

    def state(self, object_id):
        return self.states.get(self.keys[object_id])

    def value(self, object_id):
        state = self.state(object_id)
        return None if state is None else state.state

    async def until(self, name, condition, timeout=10.0):
        deadline = time.monotonic() + timeout
        while not condition() and time.monotonic() < deadline:
            await asyncio.sleep(0.05)
        check(name, condition(), self.summary())

    def summary(self):
        names = ["radio_mode", "radio_status", "radio_running_firmware", "radio_last_error", "radio_client_connected"]
        return "; ".join(f"{name}={self.value(name)!r}" for name in names if name in self.keys)


def log_since(offset):
    with open(AGENT_LOG) as file:
        file.seek(offset)
        return file.read()


def write_tool(name, body):
    path = os.path.join(TOOLS, name)
    with open(path, "w") as file:
        file.write("#!/bin/sh\n" + body)
    os.chmod(path, 0o755)


def lines(path):
    try:
        with open(path) as file:
            return file.read().splitlines()
    except FileNotFoundError:
        return []


def radio_check(*arguments):
    environment = dict(os.environ, WALLVIEW_RADIO_SERIAL=SERIAL)
    try:
        finished = subprocess.run([AGENT, "radio-check", *arguments], env=environment, capture_output=True, text=True, timeout=30)
    except subprocess.TimeoutExpired:
        return None, "timed out"
    return finished.returncode, finished.stdout + finished.stderr


def ncp_image(version):
    return build_image({"metadata_version": 1, "fw_type": "zigbee_ncp", "ezsp_version": version, "baudrate": 115200})


def rcp_test_image():
    return build_image({"metadata_version": 1, "fw_type": "openthread_rcp", "ot_rcp_version": "SL-OPENTHREAD/3.1.1.0", "baudrate": 115200})


def router_test_image():
    return build_image({"metadata_version": 1, "fw_type": "zigbee_router", "sdk_version": "2026.6.1", "baudrate": 115200})


def write_images(directory, image, rcp_image=None, router_image=None):
    os.makedirs(directory)
    files = [(NCP_NAME, image)] + ([(RCP_NAME, rcp_image)] if rcp_image else []) + ([(ROUTER_NAME, router_image)] if router_image else [])
    for name, content in files:
        with open(os.path.join(directory, name), "wb") as file:
            file.write(content)
    with open(os.path.join(directory, "SHA256SUMS"), "w") as file:
        for name, content in files:
            file.write(f"{hashlib.sha256(content).hexdigest()}  {name}\n")


def prepare():
    os.makedirs(TOOLS)
    write_tool("wallview-boot", f"""echo "$*" >> {BOOT_LOG}
case "$1" in
hold) mkdir -p /run/wallview; echo $(($(cut -d. -f1 /proc/uptime) + $2)) > {NO_REBOOT} ;;
release) rm -f {NO_REBOOT} ;;
esac
""")
    write_tool("reboot", f'echo "$*" >> {REBOOT_LOG}\n[ ! -e {REBOOT_FAILS} ]\n')
    write_tool("wallview-log", "exit 0\n")
    os.makedirs(EMPTY_IMAGES)
    image = ncp_image(NCP_VERSION)
    rcp_image = rcp_test_image()
    router_image = router_test_image()
    write_images(IMAGES, image)
    write_images(UNPINNED_IMAGES, ncp_image(UNPINNED_NCP_VERSION))
    write_images(FALLBACK_IMAGES, image, rcp_image)
    write_images(ROUTER_IMAGES, image, router_image=router_image)
    return image, rcp_image, router_image


async def bridge_answers():
    loop = asyncio.get_running_loop()
    connection = socket.create_connection(("127.0.0.1", 6638), timeout=5)
    connection.setblocking(False)
    try:
        await loop.sock_sendall(connection, ASH_RESET)
        deadline = time.monotonic() + 5
        received = b""
        while b"\x7e" not in received and time.monotonic() < deadline:
            try:
                received += await asyncio.wait_for(loop.sock_recv(connection, 64), 1)
            except asyncio.TimeoutError:
                pass
        return connection, Decoder(ash_valid).push(received)
    except Exception:
        connection.close()
        raise


async def connect_radio():
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    return api, HomeAssistant(api, entities)


async def failed_restart(api, home_assistant, name):
    count = len(lines(REBOOT_LOG))
    open(REBOOT_FAILS, "w").close()
    api.button_command(home_assistant.keys["restart"])
    await home_assistant.until(name, lambda: len(lines(REBOOT_LOG)) == count + 1 and home_assistant.value("operation_refusal") == "The restart command failed.")
    os.remove(REBOOT_FAILS)


async def repair_record(chip, label):
    api, home_assistant = await connect_radio()
    restart = home_assistant.keys["restart"]
    apply = home_assistant.keys["apply_radio_mode"]
    if label == "late":
        await home_assistant.until("the coordinator starts without a marker", lambda: home_assistant.value("radio_status") == "Ready", 20)
        with open(FLASH_FILE, "w") as file:
            file.write("zigbee_ncp")
    await failed_restart(api, home_assistant, f"the {label} record does not block a restart")
    await home_assistant.until(f"Radio status explains the {label} record with healthy firmware",
                               lambda: "invalid or unreadable" in (home_assistant.value("radio_status") or "")
                               and "Apply radio mode" in home_assistant.value("radio_status")
                               and NCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 20)
    resets = chip.resets
    if label == "unreadable":
        api.button_command(apply)
        await home_assistant.until("failed removal keeps repair available", lambda: "cannot remove" in (home_assistant.value("radio_last_error") or ""), 20)
        os.rmdir(FLASH_FILE)
        await failed_restart(api, home_assistant, "a restart is possible after the failed removal")
        check("a missing file alone does not end the repair", "invalid or unreadable" in (home_assistant.value("radio_status") or ""), home_assistant.summary())
        resets = chip.resets
    restarts = len(lines(REBOOT_LOG))
    api.button_command(apply)
    await home_assistant.until(f"Apply verifies the radio after the {label} record", lambda: home_assistant.value("radio_status") == "Ready", 20)
    check(f"repair of the {label} record probes without flashing or restarting",
          chip.resets > resets and chip.uploads == 0 and not os.path.exists(FLASH_FILE) and len(lines(REBOOT_LOG)) == restarts)
    api.button_command(restart)
    await home_assistant.until(f"a fresh restart succeeds after {label} record recovery", lambda: len(lines(REBOOT_LOG)) == restarts + 1)
    await api.disconnect()


async def run(chip, image):
    api, home_assistant = await connect_radio()
    wanted = ["radio_mode", "apply_radio_mode", "radio_firmware", "radio_status", "radio_flash_progress", "radio_last_error", "radio_running_firmware", "zigbee_network", "join_zigbee_network", "leave_zigbee_network"]
    missing = [name for name in wanted if name not in home_assistant.keys]
    check("the radio entities exist", not missing, missing)
    if missing:
        return
    options = home_assistant.entities["radio_mode"].options
    check("the select offers only modes this OS can run", options == ["Off", "Zigbee coordinator"], options)

    await home_assistant.until("the probe finds the OpenThread RCP", lambda: RCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 20)
    check("the radio mode starts Off", home_assistant.value("radio_mode") == "Off", home_assistant.value("radio_mode"))
    check("the Zigbee network sensor is empty outside router mode", home_assistant.value("zigbee_network") == "", home_assistant.value("zigbee_network"))
    categories = {name: home_assistant.entities[name].entity_category for name in ("join_zigbee_network", "leave_zigbee_network")}
    check("Join and Leave are config buttons", all(category == EntityCategory.CONFIG for category in categories.values()), categories)
    update = home_assistant.state("radio_firmware")
    check("no update is offered for a firmware without an image", update is not None and update.latest_version == update.current_version, update)

    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until("selecting a mode that needs other firmware only marks it pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
    check("the select shows the pending mode", home_assistant.value("radio_mode") == "Zigbee coordinator", home_assistant.value("radio_mode"))
    await asyncio.sleep(1)
    check("nothing is flashed without Apply", chip.uploads == 0 and chip.state == "rcp", (chip.uploads, chip.state))
    check("the stored mode is unchanged", read(MODE_FILE) is None, read(MODE_FILE))

    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("the upload reports progress", lambda: any(0 < value < 100 for value in home_assistant.progress), 60)
    check("restarts are held while the radio is written", os.path.exists(NO_REBOOT) and lines(BOOT_LOG) == ["hold 600"], (os.path.exists(NO_REBOOT), lines(BOOT_LOG)))
    flash_refusals = log_since(0).count("operation refused: The radio is being flashed.")
    api.button_command(home_assistant.keys["restart"])
    api.update_command(key=home_assistant.keys["wallview_os"], command=UpdateCommand.INSTALL)
    await home_assistant.until("a running flash refuses Restart and Install", lambda: log_since(0).count("operation refused: The radio is being flashed.") == flash_refusals + 2 and home_assistant.value("operation_refusal") == "The radio is being flashed.")
    check("both were refused while the flash still ran", os.path.exists(FLASH_FILE) and read(MODE_FILE) is None, (os.path.exists(FLASH_FILE), read(MODE_FILE)))
    await home_assistant.until("Apply installs the coordinator firmware and stores the mode", lambda: read(MODE_FILE) == "zigbee-coordinator", 120)
    check("the Restart button is ignored during the flash", lines(REBOOT_LOG) == [], lines(REBOOT_LOG))
    check("the status warns against a restart or power cut during the flash", any(DO_NOT_POWER_OFF in (status or "") for status in home_assistant.statuses), home_assistant.statuses)
    await home_assistant.until("the restart hold is released after the flash", lambda: not os.path.exists(NO_REBOOT) and lines(BOOT_LOG) == ["hold 600", "release"])
    await home_assistant.until("the new firmware is probed", lambda: f"EmberZNet {NCP_VERSION}" in (home_assistant.value("radio_running_firmware") or ""), 10)
    await home_assistant.until("the status returns to Ready", lambda: home_assistant.value("radio_status") == "Ready", 10)
    check("the uploaded image is the catalogued one, padded with 0xFF", chip.flashed is not None and chip.flashed.rstrip(b"\xff") == image.rstrip(b"\xff"))
    check("one upload was enough", chip.uploads == 1, chip.uploads)
    check("no partial image was ever started", not chip.partial_started)
    check("the flash marker is removed", not os.path.exists(FLASH_FILE))
    check("progress was reported during the upload", any(0 < value < 100 for value in home_assistant.progress), home_assistant.progress)
    progress = home_assistant.state("radio_flash_progress")
    check("progress is cleared afterwards", progress is not None and progress.missing_state, progress)
    check("no error is reported", home_assistant.value("radio_last_error") == "", home_assistant.value("radio_last_error"))
    update = home_assistant.state("radio_firmware")
    check("the update entity reports the running version", update.current_version == NCP_VERSION and update.latest_version == NCP_VERSION and not update.in_progress, update)
    status, output = radio_check()
    check("radio-check refuses while the Radio mode is not Off", status == 1 and "Radio mode is zigbee-coordinator; set it to Off first" in output, (status, output))

    connection = None
    for _ in range(50):
        try:
            connection, frames = await bridge_answers()
            break
        except OSError:
            await asyncio.sleep(0.2)
    check("the Zigbee bridge forwards to the new firmware", connection is not None and b"\xc1\x02\x0b" in frames, connection and frames)
    bridge_log = log_since(0)
    check("an NCP that reports hardware flow control gets it only while CTS can be read", "cannot read CTS" in bridge_log and "flow control none" in bridge_log and "flow control hardware" not in bridge_log and not chip.hardware_flow(), bridge_log[-2000:])
    await home_assistant.until("the bridge reports the connected host", lambda: home_assistant.value("radio_client_connected") is True)
    api.select_command(home_assistant.keys["radio_mode"], "Off")
    await home_assistant.until("Off applies at once and stops the bridge", lambda: read(MODE_FILE) == "off" and home_assistant.value("radio_client_connected") is False)
    if connection:
        connection.close()
    with open(FLOW_CONTROL_FILE, "w") as file:
        file.write("hardware\n")
    log_start = os.path.getsize(AGENT_LOG)
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until("selecting the coordinator again needs no flash", lambda: read(MODE_FILE) == "zigbee-coordinator" and home_assistant.value("radio_status") == "Ready")
    check("still only one upload", chip.uploads == 1, chip.uploads)
    await home_assistant.until("hardware in the flow control file sets CRTSCTS on the coordinator bridge", lambda: "flow control hardware" in log_since(log_start) and chip.hardware_flow())
    log_start = os.path.getsize(AGENT_LOG)
    api.select_command(home_assistant.keys["radio_mode"], "Off")
    await home_assistant.until("Off closes the bridge and clears CRTSCTS", lambda: read(MODE_FILE) == "off" and "bridge on port 6638 closed" in log_since(log_start) and not chip.hardware_flow())
    with open(FLOW_CONTROL_FILE, "w") as file:
        file.write("none\n")
    log_start = os.path.getsize(AGENT_LOG)
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until("none in the flow control file keeps CRTSCTS off", lambda: "flow control none" in log_since(log_start) and not chip.hardware_flow())
    check("the forced setting skips the CTS check", "cannot read CTS" not in log_since(log_start), log_since(log_start))
    with open(MODE_FILE, "w") as file:
        file.write("off\n")
    status, output = radio_check()
    check("radio-check cannot open the port while the bridge holds it", status == 1 and "in use by another program" in output, (status, output))
    with open(MODE_FILE, "w") as file:
        file.write("zigbee-coordinator\n")
    os.remove(FLOW_CONTROL_FILE)
    await api.disconnect()


async def fall_back(chip):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    await home_assistant.until("the probe finds the OpenThread RCP", lambda: RCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 20)
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until("selecting the coordinator marks it pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("a new image that starts into the bootloader is replaced by the previous firmware", lambda: "started into the bootloader" in (home_assistant.value("radio_last_error") or "") and RCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 120)
    await home_assistant.until("the status returns to Ready", lambda: home_assistant.value("radio_status") == "Ready", 10)
    last_error = home_assistant.value("radio_last_error") or ""
    check("the error names the guard line and the firmware that runs again", GUARD_LINE in last_error and "OpenThread RCP" in last_error, last_error)
    check("the agent log carries the guard line", GUARD_LINE in log_since(0))
    check("the target was uploaded once and the fallback once", chip.uploads == 2, chip.uploads)
    check("the fallback image is the one that runs", chip.flashed is not None and chip.flashed.rstrip(b"\xff") == chip.rcp_image.rstrip(b"\xff"))
    check("the previous mode is kept", read(MODE_FILE) == "off" and home_assistant.value("radio_mode") == "Off", (read(MODE_FILE), home_assistant.value("radio_mode")))
    check("the flash marker is removed after the fallback", not os.path.exists(FLASH_FILE))
    check("no partial image was started by the fallback", not chip.partial_started)
    await api.disconnect()


def read_until(connection, wanted, seconds):
    received = b""
    deadline = time.monotonic() + seconds
    connection.settimeout(0.5)
    while wanted not in received and time.monotonic() < deadline:
        try:
            chunk = connection.recv(4096)
        except socket.timeout:
            continue
        if not chunk:
            break
        received += chunk
    return received


def xmodem_packet(number, payload):
    payload = payload.ljust(BLOCK, b"\xff")
    return bytes([0x01, number & 0xFF, 0xFF - (number & 0xFF)]) + payload + struct.pack(">H", crc_ccitt(payload, 0))


def upload_by_hand(connection, image):
    for index in range(0, len(image), BLOCK):
        connection.sendall(xmodem_packet(index // BLOCK + 1, image[index : index + BLOCK]))
        if b"\x06" not in read_until(connection, b"\x06", 5):
            return b""
    connection.sendall(b"\x04")
    return read_until(connection, MENU, 10)


async def recovery_connection():
    for _ in range(150):
        try:
            return socket.create_connection(("127.0.0.1", 6638), timeout=5)
        except OSError:
            await asyncio.sleep(0.2)
    return None


async def resume_off_marker(chip, log_start):
    deadline = time.monotonic() + 120
    while "waiting for Apply radio mode" not in log_since(log_start) and time.monotonic() < deadline:
        await asyncio.sleep(0.5)
    check("the agent leaves the silent radio alone and waits for Apply", "waiting for Apply radio mode" in log_since(log_start))
    api, home_assistant = await connect_radio()
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("Apply cannot reach the silent radio", lambda: "does not answer" in (home_assistant.value("radio_last_error") or ""), 60)
    check("nothing was uploaded while the radio was silent", chip.uploads == 0, chip.uploads)
    check("the silent radio keeps its flash record", read(FLASH_FILE) == "openthread_rcp off", read(FLASH_FILE))
    api.update_command(key=home_assistant.keys["wallview_os"], command=UpdateCommand.INSTALL)
    await home_assistant.until("a silent radio does not block Install", lambda: "no update is offered" in (home_assistant.value("last_update_detail") or ""))
    await failed_restart(api, home_assistant, "a silent radio does not block Restart")
    chip.state = "bootloader"
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("Apply installs the firmware the marker names", lambda: RCP_VERSION in (home_assistant.value("radio_running_firmware") or "") and home_assistant.value("radio_status") == "Ready", 120)
    check("the marked image was uploaded once", chip.uploads == 1, chip.uploads)
    check("the marked image is the one that runs", chip.flashed is not None and chip.flashed.rstrip(b"\xff") == chip.rcp_image.rstrip(b"\xff"))
    check("the stored mode stays off", read(MODE_FILE) == "off" and home_assistant.value("radio_mode") == "Off", (read(MODE_FILE), home_assistant.value("radio_mode")))
    check("the flash marker is removed", not os.path.exists(FLASH_FILE))
    check("the last error is empty", (home_assistant.value("radio_last_error") or "") == "", home_assistant.value("radio_last_error"))
    check("no partial image was started", not chip.partial_started)
    await api.disconnect()


async def refused_resume(chip):
    api, home_assistant = await connect_radio()
    await home_assistant.until("a refused resume shows its reason", lambda: "held for maintenance" in (home_assistant.value("radio_last_error") or ""), 20)
    await home_assistant.until("Radio status offers Apply after a refused resume", lambda: "press Apply radio mode" in (home_assistant.value("radio_status") or ""))
    check("a refused resume uploads nothing and keeps its record", chip.uploads == 0 and read(FLASH_FILE) == "zigbee_ncp zigbee-coordinator", (chip.uploads, read(FLASH_FILE)))
    os.remove(NO_REBOOT)
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("Apply finishes the refused resume", lambda: home_assistant.value("radio_status") == "Ready" and NCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 120)
    check("the resumed image was uploaded once and the error is gone", chip.uploads == 1 and not os.path.exists(FLASH_FILE) and home_assistant.value("radio_last_error") == "", (chip.uploads, home_assistant.summary()))
    await api.disconnect()


async def recover(chip, log_start):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    in_bootloader = lambda: (home_assistant.value("radio_running_firmware") or "").startswith("Gecko Bootloader")
    await home_assistant.until("the probe finds the radio in its bootloader", in_bootloader, 20)
    connection = await recovery_connection()
    check("without an image the bridge stays open for a flash by hand", connection is not None)
    if connection is None:
        await api.disconnect()
        return
    with open(AGENT_LOG) as file:
        file.seek(log_start)
        bridge_log = file.read()
    check("the recovery bridge runs without hardware flow control", "flow control none" in bridge_log and "flow control hardware" not in bridge_log, bridge_log[-2000:])
    connection.sendall(b"3")
    check("the bootloader menu answers through the bridge", MENU in read_until(connection, MENU, 5))
    await asyncio.sleep(1)
    holds = lines(BOOT_LOG).count("hold 600")
    connection.sendall(b"2\r\n2")
    await asyncio.sleep(1)
    with open(AGENT_LOG) as file:
        file.seek(log_start)
        dropped_log = file.read()
    check("a run key from the host never reaches the bootloader menu before a complete upload", chip.state == "bootloader" and not chip.partial_started and "dropped run (2)" in dropped_log, (chip.state, chip.partial_started))
    check("an idle host on the bootloader holds no restarts", not os.path.exists(NO_REBOOT) and DO_NOT_POWER_OFF not in (home_assistant.value("radio_status") or ""), (lines(BOOT_LOG), home_assistant.value("radio_status")))

    connection.sendall(b"1")
    check("the bootloader starts an upload by hand", read_until(connection, b"begin upload\r\nC", 5).endswith(b"C"))
    await home_assistant.until("the status warns while a host uploads to the bootloader", lambda: DO_NOT_POWER_OFF in (home_assistant.value("radio_status") or ""))
    check("restarts are held while a host uploads to the bootloader", os.path.exists(NO_REBOOT) and lines(BOOT_LOG).count("hold 600") == holds + 1, lines(BOOT_LOG))
    api.button_command(home_assistant.keys["restart"])
    await asyncio.sleep(1)
    check("the Restart button is ignored while a host uploads to the bootloader", lines(REBOOT_LOG) == [], lines(REBOOT_LOG))
    connection.sendall(xmodem_packet(1, chip.image[:BLOCK]))
    check("the bootloader takes the first block", b"\x06" in read_until(connection, b"\x06", 5))
    connection.close()
    await home_assistant.until("the hold is released when the host leaves during an upload", lambda: not os.path.exists(NO_REBOOT) and lines(BOOT_LOG)[-1:] == ["release"])
    await home_assistant.until("after an interrupted upload the radio is found in its bootloader again", lambda: in_bootloader() and home_assistant.value("radio_client_connected") is False, 40)

    connection = await recovery_connection()
    check("the recovery bridge opens again after an interrupted upload", connection is not None)
    if connection is None:
        await api.disconnect()
        return
    connection.sendall(b"1")
    read_until(connection, b"begin upload\r\nC", 5)
    result = upload_by_hand(connection, chip.image)
    check("a flash by hand completes through the bridge", b"Serial upload complete" in result and result.endswith(MENU), result[-200:])
    await home_assistant.until("the hold is released when the upload ends, while the host stays", lambda: not os.path.exists(NO_REBOOT) and lines(BOOT_LOG)[-1:] == ["release"] and DO_NOT_POWER_OFF not in (home_assistant.value("radio_status") or ""))
    connection.sendall(b"2")
    await asyncio.sleep(0.5)
    connection.close()
    await home_assistant.until("the radio is probed again after the host leaves", lambda: f"EmberZNet {NCP_VERSION}" in (home_assistant.value("radio_running_firmware") or "") and home_assistant.value("radio_status") == "Ready", 20)
    check("the probe that finds the flashed firmware clears the marker and stores its mode", not os.path.exists(FLASH_FILE) and read(MODE_FILE) == "zigbee-coordinator", (os.path.exists(FLASH_FILE), read(MODE_FILE)))
    reopened = None
    for _ in range(50):
        try:
            reopened, frames = await bridge_answers()
            break
        except OSError:
            await asyncio.sleep(0.2)
    check("the Zigbee bridge is back for the started firmware", reopened is not None and b"\xc1\x02\x0b" in frames, reopened and frames)
    if reopened:
        reopened.close()
    check("the agent uploaded nothing itself", chip.uploads == 3 and not chip.partial_started, (chip.uploads, chip.partial_started))
    await api.disconnect()


async def router_mode(chip):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    ncp_running = lambda: f"EmberZNet {NCP_VERSION}" in (home_assistant.value("radio_running_firmware") or "")
    await home_assistant.until("the probe finds the coordinator firmware", ncp_running, 20)
    options = home_assistant.entities["radio_mode"].options
    check("the preview file makes the select offer Zigbee router", options == ["Off", "Zigbee coordinator", "Zigbee router"], options)
    check("the Zigbee network sensor is empty in coordinator mode", home_assistant.value("zigbee_network") == "", home_assistant.value("zigbee_network"))

    api.select_command(home_assistant.keys["radio_mode"], "Zigbee router")
    await home_assistant.until("the router is pending until Apply", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
    api.button_command(home_assistant.keys["join_zigbee_network"])
    await home_assistant.until("Join is refused outside router mode", lambda: "only in Zigbee router mode" in (home_assistant.value("radio_last_error") or ""))
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("Apply installs the router firmware and stores the mode", lambda: read(MODE_FILE) == "zigbee-router", 120)
    not_joined = "Not joined: open Permit join in ZHA, then press Join Zigbee network"
    await home_assistant.until("a router that is not on a network says how to join", lambda: home_assistant.value("radio_status") == not_joined, 30)
    check("the router firmware runs", "Zigbee router 9.1.1.2 GA" in (home_assistant.value("radio_running_firmware") or ""), home_assistant.value("radio_running_firmware"))
    check("the Zigbee network sensor says Not joined", home_assistant.value("zigbee_network") == "Not joined", home_assistant.value("zigbee_network"))
    check("the router image was uploaded once", chip.uploads == 1 and chip.application == "router" and not chip.partial_started, (chip.uploads, chip.application))
    check("the guard line of the starting router firmware is in the agent log", ROUTER_GUARD_LINE in log_since(0))
    check("the flash marker is removed", not os.path.exists(FLASH_FILE))
    check("no Zigbee bridge is offered in router mode", socket.socket().connect_ex(("127.0.0.1", 6638)) != 0)
    update = home_assistant.state("radio_firmware")
    check("the router has no update offer", update is not None and update.latest_version == update.current_version, update)

    api.button_command(home_assistant.keys["join_zigbee_network"])
    await home_assistant.until("Join starts network steering", lambda: "Joining…" in home_assistant.networks, 10)
    await home_assistant.until("the router joins and the sensor shows the network", lambda: home_assistant.value("zigbee_network") == "Joined: channel 25, PAN 0x1A2B, node 0x3C4D", 30)
    await home_assistant.until("a joined router is Ready", lambda: home_assistant.value("radio_status") == "Ready", 10)
    check("Join sent the steering command", "plugin network-steering start 0" in chip.commands, chip.commands)
    api.button_command(home_assistant.keys["join_zigbee_network"])
    await home_assistant.until("Join is refused while the router is on a network", lambda: "already on a Zigbee network" in (home_assistant.value("radio_last_error") or ""))

    api.button_command(home_assistant.keys["leave_zigbee_network"])
    await home_assistant.until("Leave takes the router off its network", lambda: home_assistant.value("zigbee_network") == "Not joined" and chip.network == "none", 30)
    await home_assistant.until("the status asks for a join again", lambda: home_assistant.value("radio_status") == not_joined, 10)
    check("Leave sent network leave", chip.events.count("leave") == 1, chip.events)

    api.button_command(home_assistant.keys["join_zigbee_network"])
    await home_assistant.until("the router joins again", lambda: home_assistant.value("zigbee_network").startswith("Joined: channel 25"), 30)
    api.select_command(home_assistant.keys["radio_mode"], "Off")
    await home_assistant.until("Off leaves the network first and then stores the mode", lambda: read(MODE_FILE) == "off" and chip.network == "none" and chip.events.count("leave") == 2, 40)
    await home_assistant.until("the sensor is empty in Off mode", lambda: home_assistant.value("zigbee_network") == "", 10)
    check("the router firmware stays after Off", chip.application == "router" and chip.uploads == 1, (chip.application, chip.uploads))

    api.select_command(home_assistant.keys["radio_mode"], "Zigbee router")
    await home_assistant.until("selecting the router again needs no flash", lambda: read(MODE_FILE) == "zigbee-router" and home_assistant.value("radio_status") == not_joined, 30)
    api.button_command(home_assistant.keys["join_zigbee_network"])
    await home_assistant.until("the router joins a third time", lambda: (home_assistant.value("zigbee_network") or "").startswith("Joined: channel 25"), 30)
    for failure in ("cannot record the flash", "did not leave its network"):
        chip.refuse_leave = failure == "did not leave its network"
        if not chip.refuse_leave:
            os.mkdir(FLASH_FILE + ".new")
        before = chip.commands.count("network leave")
        api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
        await home_assistant.until("the switch is pending before " + failure, lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
        api.button_command(home_assistant.keys["apply_radio_mode"])
        await home_assistant.until(failure, lambda: failure in (home_assistant.value("radio_last_error") or ""), 30)
        check("only a recorded change can ask the router to leave", chip.commands.count("network leave") == before + int(chip.refuse_leave))
        check("the router stays joined and the flash is cancelled", chip.network == "joined" and chip.uploads == 1 and not os.path.exists(FLASH_FILE))
        if not chip.refuse_leave:
            os.rmdir(FLASH_FILE + ".new")
    chip.refuse_leave = False
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until("the coordinator is pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until("Apply leaves the network and installs the coordinator firmware", lambda: read(MODE_FILE) == "zigbee-coordinator" and ncp_running(), 120)
    check("the network was left before the upload", chip.events == ["upload", "leave", "leave", "leave", "upload"], chip.events)
    check("the coordinator image is the one that runs", chip.flashed is not None and chip.flashed.rstrip(b"\xff") == chip.image.rstrip(b"\xff"))
    check("no CLI reset was ever sent", not any("reset" in command for command in chip.commands), chip.commands)
    check("no partial image was started", not chip.partial_started)
    await home_assistant.until("the coordinator is Ready", lambda: home_assistant.value("radio_status") == "Ready", 10)
    await api.disconnect()


async def router_guard(chip):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    await home_assistant.until("the probe finds the coordinator firmware", lambda: f"EmberZNet {NCP_VERSION}" in (home_assistant.value("radio_running_firmware") or ""), 20)
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee router")
    await home_assistant.until("the router is pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until(
        "a router image that cannot run lands in the bootloader and the coordinator firmware comes back",
        lambda: "started into the bootloader" in (home_assistant.value("radio_last_error") or "") and f"EmberZNet {NCP_VERSION}" in (home_assistant.value("radio_running_firmware") or ""),
        120,
    )
    await home_assistant.until("the status returns to Ready", lambda: home_assistant.value("radio_status") == "Ready", 10)
    last_error = home_assistant.value("radio_last_error") or ""
    check("the error names the router and the guard line", "Zigbee router started into the bootloader" in last_error and GUARD_LINE in last_error, last_error)
    check("the guard line is in the agent log", GUARD_LINE in log_since(0))
    check("the router image was uploaded once and the coordinator image once", chip.uploads == 2, chip.uploads)
    check("the coordinator image is the one that runs", chip.flashed is not None and chip.flashed.rstrip(b"\xff") == chip.image.rstrip(b"\xff"))
    check("the stored mode stays the coordinator", read(MODE_FILE) == "zigbee-coordinator" and home_assistant.value("radio_mode") == "Zigbee coordinator", (read(MODE_FILE), home_assistant.value("radio_mode")))
    check("the flash marker is removed after the fallback", not os.path.exists(FLASH_FILE))
    check("the guard fallback started no partial image", not chip.partial_started)
    await api.disconnect()


def start_agent(images, agent=None):
    environment = dict(os.environ, WALLVIEW_RADIO_SERIAL=SERIAL, WALLVIEW_RADIO_IMAGES=images, PATH=TOOLS + os.pathsep + os.environ.get("PATH", ""))
    with open(AGENT_LOG, "a") as log:
        agent = subprocess.Popen([agent or AGENT], env=environment, stdout=log, stderr=subprocess.STDOUT)
    for _ in range(50):
        time.sleep(0.2)
        try:
            socket.create_connection(("127.0.0.1", 6053), timeout=1).close()
            break
        except OSError:
            pass
    return agent


def stop_agent(agent):
    agent.terminate()
    agent.wait(10)


async def unpinned(chip, carries_test_pins, log_start):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    label = "an agent with test pins" if carries_test_pins else "an agent without test pins"
    await home_assistant.until(f"{label} probes the OpenThread RCP", lambda: RCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 20)
    running = home_assistant.value("radio_running_firmware") or ""
    check(f"{label} says so in the running firmware", running.endswith("(test pins)") == carries_test_pins, running)
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until(f"{label} marks the mode pending", lambda: (home_assistant.value("radio_status") or "").startswith("Press Apply radio mode"))
    api.button_command(home_assistant.keys["apply_radio_mode"])
    await home_assistant.until(f"{label} has no image for an unpinned file", lambda: "carries no" in (home_assistant.value("radio_last_error") or ""), 20)
    log = log_since(log_start)
    check(f"{label} logs that the image is not pinned", f"{NCP_NAME}: not pinned" in log, log[-1000:])
    check(f"{label} logs its test pins only when it has them", ("radio image: test pin" in log) == carries_test_pins, log[-1000:])
    check(f"{label} uploaded nothing", chip.uploads == 0 and chip.state == "rcp" and not chip.partial_started, (chip.uploads, chip.state))
    await api.disconnect()


def pins():
    ncp = hashlib.sha256(ncp_image(NCP_VERSION)).hexdigest()
    rcp = hashlib.sha256(rcp_test_image()).hexdigest()
    router = hashlib.sha256(router_test_image()).hexdigest()
    return f"{ncp}:{NCP_NAME} {rcp}:{RCP_NAME} {router}:{ROUTER_NAME}"


def main():
    if PINS_ONLY:
        print(pins())
        return
    image, rcp_image, router_image = prepare()
    status, output = radio_check("now")
    check("radio-check takes no argument", status == 2 and "usage" in output, (status, output))
    chip = Chip(image, rcp_image, router_image)
    for binary, carries_test_pins in ((RELEASE_AGENT, False), (AGENT, True)):
        log_start = os.path.getsize(AGENT_LOG) if os.path.exists(AGENT_LOG) else 0
        agent = start_agent(UNPINNED_IMAGES, binary)
        try:
            asyncio.run(unpinned(chip, carries_test_pins, log_start))
        finally:
            stop_agent(agent)
    agent = start_agent(IMAGES)
    try:
        asyncio.run(run(chip, image))
    finally:
        stop_agent(agent)
    chip.state = "bootloader"
    with open(FLOW_CONTROL_FILE, "w") as file:
        file.write("hardware\n")
    with open(MODE_FILE, "w") as file:
        file.write("off\n")
    with open(FLASH_FILE, "w") as file:
        file.write("zigbee_ncp zigbee-coordinator\n")
    status, output = radio_check()
    check("radio-check refuses while a radio flash is unfinished", status == 1 and f"{FLASH_FILE} exists" in output, (status, output))
    log_start = os.path.getsize(AGENT_LOG)
    agent = start_agent(EMPTY_IMAGES)
    try:
        asyncio.run(recover(chip, log_start))
    finally:
        stop_agent(agent)
    chip.state = "rcp"
    chip.application = "rcp"
    chip.rejects = "ncp"
    chip.uploads = 0
    chip.flashed = None
    with open(MODE_FILE, "w") as file:
        file.write("off\n")
    agent = start_agent(FALLBACK_IMAGES)
    try:
        asyncio.run(fall_back(chip))
    finally:
        stop_agent(agent)
    chip.state = "dead"
    chip.application = "rcp"
    chip.rejects = None
    chip.uploads = 0
    chip.flashed = None
    with open(MODE_FILE, "w") as file:
        file.write("off\n")
    with open(FLASH_FILE, "w") as file:
        file.write("openthread_rcp off\n")
    with open(THREAD_PREVIEW_FILE, "w"):
        pass
    log_start = os.path.getsize(AGENT_LOG)
    agent = start_agent(FALLBACK_IMAGES)
    try:
        asyncio.run(resume_off_marker(chip, log_start))
    finally:
        stop_agent(agent)
    chip.state = "ncp"
    chip.application = "ncp"
    chip.rejects = None
    chip.uploads = 0
    chip.flashed = None
    with open(MODE_FILE, "w") as file:
        file.write("zigbee-coordinator\n")
    with open(ROUTER_PREVIEW_FILE, "w"):
        pass
    chip.events = []
    chip.commands = []
    chip.network = "none"
    agent = start_agent(ROUTER_IMAGES)
    try:
        asyncio.run(router_mode(chip))
    finally:
        stop_agent(agent)
    chip.state = "ncp"
    chip.application = "ncp"
    chip.rejects = "router"
    chip.uploads = 0
    chip.flashed = None
    with open(MODE_FILE, "w") as file:
        file.write("zigbee-coordinator\n")
    agent = start_agent(ROUTER_IMAGES)
    try:
        asyncio.run(router_guard(chip))
    finally:
        stop_agent(agent)
    os.remove(ROUTER_PREVIEW_FILE)
    chip.state = "bootloader"
    chip.application = None
    chip.rejects = None
    chip.uploads = 0
    with open(MODE_FILE, "w") as file:
        file.write("off\n")
    with open(FLASH_FILE, "w") as file:
        file.write("zigbee_ncp zigbee-coordinator\n")
    with open(NO_REBOOT, "w") as file:
        file.write(f"{int(float(read('/proc/uptime').split()[0])) + 600}\n")
    agent = start_agent(IMAGES)
    try:
        asyncio.run(refused_resume(chip))
    finally:
        stop_agent(agent)
    for label in ("truncated", "unreadable", "late"):
        chip.state = chip.application = "ncp"
        chip.uploads = 0
        with open(MODE_FILE, "w") as file:
            file.write("zigbee-coordinator\n")
        open(REBOOT_LOG, "w").close()
        if label == "unreadable":
            os.mkdir(FLASH_FILE)
        elif label == "truncated":
            with open(FLASH_FILE, "w") as file:
                file.write("zigbee_ncp")
        agent = start_agent(IMAGES)
        try:
            asyncio.run(repair_record(chip, label))
        finally:
            stop_agent(agent)
    sys.exit(0 if results and all(results) else 1)


main()
