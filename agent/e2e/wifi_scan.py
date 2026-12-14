import json
import os
import select
import socket
import sys
import time

SOCKET = "/run/wallview/ui.sock"
FAKE = os.environ["FAKE"]
CALLS = os.path.join(FAKE, "calls")
SUPPLICANT = "/run/wpa_supplicant/wlan0"
CONFIGURED = "/data/wallview/wpa_supplicant.conf"
DUMP = (
    "BSS 00:00:5e:00:53:01(on wlan0)\n\tfreq: 2412.0\n\tsignal: -61.00 dBm\n\tSSID: HomeNet\n"
    "BSS 00:00:5e:00:53:02(on wlan0)\n\tfreq: 2437.0\n\tsignal: -48.00 dBm\n\tSSID: HomeNet\n"
    "BSS 00:00:5e:00:53:03(on wlan0)\n\tfreq: 2462.0\n\tsignal: -70.00 dBm\n\tSSID: Caf\\xc3\\xa9\n"
    "BSS 00:00:5e:00:53:04(on wlan0)\n\tfreq: 2412.0\n\tsignal: -30.00 dBm\n\tSSID: \n"
)
EXPECTED = [{"ssid": "HomeNet", "signal_dbm": -48}, {"ssid": "Café", "signal_dbm": -70}]
TRIGGER = "iw dev wlan0 scan trigger"
DUMPING = "iw dev wlan0 scan dump"


def write_dump(text):
    with open(os.path.join(FAKE, "dump"), "w") as dump:
        dump.write(text)


def times(command):
    with open(CALLS) as log:
        return [float(stamp) for stamp, _, rest in (line.partition(" ") for line in log) if rest.strip() == command]


def reset_calls():
    open(CALLS, "w").close()


def cadence_ok(triggers, dumps):
    if len(triggers) < 2:
        return False
    spaced = all(14.0 <= later - earlier <= 17.5 for earlier, later in zip(triggers, triggers[1:]))
    settled = all(any(2.5 <= dump - trigger <= 4.5 for dump in dumps) for trigger in triggers[:-1])
    steady = all(later - earlier <= 6.5 for earlier, later in zip(dumps, dumps[1:]))
    return spaced and settled and steady


class Client:
    def __init__(self):
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.socket.connect(SOCKET)
        self.buffer = b""
        self.state = self.next_state(time.monotonic() + 10)

    def next_state(self, deadline):
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([self.socket], [], [], remaining)[0]:
                return None
            chunk = self.socket.recv(65536)
            if not chunk:
                return None
            self.buffer += chunk
        line, _, self.buffer = self.buffer.partition(b"\n")
        message = json.loads(line)
        if message["type"] != "state":
            return self.next_state(deadline)
        return message

    def wait_for(self, condition, timeout=8.0):
        deadline = time.monotonic() + timeout
        while self.state is None or not condition(self.state["wifi"]):
            state = self.next_state(deadline)
            if state is None:
                return None
            self.state = state
        return self.state["wifi"]

    def close(self):
        self.socket.close()


def main():
    results = []
    write_dump(DUMP)
    time.sleep(3)
    results.append(("no scanning without a UI client", not times(DUMPING) and not times(TRIGGER)))
    client = Client()
    wifi = client.wait_for(lambda wifi: wifi["in_range"] == EXPECTED)
    results.append(("named 2.4 GHz networks once, strongest first", wifi is not None and wifi["connected"] is False))
    results.append(("without wpa_supplicant the link is brought up and a scan triggered", bool(times("ip link set wlan0 up")) and bool(times(TRIGGER))))
    reset_calls()
    time.sleep(33)
    results.append(("a scan every 15 s, read 3 s later and at least every 5 s", cadence_ok(times(TRIGGER), times(DUMPING))))
    write_dump(DUMP.replace("-70.00", "-52.00"))
    wifi = client.wait_for(lambda wifi: wifi["in_range"][1:] == [{"ssid": "Café", "signal_dbm": -52}])
    results.append(("a changed scan is pushed", wifi is not None))
    os.makedirs(os.path.dirname(SUPPLICANT), exist_ok=True)
    supplicant = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
    supplicant.bind(SUPPLICANT)
    time.sleep(1.5)
    reset_calls()
    time.sleep(17)
    results.append(("with wpa_supplicant running only its results are read", not times(TRIGGER) and len(times(DUMPING)) >= 3))
    supplicant.close()
    gone = time.time()
    time.sleep(20)
    triggers = times(TRIGGER)
    results.append(("a socket left by a dead wpa_supplicant does not stop scanning, 15 s after it went", os.path.exists(SUPPLICANT) and bool(triggers) and min(triggers) - gone >= 12.0))
    open(CONFIGURED, "w").close()
    time.sleep(1.5)
    reset_calls()
    time.sleep(17)
    results.append(("with Wi-Fi configured no scan is triggered", not times(TRIGGER) and len(times(DUMPING)) >= 3))
    os.remove(CONFIGURED)
    open(os.path.join(FAKE, "connected"), "w").close()
    wifi = client.wait_for(lambda wifi: wifi["connected"])
    results.append(("connected: no list", wifi is not None and wifi["in_range"] == []))
    reset_calls()
    time.sleep(7)
    results.append(("connected: no scanning", not times(DUMPING) and not times(TRIGGER)))
    os.remove(os.path.join(FAKE, "connected"))
    wifi = client.wait_for(lambda wifi: not wifi["connected"] and wifi["in_range"])
    results.append(("disconnected again: the list comes back", wifi is not None))
    client.close()
    time.sleep(2)
    reset_calls()
    time.sleep(7)
    results.append(("the last client gone: no scanning", not times(DUMPING)))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()
