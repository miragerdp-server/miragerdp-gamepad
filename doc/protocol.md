# The `MirageRDP::Gamepad` protocol

**Version 1.0**, 2026-12-12. The messages between a **client**, which holds game controllers, and a **server**, which plays them as virtual controllers. On the server's side, miragerdp-gamepad's helper speaks it; on the client's side, MirageRDP, or any program written from this document, which is the whole contract between the two: neither side needs the other's code.

## What it carries

Game controllers held by the user at a client (an RDP client, or any other program that has controllers, or makes them up), played on the server as if plugged into it. The client is a **dumb terminal**: it reports the controllers it has and their state in a generic form, whatever their make, and plays back the feedback it receives. The server decides everything else: which virtual controller to create for each one (in version 1, a DualShock 4 for every controller), which player it is, and what comes back. A new emulated model is a server change only.

The server tells the client what it made of each controller (`Attached`), so the client can show the user how the server sees their controllers.

## Transport

The protocol needs a channel that delivers each message whole, in order, both ways. It has no framing of its own: **one channel message is one protocol message**, at most 64 KiB, the usual limit of an RDP client's channels; every message defined here is far smaller.

- **Over RDP:** a dynamic virtual channel named `MirageRDP::Gamepad`, opened by the server once per RDP connection, after the connection is up. The client accepts it; it never opens it. A FreeRDP-based client does so with a dynamic virtual channel plugin listening for that name. With gnome-remote-desktop, miragerdp-gamepad's relay opens it through the server's channel door and hands it to the helper.
- **On the helper's side:** whatever the channel is, it reaches the helper as a socket on which each message travels in a frame, a 32-bit big-endian length, then the message ([the handover](handover.md)). A program can also be the client itself, with no RDP at all: it makes a socket pair, hands one end to the helper and speaks the protocol on the other ([examples/scripted-controller.py](../examples/scripted-controller.py)).

## Encoding

