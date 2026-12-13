// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! Watches logind for users logging out (`UserRemoved`: the user's last session ended), and
//! tells the service, whose slots live until then. Glue.

use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

use crate::service::notify_logout;

pub fn spawn(to_service: UnixStream) -> std::io::Result<()> {
    thread::Builder::new().name("logind".into()).spawn(move || {
        loop {
            if let Err(e) = watch(&to_service) {
                eprintln!("watching logind failed: {e}; again in 5 s");
            }
            thread::sleep(Duration::from_secs(5));
        }
    })?;
    Ok(())
}

fn watch(to_service: &UnixStream) -> Result<(), Box<dyn std::error::Error>> {
    let connection = zbus::blocking::Connection::system()?;
    let manager = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    for signal in manager.receive_signal("UserRemoved")? {
        let (uid, _path): (u32, zbus::zvariant::OwnedObjectPath) = signal.body().deserialize()?;
        notify_logout(to_service, uid)?;
    }
    Err("logind's signal stream ended".into())
}
