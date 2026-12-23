import asyncio
import hashlib
import json
import os
import shutil
import subprocess
import sys
import uuid

MIB = 1024 * 1024
LAST_UPDATE = 48
LAST_UPDATE_DETAIL = 49
PREVIOUS_VERSION = 50
UPDATE_EVENT = "esphome.wallview_update_result"
EVENT_FIELDS = ("result", "version", "reason", "result_id", "repeat")
PENDING = "/data/wallview/update-pending"
RESULT = "/data/wallview/update-result"
HOLD = "/data/wallview/update-hold"
SWITCHED = "/data/wallview/update-switched"
NO_REBOOT = "/run/wallview/no-reboot"
INCIDENT_PLACES = ("/run/wallview/events", "/data/wallview/log/delivered")
SWITCH_REASON = "switched to the other slot after repeated failed starts"
BUSYBOX = shutil.which("busybox")
UNSHARE = shutil.which("unshare")
WORK = ""


class Stop(Exception):
    pass


class Checks:
    def __init__(self):
        self.failed = []

    def __call__(self, name, passed, detail=""):
        if passed:
            print(f"ok   {name}", flush=True)
        else:
            self.failed.append(name)
            print(f"FAIL {name}", flush=True)
            if detail:
                print(f"     {detail}", flush=True)
        return bool(passed)


check = Checks()


def work(name):
    return os.path.join(WORK, name)


def read(path):
    try:
        with open(path) as file:
            return file.read()
    except FileNotFoundError:
        return ""


def fields(text):
    return dict(line.split("=", 1) for line in text.splitlines() if "=" in line)


def rewrite(path, text):
    with open(path, "w") as file:
        file.write(text)


def remove(path):
    if os.path.lexists(path):
        os.remove(path)


def run(command, **options):
    return subprocess.run(command, capture_output=True, text=True, **options)


def state(*arguments):
    return run([work("bin/wallview-state"), *arguments])


def record():
    return fields(state("status").stdout)


def slots():
    disk = read(work("disk")).strip()
    return {"A": f"{disk}p19", "B": f"{disk}p11"}


def partition_text(device, offset, length):
    with open(device, "rb") as file:
        file.seek(offset)
        return file.read(length).rstrip(b"\0").decode(errors="replace")


def incidents(kind):
    found = set()
    for place in INCIDENT_PLACES:
        if os.path.isfile(place):
            for line in read(place).splitlines():
                tokens = line.split()
                if f"kind={kind}" in tokens:
                    found.add(next((token for token in tokens if token.startswith("id=")), line))
        for directory, _, names in os.walk(place):
            for name in names:
                if not name.startswith(".") and f"kind={kind}" in read(os.path.join(directory, name)).splitlines():
                    found.add(name)
    return found


def clear_run():
    for name in os.listdir("/run"):
        path = os.path.join("/run", name)
        if os.path.isdir(path) and not os.path.islink(path):
            shutil.rmtree(path)
        else:
            os.remove(path)
    os.makedirs("/run/wallview")
    open("/run/wallview/storage-ready", "w").close()


def publish(version):
    name = f"wallview-{version}.raucb"
    channels = work("www/channels")
    with open(os.path.join(channels, name), "rb") as file:
        content = file.read()
    body = {
        "format": 1,
        "channel": "stable",
        "version": version,
        "min_version": None,
        "bundle": name,
        "size": len(content),
        "sha256": hashlib.sha256(content).hexdigest(),
        "title": f"WallView OS {version}",
        "release_url": f"https://github.com/bzumik1/wallview/releases/tag/v{version}",
        "notes": "End-to-end test.",
        "published": "2026-12-04T10:00:00Z",
    }
    with open(os.path.join(channels, "stable.json"), "w") as file:
        json.dump(body, file)


