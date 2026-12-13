# Handing a channel to the helper

**Version 1**, 2026-12-13. For anyone writing a **relay**: a program that gets a channel speaking the [`MirageRDP::Gamepad` protocol](protocol.md) from somewhere (an RDP server, or anything else) and wants its controllers to become virtual controllers on this machine. The helper (`miragerdp-gamepad`) does the rest. `miragerdp-gamepad-gnome`'s relay, for gnome-remote-desktop's channel door, is one; its code ([`relay/`](../relay/), and [`helper/src/handover.rs`](../helper/src/handover.rs), which it shares with the helper) is the reference in Rust, and [`examples/scripted-controller.py`](../examples/scripted-controller.py) the shortest one in Python.

A relay needs no privileges, and holds no controller logic: it never reads the protocol.

## What the relay hands over

A **connected stream socket** (`AF_UNIX`, `SOCK_STREAM`) whose other end is the client's side of the channel. On it, each protocol message travels as a frame:

| Field | Type | |
|---|---|---|
| length | `u32`, big-endian | the message's length in bytes, at most 65 536 |
| message | `length` bytes | one message of [the protocol](protocol.md), whole |

This is gnome-remote-desktop's channel door's framing, so the door's sockets are handed over as they come. A relay for another source wraps that source's messages the same way, typically with a `socketpair` and a thread copying both ways. The helper writes its own messages (`ServerHello`, `Attached`, `Rumble`, …) on the same socket in the same framing.

The protocol's session starts when the helper has the socket: it sends `ServerHello` first.

## The handover

1. Connect to `/run/miragerdp/gamepad.sock` (`AF_UNIX`, `SOCK_STREAM`). Every user may.
2. Send **one byte**, the handover's version, `1`, with the channel's socket attached as `SCM_RIGHTS`, in one `sendmsg`. Exactly one descriptor.
3. Close the connection. The helper answers nothing: from here, the channel's socket is the helper's, and the relay may close its own copy.

In Python, with `channel` the socket to hand over:

```python
import socket

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as helper:
    helper.connect("/run/miragerdp/gamepad.sock")
    socket.send_fds(helper, [b"\x01"], [channel.fileno()])
channel.close()
```

**One connection per channel.** The helper refuses (closes without taking it):
- a handover that isn't version 1, carries no descriptor or more than one, or a descriptor that isn't a socket;
- a handover not finished within 2 s of connecting;
- a fifth handover under way for one user, or a fifth channel open for one user.

Refusals are logged in the helper's journal (`journalctl -u miragerdp-gamepad-helper`), never told to the relay.

## Whose controllers

The helper takes the user from the kernel (`SO_PEERCRED` on the handover's connection), never from the message: the controllers become **the relay's user's**. Their device nodes belong to that user only, on no seat, so neither other sessions nor the physical seat see them. A relay therefore runs as the user who plays, typically as a systemd user unit in their session.

Each user has 4 player slots. A channel's controllers take the lowest free ones; when a channel closes, its devices stay, everything released, until the next channel's controllers take them back in order, or the user's last session ends (logind). So a reconnection, or a takeover from another device, keeps the players' numbers.

## Ending

Either side closing the channel's socket ends that channel: the helper releases its controllers (see above). A relay that loses its source (the RDP connection ended) closes its end; the helper notices at once.

## Limits

- Messages of at most 65 536 bytes (a larger length closes the channel).
- 10 000 messages per second per channel, bursts of 2 000; past that the helper stops reading the channel until it may, so a flood slows itself down rather than losing state.
- 1 MiB of the helper's messages unread by the relay's side closes the channel.

## Versions

The byte sent at the handover is this document's version. A later version may add bytes after it or other descriptors; the helper will keep accepting version 1 for as long as it ships, so a relay written for version 1 keeps working. The protocol inside the channel has its own versions ([the protocol](protocol.md), *Versions*).
