#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Javier Sastre
# SPDX-License-Identifier: GPL-2.0-or-later
"""A scripted game controller: the helper fed by a program, with no RDP at all.

It plays both the relay and the client: it makes a socket pair, hands one end to the helper
(as the relay hands over a channel from the door), and speaks the protocol (doc/protocol.md) on the
other: hello, one or more controllers' arrival, then a script of buttons, sticks, triggers,
motion and touch, printing every message the helper sends back (Attached, LightBar, Rumble).

    scripted-controller.py [--socket PATH] [--controllers N] [--wait S] [--hold S]
    scripted-controller.py --fake-door [...]

--fake-door: instead of handing the channel to the helper itself, play gnome-remote-desktop's
channel door on the session bus (owning org.gnome.RemoteDesktop.Headless, one connection at
/org/gnome/RemoteDesktop/Rdp/Connections/1), so the relay opens the channel and hands it over: a test of the relay without RDP.

--wait: seconds between Attached and the script (time to start evtest); --hold: seconds to stay
connected after it (time to try rumble from a game).

A starting point for any program that feeds the helper: a keyboard or a touch screen turned
into a gamepad, a bridge from another remote desktop protocol.
"""

import argparse
import warnings
import math
import socket
import struct
import sys
import time

warnings.filterwarnings("ignore", category=DeprecationWarning)  # GDBus register_object

HELLO, ARRIVAL, REMOVAL, STATE, MOTION, TOUCH, BATTERY = 0x01, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15
CAPS_ALL = 0x7F  # rumble, light bar, touchpad, gyro, accel, battery, analogue triggers
SOUTH, EAST, DPAD_UP, GUIDE = 1 << 0, 1 << 1, 1 << 11, 1 << 5


class Channel:
    def __init__(self, sock):
        self.sock = sock
        self.buffer = b""

    def send(self, message):
        self.sock.sendall(struct.pack(">I", len(message)) + message)

    def poll(self, timeout=0.0):
        """Prints and returns the helper's messages received within `timeout`."""
        self.sock.settimeout(timeout if timeout > 0 else 0.0001)
        try:
            data = self.sock.recv(65536)
            if not data:
                print("helper closed the channel")
                sys.exit(1)
            self.buffer += data
        except (socket.timeout, BlockingIOError):
            pass
        messages = []
        while len(self.buffer) >= 4:
            (length,) = struct.unpack(">I", self.buffer[:4])
            if len(self.buffer) < 4 + length:
                break
            message, self.buffer = self.buffer[4 : 4 + length], self.buffer[4 + length :]
            describe(message)
            messages.append(message)
        return messages


def describe(m):
    kind = m[0]
    if kind == 0x81:
        name = m[5 : 5 + m[4]].decode(errors="replace")
        print(f"<- ServerHello v{m[1]}.{m[2]}, {m[3]} controllers, {name!r}")
    elif kind == 0x90:
        (feedback,) = struct.unpack("<I", m[4:8])
        name = m[9 : 9 + m[8]].decode(errors="replace")
        print(f"<- Attached id {m[1]}: player {m[2]}, model {m[3]}, feedback {feedback:#x}, {name!r}")
    elif kind == 0x91:
        print(f"<- Refused id {m[1]}: reason {m[2]}, {m[4 : 4 + m[3]].decode(errors='replace')!r}")
    elif kind == 0x92:
        low, high = struct.unpack("<HH", m[2:6])
        print(f"<- Rumble id {m[1]}: low {low}, high {high}")
    elif kind == 0x93:
        print(f"<- LightBar id {m[1]}: #{m[2]:02x}{m[3]:02x}{m[4]:02x}")
    else:
        print(f"<- type {kind:#x}, {len(m)} bytes")


def state(cid, t, buttons=0, lx=0, ly=0, rx=0, ry=0, lt=0, rt=0):
    return struct.pack("<BBIIhhhhHH", STATE, cid, t, buttons, lx, ly, rx, ry, lt, rt)


def motion(cid, t, gyro, accel):
    return struct.pack("<BBI6f", MOTION, cid, t, *gyro, *accel)


def touch(cid, t, fingers):
    body = b"".join(struct.pack("<BHH", f, x, y) for f, x, y in fingers)
    return struct.pack("<BBIB", TOUCH, cid, t, len(fingers)) + body


DOOR_XML = """
<node>
  <interface name="org.freedesktop.DBus.ObjectManager">
    <method name="GetManagedObjects"><arg type="a{oa{sa{sv}}}" direction="out"/></method>
    <signal name="InterfacesAdded"><arg type="o"/><arg type="a{sa{sv}}"/></signal>
  </interface>
  <interface name="org.gnome.RemoteDesktop.Rdp.Channels">
    <method name="OpenChannel">
      <arg type="s" name="name" direction="in"/><arg type="h" name="fd" direction="out"/>
    </method>
  </interface>
</node>
"""