class Panel:
    def __init__(self):
        self.agent = None
        self.client = None
        self.states = {}
        self.history = {}
        self.entities = {}
        self.recorded = []
        self.changed = asyncio.Event()

    async def start(self):
        from aioesphomeapi import APIClient

        with open(work("agent.log"), "a") as log:
            self.agent = subprocess.Popen([work("bin/wallview-agent")], stdout=log, stderr=subprocess.STDOUT)
        rewrite(work("agent.pid"), f"{self.agent.pid}\n")
        for _ in range(100):
            await asyncio.sleep(0.2)
            if run(["nc", "-z", "127.0.0.1", "6053"]).returncode == 0:
                break
        self.states = {}
        self.history = {}
        self.client = APIClient("127.0.0.1", 6053, None)
        await self.client.connect(login=True)
        entities, _ = await self.client.list_entities_services()
        self.entities = {entity.name: entity for entity in entities}
        self.client.subscribe_states(self.on_state)
        self.client.subscribe_home_assistant_states_and_services(lambda state: None, self.on_service, lambda entity, attribute: None)

    async def stop(self):
        if self.client is not None:
            await self.client.disconnect()
            self.client = None
        if self.agent is not None:
            self.agent.terminate()
            self.agent.wait()
            self.agent = None
            remove(work("agent.pid"))

    def on_state(self, state):
        self.states[state.key] = state
        self.history.setdefault(state.key, []).append(state)
        self.changed.set()

    def on_service(self, call):
        if call.service == UPDATE_EVENT:
            self.recorded.append({key: call.data.get(key, "") for key in EVENT_FIELDS})
            self.changed.set()

    def text(self, key):
        state = self.states.get(key)
        return state.state if state is not None else None

    def update_states(self):
        return self.history.get(self.entities["WallView OS"].key, [])

    def progress(self, since):
        return [state.progress for state in self.update_states()[since:] if state.in_progress and state.has_progress]

    async def wait(self, condition, timeout=20):
        deadline = asyncio.get_running_loop().time() + timeout
        while not condition():
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                return False
            self.changed.clear()
            try:
                await asyncio.wait_for(self.changed.wait(), min(remaining, 0.5))
            except asyncio.TimeoutError:
                pass
        return True

    async def last_update(self, phase, expected, timeout=30):
        def current():
            return self.text(LAST_UPDATE), self.text(LAST_UPDATE_DETAIL) or ""

        arrived = await self.wait(lambda: current()[0] == phase and expected(current()[1]), timeout)
        return arrived, "{}: {}".format(*current())

    async def install(self, version):
        from aioesphomeapi import UpdateCommand

        key = self.entities["WallView OS"].key
        self.client.update_command(key=key, command=UpdateCommand.CHECK)
        offered = await self.wait(lambda: key in self.states and self.states[key].latest_version == version, 60)
        check(f"the agent's channel check offers {version}", offered, str(self.states.get(key)))
        mark = len(self.update_states())
        self.client.update_command(key=key, command=UpdateCommand.INSTALL)
        return mark