- **Byte order:** little-endian, as in RDP. Fields are packed, with no padding.
- **Types:** `u8`, `u16`, `u32` unsigned; `i16` signed (two's complement); `f32` IEEE 754 single precision. A `string` is a `u8` length, then that many bytes of UTF-8, no terminator.
- **Message types:** the first byte of every message. `0x01`–`0x7F` go from the client to the server, `0x81`–`0xFF` from the server to the client.

## Versions

The protocol has a major and a minor version, exchanged in the hellos.

- **A different major version** is incompatible: the side that sees it closes the channel. The client then shows that the server's gamepad support doesn't match.
- **A newer minor version** only adds: new message types, and new fields at the end of existing messages. So a reader **ignores a message type it doesn't know**, and **ignores bytes past the fields it knows**. A message shorter than its fields in the sender's version is a protocol error.
- **A protocol error** (an empty message, a message too short, a message type of the other direction, the reserved controller id 255, a field out of range where this document says it is an error): the side that sees it closes the channel. A `string` that isn't valid UTF-8 is read with the invalid sequences replaced, not refused. Out-of-range values this document doesn't call errors are clamped.

## The session

1. The server opens the channel and sends `ServerHello`.
2. The client answers with `ClientHello`. It sends nothing before `ServerHello`, and the server ignores anything before `ClientHello`, and any second `ClientHello`.
3. The client sends `Arrival` for each controller it already has, then whenever one is connected, and `Removal` whenever one goes. No reconnection is needed.
4. The server answers each `Arrival` with `Attached` or `Refused`.
5. For each attached controller, the client sends `State` on every change, and `Motion`, `Touch` and `Battery` if it has them. The server sends `Rumble` and `LightBar` when the game asks.
6. The channel closing (either side, or the connection carrying it ending) removes every controller. The server keeps their players' slots (below).

### Controller ids

The client numbers its controllers: an `id` from 0 to 254, unique among the controllers present on this channel, free again after `Removal` or `Refused`. 255 is reserved. The ids live as long as the channel; they are not player numbers.

- Messages for an id the receiver doesn't know (never announced, removed, refused) are ignored, not errors: they can cross a `Removal` on the way.
- `Arrival` for an id already present is a protocol error.

### Players and slots

The server gives each attached controller a **slot**, the player number games see (player 1, player 2…), in `Attached`. Slots belong to the server's session, not to the connection: when a connection ends, its controllers' virtual devices stay, idle (sticks centred, buttons up, triggers at rest, rumble stopped), until the user logs out. The next connection's controllers take the slots in the order they arrive. The client doesn't choose or keep slots; it only shows them.

## Client to server

### `0x01` ClientHello

| Field | Type | |
|---|---|---|
| type | `u8` | `0x01` |
| major | `u8` | 1 |
| minor | `u8` | 0 |
| name | `string` | the client's name and version, for the server's logs, e.g. `ExampleClient 1.0 (Linux)` |

### `0x10` Arrival

A controller was connected (or was there when the channel opened).

| Field | Type | |
|---|---|---|
| type | `u8` | `0x10` |
| id | `u8` | the client's id for it |
| vendor | `u16` | the real controller's USB or Bluetooth vendor ID, 0 if unknown |
| product | `u16` | its product ID, 0 if unknown |
| capabilities | `u32` | what it has, the bits below |
| name | `string` | its name as the client's OS gives it, e.g. `Wireless Controller` |

The capabilities (bits not listed are 0 in version 1.0 and ignored):

| Bit | Name | The controller has |
|---|---|---|
| 0 | `RUMBLE` | two rumble motors (or one: the client mixes `Rumble`'s two values) |
| 1 | `LIGHT_BAR` | a light whose colour can be set |
| 2 | `TOUCHPAD` | a touchpad (`Touch`) |
| 3 | `GYRO` | a gyroscope (`Motion`) |
| 4 | `ACCEL` | an accelerometer (`Motion`) |
| 5 | `BATTERY` | a battery the client can read (`Battery`) |
| 6 | `ANALOG_TRIGGERS` | analogue triggers (without it, `State`'s triggers are 0 or 65535) |

The client reports what the controller has **and the client can reach**: a gyroscope the OS doesn't expose is not reported.

### `0x11` Removal

| Field | Type | |
|---|---|---|
| type | `u8` | `0x11` |
| id | `u8` | |

The server releases the controller's virtual device (as at a disconnection) and frees its id. The slot stays, for a controller arriving later.

### `0x12` State

The controller's whole state: sent whenever any of it changes, never as a difference, so a lost update can't leave a button held.

| Field | Type | |
|---|---|---|
| type | `u8` | `0x12` |
| id | `u8` | |
| timestamp | `u32` | microseconds, from any origin the client picks, the same for all its messages on this channel; wraps around |
| buttons | `u32` | the buttons held, the bits below |
| left_x | `i16` | left stick, −32768 (left) to 32767 (right), 0 centred |
| left_y | `i16` | left stick, −32768 (up) to 32767 (down), 0 centred |
| right_x | `i16` | right stick, as `left_x` |
| right_y | `i16` | right stick, as `left_y` |
| left_trigger | `u16` | 0 (released) to 65535 (fully pressed) |
| right_trigger | `u16` | as `left_trigger` |

The buttons, by position, not by label (SDL 3's numbering, so a Nintendo layout's A is `EAST`):

| Bit | Name | DualShock 4 | Xbox |
|---|---|---|---|
| 0 | `SOUTH` | Cross | A |
| 1 | `EAST` | Circle | B |
| 2 | `WEST` | Square | X |
| 3 | `NORTH` | Triangle | Y |
| 4 | `BACK` | Share | View |
| 5 | `GUIDE` | PS | Xbox |
| 6 | `START` | Options | Menu |
| 7 | `LEFT_STICK` | L3 | left stick click |
| 8 | `RIGHT_STICK` | R3 | right stick click |
| 9 | `LEFT_SHOULDER` | L1 | LB |
| 10 | `RIGHT_SHOULDER` | R1 | RB |
| 11 | `DPAD_UP` | | |
| 12 | `DPAD_DOWN` | | |
| 13 | `DPAD_LEFT` | | |
| 14 | `DPAD_RIGHT` | | |
| 15 | `MISC1` | | Share (Series) |
| 16–19 | `RIGHT_PADDLE1`, `LEFT_PADDLE1`, `RIGHT_PADDLE2`, `LEFT_PADDLE2` | | Elite paddles |
| 20 | `TOUCHPAD` | the touchpad's click | |

Bits 21–31 are 0 in version 1.0 and ignored. The triggers are axes, not buttons. A client that keeps a button for itself (say, for a menu of its own) doesn't send it while it uses it. The server uses the buttons its model has and ignores the others (a DualShock 4 has no `MISC1` and no paddles).

The client sends at most 1000 `State` messages per second per controller, coalescing faster changes into the latest state; the server may drop excess ones, keeping the latest.

### `0x13` Motion

Only for a controller with `GYRO` or `ACCEL`. Sent at the sensors' rate (at most 1000 per second), or with every `State`, whichever the client's OS allows.

| Field | Type | |
|---|---|---|
| type | `u8` | `0x13` |
| id | `u8` | |
| timestamp | `u32` | as in `State` |
| gyro_x, gyro_y, gyro_z | 3 × `f32` | angular velocity, radians per second; 0 without `GYRO` |
| accel_x, accel_y, accel_z | 3 × `f32` | acceleration including gravity, metres per second squared; 0 without `ACCEL` |

**The axes** (SDL's, for a gamepad): the controller held in both hands in front of the user, face buttons up, x points right, y points up (out of its face), z points toward the user. Rotations are positive by the right-hand rule about those axes. Held flat and still, the accelerometer reads (0, +9.80665, 0).

The client converts from its OS's frame and units (Android's `SensorEvent`, Apple's `GCMotion` in g) to these. A non-finite value (NaN, infinity) is read as 0.

### `0x14` Touch

Only for a controller with `TOUCHPAD`. Sent whenever a finger touches, moves or lifts.

| Field | Type | |
|---|---|---|
| type | `u8` | `0x14` |
| id | `u8` | |
| timestamp | `u32` | as in `State` |
| count | `u8` | fingers on the pad now, 0 to 2 |
| then, per finger: | | |
| finger | `u8` | an id stable while the finger stays down |
| x | `u16` | 0 (left edge) to 65535 (right edge) |
| y | `u16` | 0 (top edge) to 65535 (bottom edge) |

A count above 2 is a protocol error. The pad's click is `State`'s `TOUCHPAD` button.

### `0x15` Battery

Only for a controller with `BATTERY`. Sent on arrival and whenever it changes.

| Field | Type | |
|---|---|---|
| type | `u8` | `0x15` |
| id | `u8` | |
| status | `u8` | 0 unknown, 1 discharging, 2 charging, 3 full, 4 wired without battery |
| level | `u8` | percent, 0 to 100; 255 unknown |

## Server to client

### `0x81` ServerHello

| Field | Type | |
|---|---|---|
| type | `u8` | `0x81` |
| major | `u8` | 1 |
| minor | `u8` | 0 |
| max_controllers | `u8` | how many controllers this server attaches at once; more are refused |
| name | `string` | the server's side and version, for the client's logs, e.g. `miragerdp-gamepad-helper 0.2.1` |

### `0x90` Attached

The answer to an `Arrival`: the server emulates this controller.

| Field | Type | |
|---|---|---|
| type | `u8` | `0x90` |
| id | `u8` | the client's id |
| slot | `u8` | the player number games see, from 1 |
| model | `u8` | the emulated model, the list below |
| feedback | `u32` | what may come back: `RUMBLE` (bit 0) and `LIGHT_BAR` (bit 1), with `Arrival`'s bit numbers; only bits the controller reported |
| name | `string` | the emulated device, as the server's games see it, e.g. `Sony DualShock 4 (virtual)` |

The client may show these to the user: each controller, its player number, the device the server made of it.

The models:

| Value | Model | Linux sees |
|---|---|---|
| 1 | DualShock 4, second version | `054c:09cc`, bound by `hid-playstation` |

The client doesn't interpret the model beyond showing it; an unknown value is shown as the `name`.

### `0x91` Refused

The answer to an `Arrival`: the server doesn't emulate this controller. The id is free again.

| Field | Type | |
|---|---|---|
| type | `u8` | `0x91` |
| id | `u8` | |
| reason | `u8` | 1 no free slot, 2 the server can't create devices now, 3 not allowed for this user, 0 other |
| message | `string` | a sentence for the user, e.g. `All 4 players are taken` |

The client shows it and doesn't retry by itself; it may send `Arrival` again later (say, after another controller's `Removal`).

### `0x92` Rumble

| Field | Type | |
|---|---|---|
| type | `u8` | `0x92` |
| id | `u8` | |
| low | `u16` | the low-frequency (heavy, left) motor, 0 off to 65535 full |
| high | `u16` | the high-frequency (light, right) motor, 0 off to 65535 full |

Each `Rumble` holds until the next: there is no duration. The server sends `0, 0` when the game stops it, and the client stops every motor when the channel closes or the controller goes.

### `0x93` LightBar

| Field | Type | |
|---|---|---|
| type | `u8` | `0x93` |
| id | `u8` | |
| red, green, blue | 3 × `u8` | the colour |

Sent when the game sets it, and right after `Attached` with the slot's last colour (or the model's default for the player number), so the controller shows its player from the start.

## Message types at a glance

| Type | Name | Direction |
|---|---|---|
| `0x01` | ClientHello | client → server |
| `0x10` | Arrival | client → server |
| `0x11` | Removal | client → server |
| `0x12` | State | client → server |
| `0x13` | Motion | client → server |
| `0x14` | Touch | client → server |
| `0x15` | Battery | client → server |
| `0x81` | ServerHello | server → client |
| `0x90` | Attached | server → client |
| `0x91` | Refused | server → client |
| `0x92` | Rumble | server → client |
| `0x93` | LightBar | server → client |

## Later minor versions (not in 1.0)

Ideas, so 1.0 leaves room for them: more models (Xbox, DualSense, Switch Pro, a generic pad), trigger rumble, player LEDs, the motion sensors' rate asked by the server, the server's slots listed on request.
