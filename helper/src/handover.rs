// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The relay hands a channel's socket to the helper: one connection to the helper's socket per
//! channel, one byte (the handover's version) carrying the socket as `SCM_RIGHTS`. The helper
//! takes the sender's user from the kernel (`SO_PEERCRED`), never from the message.

use std::io::{self, IoSlice, IoSliceMut};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

use nix::sys::socket::{
    ControlMessage, ControlMessageOwned, MsgFlags, getsockopt, recvmsg, sendmsg,
    sockopt::PeerCredentials,
};
use nix::sys::stat::{SFlag, fstat};

/// Where the helper listens (its unit's `RuntimeDirectory`).
pub const SOCKET_PATH: &str = "/run/miragerdp/gamepad.sock";

pub const VERSION: u8 = 1;

/// Sends `channel` (a channel's socket from the door) to the helper.
pub fn send_channel(helper: &UnixStream, channel: impl AsFd) -> io::Result<()> {
    let fds = [channel.as_fd().as_raw_fd()];
    let control = [ControlMessage::ScmRights(&fds)];
    let payload = [VERSION];
    let sent = sendmsg::<()>(
        helper.as_raw_fd(),
        &[IoSlice::new(&payload)],
        &control,
        MsgFlags::MSG_NOSIGNAL,
        None,
    )?;
    if sent != 1 {
        return Err(io::Error::new(io::ErrorKind::WriteZero, "handover not sent"));
    }
    Ok(())
}

/// What the helper received: the sender's user and the channel's socket.
#[derive(Debug)]
pub struct Handover {
    pub uid: u32,
    pub channel: UnixStream,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Receives one handover from a relay's connection.
pub fn receive_channel(relay: &UnixStream) -> io::Result<Handover> {
    let uid = getsockopt(relay, PeerCredentials)?.uid();
    let mut payload = [0u8; 1];
    let mut space = nix::cmsg_space!([RawFd; 1]);
    let mut received: Vec<OwnedFd> = Vec::new();
    let bytes = {
        let mut iov = [IoSliceMut::new(&mut payload)];
        let message = recvmsg::<()>(
            relay.as_raw_fd(),
            &mut iov,
            Some(&mut space),
            MsgFlags::MSG_CMSG_CLOEXEC,
        )?;
        for control in message.cmsgs()? {
            if let ControlMessageOwned::ScmRights(fds) = control {
                for fd in fds {
                    // SAFETY: SCM_RIGHTS gave this process a new descriptor, owned by no one
                    // else; wrapping it at once closes it on every path below.
                    received.push(unsafe { OwnedFd::from_raw_fd(fd) });
                }
            }
        }
        if message.flags.contains(MsgFlags::MSG_CTRUNC) {
            return Err(invalid("descriptors truncated"));
        }
        message.bytes
    };
    if bytes != 1 || payload[0] != VERSION {
        return Err(invalid("not a version 1 handover"));
    }
    if received.len() != 1 {
        return Err(invalid("a handover carries exactly one socket"));
    }
    let channel = received.pop().unwrap();
    // Only a socket: the helper reads and writes nothing else for a user.
    let mode = SFlag::from_bits_truncate(fstat(&channel)?.st_mode);
    if mode & SFlag::S_IFMT != SFlag::S_IFSOCK {
        return Err(invalid("the handed-over descriptor isn't a socket"));
    }
    Ok(Handover { uid, channel: UnixStream::from(channel) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn a_channel_crosses_with_its_senders_user() {
        let (relay, helper) = UnixStream::pair().unwrap();
        let (mut door, program) = UnixStream::pair().unwrap();
        send_channel(&relay, &program).unwrap();
        drop(program);
        let handover = receive_channel(&helper).unwrap();
        assert_eq!(handover.uid, nix::unistd::getuid().as_raw());
        let mut channel = handover.channel;
        door.write_all(b"ping").unwrap();
        let mut got = [0u8; 4];
        channel.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ping");
    }

    #[test]
    fn a_message_without_a_socket_is_refused() {
        let (mut relay, helper) = UnixStream::pair().unwrap();
        relay.write_all(&[VERSION]).unwrap();
        assert!(receive_channel(&helper).is_err());
    }

    #[test]
    fn a_file_is_refused() {
        let (relay, helper) = UnixStream::pair().unwrap();
        let file = std::fs::File::open("/dev/null").unwrap();
        send_channel(&relay, &file).unwrap();
        assert!(receive_channel(&helper).is_err());
    }
}
