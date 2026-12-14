import asyncio
import base64
import json
import os
import signal
import socket
import subprocess
import sys
import time

from aioesphomeapi import APIClient, Event, EventInfo, SensorInfo, SensorState, SensorStateClass, TextSensorInfo, TextSensorState

DATA = "/data/wallview"
SPOOL = "/run/wallview/events"
DELIVERED = f"{SPOOL}/delivered"
UI_SOCKET = "/run/wallview/ui.sock"
NAMES = "/run/e2e-names.json"
KEY_FILE = f"{DATA}/api.key"
SSID = "CanaryNet-7Q"
PSK = "canary-psk-9X2b"
HOST = "canary-host.example"
CANARIES = [SSID, PSK, HOST, "192.0.2.10"]
KINDS = [
    "kernel_crash",
    "overheating",
    "pmic_fault",
    "hung_shutdown",
    "supervisor_restart",
    "watchdog_reset",
    "power_loss",
    "rescue_boot",
    "unknown_restart",
    "network_recovery",
    "browser_recovery",
    "out_of_memory",
    "storage_problem",
    "update_failed",
    "update_rolled_back",
]
GRACE = 120


def boot_id():
    with open("/proc/sys/kernel/random/boot_id") as file:
        return file.read().replace("-", "")[:8]


def uptime():
    with open("/proc/uptime") as file:
        return float(file.read().split()[0])


def spool_name(offset):
    return f"{boot_id()}-{int(uptime() * 100) + offset:010d}-{os.getpid()}"


def spool(name, kind, severity, detail):
    content = f"kind={kind}\nseverity={severity}\nboot={boot_id()}\nseq=-\nup={uptime():.2f}\nutc=-\ndetail={detail}\n"
    with open(f"{SPOOL}/.{name}", "w") as file:
        file.write(content)
    os.rename(f"{SPOOL}/.{name}", f"{SPOOL}/{name}")


def prepare():
    with open(f"{DATA}/wpa_supplicant.conf", "w") as file:
        file.write(f'network={{\n\tssid="{SSID}"\n\tpsk="{PSK}"\n}}\n')
    with open(f"{DATA}/url", "w") as file:
        file.write(f"http://{HOST}:8123/\n")
    with open(KEY_FILE, "w") as file:
        file.write(base64.b64encode(os.urandom(32)).decode() + "\n")
    os.chmod(KEY_FILE, 0o600)
    with open(f"{DATA}/log/fault-restarts", "w") as file:
        file.write("3\n")
    with open(f"{DATA}/log/power-cuts", "w") as file:
        file.write("2\n")
    with open("/run/wallview/last-boot", "w") as file:
        file.write(f"boot=0f0e0d0c\nreason=watchdog reset\ndetail=last sign of life from {HOST}\nalive_utc=-\n")
    names = {"warning": spool_name(0), "info": spool_name(1)}
    spool(names["warning"], "network_recovery", "warning", f"wpa_supplicant restarted on {SSID} with {PSK} near {HOST} at 192.0.2.10")
    spool(names["info"], "time_step", "info", "stepped by 3600 s")
    with open(NAMES, "w") as file:
        json.dump(names, file)


def ui_connected():
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(5)
    try:
        client.connect(UI_SOCKET)
        return json.loads(client.makefile("rb").readline())["home_assistant"]["connected"]
    finally:
        client.close()


