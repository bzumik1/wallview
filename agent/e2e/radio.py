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
import threading
import time
import tty
import zlib

from aioesphomeapi import APIClient

AGENT = sys.argv[1]
WORK = sys.argv[2]
IMAGES = os.path.join(WORK, "radio")
SERIAL = os.path.join(WORK, "radio-tty")
AGENT_LOG = os.path.join(WORK, "agent.log")
EMPTY_IMAGES = os.path.join(WORK, "no-radio-images")
TOOLS = os.path.join(WORK, "bin")
BOOT_LOG = os.path.join(WORK, "wallview-boot.log")
REBOOT_LOG = os.path.join(WORK, "reboot.log")
NO_REBOOT = "/run/wallview/no-reboot"
DO_NOT_POWER_OFF = "Do not restart or power off the panel."
MODE_FILE = "/data/wallview/radio-mode"
FLASH_FILE = "/data/wallview/radio-flash"
FLOW_CONTROL_FILE = "/data/wallview/radio-flow-control"
ZERO = base64.b64encode(bytes(32)).decode()
MENU = b"\r\nGecko Bootloader v1.12.00\r\n1. upload gbl\r\n2. run\r\n3. ebl info\r\nBL > "
RCP_VERSION = "SL-OPENTHREAD/2.4.4.0_GitHub-7074a43e4; EFR32; Oct 21 2024 14:40:57"
NCP_VERSION = "9.1.1.2"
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
    def __init__(self, image):
        self.master, self.slave = os.openpty()
        tty.setraw(self.slave)
        os.symlink(os.ttyname(self.slave), SERIAL)
        self.image = image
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
        self.ncp_frame = 0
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
            else:
                data = b""

    def start_application(self):
        if self.application is None:
            self.partial_started = True
            self.state = "dead"
            return
        self.state = self.application
        self.ash = Decoder(ash_valid)
        self.hdlc = Decoder(hdlc_valid)
        self.ncp_frame = 0

    def rcp(self, frame):
        if frame == b"\x81\x02\x02":
            self.emit(hdlc_frame(b"\x81\x06\x02" + RCP_VERSION.encode() + b"\0"))
        elif frame == b"\x81\x01\x03":
            self.state = "bootloader"

    def bootloader_byte(self, byte):
        if self.receiving is not None:
            self.xmodem(byte)
        elif byte == ord("1"):
            self.uploads += 1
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
            tail = received[len(self.image):]
            if received[: len(self.image)] == self.image and tail == b"\xff" * len(tail):
                self.application = "ncp"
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
        if frame_id == 0x0000:
            self.ncp_send(response + bytes([19, 2]) + struct.pack("<H", 0x9112))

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
        api.subscribe_states(self.received)

    def received(self, state):
        self.states[state.key] = state
        if state.key == self.keys.get("radio_flash_progress") and not state.missing_state:
            self.progress.append(state.state)
        if state.key == self.keys.get("radio_status"):
            self.statuses.append(state.state)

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


def prepare():
    os.makedirs(TOOLS)
    write_tool("wallview-boot", f"""echo "$*" >> {BOOT_LOG}
case "$1" in
hold) mkdir -p /run/wallview; echo $(($(cut -d. -f1 /proc/uptime) + $2)) > {NO_REBOOT} ;;
release) rm -f {NO_REBOOT} ;;
esac
""")
    write_tool("reboot", f'echo "$*" >> {REBOOT_LOG}\n')
    write_tool("wallview-log", "exit 0\n")
    os.makedirs(EMPTY_IMAGES)
    os.makedirs(IMAGES)
    image = build_image({"metadata_version": 1, "fw_type": "zigbee_ncp", "ezsp_version": NCP_VERSION, "baudrate": 115200})
    name = "skyconnect_zigbee_ncp_test.gbl"
    with open(os.path.join(IMAGES, name), "wb") as file:
        file.write(image)
    with open(os.path.join(IMAGES, "SHA256SUMS"), "w") as file:
        file.write(f"{hashlib.sha256(image).hexdigest()}  {name}\n")
    return image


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


async def run(chip, image):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    home_assistant = HomeAssistant(api, entities)
    wanted = ["radio_mode", "apply_radio_mode", "radio_firmware", "radio_status", "radio_flash_progress", "radio_last_error", "radio_running_firmware"]
    missing = [name for name in wanted if name not in home_assistant.keys]
    check("the radio entities exist", not missing, missing)
    if missing:
        return
    options = home_assistant.entities["radio_mode"].options
    check("the select offers only modes this OS can run", options == ["Off", "Zigbee coordinator"], options)

    await home_assistant.until("the probe finds the OpenThread RCP", lambda: RCP_VERSION in (home_assistant.value("radio_running_firmware") or ""), 20)
    check("the radio mode starts Off", home_assistant.value("radio_mode") == "Off", home_assistant.value("radio_mode"))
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
    api.button_command(home_assistant.keys["restart"])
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

    connection = None
    for _ in range(50):
        try:
            connection, frames = await bridge_answers()
            break
        except OSError:
            await asyncio.sleep(0.2)
    check("the Zigbee bridge forwards to the new firmware", connection is not None and b"\xc1\x02\x0b" in frames, connection and frames)
    await home_assistant.until("the bridge reports the connected host", lambda: home_assistant.value("radio_client_connected") is True)
    api.select_command(home_assistant.keys["radio_mode"], "Off")
    await home_assistant.until("Off applies at once and stops the bridge", lambda: read(MODE_FILE) == "off" and home_assistant.value("radio_client_connected") is False)
    if connection:
        connection.close()
    api.select_command(home_assistant.keys["radio_mode"], "Zigbee coordinator")
    await home_assistant.until("selecting the coordinator again needs no flash", lambda: read(MODE_FILE) == "zigbee-coordinator" and home_assistant.value("radio_status") == "Ready")
    check("still only one upload", chip.uploads == 1, chip.uploads)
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


def start_agent(images):
    environment = dict(os.environ, WALLVIEW_RADIO_SERIAL=SERIAL, WALLVIEW_RADIO_IMAGES=images, PATH=TOOLS + os.pathsep + os.environ.get("PATH", ""))
    with open(AGENT_LOG, "a") as log:
        agent = subprocess.Popen([AGENT], env=environment, stdout=log, stderr=subprocess.STDOUT)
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


def main():
    image = prepare()
    chip = Chip(image)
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
    log_start = os.path.getsize(AGENT_LOG)
    agent = start_agent(EMPTY_IMAGES)
    try:
        asyncio.run(recover(chip, log_start))
    finally:
        stop_agent(agent)
    sys.exit(0 if results and all(results) else 1)


main()
