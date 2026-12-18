#!/usr/bin/env python3
"""A fake Bluetooth LE bike sensor, for testing Ferrovelo without one.

Turns a Linux machine's Bluetooth adapter (through BlueZ) into a device that
advertises the Heart Rate and Cycling Power services and notifies a
measurement of each every second: heart rate drifting around 135 bpm, power
around 220 W with crank revolutions at about 90 rpm.

    python3 tools/fake-sensor.py [--name NAME] [--no-hr] [--no-power]

Needs python3-dbus and python3-gobject; stop it with Ctrl-C.
"""

import argparse
import math
import struct
import time

import dbus
import dbus.exceptions
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

BLUEZ = "org.bluez"
OM = "org.freedesktop.DBus.ObjectManager"
PROPS = "org.freedesktop.DBus.Properties"
GATT_SERVICE = "org.bluez.GattService1"
GATT_CHRC = "org.bluez.GattCharacteristic1"
ADVERT = "org.bluez.LEAdvertisement1"


def uuid16(u):
    return f"0000{u:04x}-0000-1000-8000-00805f9b34fb"


class Application(dbus.service.Object):
    def __init__(self, bus):
        self.path = "/ferrovelo"
        self.services = []
        super().__init__(bus, self.path)

    @dbus.service.method(OM, out_signature="a{oa{sa{sv}}}")
    def GetManagedObjects(self):
        objects = {}
        for s in self.services:
            objects[s.path] = s.properties()
            for c in s.characteristics:
                objects[c.path] = c.properties()
        return objects


class Service(dbus.service.Object):
    def __init__(self, bus, app, index, uuid):
        self.path = f"{app.path}/service{index}"
        self.uuid = uuid
        self.characteristics = []
        super().__init__(bus, self.path)

    def properties(self):
        paths = [dbus.ObjectPath(c.path) for c in self.characteristics]
        return {
            GATT_SERVICE: {
                "UUID": uuid16(self.uuid),
                "Primary": True,
                "Characteristics": dbus.Array(paths, signature="o"),
            }
        }


class Characteristic(dbus.service.Object):
    def __init__(self, bus, service, index, uuid, flags, value=b""):
        self.path = f"{service.path}/char{index}"
        self.service = service
        self.uuid = uuid
        self.flags = flags
        self.value = value
        self.notifying = False
        super().__init__(bus, self.path)
        service.characteristics.append(self)

    def properties(self):
        return {
            GATT_CHRC: {
                "Service": dbus.ObjectPath(self.service.path),
                "UUID": uuid16(self.uuid),
                "Flags": self.flags,
            }
        }

    @dbus.service.method(PROPS, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return self.properties()[GATT_CHRC]

    @dbus.service.method(GATT_CHRC, in_signature="a{sv}", out_signature="ay")
    def ReadValue(self, options):
        return dbus.Array(self.value, signature="y")

    @dbus.service.method(GATT_CHRC)
    def StartNotify(self):
        self.notifying = True
        print(f"{self.uuid:04x}: notifications on")

    @dbus.service.method(GATT_CHRC)
    def StopNotify(self):
        self.notifying = False
        print(f"{self.uuid:04x}: notifications off")

    @dbus.service.signal(PROPS, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, invalidated):
        pass

    def notify(self, value):
        self.value = value
        if self.notifying:
            self.PropertiesChanged(GATT_CHRC, {"Value": dbus.Array(value, signature="y")}, [])


class Advertisement(dbus.service.Object):
    def __init__(self, bus, name, uuids):
        self.path = "/ferrovelo/advert0"
        self.name = name
        self.uuids = uuids
        super().__init__(bus, self.path)

    @dbus.service.method(PROPS, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return {
            "Type": "peripheral",
            "ServiceUUIDs": dbus.Array([uuid16(u) for u in self.uuids], signature="s"),
            "LocalName": dbus.String(self.name),
        }

    @dbus.service.method(ADVERT)
    def Release(self):
        pass


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--name", default="FV Test")
    parser.add_argument("--no-hr", action="store_true")
    parser.add_argument("--no-power", action="store_true")
    args = parser.parse_args()

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SystemBus()
    adapter_path = next(
        path
        for path, ifaces in bus.get_object(BLUEZ, "/").GetManagedObjects(dbus_interface=OM).items()
        if "org.bluez.GattManager1" in ifaces
    )
    adapter = bus.get_object(BLUEZ, adapter_path)

    app = Application(bus)
    uuids = []
    hr = power = None
    if not args.no_hr:
        service = Service(bus, app, len(app.services), 0x180D)
        hr = Characteristic(bus, service, 0, 0x2A37, ["notify"])
        Characteristic(bus, service, 1, 0x2A38, ["read"], b"\x01")  # chest
        app.services.append(service)
        uuids.append(0x180D)
    if not args.no_power:
        service = Service(bus, app, len(app.services), 0x1818)
        power = Characteristic(bus, service, 0, 0x2A63, ["notify"])
        # Features: crank revolution data supported.
        Characteristic(bus, service, 1, 0x2A65, ["read"], struct.pack("<I", 1 << 3))
        Characteristic(bus, service, 2, 0x2A5D, ["read"], b"\x05")  # left crank
        app.services.append(service)
        uuids.append(0x1818)

    loop = GLib.MainLoop()
    gatt = dbus.Interface(adapter, "org.bluez.GattManager1")
    gatt.RegisterApplication(
        app.path, {}, reply_handler=lambda: print("GATT registered"),
        error_handler=lambda e: (print(f"GATT: {e}"), loop.quit()),
    )
    advert = Advertisement(bus, args.name, uuids)
    adverts = dbus.Interface(adapter, "org.bluez.LEAdvertisingManager1")
    adverts.RegisterAdvertisement(
        advert.path, {}, reply_handler=lambda: print(f"advertising as {args.name!r}"),
        error_handler=lambda e: (print(f"advert: {e}"), loop.quit()),
    )

    start = time.monotonic()
    crank = {"revs": 0, "time": 0.0}

    def tick():
        t = time.monotonic() - start
        if hr:
            bpm = int(135 + 10 * math.sin(t / 20))
            hr.notify(bytes([0x00, bpm]))
        if power:
            watts = int(220 + 30 * math.sin(t / 7))
            rpm = 90 + 5 * math.sin(t / 11)
            # Whole revolutions so far, and when the last one happened.
            while crank["time"] + 60 / rpm <= t:
                crank["time"] += 60 / rpm
                crank["revs"] += 1
            event = int(crank["time"] * 1024) & 0xFFFF
            # Flags: crank revolution data present.
            power.notify(struct.pack("<HhHH", 1 << 5, watts, crank["revs"] & 0xFFFF, event))
        return True

    GLib.timeout_add(1000, tick)
    try:
        loop.run()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
