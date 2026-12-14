import json
import os
import select
import socket
import sys
import threading
import time

SOCKET = "/run/wallview/ui.sock"
FAKE = os.environ["FAKE"]
SUPPLICANT = "/run/wpa_supplicant/wlan0"
CONFIG = "/data/wallview/wpa_supplicant.conf"
HOME_NET = "486f6d654e6574"


class Supplicant:
    def __init__(self):
        os.makedirs(os.path.dirname(SUPPLICANT), exist_ok=True)
        if os.path.exists(SUPPLICANT):
            os.remove(SUPPLICANT)
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.socket.bind(SUPPLICANT)
        self.monitors = set()
        self.attaches = 0
        self.pings = 0
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                data, address = self.socket.recvfrom(4096)
            except OSError:
                return
            reply = None
            if data == b"ATTACH":
                self.monitors.add(address)
                self.attaches += 1
                reply = b"OK\n"
            elif data == b"PING":
                self.pings += 1
                reply = b"PONG\n"
            if reply is not None:
                try:
                    self.socket.sendto(reply, address)
                except OSError:
                    return

    def event(self, text):
        for address in list(self.monitors):
            self.socket.sendto(b"<3>" + text.encode(), address)

    def die(self):
        self.socket.close()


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


def wait_until(condition, timeout=8.0):
    deadline = time.monotonic() + timeout
    while not condition():
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.2)
    return True


def touch(name):
    open(os.path.join(FAKE, name), "w").close()


def main():
    results = []
    client = Client()
    wifi = client.wait_for(lambda wifi: wifi["state"] == "off")
    results.append(("no configuration: off", wifi is not None and wifi["network"] is None and wifi["error"] is None))
    with open(CONFIG, "w") as config:
        config.write(f"ctrl_interface=/run/wpa_supplicant\nnetwork={{\n\tssid={HOME_NET}\n\tpsk=00\n}}\n")
    wifi = client.wait_for(lambda wifi: wifi["state"] == "starting")
    results.append(("configured without wpa_supplicant: starting, with the network's name", wifi is not None and wifi["network"] == "HomeNet"))
    supplicant = Supplicant()
    attached = wait_until(lambda: supplicant.attaches >= 1)
    wifi = client.wait_for(lambda wifi: wifi["state"] == "searching")
    results.append(("wpa_supplicant running: the agent attaches, searching", attached and wifi is not None))
    supplicant.event('CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid="HomeNet" auth_failures=1 duration=10 reason=WRONG_KEY')
    wifi = client.wait_for(lambda wifi: wifi["error"] == "wrong_password")
    supplicant.event("CTRL-EVENT-NETWORK-NOT-FOUND ")
    replaced = client.wait_for(lambda wifi: wifi["error"] != "wrong_password", timeout=3)
    results.append(("wrong password, not replaced by a later not found", wifi is not None and replaced is None))
    supplicant.event("CTRL-EVENT-CONNECTED - Connection to 00:00:5e:00:53:01 completed [id=0 id_str=]")
    wifi = client.wait_for(lambda wifi: wifi["error"] is None)
    supplicant.event("CTRL-EVENT-NETWORK-NOT-FOUND ")
    not_found = client.wait_for(lambda wifi: wifi["error"] == "not_found")
    supplicant.event("CTRL-EVENT-ASSOC-REJECT bssid=00:00:5e:00:53:01 status_code=17")
    rejected = client.wait_for(lambda wifi: wifi["error"] == "rejected")
    results.append(("connected clears it; then not found, then rejected", wifi is not None and not_found is not None and rejected is not None))
    pings = supplicant.pings
    results.append(("a quiet wpa_supplicant is pinged", wait_until(lambda: supplicant.pings > pings, timeout=12)))
    supplicant.die()
    supplicant = Supplicant()
    reattached = wait_until(lambda: supplicant.attaches >= 1, timeout=20)
    wifi = client.wait_for(lambda wifi: wifi["error"] is None, timeout=20)
    results.append(("a new wpa_supplicant is followed and starts without an error", reattached and wifi is not None))
    supplicant.event('CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid="HomeNet" auth_failures=1 duration=10 reason=WRONG_KEY')
    wrong = client.wait_for(lambda wifi: wifi["error"] == "wrong_password")
    attaches = supplicant.attaches
    supplicant.event("CTRL-EVENT-TERMINATING ")
    cleared = client.wait_for(lambda wifi: wifi["error"] is None, timeout=2)
    again = wait_until(lambda: supplicant.attaches > attaches, timeout=6)
    results.append(("wpa_supplicant terminating clears the error at once, then the agent attaches again", wrong is not None and cleared is not None and again))
    touch("associated")
    wifi = client.wait_for(lambda wifi: wifi["state"] == "waiting_for_address")
    started = time.monotonic()
    no_address = client.wait_for(lambda wifi: wifi["error"] == "no_address", timeout=25)
    waited = time.monotonic() - started
    results.append(("associated without an address: waiting, then no address after 20 s", wifi is not None and wifi["error"] is None and no_address is not None and 18 <= waited <= 23))
    touch("address")
    wifi = client.wait_for(lambda wifi: wifi["state"] == "connected")
    results.append(("connected: no error", wifi is not None and wifi["error"] is None and wifi["connected"] is True))
    os.remove(os.path.join(FAKE, "associated"))
    os.remove(os.path.join(FAKE, "address"))
    supplicant.die()
    wifi = client.wait_for(lambda wifi: wifi["state"] == "starting")
    results.append(("a dead wpa_supplicant's socket file: starting", wifi is not None and os.path.exists(SUPPLICANT)))
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    sys.exit(0 if all(ok for _, ok in results) else 1)


main()
