import asyncio
import base64
import os
import shutil
import subprocess
import sys

from aioesphomeapi import APIClient, EntityCategory

SETTING = "/data/wallview/browser"
KEY_FILE = "/data/wallview/api.key"
MARKER = "/run/wallview/kiosk-webkit"
PENDING = "/run/wallview/kiosk-switch"
BOOT_COMPLETE = "/run/wallview/boot-complete"
SUPERVISOR_PIDFILE = "/run/wallview/kiosk.pid"
CMDLINE = "/run/cmdline"
AB_STATUS = "/run/ab-status"
CALLS = "/run/s99-calls"
EXIT = "/run/s99-exit"
SLEEP = "/run/s99-sleep"
SELECT = 55
ENGINE = 56
SWITCH_INTERVAL = 60
NOTICE_AND_RESEND = 50

results = []


def check(name, passed):
    results.append((name, passed))


def read(path):
    try:
        with open(path) as file:
            return file.read()
    except FileNotFoundError:
        return None


def write(path, text):
    with open(path, "w") as file:
        file.write(text)


def pending_engine():
    record = read(PENDING)
    return record.split()[0] if record else None


def uptime():
    return float(read("/proc/uptime").split()[0])


def key():
    return read(KEY_FILE).strip()


class Panel:
    def __init__(self, psk):
        self.client = APIClient("127.0.0.1", 6053, None, noise_psk=psk)
        self.history = {SELECT: [], ENGINE: []}
        self.changed = asyncio.Event()

    async def connect(self):
        await self.client.connect(login=True)
        entities, _ = await self.client.list_entities_services()
        self.client.subscribe_states(self.on_state)
        return {entity.name: entity for entity in entities}

    def on_state(self, state):
        if state.key in self.history:
            self.history[state.key].append(state)
            self.changed.set()

    def mark(self):
        return {key: len(states) for key, states in self.history.items()}

    def latest(self, key):
        states = self.history[key]
        return states[-1] if states else None

    async def wait_for(self, key, condition, timeout=10, since=None):
        loop = asyncio.get_running_loop()
        deadline = loop.time() + timeout
        start = 0 if since is None else since[key]
        while True:
            for state in self.history[key][start:]:
                if condition(state):
                    return state
            remaining = deadline - loop.time()
            if remaining <= 0:
                return self.latest(key)
            self.changed.clear()
            try:
                await asyncio.wait_for(self.changed.wait(), remaining)
            except asyncio.TimeoutError:
                pass

    async def engine(self, condition, timeout=10, since=None):
        state = await self.wait_for(ENGINE, lambda state: condition(state.state), timeout, since)
        return state.state if state else None

    async def select(self, condition, timeout=10, since=None):
        return await self.wait_for(SELECT, condition, timeout, since)

    def choose(self, label):
        mark = self.mark()
        self.client.select_command(SELECT, label)
        return mark


def shows(label):
    return lambda state: not state.missing_state and state.state == label


def unknown(state):
    return state.missing_state


async def unkeyed():
    panel = Panel(None)
    by_name = await panel.connect()
    select = by_name.get("Kiosk browser")
    engine = by_name.get("Kiosk engine")
    check("entities listed", select is not None and engine is not None)
    check("select keys and options", select.key == SELECT and engine.key == ENGINE and select.options == ["Chromium", "WebKit"])
    check("select is a config entity, disabled by default", select.entity_category == EntityCategory.CONFIG and select.disabled_by_default)
    check("engine is diagnostic", engine.entity_category == EntityCategory.DIAGNOSTIC)
    check("no setting is WebKit before the default changes", (await panel.select(lambda state: True)).state == "WebKit")
    check("no kiosk is Not running", await panel.engine(lambda text: True) == "Not running")
    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=mark)
    check("a switch from a connection without the API key is refused", text == "switch refused: panel not adopted")
    check("the refused switch stored nothing and restarted nothing", read(SETTING) is None and read(CALLS) is None and read(PENDING) is None)
    await panel.client.disconnect()


def adopt():
    write(KEY_FILE, base64.b64encode(os.urandom(32)).decode() + "\n")
    os.chmod(KEY_FILE, 0o600)


async def wait_out_the_interval(since):
    await asyncio.sleep(max(0.0, since + SWITCH_INTERVAL + 1 - asyncio.get_running_loop().time()))


