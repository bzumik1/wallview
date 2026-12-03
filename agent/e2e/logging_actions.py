import asyncio
import base64
import datetime
import json
import os
import stat
import sys
import time

from aioesphomeapi import APIClient, Event, LogLevel, SupportsResponseType, TextSensorState

DATA = "/data/wallview"
SPOOL = "/run/wallview/events"
DELIVERED = f"{SPOOL}/delivered"
MESSAGES = "/run/wallview/log/messages"
HISTORY = f"{DATA}/log/delivered"
TIME_HA = "/run/wallview/time-ha"
KEY_FILE = f"{DATA}/api.key"
STATE = "/run/e2e-actions.json"
SSID = "CanaryNet-7Q"
PSK = "canary-psk-9X2b"
HOST = "canary-host.example"
CANARIES = [SSID, PSK, HOST, "192.0.2.10"]
ZERO = base64.b64encode(bytes(32)).decode()
SECTIONS = {"format", "generated", "versions", "system", "restart", "incidents", "supervisor", "network", "storage", "time", "log", "boots", "crash_records", "misc"}
QUEUED_DETAIL = f"wpa_supplicant restarted on {SSID} at 192.0.2.10"

results = []


def check(name, ok):
    results.append((name, bool(ok)))


def boot_id():
    with open("/proc/sys/kernel/random/boot_id") as file:
        return file.read().replace("-", "")[:8]


def uptime():
    with open("/proc/uptime") as file:
        return float(file.read().split()[0])


