import hashlib
import json
import os
import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

INSTALLER = "de.pengutronix.rauc.Installer"
PROPERTIES = "org.freedesktop.DBus.Properties"
REFUSAL = "/run/wallview/update-refusal"
STATE = sys.argv[1]
STATUS = os.path.join(STATE, "status")
CALLS = os.path.join(STATE, "rauc.log")
OPERATION = os.path.join(STATE, "operation")


def record(entry):
    with open(CALLS, "a") as file:
        file.write(json.dumps(entry) + "\n")


def bundle_fields(path):
    with open(path, "rb") as file:
        content = file.read()
    fields = {}
    for line in content.decode(errors="replace").splitlines():
        key, _, value = line.partition("=")
        fields[key] = value
    return fields, hashlib.sha256(content).hexdigest()


def mark_target(version):
    with open(STATUS) as file:
        lines = file.read().splitlines()
    values = dict(line.split("=", 1) for line in lines if "=" in line)
    values.update({"primary": "B", "slot_b_status": "trial", "slot_b_reason": "none", "slot_b_version": version})
    with open(STATUS, "w") as file:
        file.write("".join(f"{key}={value}\n" for key, value in values.items()))


class Installer(dbus.service.Object):
    def __init__(self, bus):
        super().__init__(bus, "/")
        self.progress = (0, "", 1)
        self.last_error = ""
        self.operation = "idle"

    @dbus.service.method(INSTALLER, in_signature="sa{sv}", out_signature="a{sv}")
    def InspectBundle(self, path, options):
        fields, digest = bundle_fields(path)
        record({"call": "inspect", "path": str(path)})
        update = dbus.Dictionary({"compatible": dbus.String("wallview-nspanel-pro-86", variant_level=1), "version": dbus.String(fields.get("version", ""), variant_level=1)}, signature="sv")
        return dbus.Dictionary({"manifest-hash": dbus.String(digest, variant_level=1), "update": dbus.Dictionary(update, signature="sv", variant_level=2)}, signature="sv")

    @dbus.service.method(INSTALLER, in_signature="sa{sv}", out_signature="")
    def InstallBundle(self, path, options):
        fields, digest = bundle_fields(path)
        required = str(options.get("require-manifest-hash", ""))
        record({"call": "install", "path": str(path), "manifest_hash": required, "refusal_present": os.path.exists(REFUSAL)})
        self.last_error = ""
        self.progress = (0, "", 1)
        self.operation = "installing"
        steps = [10, 40, 70, 100]

        def step():
            if required != digest:
                return self.finish(1, "the manifest hash differs")
            if "refuse" in fields:
                with open(REFUSAL, "w") as file:
                    file.write(fields["refuse"] + "\n")
                return self.finish(1, "Installation error: Failed to run pre-install handler")
            if "fail" in fields:
                return self.finish(1, fields["fail"])
            if steps:
                self.progress = (steps.pop(0), "Installing", 1)
                return True
            mark_target(fields.get("version", ""))
            return self.finish(0, "")

        GLib.timeout_add(400, step)
        if "lost-reply" in fields:
            raise dbus.exceptions.DBusException("reply lost", name="org.freedesktop.DBus.Error.NoReply")

    def finish(self, code, error):
        self.last_error = error
        self.operation = "idle"
        self.Completed(code)
        return False

    @dbus.service.signal(INSTALLER, signature="i")
    def Completed(self, code):
        pass

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        if name == "Progress":
            return dbus.Struct((dbus.Int32(self.progress[0]), dbus.String(self.progress[1]), dbus.Int32(self.progress[2])), signature="isi")
        if name == "Operation":
            if os.path.exists(OPERATION):
                with open(OPERATION) as file:
                    operation = file.read().strip()
                if operation == "unavailable":
                    raise dbus.exceptions.DBusException("operation unavailable")
                return dbus.String(operation)
            return dbus.String(self.operation)
        if name == "LastError":
            return dbus.String(self.last_error)
        raise dbus.exceptions.DBusException(f"no property {name}", name="org.freedesktop.DBus.Error.UnknownProperty")


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
name = dbus.service.BusName("de.pengutronix.rauc", bus)
installer = Installer(bus)
GLib.MainLoop().run()
