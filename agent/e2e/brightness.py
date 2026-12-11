import asyncio
import base64
import json
import os
import sys
import time

from aioesphomeapi import APIClient

BACKLIGHT = "/sys/class/backlight/backlight"
SENSOR = "/sys/bus/iio/devices/iio:device0"
MAX_BRIGHTNESS = 1666
LIT_ROOM = 173
ZERO = base64.b64encode(bytes(32)).decode()
EFFECTS = ["Auto", "Auto (adjusted)", "Manual"]
results = []


def write(path, value):
    with open(path, "w") as file:
        file.write(f"{value}\n")


def prepare():
    os.makedirs(BACKLIGHT)
    for name, value in {"brightness": 833, "max_brightness": MAX_BRIGHTNESS, "bl_power": 0, "scale": "linear"}.items():
        write(f"{BACKLIGHT}/{name}", value)
    os.makedirs(SENSOR)
    sensor = {"name": "stk3310", "in_illuminance_raw": LIT_ROOM, "in_illuminance_scale": 0.1, "in_illuminance_integration_time": 0.18944}
    for name, value in sensor.items():
        write(f"{SENSOR}/{name}", value)


class Broker:
    def __init__(self):
        self.published = {}
        self.subscribed = set()
        self.agent = None

    async def serve(self, reader, writer):
        self.agent = writer
        try:
            while True:
                kind = (await reader.readexactly(1))[0]
                length = shift = 0
                while True:
                    byte = (await reader.readexactly(1))[0]
                    length |= (byte & 0x7F) << shift
                    shift += 7
                    if byte < 0x80:
                        break
                self.handle(kind, await reader.readexactly(length), writer)
                await writer.drain()
        except (asyncio.IncompleteReadError, ConnectionError):
            pass

    def handle(self, kind, body, writer):
        if kind >> 4 == 1:
            writer.write(b"\x20\x02\x00\x00")
        elif kind >> 4 == 3:
            end = 2 + int.from_bytes(body[:2], "big")
            topic = body[2:end].decode()
            if kind & 0x06:
                writer.write(b"\x40\x02" + body[end : end + 2])
                end += 2
            self.published[topic] = body[end:].decode()
        elif kind >> 4 == 8:
            length = int.from_bytes(body[2:4], "big")
            self.subscribed.add(body[4 : 4 + length].decode())
            writer.write(b"\x90\x03" + body[:2] + b"\x00")
        elif kind >> 4 == 12:
            writer.write(b"\xd0\x00")

    def send(self, topic, payload):
        name = topic.encode()
        body = len(name).to_bytes(2, "big") + name + json.dumps(payload).encode()
        assert len(body) < 128
        self.agent.write(bytes([0x30, len(body)]) + body)

    def topic(self, ending):
        return next((topic for topic in self.published if topic.endswith(ending)), None)

    def state(self):
        topic = self.topic("/backlight/state")
        return json.loads(self.published[topic]) if topic else {}


class Panel:
    def __init__(self, api, broker, entities):
        self.api = api
        self.broker = broker
        self.keys = {entity.object_id: entity.key for entity in entities}
        self.effects = next(entity.effects for entity in entities if entity.object_id == "display")
        self.states = {}
        api.subscribe_states(lambda state: self.states.__setitem__(state.key, state))

    def light(self, **command):
        self.api.light_command(self.keys["display"], **command)

    def number(self, name, value):
        self.api.number_command(self.keys[name], value)

    def auto(self, on):
        self.api.switch_command(self.keys["auto_brightness"], on)

    def mqtt(self, **command):
        self.broker.send(self.broker.topic("/backlight/state").replace("/state", "/set"), command)

    def reads(self):
        light = self.states.get(self.keys["display"])
        number = self.states.get(self.keys["display_brightness"])
        switch = self.states.get(self.keys["auto_brightness"])
        if not (light and number and switch):
            return None
        return (round(number.state), light.effect, switch.state, light.state)

    async def until(self, name, condition, timeout=10.0):
        deadline = time.monotonic() + timeout
        while not condition() and time.monotonic() < deadline:
            await asyncio.sleep(0.1)
        ok = bool(condition())
        results.append(ok)
        print(("PASS " if ok else "FAIL ") + name + ("" if ok else f": {self.reads()} {self.broker.state()}"), flush=True)

    async def shows(self, name, percent, effect, auto, on=True, timeout=10.0):
        await self.until(name, lambda: self.reads() == (percent, effect, auto, on), timeout)

    async def mqtt_shows(self, name, brightness, effect, on="ON"):
        expected = {"state": on, "brightness": brightness, "effect": effect}
        await self.until(name, lambda: self.broker.state() == expected)


