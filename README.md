# miragerdp-gamepad

Game controllers held somewhere else, played on this Linux machine's games as if they were plugged into it. Each one becomes a virtual DualShock 4 that Linux's own driver, SDL and Steam see like the real thing: sticks, buttons, analogue triggers, touchpad, gyroscope, accelerometer and battery. The game's rumble and light bar go back to the controller in the user's hands. Several controllers play at once, and each user's controllers are theirs alone: no other session, and no one at the physical screen, sees them.

It was made for MirageRDP, a low-latency RDP client, whose controllers reach a GNOME Remote Desktop server through an RDP channel of their own, `MirageRDP::Gamepad`. But the helper at its heart is fed through a socket, so anything can feed it: another remote desktop server, a game streaming bridge, a program that turns a keyboard into a gamepad.

It's licensed under the GNU General Public License v2 or later.

## Contents

- [How it works](#how-it-works)
- [Installation](#installation)
- [Trying it](#trying-it)
- [Feeding it from your own program](#feeding-it-from-your-own-program)
- [Building](#building)
- [Bug reporting](#bug-reporting)
- [Contributing](#contributing)

## How it works

```
client ──channel──▶ relay ──socket──▶ helper ──/dev/uhid──▶ kernel ──▶ games
```

- **The client** has the controllers and speaks the [`MirageRDP::Gamepad` protocol](doc/protocol.md): it reports each controller and its state, and plays back rumble and light bar.
- **The relay** runs as the user in their session. It gets the client's channel from somewhere and hands its socket to the helper. `miragerdp-gamepad-gnome` is the relay for GNOME Remote Desktop: at each RDP connection, it opens the channel through gnome-remote-desktop's channel door.
- **The helper** is a sandboxed system service, the only program that reads the protocol and the only one allowed to create devices. It creates the controllers for the relay's user only, keeps each player's number across reconnections until logout, and turns the game's feedback into messages for the client.

[doc/design.md](doc/design.md) explains how the helper keeps each user's controllers to that user, and what it will and won't create.

There are two packages:

| Package | Contents |
|---|---|
| `miragerdp-gamepad` | the helper, its system service, its udev rules and its account |
| `miragerdp-gamepad-gnome` | the relay for GNOME Remote Desktop, its user service, and the file allowing its channel at gnome-remote-desktop's door |

## Installation

### Ubuntu 26.04 LTS

The PPA [MirageRDP Server](https://launchpad.net/~miragerdp/+archive/ubuntu/server) has both packages, and a gnome-remote-desktop with the channel door, which recommends them:

```sh
sudo add-apt-repository ppa:miragerdp/server
sudo apt install gnome-remote-desktop miragerdp-gamepad-gnome
```

Then log out and in again, so the relay starts in your session. gnome-remote-desktop itself is set up as its own [README](https://gitlab.gnome.org/GNOME/gnome-remote-desktop/-/blob/main/README.md) explains.

### Turning it off

- For one user: `systemctl --user mask --now miragerdp-gamepad-relay` (the relay is enabled for every user, so a user masks it rather than disabling it).
- For everyone, at gnome-remote-desktop's door: an empty file `/etc/gnome-remote-desktop/channels.d/miragerdp-gamepad.conf` keeps the channel from opening.
- Or remove the packages: `sudo apt remove miragerdp-gamepad miragerdp-gamepad-gnome`.

### With GNOME Remote Desktop elsewhere

The relay needs a gnome-remote-desktop with the channel door: the door lets a program in the session open an RDP dynamic virtual channel by name. It answers GNOME's [issue #394](https://gitlab.gnome.org/GNOME/gnome-remote-desktop/-/issues/394) and is offered upstream in [merge request !475](https://gitlab.gnome.org/GNOME/gnome-remote-desktop/-/merge_requests/475); until it is merged, gnome-remote-desktop 50.2 with the door is on the branch [`feat/rdp-channel-door`](https://gitlab.gnome.org/jsastrem/gnome-remote-desktop/-/tree/feat/rdp-channel-door) of a fork, and packaged for Ubuntu in the PPA above. The helper alone needs nothing but Linux's `uhid` and `hid-playstation`, and systemd.

## Trying it

Connect from a client with controllers, then, in the session:

```sh
/usr/libexec/installed-tests/SDL3/testcontroller
```

SDL's controller test (Ubuntu's `libsdl3-tests`) draws the controller and shows what it reports: buttons, sticks, triggers, touchpad, motion and battery. It also sets rumble and the light bar, which should reach the controller in your hands.

Without a client, [examples/scripted-controller.py](examples/scripted-controller.py) plays a controller through the helper itself.

The services' logs:

```sh
journalctl -u miragerdp-gamepad-helper
journalctl --user -u miragerdp-gamepad-relay
```

## Feeding it from your own program

- **A client of your own**, over RDP or not: [doc/protocol.md](doc/protocol.md) is the whole protocol.
- **A relay of your own**, for another server or another source: [doc/handover.md](doc/handover.md) explains how to hand a socket to the helper, in a few lines. [examples/scripted-controller.py](examples/scripted-controller.py) does it in Python, playing the client too; the relay in [relay/](relay/) does it in Rust.
- **A program using gnome-remote-desktop's channel door** for a channel of its own, gamepads or not: [examples/door-echo.py](examples/door-echo.py) is a complete door client in Python (its test needs an RDP client that sends every message of the channel back), and the door's D-Bus interface is described in gnome-remote-desktop's `src/org.gnome.RemoteDesktop.Rdp.Channels.xml`.

## Building

The build uses only crates Debian and Ubuntu package (`librust-*-dev`), offline (`.cargo/config.toml`). On Ubuntu 26.04:

```sh
sudo apt install cargo rustc librust-nix-dev librust-zbus-dev
cargo build --release
cargo test
```

The Debian packages, from this directory:

```sh
sudo apt build-dep .
dpkg-buildpackage -b -us -uc
```

| Path | |
|---|---|
| `helper/` | the helper: the protocol, the DualShock 4's reports, the slots and the users' state (each tested apart from the I/O), `uhid`, logind and the event loop |
| `relay/` | the relay for gnome-remote-desktop's channel door |
| `data/` | the systemd units, the udev rules, the door's allow-list file |
| `debian/` | the packaging |
| `doc/` | the protocol, the handover, the design |
| `examples/` | the scripted controller and the door client |

## Bug reporting

Please file issues in the [issue tracker](https://github.com/miragerdp-server/miragerdp-gamepad/issues) on GitHub.

## Contributing

miragerdp-gamepad uses pull requests filed against [its GitHub repository](https://github.com/miragerdp-server/miragerdp-gamepad/pulls).