def wait_until(condition, timeout, step=0.5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(step)
    return condition()


def key():
    with open(KEY_FILE) as file:
        return file.read().strip()


async def incident_session(results):
    with open(NAMES) as file:
        names = json.load(file)
    warning, info = names["warning"], names["info"]
    api = APIClient("127.0.0.1", 6053, None, noise_psk=key())
    await api.connect(login=True)
    connected_at = time.monotonic()
    entities, _ = await api.list_entities_services()
    by_key = {entity.key: entity for entity in entities}
    incident = by_key.get(33)
    results.append(("key 33 is the Incident event entity with the 15 kinds", isinstance(incident, EventInfo) and list(incident.event_types) == KINDS and int(incident.entity_category) == 0))
    text_keys = all(isinstance(by_key.get(key), TextSensorInfo) for key in (34, 35, 36, 38, 39))
    timestamps = all(by_key[key].device_class == "timestamp" for key in (36, 39)) if text_keys else False
    results.append(("keys 34-36 and 38-39 are text sensors, 36 and 39 timestamps", text_keys and timestamps))
    counters = all(isinstance(by_key.get(key), SensorInfo) and by_key[key].state_class == SensorStateClass.TOTAL_INCREASING for key in (37, 40))
    results.append(("keys 37 and 40 are total_increasing sensors", counters))

    received = []

    def on_state(state):
        received.append(("state", time.monotonic(), state))

    def on_service(call):
        if call.service not in ("esphome.wallview_voice_fillers_wanted", "esphome.wallview_language_requested"):
            received.append(("service", time.monotonic(), call))

    api.subscribe_home_assistant_states_and_services(on_state, on_service, lambda entity, attribute: None)
    await asyncio.sleep(3)
    dump = [item[2] for item in received if item[0] == "state"]
    results.append(("the state dump has no key 33", dump and not any(state.key == 33 for state in dump)))
    results.append(("the info event was moved without Home Assistant", os.path.exists(f"{DELIVERED}/{info}") and not os.path.exists(f"{SPOOL}/{info}")))
    restart_reason = next((state for state in dump if isinstance(state, TextSensorState) and state.key == 34), None)
    results.append(("Last restart reason comes from the boot record", restart_reason is not None and restart_reason.state == "watchdog reset"))
    restart_detail = next((state for state in dump if isinstance(state, TextSensorState) and state.key == 35), None)
    results.append(("Last restart detail is redacted", restart_detail is not None and HOST not in restart_detail.state and restart_detail.state.startswith("last sign of life")))

    await asyncio.sleep(GRACE - 25 - (time.monotonic() - connected_at))
    results.append(("no incident in the grace", not any(item[0] == "service" for item in received) and os.path.exists(f"{SPOOL}/{warning}")))
    results.append(("the UI socket counts the idle keyed connection as connected", ui_connected()))

    deadline = connected_at + GRACE + 20
    while time.monotonic() < deadline and not any(item[0] == "service" for item in received):
        await asyncio.sleep(0.2)
    services = [item for item in received if item[0] == "service"]
    if not services:
        results.append(("the bus event arrived after the grace", False))
        await api.disconnect()
        return
    _, arrived, call = services[0]
    results.append(("the bus event arrived after the grace", arrived - connected_at >= GRACE - 1))
    data = call.data
    results.append(("the bus event is esphome.wallview_incident", call.is_event and call.service == "esphome.wallview_incident"))
    results.append(("its data are strings", data and all(isinstance(value, str) for value in data.values())))
    results.append(("incident_id is the spool name", data.get("incident_id") == warning))
    results.append(("kind, severity, count and repeat", data.get("kind") == "network_recovery" and data.get("severity") == "warning" and data.get("count") == "1" and data.get("repeat") == "false"))
    results.append(("the detail is redacted", data.get("detail", "").startswith("wpa_supplicant restarted") and not any(canary in data.get("detail", "") for canary in CANARIES)))
    index = received.index(services[0])
    event = next((position for position, item in enumerate(received) if item[0] == "state" and isinstance(item[2], Event) and item[2].key == 33), None)
    results.append(("key 33 fired network_recovery before the bus event", event is not None and event < index and received[event][2].event_type == "network_recovery"))
    detail = max((position for position, item in enumerate(received) if item[0] == "state" and isinstance(item[2], TextSensorState) and item[2].key == 38 and item[2].state), default=None)
    moment = max((position for position, item in enumerate(received) if item[0] == "state" and isinstance(item[2], TextSensorState) and item[2].key == 39), default=None)
    results.append(("sensors 38 and 39 updated before the event", detail is not None and moment is not None and event is not None and detail < event and moment < event))
    results.append(("sensor 38 is redacted", detail is not None and not any(canary in received[detail][2].state for canary in CANARIES)))
    counts = {item[2].key: item[2].state for item in received if item[0] == "state" and isinstance(item[2], SensorState) and item[2].key in (37, 40)}
    results.append(("fault restarts 3 and power cuts 2", counts.get(37) == 3 and counts.get(40) == 2))
    moved = wait_until(lambda: os.path.exists(f"{DELIVERED}/{warning}") and not os.path.exists(f"{SPOOL}/{warning}"), 5, 0.1)
    results.append(("the ping round trip moved the file to delivered/", moved))
    results.append(("no second bus event", len([item for item in received if item[0] == "service"]) == 1))
    await api.disconnect()
    results.append(("the UI socket drops a closed connection", wait_until(lambda: not ui_connected(), 5)))


FROZEN_CLIENT = """
import asyncio, sys
from aioesphomeapi import APIClient
async def main():
    api = APIClient("127.0.0.1", 6053, None, noise_psk=sys.argv[1])
    await api.connect(login=True)
    api.subscribe_states(lambda state: None)
    print("ready", flush=True)
    await asyncio.sleep(3600)
asyncio.run(main())
"""


def frozen_host(results):
    client = subprocess.Popen([sys.executable, "-c", FROZEN_CLIENT, key()], stdout=subprocess.PIPE, text=True)
    try:
        ready = client.stdout.readline().strip() == "ready"
        results.append(("a keyed client counts as connected", ready and wait_until(ui_connected, 5)))
        open_before = established()
        os.kill(client.pid, signal.SIGSTOP)
        stopped = time.monotonic()
        dropped = wait_until(lambda: not ui_connected(), 90, 1)
        elapsed = time.monotonic() - stopped
        results.append((f"a frozen Home Assistant stops counting after about 60 s ({elapsed:.0f} s)", dropped and 55 <= elapsed <= 75))
        results.append(("the agent closed the frozen connection", open_before and wait_until(lambda: not established(), 10)))
    finally:
        os.kill(client.pid, signal.SIGKILL)
        client.wait()


def established():
    output = subprocess.run(["ss", "-Htn", "state", "established", "( sport = :6053 )"], capture_output=True, text=True).stdout
    return bool(output.strip())


def redact_cli(results):
    line = f"joined {SSID} psk {PSK} via http://{HOST}:8123/x from 192.0.2.10\n"
    output = subprocess.run([os.environ["AGENT"], "redact"], input=line, capture_output=True, text=True, timeout=20).stdout
    results.append(("wallview-agent redact filters stdin", output.startswith("joined") and not any(canary in output for canary in CANARIES)))


def run():
    results = []
    asyncio.run(incident_session(results))
    frozen_host(results)
    redact_cli(results)
    results = [(name, bool(ok)) for name, ok in results]
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    print(f"{sum(ok for _, ok in results)}/{len(results)} checks pass")
    sys.exit(0 if all(ok for _, ok in results) else 1)


if sys.argv[1:] == ["prepare"]:
    prepare()
else:
    run()