async def provision():
    api = APIClient("127.0.0.1", 6053, None, noise_psk=ZERO)
    await api.connect(login=True)
    key = base64.b64encode(os.urandom(32))
    await api.noise_encryption_set_key(key)
    try:
        await api.disconnect()
    except Exception:
        pass
    return key.decode()


async def over_esphome(panel):
    await panel.until(f"the light lists its effects {panel.effects}", lambda: list(panel.effects) == EFFECTS)
    await panel.shows("starts with a fixed brightness", 50, "Manual", False)
    panel.light(effect="Auto")
    await panel.shows("effect Auto follows the light sensor", 37, "Auto", True)
    panel.number("display_brightness", 60)
    await panel.shows("Display brightness adjusts Auto", 60, "Auto (adjusted)", True)
    panel.light(state=True, brightness=0.8)
    await panel.shows("the light's brightness adjusts Auto", 80, "Auto (adjusted)", True)
    panel.light(state=True, effect="Manual", brightness=0.3)
    await panel.shows("effect Manual with a brightness sets a fixed one", 30, "Manual", False)
    await asyncio.sleep(1.5)
    await panel.shows("a fixed brightness does not follow the sensor", 30, "Manual", False)
    panel.auto(True)
    await panel.shows("the switch turns plain Auto on", 37, "Auto", True)
    panel.number("display_brightness", 70)
    await panel.shows("an adjustment before a scene", 70, "Auto (adjusted)", True)
    panel.light(state=True, effect="Auto (adjusted)", brightness=0.2)
    await panel.shows("a scene saved while adjusted gives plain Auto", 37, "Auto", True)
    panel.number("display_brightness", 70)
    await panel.shows("an adjustment before the light is turned off", 70, "Auto (adjusted)", True)
    panel.light(state=False)
    await panel.shows("the light turned off clears the adjustment", 37, "Auto", True, on=False)
    panel.light(state=True, brightness=0.5)
    await panel.shows("the light turned on with a brightness adjusts Auto", 50, "Auto (adjusted)", True)
    panel.auto(True)
    await panel.shows("Auto turned on while on clears the adjustment", 37, "Auto", True)
    panel.number("auto_brightness_maximum", 30)
    await panel.shows("a lower maximum moves plain Auto", 15, "Auto", True)
    panel.number("display_brightness", 90)
    await panel.shows("a brightness past the maximum comes back as the maximum", 30, "Auto (adjusted)", True)
    panel.number("display_brightness", 15)
    await panel.shows("the percent of plain Auto ends the adjustment", 15, "Auto", True)
    panel.number("auto_brightness_maximum", 100)
    await panel.shows("the old maximum is back", 37, "Auto", True)
    panel.number("auto_brightness_minimum", 50)
    await panel.until("a higher minimum moves plain Auto", lambda: panel.reads()[0] > 50 and panel.reads()[1] == "Auto")
    panel.number("display_brightness", 10)
    await panel.shows("a brightness below the minimum comes back as the minimum", 50, "Auto (adjusted)", True)
    panel.number("auto_brightness_minimum", 5)
    panel.auto(True)
    await panel.shows("the old minimum is back", 37, "Auto", True)
    panel.number("auto_brightness_maximum", 30)
    panel.number("display_brightness", 20)
    await asyncio.sleep(2)
    await panel.shows("a brightness right after a new maximum stays", 20, "Auto (adjusted)", True)
    panel.number("auto_brightness_maximum", 100)
    panel.auto(True)
    await panel.shows("plain Auto between the limits", 37, "Auto", True)
    panel.number("display_brightness", 60)
    await panel.shows("an adjustment before Auto is turned off", 60, "Auto (adjusted)", True)
    panel.auto(False)
    await panel.shows("Auto turned off keeps the brightness", 60, "Manual", False)
    panel.auto(True)
    await panel.shows("Auto turned on again starts plain", 37, "Auto", True)
    panel.light(effect="Manual", brightness=0.6)
    await panel.shows("a fixed brightness before Auto is turned on", 60, "Manual", False)
    panel.auto(True)
    panel.number("display_brightness", 60)
    await asyncio.sleep(2)
    await panel.shows("the brightness shown, requested right after Auto on, stays", 60, "Auto (adjusted)", True)
    panel.auto(True)
    await panel.shows("plain Auto before MQTT", 37, "Auto", True)