async def keyed():
    loop = asyncio.get_running_loop()
    panel = Panel(key())
    await panel.connect()
    await panel.select(lambda state: True)

    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=mark)
    check("refused while the panel starts", text == "switch refused: panel is still starting" and read(SETTING) is None)

    write(BOOT_COMPLETE, "")
    mark = panel.choose("WebKit")
    await asyncio.sleep(1)
    engine_texts = [state.state for state in panel.history[ENGINE][mark[ENGINE]:]]
    check("the configured choice changes nothing", read(SETTING) is None and read(CALLS) is None and not any(text.startswith("Switching") for text in engine_texts))

    write(CMDLINE, "console=ttyS2 root=/dev/mmcblk0p5 rauc.slot=A\n")
    write(AB_STATUS, "booted=A\nrecord=valid\nprimary=A\nslot_a_status=trial\nslot_b_status=good\n")
    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=mark)
    check("refused on a trial", text == "switch refused: update on trial" and read(SETTING) is None and read(CALLS) is None)

    write(AB_STATUS, "booted=A\nrecord=valid\nprimary=A\nslot_a_status=good\nslot_b_status=good\n")
    write(MARKER, "failing\n")
    write(SLEEP, "2\n")
    started = loop.time()
    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text == "Switching to Chromium", since=mark)
    check("the switch is shown while it runs", text == "Switching to Chromium")
    await asyncio.sleep(0.5)
    check("the switch is recorded as pending while it runs", pending_engine() == "chromium" and read(SETTING) == "chromium\n")
    second = panel.choose("WebKit")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=second)
    check("refused while another switch runs", text == "switch refused: another switch is running")
    text = await panel.engine(lambda text: text == "Not running", since=second)
    check("a successful switch ends", text == "Not running")
    check("a successful switch stored Chromium and restarted the kiosk once", read(SETTING) == "chromium\n" and read(CALLS) == "restart\n")
    check("a successful switch removes the pending record and the WebKit marker", read(PENDING) is None and not os.path.exists(MARKER))
    state = await panel.select(shows("Chromium"), since=mark)
    check("the select shows Chromium after the switch", state is not None and shows("Chromium")(state))

    mark = panel.choose("WebKit")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=mark)
    check("a switch within a minute is refused", text.startswith("switch refused: wait ") and read(CALLS) == "restart\n")

    await wait_out_the_interval(started)
    write(SLEEP, "0\n")
    started = loop.time()
    mark = panel.choose("WebKit")
    state = await panel.select(shows("WebKit"), since=mark)
    check("the switch back stores WebKit", state is not None and shows("WebKit")(state) and read(SETTING) == "webkit\n")
    await panel.engine(lambda text: text == "Not running", since=mark)
    check("the switch back restarted the kiosk", read(CALLS) == "restart\nrestart\n" and read(PENDING) is None)

    await wait_out_the_interval(started)
    write(MARKER, "failing\n")
    write(EXIT, "1\n")
    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text.startswith("switch failed"), since=mark)
    check("a failed restart is reported", text == "switch failed: kiosk restart failed")
    check("the setting is stored and the kiosk was restarted", read(SETTING) == "chromium\n" and read(CALLS) == "restart\nrestart\nrestart\n")
    check("the WebKit marker is removed", not os.path.exists(MARKER))
    check("the failed switch stays pending", pending_engine() == "chromium")
    failed = panel.mark()
    state = await panel.select(lambda state: True, since=failed, timeout=20)
    check("the select shows the stored engine while the failure shows", state is not None and shows("Chromium")(state))
    state = await panel.select(unknown, since=failed, timeout=NOTICE_AND_RESEND)
    check("then the select has no state while Chromium can be chosen again", state is not None and state.missing_state)
    check("the engine asks to choose it again", panel.latest(ENGINE).state == "Switch to Chromium not done, choose it again")

    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=mark)
    check("a retry after a failed restart is rate limited, not ignored", text.startswith("switch refused: wait ") and read(CALLS) == "restart\nrestart\nrestart\n")
    state = await panel.select(shows("Chromium"), since=mark)
    check("the refused retry sends the stored engine, so Home Assistant resets its dropdown", state is not None and shows("Chromium")(state))
    await panel.client.disconnect()


async def restarted():
    write(PENDING, f"chromium {int(uptime())}\n")
    panel = Panel(key())
    await panel.connect()
    text = await panel.engine(lambda text: True)
    check("after an agent restart the pending switch is still owed", text == "Switch to Chromium not done, choose it again")
    state = await panel.select(lambda state: True)
    check("after an agent restart the select has no state", state is not None and state.missing_state)
    mark = panel.choose("Chromium")
    text = await panel.engine(lambda text: text.startswith("switch refused"), since=mark)
    check("after an agent restart the pending switch still counts for the rate limit", text is not None and text.startswith("switch refused: wait ") and read(CALLS) == "restart\nrestart\nrestart\n")

    fake = "/run/fake/wallview-kiosk"
    os.makedirs(os.path.dirname(fake), exist_ok=True)
    shutil.copy(shutil.which("sleep"), fake)
    supervisor = subprocess.Popen([fake, "60"])
    try:
        write(SUPERVISOR_PIDFILE, f"{supervisor.pid}\n")
        mark = panel.mark()
        text = await panel.engine(lambda text: text == "Chromium", since=mark, timeout=NOTICE_AND_RESEND)
        check("once Chromium runs the engine says so", text == "Chromium")
        check("once Chromium runs the pending switch is settled", read(PENDING) is None)
        check("once Chromium runs the select shows it", shows("Chromium")(panel.latest(SELECT)))
    finally:
        supervisor.kill()
        supervisor.wait()
        os.remove(SUPERVISOR_PIDFILE)

    write(PENDING, f"chromium {int(uptime())}\n")
    mark = panel.mark()
    state = await panel.select(unknown, since=mark, timeout=NOTICE_AND_RESEND)
    check("a failed switch to Chromium is owed again", state is not None and state.missing_state)
    write(SETTING, "webkit\n")
    mark = panel.mark()
    state = await panel.select(shows("WebKit"), since=mark, timeout=NOTICE_AND_RESEND)
    check("a manual way back to WebKit shows in the select", state is not None and shows("WebKit")(state))
    check("a manual way back to WebKit settles the pending switch", read(PENDING) is None)
    write(SETTING, "chromium\n")
    await asyncio.sleep(1)
    mark = panel.mark()
    text = await panel.engine(lambda text: True, since=mark, timeout=NOTICE_AND_RESEND)
    state = panel.latest(SELECT)
    check("a later manual chromium setting does not revive the old switch", text == "Not running" and shows("Chromium")(state))
    await panel.client.disconnect()


def main():
    phase = sys.argv[1]
    if phase == "adopt":
        adopt()
        return
    asyncio.run({"unkeyed": unkeyed, "keyed": keyed, "restarted": restarted}[phase]())
    for name, passed in results:
        print(("PASS " if passed else "FAIL ") + f"{phase}: {name}")
    sys.exit(1 if any(not passed for _, passed in results) else 0)


main()
