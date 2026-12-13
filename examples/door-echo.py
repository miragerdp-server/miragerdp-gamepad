#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Javier Sastre
# SPDX-License-Identifier: GPL-2.0-or-later
"""Use gnome-remote-desktop's channel door: open a channel, echo messages.

A complete client of the door, the way a program in the session uses it:
list the RDP connections, open a dynamic virtual channel by name on each,
send framed messages and read them back. The RDP client must accept the
channel and send every message back (an echo); the door itself carries any
messages, so a real program replaces the echo test with its own protocol.

Run it in the session (the user's, or a remote login screen's), as its
user. The channel must be allowed by a file in
/etc/gnome-remote-desktop/channels.d/, for instance:

    [Example::Echo]
    LoginScreen=false

With --watch it keeps running: it waits on the open channel until either
side closes it, and tests every new connection (a takeover, a
reconnection), so that the channel's closing and reopening can be seen.

    door-echo.py --channel NAME [--sizes 1,16,4096,65536] [--watch]

Exit status: 0 if every message came back, 1 otherwise.
"""

import argparse
import os
import select
import socket
import struct
import sys
import time

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

DAEMON_NAMES = (
    "org.gnome.RemoteDesktop.Handover",
    "org.gnome.RemoteDesktop.Headless",
    "org.gnome.RemoteDesktop.User",
)
CONNECTIONS_PATH = "/org/gnome/RemoteDesktop/Rdp/Connections"
INTERFACE = "org.gnome.RemoteDesktop.Rdp.Channels"
HEADER = struct.Struct("!I")
RECEIVE_TIMEOUT_S = 10


def log(message):
    print(time.strftime("%H:%M:%S"), message, flush=True)


def connections(bus):
    """The door's connection objects: (bus name, object path) pairs."""
    found = []
    names = bus.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "ListNames", None, GLib.VariantType("(as)"),
        Gio.DBusCallFlags.NONE, -1, None).unpack()[0]
    for name in DAEMON_NAMES:
        if name not in names:
            continue
        try:
            objects = bus.call_sync(
                name, CONNECTIONS_PATH, "org.freedesktop.DBus.ObjectManager",
                "GetManagedObjects", None, GLib.VariantType("(a{oa{sa{sv}}})"),
                Gio.DBusCallFlags.NONE, -1, None).unpack()[0]
        except GLib.Error:
            continue
        found.extend((name, path) for path, interfaces in objects.items()
                     if INTERFACE in interfaces)
    return sorted(found)


def open_channel(bus, name, path, channel):
    result, fd_list = bus.call_with_unix_fd_list_sync(
        name, path, INTERFACE, "OpenChannel", GLib.Variant("(s)", (channel,)),
        GLib.VariantType("(h)"), Gio.DBusCallFlags.NONE, 20000, None, None)
    fd = fd_list.steal_fds()[result.unpack()[0]]
    return socket.socket(fileno=fd)


def receive_exactly(sock, size):
    data = bytearray()
    deadline = time.monotonic() + RECEIVE_TIMEOUT_S
    while len(data) < size:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"{len(data)} of {size} bytes in {RECEIVE_TIMEOUT_S} s")
        sock.settimeout(remaining)
        chunk = sock.recv(size - len(data))
        if not chunk:
            raise ConnectionError("the door closed the socket")
        data += chunk
    return bytes(data)


def payload(index, size):
    """Recognisable bytes: the message's index, then a counting pattern."""
    pattern = bytes((index + i) & 0xFF for i in range(min(size, 256)))
    return (pattern * (size // 256 + 1))[:size]


def echo_test(sock, sizes):
    ok = True
    for index, size in enumerate(sizes):
        message = payload(index, size)
        start = time.monotonic()
        sock.sendall(HEADER.pack(size) + message)
        if size == 0:
            # The door carries no empty message: nothing comes back.
            log(f"  {size:>8} bytes: sent (empty messages are not carried)")
            continue
        (echoed_size,) = HEADER.unpack(receive_exactly(sock, HEADER.size))
        echoed = receive_exactly(sock, echoed_size)
        elapsed_ms = (time.monotonic() - start) * 1000
        if echoed == message:
            log(f"  {size:>8} bytes: back whole in {elapsed_ms:.1f} ms")
        else:
            log(f"  {size:>8} bytes: MISMATCH, {echoed_size} bytes came back")
            ok = False
    return ok


def wait_for_close(sock, bus, known):
    """Waits until either side closes the channel or a new connection comes."""
    while True:
        readable, _, _ = select.select([sock], [], [], 1.0)
        if readable:
            try:
                data = sock.recv(65536)
            except OSError as error:
                log(f"  channel closed: {error}")
                return
            if not data:
                log("  channel closed by the door (the client or the connection)")
                return
            log(f"  {len(data)} unexpected bytes from the client")
        if set(connections(bus)) - known:
            log("  a new connection appeared")
            return


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--channel", required=True,
                        help="the channel's name, such as Example::Echo")
    parser.add_argument("--sizes", default="1,16,4096,65536",
                        help="comma-separated message sizes, in bytes")
    parser.add_argument("--watch", action="store_true",
                        help="keep the channel open and test new connections")
    args = parser.parse_args()
    sizes = [int(size) for size in args.sizes.split(",")]

    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    tested = set()
    all_ok = True
    while True:
        try:
            current = connections(bus)
        except GLib.Error as error:
            # A login screen's bus goes away with its session.
            log(f"session bus gone: {error.message}")
            return 0 if all_ok else 1
        new = [connection for connection in current if connection not in tested]
        if not new and not args.watch:
            if not tested:
                log("no connection offers the channel door")
                return 1
            return 0 if all_ok else 1
        for name, path in new:
            tested.add((name, path))
            log(f"{name} {path}: opening {args.channel}")
            try:
                sock = open_channel(bus, name, path, args.channel)
            except GLib.Error as error:
                remote_error = Gio.DBusError.get_remote_error(error)
                # PyGObject's copy of the error keeps the remote error's prefix.
                message = error.message.removeprefix(f"GDBus.Error:{remote_error}: ")
                log(f"  refused: {remote_error}: {message}")
                all_ok = False
                continue
            with sock:
                try:
                    all_ok = echo_test(sock, sizes) and all_ok
                except (TimeoutError, ConnectionError, OSError) as error:
                    log(f"  failed: {error}")
                    all_ok = False
                    continue
                if args.watch:
                    wait_for_close(sock, bus, set(current))
        if args.watch:
            time.sleep(1)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
