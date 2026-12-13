// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The relay's decisions, apart from its D-Bus glue. Pure.

/// The channel the relay opens.
pub const CHANNEL: &str = "MirageRDP::Gamepad";

/// gnome-remote-desktop's channel door: its interface, and where it lists its connections.
pub const INTERFACE: &str = "org.gnome.RemoteDesktop.Rdp.Channels";
pub const CONNECTIONS_PATH: &str = "/org/gnome/RemoteDesktop/Rdp/Connections";

/// The names gnome-remote-desktop's processes own on the session bus, one per kind of daemon
/// that holds a connection: remote login's handover, headless, desktop sharing.
pub const DAEMON_NAMES: [&str; 3] = [
    "org.gnome.RemoteDesktop.Handover",
    "org.gnome.RemoteDesktop.Headless",
    "org.gnome.RemoteDesktop.User",
];

/// Ubuntu's range of regular users (`login.defs`), when the file doesn't say.
const UID_MIN: u32 = 1000;
const UID_MAX: u32 = 60000;

/// Whether the relay serves `uid`: only regular users, as `login.defs`'s `UID_MIN` and
/// `UID_MAX` say, so not the login screen's accounts (`gdm`, `gdm-greeter-N`).
pub fn is_regular_user(uid: u32, login_defs: &str) -> bool {
    let value = |key: &str| {
        login_defs.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some(key)).then(|| words.next()?.parse::<u32>().ok()).flatten()
        })
    };
    let min = value("UID_MIN").unwrap_or(UID_MIN);
    let max = value("UID_MAX").unwrap_or(UID_MAX);
    (min..=max).contains(&uid)
}

/// A new object is a connection to open the channel on when it has the door's interface and
/// lives under the connections' path.
pub fn is_connection(path: &str, interfaces: &[&str]) -> bool {
    path.strip_prefix(CONNECTIONS_PATH)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|leaf| !leaf.is_empty() && !leaf.contains('/'))
        && interfaces.contains(&INTERFACE)
}

/// What an `OpenChannel` error means for the log: the expected refusals (a client without
/// MirageRDP's channel, the channel already open) are not failures.
pub fn describe_refusal(error_name: &str) -> &'static str {
    match error_name {
        "org.gnome.RemoteDesktop.Error.ChannelRefused" => "the client has no gamepad channel",
        "org.gnome.RemoteDesktop.Error.ChannelBusy" => "the channel is open already",
        "org.gnome.RemoteDesktop.Error.ChannelNotAllowed" => {
            "the door doesn't allow it here (channels.d, or the login screen)"
        }
        "org.gnome.RemoteDesktop.Error.Timeout" => "the client didn't answer",
        "org.gnome.RemoteDesktop.Error.ConnectionClosed" => "the connection ended",
        "org.gnome.RemoteDesktop.Error.TooManyChannels" => "the connection has too many channels",
        _ => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_are_the_doors_objects_one_level_down() {
        assert!(is_connection("/org/gnome/RemoteDesktop/Rdp/Connections/3", &[INTERFACE]));
        assert!(!is_connection("/org/gnome/RemoteDesktop/Rdp/Connections/3", &["org.example.X"]));
        assert!(!is_connection("/org/gnome/RemoteDesktop/Rdp/Connections", &[INTERFACE]));
        assert!(!is_connection("/org/gnome/RemoteDesktop/Rdp/Connections/", &[INTERFACE]));
        assert!(!is_connection("/org/gnome/RemoteDesktop/Rdp/Connections/3/4", &[INTERFACE]));
        assert!(!is_connection("/org/gnome/RemoteDesktop/Rdp/Connections3", &[INTERFACE]));
    }

    #[test]
    fn only_regular_users() {
        let defs = "# comment UID_MIN 5\nUID_MIN\t\t\t 1000\nUID_MAX\t\t\t60000\nSYS_UID_MAX 999\n";
        assert!(is_regular_user(1000, defs));
        assert!(is_regular_user(60000, defs));
        assert!(!is_regular_user(975, defs), "gdm");
        assert!(!is_regular_user(60628, defs), "gdm-greeter-2");
        assert!(!is_regular_user(0, defs));
        assert!(is_regular_user(500, "UID_MIN 500\n"));
        assert!(is_regular_user(1000, ""), "Ubuntu's defaults");
        assert!(!is_regular_user(60628, "UID_MIN x\n"));
    }

    #[test]
    fn refusals_are_named() {
        assert_eq!(
            describe_refusal("org.gnome.RemoteDesktop.Error.ChannelRefused"),
            "the client has no gamepad channel"
        );
        assert_eq!(describe_refusal("org.freedesktop.DBus.Error.NoReply"), "failed");
    }
}
