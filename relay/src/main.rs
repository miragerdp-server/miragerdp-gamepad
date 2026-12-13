// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! miragerdp-gamepad-relay: runs in each user's session. At each RDP connection it opens
//! `MirageRDP::Gamepad` through gnome-remote-desktop's channel door and hands the channel's
//! socket to the helper, which does the rest. It holds nothing afterwards: the channel ends
//! with the connection, and the helper sees it close. Glue; its decisions are in lib.rs.
//!
//! Option (for tests): `--socket PATH`, the helper's socket (default /run/miragerdp/gamepad.sock).
//! For its unit's `ExecCondition`: `--should-run` succeeds only for a regular user.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use miragerdp_gamepad_helper::handover::{SOCKET_PATH, send_channel};
use miragerdp_gamepad_relay::{
    CHANNEL, CONNECTIONS_PATH, DAEMON_NAMES, INTERFACE, describe_refusal, is_connection,
    is_regular_user,
};
use zbus::blocking::{Connection, MessageIterator, fdo};
use zbus::message::Type;
use zbus::names::BusName;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::MatchRule;

type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;

fn log(message: impl AsRef<str>) {
    eprintln!("{}", message.as_ref());
}

/// Opens the channel on one connection and hands it to the helper. Runs in its own thread:
/// `OpenChannel` returns only once the client has answered.
fn open_and_hand_over(bus: Connection, owner: String, path: String, helper: Arc<PathBuf>) {
    let reply = bus.call_method(Some(owner.as_str()), path.as_str(), Some(INTERFACE), "OpenChannel", &(CHANNEL,));
    let reply = match reply {
        Ok(reply) => reply,
        Err(zbus::Error::MethodError(name, detail, _)) => {
            let detail = detail.unwrap_or_default();
            return log(format!("{path}: not opened, {}: {detail}", describe_refusal(name.as_str())));
        }
        Err(e) => return log(format!("{path}: not opened: {e}")),
    };
    let channel: OwnedFd = match reply.body().deserialize::<zbus::zvariant::OwnedFd>() {
        Ok(fd) => fd.into(),
        Err(e) => return log(format!("{path}: an unexpected reply: {e}")),
    };
    let result = UnixStream::connect(helper.as_path()).and_then(|stream| send_channel(&stream, &channel));
    match result {
        Ok(()) => log(format!("{path}: channel opened and handed to the helper")),
        // Dropping the channel's socket closes the channel: the client learns there are no
        // controllers here.
        Err(e) => log(format!("{path}: the helper is unreachable ({}): {e}", helper.display())),
    }
}

/// The unique name owning one of gnome-remote-desktop's names, if `sender` is one.
fn is_daemon(dbus: &fdo::DBusProxy, sender: &str) -> bool {
    DAEMON_NAMES.iter().any(|name| {
        BusName::try_from(*name)
            .ok()
            .and_then(|name| dbus.get_name_owner(name).ok())
            .is_some_and(|owner| owner.as_str() == sender)
    })
}

fn spawn_open(bus: &Connection, owner: &str, path: &str, helper: &Arc<PathBuf>) {
    let (bus, owner, path, helper) = (bus.clone(), owner.to_string(), path.to_string(), helper.clone());
    thread::spawn(move || open_and_hand_over(bus, owner, path, helper));
}

/// The connections already there when the relay starts.
fn open_existing(bus: &Connection, dbus: &fdo::DBusProxy, helper: &Arc<PathBuf>) {
    for name in DAEMON_NAMES {
        let Ok(owner) = BusName::try_from(name).map_err(zbus::Error::from).and_then(|n| Ok(dbus.get_name_owner(n)?)) else {
            continue;
        };
        let manager = fdo::ObjectManagerProxy::builder(bus)
            .destination(owner.to_string())
            .and_then(|b| b.path(CONNECTIONS_PATH))
            .and_then(|b| b.build());
        let Ok(objects) = manager.and_then(|m| Ok(m.get_managed_objects()?)) else {
            continue;
        };
        for (path, interfaces) in objects {
            let names: Vec<&str> = interfaces.keys().map(|i| i.as_str()).collect();
            if is_connection(path.as_str(), &names) {
                spawn_open(bus, owner.as_str(), path.as_str(), helper);
            }
        }
    }
}

fn run(helper: Arc<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let bus = Connection::session()?;
    let dbus = fdo::DBusProxy::new(&bus)?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.DBus.ObjectManager")?
        .member("InterfacesAdded")?
        .path(CONNECTIONS_PATH)?
        .build();
    // Subscribed before the scan, so a connection arriving in between isn't missed (one seen
    // twice is refused the second time as busy).
    let signals = MessageIterator::for_match_rule(rule, &bus, Some(64))?;
    log(format!("watching for RDP connections; the helper at {}", helper.display()));
    open_existing(&bus, &dbus, &helper);
    for message in signals {
        let message = message?;
        let header = message.header();
        let Some(sender) = header.sender().map(|s| s.to_string()) else {
            continue;
        };
        let Ok((path, interfaces)) = message.body().deserialize::<(OwnedObjectPath, Interfaces)>() else {
            continue;
        };
        let names: Vec<&str> = interfaces.keys().map(String::as_str).collect();
        if !is_connection(path.as_str(), &names) {
            continue;
        }
        // Only gnome-remote-desktop's own processes: anyone else on the bus could otherwise
        // have the relay hand the helper a socket of their choosing.
        if !is_daemon(&dbus, &sender) {
            log(format!("{path}: announced by {sender}, not gnome-remote-desktop: ignored"));
            continue;
        }
        spawn_open(&bus, &sender, path.as_str(), &helper);
    }
    Err("the session bus closed".into())
}

fn main() -> ExitCode {
    let mut helper = PathBuf::from(SOCKET_PATH);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--should-run" {
            let defs = std::fs::read_to_string("/etc/login.defs").unwrap_or_default();
            // The process's own uid: the owner of /proc/self.
            let uid = std::fs::metadata("/proc/self").map(|m| m.uid());
            return match uid {
                Ok(uid) if is_regular_user(uid, &defs) => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            };
        }
        match (arg.as_str(), args.next()) {
            ("--socket", Some(path)) => helper = path.into(),
            _ => {
                eprintln!("miragerdp-gamepad-relay: usage: [--socket PATH]");
                return ExitCode::FAILURE;
            }
        }
    }
    // On any error the relay exits, and its user unit restarts it.
    match run(Arc::new(helper)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(format!("miragerdp-gamepad-relay: {e}"));
            ExitCode::FAILURE
        }
    }
}
