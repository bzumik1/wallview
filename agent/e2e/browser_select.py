import asyncio
import os
import sys

from aioesphomeapi import APIClient, EntityCategory

SETTING = "/data/wallview/browser"
MARKER = "/run/wallview/kiosk-webkit"
BOOT_COMPLETE = "/run/wallview/boot-complete"
CALLS = "/run/s99-calls"
EXIT = "/run/s99-exit"


def read(path):
    try:
        with open(path) as file:
            return file.read()
    except FileNotFoundError:
        return None


def write(path, text):
    with open(path, "w") as file:
        file.write(text)


async def main():
    results = []
    states = {}
    changed = asyncio.Event()

    def on_state(state):
        states[state.key] = state
        changed.set()

    async def wait_for(key, condition, timeout=10):
        deadline = asyncio.get_running_loop().time() + timeout
        while True:
            state = states.get(key)
            if state is not None and condition(state):
                return state
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                return state
            changed.clear()
            try:
                await asyncio.wait_for(changed.wait(), remaining)
            except asyncio.TimeoutError:
                pass

    client = APIClient("127.0.0.1", 6053, None)
    await client.connect(login=True)
    entities, _ = await client.list_entities_services()
    by_name = {entity.name: entity for entity in entities}
    select = by_name.get("Kiosk browser")
    engine = by_name.get("Kiosk engine")
    results.append(("entities listed", select is not None and engine is not None))
    results.append(("select keys and options", select.key == 55 and engine.key == 56 and select.options == ["Chromium", "WebKit"]))
    results.append(("select is a config entity, disabled by default", select.entity_category == EntityCategory.CONFIG and select.disabled_by_default))
    results.append(("engine is diagnostic", engine.entity_category == EntityCategory.DIAGNOSTIC))
    client.subscribe_states(on_state)

    state = await wait_for(select.key, lambda state: True)
    results.append(("no setting is WebKit before the default changes", state.state == "WebKit"))
    state = await wait_for(engine.key, lambda state: True)
    results.append(("no kiosk is Not running", state.state == "Not running"))

    client.select_command(select.key, "WebKit")
    await asyncio.sleep(1)
    results.append(("the configured choice changes nothing", read(SETTING) is None and read(CALLS) is None))

    client.select_command(select.key, "Chromium")
    state = await wait_for(engine.key, lambda state: state.state.startswith("switch refused"))
    results.append(("refused while the panel starts", state.state == "switch refused: panel is still starting" and read(SETTING) is None))

    write(BOOT_COMPLETE, "")
    write(MARKER, "failing\n")
    write(EXIT, "1\n")
    client.select_command(select.key, "Chromium")
    state = await wait_for(engine.key, lambda state: state.state.startswith("switch failed"))
    results.append(("a failed restart is reported", state.state == "switch failed: kiosk restart failed"))
    results.append(("the setting is stored", read(SETTING) == "chromium\n"))
    results.append(("the kiosk was restarted", read(CALLS) == "restart\n"))
    results.append(("the WebKit marker is removed", not os.path.exists(MARKER)))
    state = await wait_for(select.key, lambda state: state.state == "WebKit")
    results.append(("the select shows WebKit while Chromium can be chosen again", state.state == "WebKit" and read(SETTING) == "chromium\n"))

    client.select_command(select.key, "Chromium")
    state = await wait_for(engine.key, lambda state: state.state.startswith("switch refused"))
    results.append(("a retry after a failed restart is rate limited, not ignored", state.state.startswith("switch refused: wait ") and read(CALLS) == "restart\n"))

    await client.disconnect()
    failed = [name for name, passed in results if not passed]
    for name, passed in results:
        print(("PASS " if passed else "FAIL ") + name)
    sys.exit(1 if failed else 0)


asyncio.run(main())