async def over_mqtt(panel):
    await panel.until("the agent reaches the broker", lambda: panel.broker.topic("/backlight/state") and len(panel.broker.subscribed) == 3, 20)
    discovery = json.loads(panel.broker.published[panel.broker.topic("/backlight/config")])
    await panel.until("MQTT discovery lists the effects", lambda: discovery.get("effect") is True and discovery.get("effect_list") == EFFECTS)
    with open(f"{BACKLIGHT}/brightness") as file:
        plain = int(file.read())
    await panel.mqtt_shows("the MQTT light reads plain Auto", plain, "Auto")
    panel.mqtt(state="ON", brightness=1000)
    await panel.mqtt_shows("an MQTT brightness adjusts Auto", 1000, "Auto (adjusted)")
    await panel.shows("Home Assistant over ESPHome sees it", 60, "Auto (adjusted)", True)
    panel.mqtt(state="ON", effect="Manual", brightness=500)
    await panel.mqtt_shows("MQTT effect Manual with a brightness sets a fixed one", 500, "Manual")
    panel.mqtt(state="ON", effect="Auto", brightness=1500)
    await panel.mqtt_shows("MQTT effect Auto ignores a brightness", plain, "Auto")
    panel.number("auto_brightness_maximum", 60)
    panel.mqtt(brightness=1500)
    await panel.mqtt_shows("an MQTT brightness past the maximum comes back as the maximum", 1000, "Auto (adjusted)")
    panel.number("auto_brightness_maximum", 100)
    panel.mqtt(state="ON", effect="Auto")
    await panel.mqtt_shows("plain Auto with the old maximum", plain, "Auto")
    panel.mqtt(brightness=1000)
    await panel.mqtt_shows("an MQTT adjustment before OFF", 1000, "Auto (adjusted)")
    panel.mqtt(state="OFF")
    await panel.mqtt_shows("MQTT OFF clears the adjustment", plain, "Auto", on="OFF")
    panel.mqtt(state="ON")
    await panel.mqtt_shows("MQTT ON lights plain Auto", plain, "Auto")


async def in_a_dark_room(panel):
    panel.number("display_brightness", 80)
    await panel.until("an adjustment before the dark", lambda: panel.reads()[:2] == (80, "Auto (adjusted)"))
    write(f"{SENSOR}/in_illuminance_raw", 0)
    await asyncio.sleep(45)
    await panel.until("the adjustment lasts for the first minute of darkness", lambda: panel.reads()[1] == "Auto (adjusted)")
    await panel.until("the dark room clears the adjustment", lambda: panel.reads()[0] <= 7 and panel.reads()[1] == "Auto", 40)
    panel.number("display_brightness", 20)
    await panel.until("an adjustment made in the dark", lambda: panel.reads()[:2] == (20, "Auto (adjusted)"))
    await asyncio.sleep(3)
    await panel.until("stays in the dark", lambda: panel.reads()[:2] == (20, "Auto (adjusted)"))


async def run():
    broker = Broker()
    server = await asyncio.start_server(broker.serve, "127.0.0.1", 1883)
    key = await provision()
    await asyncio.sleep(1)
    api = APIClient("127.0.0.1", 6053, None, noise_psk=key)
    await api.connect(login=True)
    entities, _ = await api.list_entities_services()
    panel = Panel(api, broker, entities)
    await over_esphome(panel)
    await over_mqtt(panel)
    await in_a_dark_room(panel)
    await api.disconnect()
    server.close()
    sys.exit(0 if all(results) else 1)


if sys.argv[1] == "prepare":
    prepare()
else:
    asyncio.run(run())
