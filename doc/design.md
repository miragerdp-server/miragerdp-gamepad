# How miragerdp-gamepad works, and whom it serves

The helper creates input devices on behalf of users, from messages that come, through a relay, from somewhere else, often the network. This document explains how it keeps each user's controllers to that user, and what it will and won't create. The messages are in [the protocol](protocol.md); how a relay reaches the helper is in [the handover](handover.md).

## The pieces

```
client (RDP or any program)
  └─ channel ─▶ relay (runs as the user, in their session)
                  └─ handover: the channel's socket ─▶ helper (system service, account miragerdp)
                                                         └─ /dev/uhid ─▶ kernel (hid-playstation)
                                                                           └─▶ games, SDL, Steam
```

- **The relay** runs as the user, as a systemd user unit. `miragerdp-gamepad-gnome`'s relay watches gnome-remote-desktop's RDP connections in the session, opens the `MirageRDP::Gamepad` channel on each through the server's channel door, and hands the channel's socket to the helper. It never reads the protocol, and holds nothing once the socket is handed over. It runs for regular users only (`login.defs`' `UID_MIN` to `UID_MAX`), so not for the display manager's accounts.
- **The helper** is the only program that reads the protocol, and the only one allowed to create devices.

## The helper's privileges

Creating a HID device through `/dev/uhid` is powerful: whoever can open it can create any device, a keyboard typing into any session included. So `/dev/uhid` is opened to one account, and that account runs one program:

- The helper runs as its own system account, `miragerdp` (created by systemd's sysusers), never as root. The udev rules give `/dev/uhid` to the `miragerdp` group only (and root).
- Its unit takes everything else away: no capabilities, no new privileges, `/dev/uhid` the only device, Unix sockets the only address family, no network, a read-only system, no home directories, a system-call filter (`@system-service`, without `@privileged` and `@resources`), no writable and executable memory.
- It listens on `/run/miragerdp/gamepad.sock`, which every user may reach: reaching it only ever creates controllers for the caller.

## Whose controllers

- **The user comes from the kernel.** The helper reads the caller's user from the handover's connection (`SO_PEERCRED`), never from a message. A program can therefore create controllers for its own user only.
- **Each device carries its owner.** Its `phys` is `miragerdp/<uid>/<slot>`. The udev rules match only devices under `/devices/virtual/misc/uhid/` whose HID parent has such a `phys`, and set every node they make (`event`, `js`, `hidraw`) to mode `0600`, owned by root, then by the user the helper names for that `phys` (`--udev-owner`, a strict parse: if it fails, the node stays root's).
- **No seat, so no one else.** On a desktop, udev's `uaccess` tag and logind give a device on a seat to that seat's active user. Our devices must go to no seat: a remote user's controller must not be readable by whoever sits at the physical screen. The rules remove the `seat` and `uaccess` tags, and also set `ID_SEAT=seat-miragerdp`, a seat that never exists: udev keeps every tag a device has ever had, and a later event (a package running `udevadm trigger`, for instance) would otherwise match the old `uaccess` tag and grant the physical seat's user. A seat that doesn't exist has no active user to grant.
- **Not a pointer.** `LIBINPUT_IGNORE_DEVICE` keeps the desktop from taking the DualShock 4's touchpad as a mouse.

## What it creates

- **One fixed model:** a USB DualShock 4, second version (`054c:09cc`), which Linux's `hid-playstation` driver binds. Its report descriptor is the helper's own, fixed.
- **Reports from fields, never from bytes received.** Every input report the kernel sees is built by the helper from parsed, range-checked fields (buttons, sticks, triggers, touch, motion, battery). No byte from a message is passed through. The feature reports the driver asks for at probe are answered with the helper's own calibration and a made-up MAC per user and slot.
- **Feedback back.** The game's output reports are decoded into rumble and light bar colour, and sent to the client as `Rumble` and `LightBar`.

## Players and slots

Each user has 4 slots, the player numbers games see. A channel's controllers take the lowest free ones in the order they arrive. When a channel closes, its devices stay, with everything released (sticks centred, buttons up, rumble stopped), until the next channel's controllers take them again, or until the user's last session ends (logind's `UserRemoved`). So a dropped connection, a reconnection or a takeover from another device keeps every player's number, and games never see their controllers vanish.

## Limits

Every user, and every program of every user, can reach the helper, so it bounds what each may cost:

- 4 controllers and 4 open channels per user; 4 handovers under way per user, each finished within 2 seconds.
- Messages of at most 64 KiB.
- 10 000 messages per second per channel, bursts of 2 000. Past that the helper stops reading the channel until it may, so a flood slows itself down rather than losing state.
- 1 MiB of messages the client doesn't read closes its channel.
- One thread owns all state and waits on everything with `poll`, so no caller can block another.

## The language

Both programs are in Rust: the helper sits on a boundary between users, reads input from all of them, and can create devices in every session, so its memory safety is checked by the compiler rather than hoped for. `unsafe` is used once, where `SCM_RIGHTS` delivers a descriptor. The build uses only crates Debian and Ubuntu package, offline.