class Device:
    def __init__(self):
        self.panel = Panel()
        self.rauc = None
        self.checkpoints = []
        self.mark = 0

    async def power_off(self):
        await self.panel.stop()
        if self.rauc is not None:
            self.rauc.terminate()
            self.rauc.wait()
            self.rauc = None
            remove(work("rauc.pid"))

    def loader(self):
        remove(work("loader.slot"))
        remove(work("loader.cmdline"))
        with open(work("loader.log"), "a") as log:
            subprocess.run([UNSHARE, "-m", BUSYBOX, "sh", work("loader-run.sh")], env={"PATH": work("busybox")}, stdout=log, stderr=subprocess.STDOUT)
        return read(work("loader.slot")).strip(), read(work("loader.cmdline")).strip()

    async def power_on(self, userspace=True):
        await self.power_off()
        remove(work("reboot-requested"))
        candidate, cmdline = self.loader()
        rewrite(work("cmdline"), cmdline + "\n")
        rewrite(work("boot_id"), f"{uuid.uuid4()}\n")
        clear_run()
        if candidate != "primary":
            return candidate or "nothing"
        slot = next((token.split("=", 1)[1] for token in cmdline.split() if token.startswith("rauc.slot=")), "")
        if slot not in ("A", "B"):
            return f"primary without a slot ({cmdline})"
        os_release = partition_text(slots()[slot], 64 * MIB, 4096)
        release = next((token.split("=", 1)[1] for token in cmdline.split() if token.startswith("release=")), "")
        if fields(os_release.replace('"', "")).get("VERSION_ID") != release:
            return f"slot {slot} with the boot copy of {release or 'no release'}, its os-release says {os_release!r}"
        rewrite(work("os-release"), os_release)
        with open(work("init.log"), "a") as log:
            subprocess.run([BUSYBOX, "sh", work("init-run.sh")], stdout=log, stderr=subprocess.STDOUT)
        if not userspace:
            return slot
        with open(work("rauc.log"), "a") as log:
            self.rauc = subprocess.Popen([work("rauc"), f"--conf={work('system.conf')}", "service"], stdout=log, stderr=subprocess.STDOUT)
        rewrite(work("rauc.pid"), f"{self.rauc.pid}\n")
        for _ in range(50):
            await asyncio.sleep(0.2)
            if run([work("rauc"), f"--conf={work('system.conf')}", "status"]).returncode == 0:
                break
        await self.panel.start()
        return slot

    async def start(self, expected, name, userspace=True):
        started = await self.power_on(userspace)
        if not check(name, started == expected, f"started {started}, expected {expected}"):
            raise Stop(name)

    def golden(self):
        remove(work("golden.end"))
        for marker in ("/run/wallview-ssh", "/run/wallview-log3"):
            open(marker, "w").close()
        with open(work("golden.log"), "a") as log:
            subprocess.run([BUSYBOX, "sh", work("golden-run.sh")], stdout=log, stderr=subprocess.STDOUT, timeout=600)
        return read(work("golden.end")).strip(), fields(read("/run/golden-repair.out"))

    def events(self):
        return self.panel.recorded[self.mark :]

    def event(self, result, version):
        return next((event for event in self.events() if event["result"] == result and event["version"] == version), None)

    async def reported(self, result, version):
        return await self.panel.wait(lambda: self.event(result, version) is not None, 15)

    def checkpoint(self, label, issue=None, version="", reason=""):
        self.checkpoints.append(
            {
                "label": label,
                "events": self.events(),
                "issue": None if issue is None else {"key": issue, "version": version, "reason": reason},
            }
        )
        self.mark = len(self.panel.recorded)


def healthy():
    result = state("userspace-up")
    check("the health stand-in reports userspace up on the good slot", result.returncode == 0, result.stderr.strip())


def mark_good():
    result = state("mark-good")
    check("the health stand-in marks the slot good", result.returncode == 0, result.stderr.strip())


async def install(device, version, slot):
    panel = device.panel
    publish(version)
    rewrite(work("calls"), "")
    mark = await panel.install(version)
    restarted = await panel.wait(lambda: os.path.exists(work("reboot-requested")), 240)
    check(f"the agent downloads {version}, RAUC writes it to slot {slot} and the agent restarts the panel", restarted, panel.text(LAST_UPDATE_DETAIL) or "")
    progress = panel.progress(mark)
    check("the progress starts at 0, never falls, moves on into the write (above 45 %) and stays at most 90 %", bool(progress) and progress[0] == 0 and progress == sorted(progress) and max(progress) <= 90 and any(45 < value < 90 for value in progress), str(progress))
    calls = [line for line in read(work("calls")).splitlines() if line.split(" ", 1)[0] in ("expect", "set-state", "set-primary")]
    expected = [f"expect {slot} {version} ", f"set-state {slot} bad", f"set-primary {slot}"]
    check(
        "RAUC runs the pre-install handler and the custom backend: expect, set-state bad, write, set-primary",
        len(calls) == 3 and all(call.startswith(prefix) for call, prefix in zip(calls, expected)),
        " | ".join(calls),
    )
    status = record()
    letter = slot.lower()
    check(f"slot {slot} is the primary on trial with {version}", status.get("primary") == slot and status.get(f"slot_{letter}_status") == "trial" and status.get(f"slot_{letter}_version") == version, str(status))
    pending = fields(read(PENDING))
    check(f"the agent records the pending install of {version} into slot {slot}", pending.get("kind") == "install" and pending.get("version") == version and pending.get("slot") == slot, str(pending))


async def trial(device, slot, version):
    await device.start(slot, f"the frozen loader starts slot {slot} with {version}")
    arrived, seen = await device.panel.last_update("verifying", lambda detail: version in detail)
    check(f"{version} runs on trial and Last update shows verifying", arrived, seen)