def fake_door_channel():
    """Plays the door until a caller opens MirageRDP::Gamepad; returns our end of it."""
    import threading

    from gi.repository import Gio, GLib

    path = "/org/gnome/RemoteDesktop/Rdp/Connections"
    connection_path = path + "/1"
    interface = "org.gnome.RemoteDesktop.Rdp.Channels"
    node = Gio.DBusNodeInfo.new_for_xml(DOOR_XML)
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    loop = GLib.MainLoop()
    result = {}

    def on_call(conn, sender, obj, iface, method, params, invocation):
        if method == "GetManagedObjects":
            invocation.return_value(GLib.Variant("(a{oa{sa{sv}}})", ({connection_path: {interface: {}}},)))
        elif method == "OpenChannel":
            (name,) = params.unpack()
            if name != "MirageRDP::Gamepad" or "sock" in result:
                invocation.return_dbus_error("org.gnome.RemoteDesktop.Error.ChannelBusy", name)
                return
            ours, theirs = socket.socketpair()
            fds = Gio.UnixFDList.new_from_array([theirs.detach()])
            invocation.return_value_with_unix_fd_list(GLib.Variant("(h)", (0,)), fds)
            print(f"fake door: {sender} opened {name}")
            result["sock"] = ours
            loop.quit()

    bus.register_object(path, node.interfaces[0], on_call)
    bus.register_object(connection_path, node.interfaces[1], on_call)

    def on_name(conn, name):
        print(f"fake door: owning {name}, announcing {connection_path}")
        conn.emit_signal(None, path, "org.freedesktop.DBus.ObjectManager", "InterfacesAdded",
                         GLib.Variant("(oa{sa{sv}})", (connection_path, {interface: {}})))

    def on_lost(conn, name):
        print(f"fake door: {name} is taken")
        loop.quit()

    Gio.bus_own_name_on_connection(bus, "org.gnome.RemoteDesktop.Headless",
                                   Gio.BusNameOwnerFlags.NONE, on_name, on_lost)
    GLib.timeout_add_seconds(30, loop.quit)
    loop.run()
    if "sock" not in result:
        print("fake door: nobody opened the channel")
        sys.exit(1)
    # Keep serving D-Bus (the name stays owned) while the script runs.
    threading.Thread(target=GLib.MainLoop().run, daemon=True).start()
    return result["sock"]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--socket", default="/run/miragerdp/gamepad.sock")
    parser.add_argument("--controllers", type=int, default=1)
    parser.add_argument("--wait", type=float, default=0.0)
    parser.add_argument("--hold", type=float, default=0.0)
    parser.add_argument("--fake-door", action="store_true")
    args = parser.parse_args()

    if args.fake_door:
        ours = fake_door_channel()
    else:
        helper = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        helper.connect(args.socket)
        ours, theirs = socket.socketpair()
        socket.send_fds(helper, [b"\x01"], [theirs.fileno()])
        theirs.close()
        helper.close()
    channel = Channel(ours)
    channel.poll(2.0)
    channel.send(struct.pack("<BBBB", HELLO, 1, 0, 7) + b"scripts")
    ids = list(range(args.controllers))
    for cid in ids:
        name = b"Scripted Controller"
        channel.send(struct.pack("<BBHHIB", ARRIVAL, cid, 0x054C, 0x09CC, CAPS_ALL, len(name)) + name)
        channel.poll(1.0)
        channel.send(struct.pack("<BBBB", BATTERY, cid, 1, 60))
    end = time.monotonic() + args.wait
    while time.monotonic() < end:
        channel.poll(0.1)

    t0 = time.monotonic()

    def now():
        return int((time.monotonic() - t0) * 1e6) & 0xFFFFFFFF

    script = [
        ("cross", dict(buttons=SOUTH)),
        ("release", dict()),
        ("circle + d-pad up", dict(buttons=EAST | DPAD_UP)),
        ("PS", dict(buttons=GUIDE)),
        ("left stick right, down", dict(lx=32767, ly=32767)),
        ("right stick left, up", dict(rx=-32768, ry=-32768)),
        ("left trigger half, right full", dict(lt=32768, rt=65535)),
        ("release", dict()),
    ]
    for label, fields in script:
        for cid in ids:
            print(f"-> {label} (id {cid})")
            channel.send(state(cid, now(), **fields))
        channel.poll(0.3)
    print("-> motion: 90 °/s about x, gravity on y")
    for cid in ids:
        channel.send(motion(cid, now(), (math.radians(90), 0, 0), (0, 9.80665, 0)))
    channel.poll(0.3)
    print("-> touch: one finger in the middle, then lifted")
    for cid in ids:
        channel.send(touch(cid, now(), [(1, 32768, 32768)]))
    channel.poll(0.3)
    for cid in ids:
        channel.send(touch(cid, now(), []))
    channel.poll(0.3)
    end = time.monotonic() + args.hold
    while time.monotonic() < end:
        channel.poll(0.1)
    print("done; closing the channel")


if __name__ == "__main__":
    main()
