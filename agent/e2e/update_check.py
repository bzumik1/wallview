import asyncio
import json
import os
import sys

from aioesphomeapi import APIClient, UpdateCommand

CHANNELS = sys.argv[1]
SETTINGS = "/data/wallview/update"
HOLD = "/data/wallview/update-hold"
SHA = "0123456789abcdef" * 4


def publish(channel, version, min_version=None, notes="Fixes."):
    body = {
        "format": 1,
        "channel": channel,
        "version": version,
        "min_version": min_version,
        "bundle": f"wallview-{version}.raucb",
        "size": 170000000,
        "sha256": SHA,
        "title": f"WallView OS {version}",
        "release_url": f"https://github.com/bzumik1/wallview/releases/tag/v{version}",
        "notes": notes,
        "published": "2026-12-04T10:00:00Z",
    }
    with open(os.path.join(CHANNELS, f"{channel}.json"), "w") as file:
        json.dump(body, file)


async def main():
    results = []
    states = {}
    received = {}
    changed = asyncio.Event()

    def on_state(state):
        states[state.key] = state
        received[state.key] = received.get(state.key, 0) + 1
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

    publish("stable", "2026.12.1")
    publish("beta", "2026.12.0b1")
    client = APIClient("127.0.0.1", 6053, None)
    await client.connect(login=True)
    info = await client.device_info()
    results.append(("project_version is the OS version", info.project_version == "2026.12.0"))
    entities, _ = await client.list_entities_services()
    by_name = {entity.name: entity for entity in entities}
    update = by_name.get("WallView OS")
    channel = by_name.get("Update channel")
    source = by_name.get("Update source URL")
    automatic = by_name.get("Check for updates automatically")
    button = by_name.get("Check for updates")
    results.append(("update entities listed", all(entity is not None for entity in (update, channel, source, automatic, button))))
    results.append(("update entity is firmware", update is not None and update.device_class == "firmware"))
    results.append(("Dev offered on a dev image", channel is not None and channel.options == ["Stable", "Beta", "Dev"]))
    client.subscribe_states(on_state)

    state = await wait_for(update.key, lambda state: True)
    for entity in (channel, source, automatic):
        await wait_for(entity.key, lambda state: True)
    results.append(("no check while automatic checks are off", state.current_version == "2026.12.0" and state.latest_version == "2026.12.0"))
    results.append(("settings reported", states[channel.key].state == "Stable" and states[automatic.key].state is False))
    results.append(("source reported", states[source.key].state == "http://127.0.0.1:8765/channels"))

    client.update_command(key=update.key, command=UpdateCommand.CHECK)
    state = await wait_for(update.key, lambda state: state.latest_version == "2026.12.1")
    results.append(("check offers the newer Stable version", state.latest_version == "2026.12.1"))
    results.append(("title, notes and release URL", state.title == "WallView OS 2026.12.1" and state.release_summary == "Fixes." and state.release_url.endswith("/v2026.12.1")))

    client.select_command(channel.key, "Beta")
    state = await wait_for(update.key, lambda state: state.latest_version == "2026.12.0" and state.release_summary == "")
    results.append(("channel change clears the result", state.latest_version == "2026.12.0" and state.release_summary == ""))
    results.append(("channel stored", "channel=beta" in open(SETTINGS).read()))
    client.update_command(key=update.key, command=UpdateCommand.CHECK)
    state = await wait_for(update.key, lambda state: "older" in state.release_summary)
    results.append(("older Beta is not offered", state.latest_version == "2026.12.0" and "older" in state.release_summary))

    publish("stable", "2026.12.2", min_version="2026.12.1")
    client.select_command(channel.key, "Stable")
    await wait_for(channel.key, lambda state: state.state == "Stable")
    client.update_command(key=update.key, command=UpdateCommand.CHECK)
    state = await wait_for(update.key, lambda state: "needs at least" in state.release_summary)
    results.append(("minimum version refuses", state.latest_version == "2026.12.0" and "needs at least 2026.12.1" in state.release_summary))

    publish("stable", "2026.12.1")
    with open(HOLD, "w") as file:
        file.write("version=2026.12.1\nreason=it failed its trial on this panel\n")
    client.update_command(key=update.key, command=UpdateCommand.CHECK)
    state = await wait_for(update.key, lambda state: "held" in state.release_summary)
    results.append(("a held version is not offered", state.latest_version == "2026.12.0" and "failed its trial" in state.release_summary))
    client.button_command(button.key)
    state = await wait_for(update.key, lambda state: state.latest_version == "2026.12.1")
    results.append(("the button releases the hold", state.latest_version == "2026.12.1" and not os.path.exists(HOLD)))

    os.remove(os.path.join(CHANNELS, "stable.json"))
    client.update_command(key=update.key, command=UpdateCommand.CHECK)
    await asyncio.sleep(3)
    results.append(("a failed check keeps the last result", states[update.key].latest_version == "2026.12.1"))

    sent = received[source.key]
    client.text_command(source.key, "http://homeassistant.local:8123")
    state = await wait_for(source.key, lambda state: received[source.key] > sent)
    results.append(("a .local source is refused and sent back", received[source.key] > sent and state.state == "http://127.0.0.1:8765/channels" and ".local" not in open(SETTINGS).read()))
    client.text_command(source.key, "http://192.0.2.10:8080/wallview/")
    state = await wait_for(source.key, lambda state: state.state == "http://192.0.2.10:8080/wallview")
    results.append(("a new source is stored", state.state == "http://192.0.2.10:8080/wallview" and "source=http://192.0.2.10:8080/wallview" in open(SETTINGS).read()))
    client.text_command(source.key, "")
    state = await wait_for(source.key, lambda state: state.state.startswith("https://github.com/"))
    results.append(("an empty source restores the default", state.state == "https://github.com/bzumik1/wallview/releases/download/channels"))

    client.switch_command(automatic.key, True)
    state = await wait_for(automatic.key, lambda state: state.state is True)
    results.append(("automatic checks stored", state.state is True and "automatic=1" in open(SETTINGS).read()))

    await client.disconnect()
    failed = [name for name, passed in results if not passed]
    for name, passed in results:
        print(("PASS " if passed else "FAIL ") + name)
    sys.exit(1 if failed else 0)


asyncio.run(main())