async def passed_trial(device, slot, version):
    await trial(device, slot, version)
    mark_good()
    good = f"{version} runs and is marked good"
    arrived, seen = await device.panel.last_update("good", lambda detail: detail == good)
    check(f"Last update: good, {good}", arrived, seen)
    check("the good result reaches Home Assistant as an event", await device.reported("good", version))


async def golden(device, name):
    await device.start("golden", name)
    return device.golden()


async def scenario(device):
    panel = device.panel
    rewrite(work("cmdline"), f"rauc.slot=A {partition_text(slots()['A'], 64, 512)} wallview.slot=primary\n")
    for arguments in (
        ("--admin", "init"),
        ("--admin", "slot-adopt", "A"),
        ("--admin", "slot-set", "A", "status=good", "primary", "version=2026.12.1"),
        ("--admin", "golden-adopt"),
        ("set-primary", "A"),
    ):
        result = state(*arguments)
        if result.returncode != 0:
            raise Stop(f"wallview-state {' '.join(arguments)}: {result.stderr.strip()}")

    print("\n== 2026.12.1 runs from slot A", flush=True)
    await device.start("A", "the frozen loader starts slot A from the boot copy")
    check("the agent runs 2026.12.1 and Last update is idle", await panel.wait(lambda: panel.text(LAST_UPDATE) == "idle"), str(panel.text(LAST_UPDATE)))
    healthy()
    device.checkpoint("2026.12.1 runs from slot A")

    print("\n== install of 2026.12.2 into slot B, trial, mark-good", flush=True)
    await install(device, "2026.12.2", "B")
    await passed_trial(device, "B", "2026.12.2")
    status = record()
    check("B is good, A keeps 2026.12.1 as good, tries 0", status.get("slot_b_status") == "good" and status.get("slot_a_status") == "good" and status.get("slot_a_version") == "2026.12.1" and status.get("tries") == "0", str(status))
    device.checkpoint("2026.12.2 installed into slot B and marked good")

    print("\n== one record copy becomes unreadable after mark-good", flush=True)
    for copy in ("0", "1"):
        rewrite(work("unreadable-copy"), copy)
        for attempt in range(1, 5):
            await device.start("B", f"copy {copy} unreadable, start {attempt}: the frozen loader starts slot B", userspace=False)
            status = record()
            check(f"copy {copy} unreadable, start {attempt}: slot B is good in the surviving copy", status.get(f"record_copy_{copy}") == "read-error" and status.get("slot_b_status") == "good", str(status))
            healthy()
            check(f"copy {copy} unreadable, start {attempt}: tries 0", record().get("tries") == "0", str(record().get("tries")))
        remove(work("unreadable-copy"))
    await device.start("B", "both copies readable again: the frozen loader starts slot B")
    arrived, seen = await panel.last_update("good", lambda detail: "2026.12.2" in detail)
    check("the last update is still 2026.12.2, marked good", arrived, seen)
    healthy()

    print("\n== 2026.12.5 refused by the pre-install handler", flush=True)
    publish("2026.12.5")
    before = fields(read(RESULT)).get("id")
    await panel.install("2026.12.5")
    await panel.wait(lambda: fields(read(RESULT)).get("id") != before, 180)
    arrived, seen = await panel.last_update("refused", lambda detail: "at least version 2026.12.9" in detail)
    check("Last update: refused, 2026.12.5 needs at least 2026.12.9", arrived, seen)
    status = record()
    check("slot A stays good with 2026.12.1, B stays the primary", status.get("slot_a_status") == "good" and status.get("slot_a_version") == "2026.12.1" and status.get("primary") == "B", str(status))
    check("no restart, the reboot hold is released and nothing is pending", not os.path.exists(work("reboot-requested")) and not os.path.exists(NO_REBOOT) and not os.path.exists(PENDING))
    check("the refusal reaches Home Assistant as an event", await device.reported("refused", "2026.12.5"))
    device.checkpoint("2026.12.5 refused by the pre-install handler")

    print("\n== install of 2026.12.3 into slot A, failed trial, golden repair", flush=True)
    known = incidents("update_rolled_back")
    await install(device, "2026.12.3", "A")
    for attempt in (1, 2):
        await trial(device, "A", "2026.12.3")
        check(f"trial start {attempt}: the loader counted try {attempt}", record().get("tries") == str(attempt), str(record().get("tries")))
    end, plan = await golden(device, "after two trial starts without mark-good the frozen loader starts golden")
    check("golden finds the failed trial and restores slot B, then restarts", end == "reboot" and plan.get("decision") == "trial-failed" and plan.get("source") == "B", f"{end} {plan}")
    status = record()
    check("A is bad (trial-failed), B is the primary, tries 0", status.get("slot_a_status") == "bad" and status.get("slot_a_reason") == "trial-failed" and status.get("primary") == "B" and status.get("tries") == "0", str(status))
    await device.start("B", "the frozen loader starts slot B from the restored boot copy")
    rolled_back = "2026.12.3 failed its trial on this panel; 2026.12.2 runs again"
    arrived, seen = await panel.last_update("rolled back", lambda detail: detail == rolled_back)
    check("Last update: rolled back, 2026.12.3 failed its trial", arrived, seen)
    check("the agent holds 2026.12.3", fields(read(HOLD)).get("version") == "2026.12.3", read(HOLD))
    check("the agent records a new update_rolled_back incident", await panel.wait(lambda: len(incidents("update_rolled_back") - known) == 1, 15), str(incidents("update_rolled_back") - known))
    check("the roll back reaches Home Assistant as an event", await device.reported("rolled back", "2026.12.3"))
    healthy()
    device.checkpoint("2026.12.3 failed its trial, golden restored 2026.12.2", "update_rolled_back", "2026.12.3", rolled_back)

    print("\n== Previous version while slot A is bad", flush=True)
    before = fields(read(RESULT)).get("id")
    panel.client.button_command(PREVIOUS_VERSION)
    await panel.wait(lambda: fields(read(RESULT)).get("id") != before, 30)
    arrived, seen = await panel.last_update("refused", lambda detail: "slot A" in detail and detail.endswith("it is bad"))
    check("Last update: refused, Previous version needs slot A to be good", arrived, seen)
    check("the refusal reaches Home Assistant as an event", await device.reported("refused", ""))
    device.checkpoint("Previous version refused while slot A is bad", "update_rolled_back", "2026.12.3", rolled_back)

    print("\n== install of 2026.12.4 into slot A, trial, mark-good", flush=True)
    await install(device, "2026.12.4", "A")
    await passed_trial(device, "A", "2026.12.4")
    device.checkpoint("2026.12.4 installed into slot A and marked good")

    print("\n== Previous version back to 2026.12.2 in slot B", flush=True)
    rewrite(work("calls"), "")
    panel.client.button_command(PREVIOUS_VERSION)
    restarted = await panel.wait(lambda: os.path.exists(work("reboot-requested")), 60)
    status = record()
    check("Previous version makes slot B the primary on trial and restarts", restarted and status.get("primary") == "B" and status.get("slot_b_status") == "trial", str(status))
    pending = fields(read(PENDING))
    check("the agent records the pending switch to 2026.12.2 from 2026.12.4", pending.get("kind") == "previous" and pending.get("version") == "2026.12.2" and pending.get("from") == "2026.12.4" and pending.get("slot") == "B", str(pending))
    await passed_trial(device, "B", "2026.12.2")
    hold = fields(read(HOLD))
    check("the agent holds 2026.12.4, left with Previous version", hold.get("version") == "2026.12.4" and hold.get("reason") == "it was left with Previous version", str(hold))
    device.checkpoint("Previous version went back to 2026.12.2 in slot B")

    print("\n== slot B stops starting: golden retries, then switches to slot A", flush=True)
    known = incidents("update_rolled_back")
    for attempt in (1, 2):
        await device.start("B", f"failed start {attempt}: the frozen loader starts slot B, its userspace never comes up", userspace=False)
    end, plan = await golden(device, "after two failed starts the frozen loader starts golden")
    check("golden retries the good slot B once and restarts", end == "reboot" and plan.get("decision") == "retry" and plan.get("action") == "retry", f"{end} {plan}")
    check("the retry resets the tries", record().get("tries") == "0", str(record().get("tries")))
    for attempt in (1, 2):
        await device.start("B", f"failed start {attempt} after the retry: the frozen loader starts slot B again", userspace=False)
    end, plan = await golden(device, "after two more failed starts the frozen loader starts golden")
    check("golden switches to slot A and restarts", end == "reboot" and plan.get("decision") == "switch" and plan.get("source") == "A" and plan.get("switched") == "1", f"{end} {plan}")
    status = record()
    check("A is the primary, switched_by_golden is set, tries 0", status.get("primary") == "A" and status.get("switched_by_golden") == "1" and status.get("tries") == "0", str(status))
    await device.start("A", "the frozen loader starts slot A with 2026.12.4")
    healthy()
    arrived, seen = await panel.last_update("rolled back", lambda detail: detail == SWITCH_REASON)
    check("Last update: rolled back, switched to the other slot", arrived, seen)
    check("the switch reaches Home Assistant as an event for 2026.12.2", await device.reported("rolled back", "2026.12.2"))
    check("the agent remembers that it reported the switch from slot A", read(SWITCHED).strip() == "A", read(SWITCHED))
    check("the agent records a new update_rolled_back incident", await panel.wait(lambda: len(incidents("update_rolled_back") - known) == 1, 15), str(incidents("update_rolled_back") - known))
    device.checkpoint("2026.12.2 did not start after a retry, golden switched to 2026.12.4 in slot A", "update_rolled_back", "2026.12.2", SWITCH_REASON)

    print("\n== a restart repeats the stored result", flush=True)
    await device.start("A", "the frozen loader starts slot A again")
    healthy()
    repeated = await panel.wait(lambda: panel.text(LAST_UPDATE) == "rolled back" and any(event["result"] == "rolled back" and event["repeat"] == "true" for event in device.events()), 15)
    check("the stored result is sent again as a repeat and Last update keeps it", repeated, f"{panel.text(LAST_UPDATE)}: {device.events()}")
    device.checkpoint("a restart repeats the stored result", "update_rolled_back", "2026.12.2", SWITCH_REASON)