def iso(seconds):
    return datetime.datetime.fromtimestamp(seconds, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_iso(text):
    return datetime.datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


def history_line(identifier, fields, detail, delivered_boot, delivered_up, delivered_utc):
    front = " ".join(f"{key}={value}" for key, value in fields.items())
    return f"{front} detail={detail}  delivered_boot={delivered_boot} delivered_up={delivered_up} delivered_utc={delivered_utc} id={identifier}\n"


def log_line(level, tag, text):
    return f"{time.strftime('%b %e %H:%M:%S')} wallview-panel user.{level} {tag}: {text}\n"


def append_log(text):
    with open(MESSAGES, "a") as file:
        file.write(text)


def prepare():
    now = time.time()
    boot = boot_id()
    with open(f"{DATA}/wpa_supplicant.conf", "w") as file:
        file.write(f'network={{\n\tssid="{SSID}"\n\tpsk="{PSK}"\n}}\n')
    with open(f"{DATA}/url", "w") as file:
        file.write(f"http://{HOST}:8123/\n")
    with open(KEY_FILE, "w") as file:
        file.write(base64.b64encode(os.urandom(32)).decode() + "\n")
    os.chmod(KEY_FILE, 0o600)
    old_boot = "0a0b0c0d"
    ids = {
        "recent": f"{old_boot}-0000005000-77",
        "summary": f"{old_boot}-0000003000-71",
        "middle": f"{old_boot}-0000002000-71",
        "old": f"{old_boot}-0000001000-70",
        "future": f"{old_boot}-0000006000-78",
        "untimed": f"{old_boot}-0000007000-79",
    }
    base = {"boot": old_boot, "seq": "8", "utc": "-"}
    lines = [
        history_line(ids["old"], {"kind": "network_recovery", "severity": "warning", **base, "up": "10.00", "sent_id": ids["old"]}, "old one", boot, "1.00", iso(now - 90000)),
        history_line(ids["middle"], {"kind": "browser_recovery", "severity": "critical", **base, "up": "20.00", "sent_id": ids["summary"]}, "crash reload 1", boot, "2.00", iso(now - 7200)),
        history_line(
            ids["summary"],
            {"kind": "browser_recovery", "severity": "warning", **base, "up": "30.00", "sent_id": ids["summary"], "sent_count": "3", "sent_severity": "critical", "sent_first_boot": old_boot, "sent_first_up": "10.00", "sent_first_utc": "-"},
            "crash reload 2",
            boot,
            "3.00",
            iso(now - 7200),
        ),
        history_line(ids["recent"], {"kind": "power_loss", "severity": "critical", **base, "up": "50.00", "sent_id": ids["recent"]}, f"power cut near {HOST}", boot, "4.00", iso(now - 3600)),
        history_line(ids["future"], {"kind": "power_loss", "severity": "critical", **base, "up": "60.00", "sent_id": ids["future"]}, "from the future", boot, "5.00", iso(now + 3600)),
        history_line(ids["untimed"], {"kind": "power_loss", "severity": "critical", **base, "up": "70.00", "sent_id": ids["untimed"]}, "untimed", "0f0f0f0f", "6.00", "-"),
    ]
    with open(HISTORY, "w") as file:
        file.writelines(lines)
    queued = f"{boot}-{int(uptime() * 100):010d}-{os.getpid()}"
    with open(f"{SPOOL}/.{queued}", "w") as file:
        file.write(f"kind=network_recovery\nseverity=warning\nboot={boot}\nseq=-\nup={uptime():.2f}\nutc=-\ndetail={QUEUED_DETAIL}\n")
    os.rename(f"{SPOOL}/.{queued}", f"{SPOOL}/{queued}")
    filler = "".join(log_line("info", "filler", f"line {index} " + "x" * 80) for index in range(1500))
    with open(MESSAGES, "w") as file:
        file.write(filler + log_line("info", "secret", f"joined {SSID} with {PSK} via {HOST} at 192.0.2.10"))
    with open(STATE, "w") as file:
        json.dump({"ids": ids, "queued": queued}, file)


def key():
    with open(KEY_FILE) as file:
        return file.read().strip()


async def connect(psk):
    api = APIClient("127.0.0.1", 6053, None, noise_psk=psk)
    await api.connect(login=True)
    _, services = await api.list_entities_services()
    return api, {service.name: service for service in services}


class Home:
    def __init__(self, api, services):
        self.api = api
        self.services = services
        self.items = []

    def subscribe(self):
        self.api.subscribe_home_assistant_states_and_services(self.items.append, self.items.append, lambda entity, attribute: None)

    def bus(self, repeat):
        return [item.data for item in self.items if getattr(item, "service", None) == "esphome.wallview_incident" and item.data.get("repeat") == repeat]

    def states(self, key, kind):
        return [item for item in self.items if isinstance(item, kind) and item.key == key]

    async def replay(self):
        response = await self.api.execute_service(self.services["replay_incidents"], {}, return_response=False, timeout=10)
        return response is not None and response.success

    async def diagnostics(self):
        return await self.api.execute_service(self.services["diagnostics"], {}, return_response=True, timeout=25)


async def wait_for(condition, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if condition():
            return True
        await asyncio.sleep(0.2)
    return condition()


async def replay_phase(state):
    ids = state["ids"]
    api, services = await connect(key())
    replay = services.get("replay_incidents")
    diagnostics = services.get("diagnostics")
    check("action diagnostics: key 41, response only, no arguments", diagnostics and diagnostics.key == 41 and diagnostics.supports_response == SupportsResponseType.ONLY and not diagnostics.args)
    check("action replay_incidents: key 42, status, no arguments", replay and replay.key == 42 and replay.supports_response == SupportsResponseType.STATUS and not replay.args)
    home = Home(api, services)
    home.subscribe()
    await asyncio.sleep(4)
    real = time.time()
    check("the time from Home Assistant is recorded while NTP has no time", os.path.exists(TIME_HA))
    if os.path.exists(TIME_HA):
        check("time-ha has mode 0600", stat.S_IMODE(os.stat(TIME_HA).st_mode) == 0o600)
        with open(TIME_HA) as file:
            boot_epoch = int(file.read().strip())
        check("time-ha holds the boot's Unix time in seconds", abs(boot_epoch - (real - uptime())) <= 3)
    restart = [item.state for item in home.states(36, TextSensorState) if item.state]
    check("Last restart comes from Home Assistant's time", restart and abs(parse_iso(restart[-1]) - (real - uptime())) <= 5)
    check("the grace holds the queued incident until the replay call", not home.bus("false") and os.path.exists(f"{SPOOL}/{state['queued']}"))
    check("replay_incidents answers success", await home.replay())
    replayed_at = time.monotonic()
    await wait_for(lambda: home.bus("false") and len(home.bus("true")) >= 2, 10)
    queued = home.bus("false")
    check("the queued incident goes out at once with key 33", queued and queued[0]["incident_id"] == state["queued"] and any(isinstance(item, Event) and item.key == 33 for item in home.items))
    check("its occurred_utc comes from Home Assistant's time", queued and queued[0]["occurred_utc"] and abs(parse_iso(queued[0]["occurred_utc"]) - time.time()) <= 60)
    check("its detail is redacted", queued and not any(canary in queued[0]["detail"] for canary in CANARIES))
    replayed = {event["incident_id"]: event for event in home.bus("true")}
    check("the recent and the summary history entries are replayed", ids["recent"] in replayed and ids["summary"] in replayed)
    check("the merged, old, future and untimed entries are not", not any(ids[name] in replayed for name in ("middle", "old", "future", "untimed")))
    check("nothing else is replayed", set(replayed) <= {ids["recent"], ids["summary"], state["queued"]})
    summary = replayed.get(ids["summary"], {})
    check("the summary keeps its original data", summary.get("count") == "3" and summary.get("severity") == "critical" and summary.get("first_uptime") == "10.00" and summary.get("kind") == "browser_recovery")
    check("a replayed detail is redacted", HOST not in replayed.get(ids["recent"], {}).get("detail", HOST))
    check("the replay fires key 33 only for the queued incident", len([item for item in home.items if isinstance(item, Event) and item.key == 33]) == 1)
    details = [item.state for item in home.states(38, TextSensorState)]
    check("the replay leaves sensors 38 and 39 alone", details and details[-1].startswith("wpa_supplicant restarted") and not any("power cut" in detail or "crash reload" in detail for detail in details))
    check("the queued incident is moved after the ping round trip", await wait_for(lambda: os.path.exists(f"{DELIVERED}/{state['queued']}"), 5))
    count = len(home.bus("true"))
    check("a second call answers success", await home.replay())
    await asyncio.sleep(3)
    check("a second call on the connection re-sends nothing", len(home.bus("true")) == count)
    await api.disconnect()

    await asyncio.sleep(max(0, replayed_at + 30 - time.monotonic()))
    api, services = await connect(key())
    early = Home(api, services)
    early.subscribe()
    await asyncio.sleep(1)
    await early.replay()
    await asyncio.sleep(3)
    check("a replay 30 s after a clean stop re-sends nothing", not early.bus("true"))
    await api.disconnect()

    await asyncio.sleep(max(0, replayed_at + 63 - time.monotonic()))
    api, services = await connect(key())
    late = Home(api, services)
    check("a call before the actions subscription answers success", await late.replay())
    await asyncio.sleep(2)
    late.subscribe()
    await wait_for(lambda: len(late.bus("true")) >= 2, 10)
    replayed = {event["incident_id"] for event in late.bus("true")}
    check("it replays once the connection subscribes, 60 s after a clean stop", ids["recent"] in replayed and ids["summary"] in replayed)
    return api, late


async def logs_phase(first_api):
    lines = {"d": [], "e": [], "f": []}
    api_d, _ = first_api, None
    api_e, _ = await connect(key())
    api_f, _ = await connect(key())
    stop_d = api_d.subscribe_logs(lines["d"].append, log_level=LogLevel.LOG_LEVEL_WARN)
    await asyncio.sleep(1.5)
    append_log(log_line("info", "alpha", "info line") + log_line("warn", "beta", f"warn about {SSID}") + log_line("err", "gamma", f"error with {PSK} at 192.0.2.10") + log_line("info", "wallview-log", "probe"))
    await wait_for(lambda: len(lines["d"]) >= 2, 5)
    await asyncio.sleep(1)
    texts = [line.message.decode() for line in lines["d"]]
    check("live logs at WARN carry only warn and err lines", [line.level for line in lines["d"]] == [LogLevel.LOG_LEVEL_WARN, LogLevel.LOG_LEVEL_ERROR] and texts[0].startswith("beta: warn about") and texts[1].startswith("gamma: error with"))
    check("live log lines are redacted", texts and not any(canary in text for canary in CANARIES for text in texts))
    check("the daemon's probe lines are skipped", not any("probe" in text for text in texts))
    stop_d()
    lines["d"].clear()
    stop_d = api_d.subscribe_logs(lines["d"].append, log_level=LogLevel.LOG_LEVEL_DEBUG, dump_config=True)
    await wait_for(lambda: len(lines["d"]) >= 3, 5)
    config = [line.message.decode() for line in lines["d"] if line.level == LogLevel.LOG_LEVEL_CONFIG]
    check("dump_config adds the three CONFIG lines", len(config) == 3 and config[0].startswith("WallView agent") and config[2].startswith("Time: "))
    append_log(log_line("info", "delta", "info after the level change"))
    check("a new request changes the level", await wait_for(lambda: any(line.message.decode() == "delta: info after the level change" for line in lines["d"]), 5))
    lines["d"].clear()
    append_log("".join(log_line("info", "flood", f"{index} " + "y" * 90) for index in range(4000)))
    await asyncio.sleep(4)
    flood = [line for line in lines["d"] if line.message.decode().startswith("flood: ")]
    received = sum(len(line.message) for line in flood)
    check(f"a 4000-line flood is limited to about 16 KiB/s ({received} bytes in 4 s)", 0 < received <= 32768 + 16384 * 5)
    check("a WARN line counts the dropped lines", await wait_for(lambda: any(line.level == LogLevel.LOG_LEVEL_WARN and "live log lines dropped" in line.message.decode() for line in lines["d"]), 10))
    api_e.subscribe_logs(lines["e"].append, log_level=LogLevel.LOG_LEVEL_WARN)
    await asyncio.sleep(1)
    api_f.subscribe_logs(lines["f"].append, log_level=LogLevel.LOG_LEVEL_WARN)
    await asyncio.sleep(1.5)
    append_log(log_line("warn", "epsilon", "two followers"))
    await wait_for(lambda: any(line.message.decode() == "epsilon: two followers" for line in lines["e"]), 5)
    await asyncio.sleep(1)
    check("a second connection follows the logs", any(line.message.decode() == "epsilon: two followers" for line in lines["e"]))
    check("a third connection is refused", not any(line.message.decode() == "epsilon: two followers" for line in lines["f"]))
    stop_d()
    api_d.subscribe_logs(lines["d"].append, log_level=LogLevel.LOG_LEVEL_NONE)
    await asyncio.sleep(6)
    lines["d"].clear()
    append_log(log_line("warn", "zeta", "after none"))
    await wait_for(lambda: any(line.message.decode() == "zeta: after none" for line in lines["f"]), 6)
    await asyncio.sleep(1)
    check("LOG_LEVEL_NONE stops the stream", not any(line.message.decode() == "zeta: after none" for line in lines["d"]))
    check("the refused connection gets the free place within 5 s", any(line.message.decode() == "zeta: after none" for line in lines["f"]))
    await api_e.disconnect()
    await api_f.disconnect()


async def diagnostics_phase(home):
    started = time.monotonic()
    first = await home.diagnostics()
    elapsed = time.monotonic() - started
    check(f"diagnostics answer within 9 s ({elapsed:.1f} s)", first is not None and first.success and elapsed <= 9)
    if not (first and first.success):
        return
    data = first.response_data
    report = json.loads(data)
    check(f"diagnostics are at most 60 KiB and near it ({len(data)} bytes)", 40000 <= len(data) <= 60 * 1024)
    check("every section is there", SECTIONS <= set(report))
    check("the OS version is read through the /etc/os-release link", isinstance(report.get("versions", {}).get("os"), str) and report["versions"]["os"])
    check("the time source is Home Assistant", report.get("generated", {}).get("time") == "ha")
    check("no canary in the diagnostics", not any(canary in data.decode() for canary in CANARIES))
    started = time.monotonic()
    second = await home.diagnostics()
    waited = time.monotonic() - started
    check(f"a quick second call on the connection waits for 5 s ({waited:.1f} s)", second is not None and second.success and waited >= 4.5)
    api, services = await connect(key())
    other = await Home(api, services).diagnostics()
    check("another connection within 30 s gets the same answer", other is not None and other.success and other.response_data == data)
    await api.disconnect()


async def keyed():
    with open(STATE) as file:
        state = json.load(file)
    api, home = await replay_phase(state)
    await logs_phase(api)
    await diagnostics_phase(home)
    await api.disconnect()


async def refused(psk, label):
    api, services = await connect(psk)
    home = Home(api, services)
    home.subscribe()
    lines = []
    api.subscribe_logs(lines.append, log_level=LogLevel.LOG_LEVEL_WARN)
    await asyncio.sleep(1.5)
    append_log(log_line("warn", "eta", f"{label} session"))
    await asyncio.sleep(2)
    check(f"live logs are refused {label}", not lines)
    response = await home.diagnostics()
    check(f"diagnostics are refused {label}", response is not None and not response.success and response.error_message)
    check(f"replay_incidents still answers success {label}", await home.replay())
    await asyncio.sleep(7)
    check(f"the replay re-sends nothing {label}", not home.bus("true"))
    check(f"no time from Home Assistant {label}", not os.path.exists(TIME_HA))
    await api.disconnect()


async def unkeyed():
    await refused(None, "on a plaintext connection")
    await refused(ZERO, "with the all-zero key")


def report():
    for name, ok in results:
        print(("PASS " if ok else "FAIL ") + name)
    print(f"{sum(ok for _, ok in results)}/{len(results)} checks pass")
    return all(ok for _, ok in results)


command = sys.argv[1]
if command == "prepare":
    prepare()
elif command == "unkey":
    for path in (KEY_FILE, TIME_HA):
        if os.path.exists(path):
            os.remove(path)
else:
    asyncio.run(keyed() if command == "keyed" else unkeyed())
    sys.exit(0 if report() else 1)
