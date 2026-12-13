// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! miragerdp-gamepad-helper: the system service creating virtual game controllers, each for the
//! user whose relay hands it a channel (doc/handover.md). Run by systemd as `miragerdp`, the only account allowed `/dev/uhid`.
//!
//! Options (for tests): `--socket PATH` (default /run/miragerdp/gamepad.sock), `--uhid PATH`
//! (default /dev/uhid). For the udev rules: `--udev-owner PHYS` prints the uid one of our
//! devices belongs to, and fails for anything else (the node then stays root's).

use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::ExitCode;

use miragerdp_gamepad_helper::handover::SOCKET_PATH;
use miragerdp_gamepad_helper::service::{Config, Service};
use miragerdp_gamepad_helper::{logind, phys, user::SERVER_NAME};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut socket = PathBuf::from(SOCKET_PATH);
    let mut uhid = PathBuf::from("/dev/uhid");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--udev-owner" => {
                let phys = args.next().ok_or("--udev-owner needs a phys")?;
                let (uid, _) = phys::parse(&phys).ok_or("not one of our devices")?;
                println!("{uid}");
                return Ok(());
            }
            "--socket" => socket = args.next().ok_or("--socket needs a path")?.into(),
            "--uhid" => uhid = args.next().ok_or("--uhid needs a path")?.into(),
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    // A socket left by an earlier run is replaced; anything else at the path is an error.
    if let Ok(meta) = fs::symlink_metadata(&socket) {
        if !meta.file_type().is_socket() {
            return Err(format!("{} exists and isn't a socket", socket.display()).into());
        }
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    // Every user may connect: the kernel names the caller, and each gets their own devices.
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o666))?;
    let (to_service, logouts) = UnixStream::pair()?;
    logind::spawn(to_service)?;
    eprintln!("{SERVER_NAME}: listening on {}", socket.display());
    Service::new(Config { uhid }, listener, logouts)?.run()?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("miragerdp-gamepad-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