def normalized(checkpoints):
    ids = {}
    for checkpoint in checkpoints:
        for event in checkpoint["events"]:
            event["result_id"] = ids.setdefault(event["result_id"], f"{len(ids) + 1:016x}")
    return {"checkpoints": checkpoints}


async def run_scenario():
    device = Device()
    try:
        await scenario(device)
    except Stop as stop:
        print(f"stopped: {stop}", flush=True)
        check.failed.append(str(stop))
    finally:
        await device.power_off()
    with open(work("results.json"), "w") as file:
        json.dump(normalized(device.checkpoints), file, indent=2)
        file.write("\n")
    print(f"\n{len(check.failed)} failed" if check.failed else "\nthe A/B path passed", flush=True)
    return 1 if check.failed else 0


def projection(path):
    with open(path) as file:
        checkpoints = json.load(file)["checkpoints"]
    seen = set()
    steps = []
    for checkpoint in checkpoints:
        results = []
        for event in checkpoint["events"]:
            if event["result_id"] not in seen:
                seen.add(event["result_id"])
                results.append([event["result"], event["version"], event["reason"]])
        steps.append({"label": checkpoint["label"], "issue": checkpoint["issue"], "results": results})
    return steps


def compare(results, fixture):
    fresh = projection(results)
    recorded = projection(fixture)
    if fresh == recorded:
        print("ok   the new results of every step match the recording")
        return 0
    for number in range(max(len(fresh), len(recorded))):
        left = fresh[number] if number < len(fresh) else None
        right = recorded[number] if number < len(recorded) else None
        if left != right:
            print(f"step {number + 1}:\n  now:      {json.dumps(left)}\n  recorded: {json.dumps(right)}")
    return 1


def main():
    global WORK
    if len(sys.argv) == 3 and sys.argv[1] == "run":
        WORK = sys.argv[2]
        return asyncio.run(run_scenario())
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        return compare(sys.argv[2], sys.argv[3])
    print(f"usage: {sys.argv[0]} run WORK | compare RESULTS RECORDING", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
