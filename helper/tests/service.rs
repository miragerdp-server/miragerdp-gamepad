// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The service end to end, without root: a plain file stands in for /dev/uhid (writes land in
//! it, reads find nothing), a socket pair for the door's channel.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use miragerdp_gamepad_helper::framing::{FrameDecoder, encode_frame};
use miragerdp_gamepad_helper::handover::send_channel;
use miragerdp_gamepad_helper::protocol::{MAJOR, capability, client_type, server_type};
use miragerdp_gamepad_helper::service::{Config, Service, notify_logout};

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("miragerdp-helper-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn read_frame(door: &mut UnixStream, decoder: &mut FrameDecoder) -> Vec<u8> {
    loop {
        if let Some(frame) = decoder.next_frame().unwrap() {
            return frame;
        }
        let mut buffer = [0u8; 4096];
        let n = door.read(&mut buffer).expect("a frame from the helper");
        assert!(n > 0, "the helper closed the channel");
        decoder.push(&buffer[..n]);
    }
}

#[test]
fn a_relays_channel_gets_its_controllers_attached() {
    let dir = scratch();
    let uhid = dir.join("uhid");
    std::fs::write(&uhid, b"").unwrap();
    let socket = dir.join("gamepad.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (to_service, logouts) = UnixStream::pair().unwrap();
    let mut service = Service::new(Config { uhid: uhid.clone() }, listener, logouts).unwrap();
    std::thread::spawn(move || service.run());

    // The relay's part: a channel from the door, handed over.
    let (mut door, program) = UnixStream::pair().unwrap();
    door.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let relay = UnixStream::connect(&socket).unwrap();
    send_channel(&relay, &program).unwrap();
    drop(program);

    // The client's part, at the door's end.
    let mut decoder = FrameDecoder::default();
    let hello = read_frame(&mut door, &mut decoder);
    assert_eq!(&hello[..4], &[server_type::HELLO, MAJOR, 0, 4]);
    door.write_all(&encode_frame(&[client_type::HELLO, MAJOR, 0, 0])).unwrap();
    let mut arrival = vec![client_type::ARRIVAL, 9, 0x4c, 0x05, 0xcc, 0x09];
    arrival.extend_from_slice(&(capability::RUMBLE | capability::LIGHT_BAR).to_le_bytes());
    arrival.push(0);
    door.write_all(&encode_frame(&arrival)).unwrap();
    let attached = read_frame(&mut door, &mut decoder);
    assert_eq!(&attached[..4], &[server_type::ATTACHED, 9, 1, 1], "id 9, player 1, a DS4");
    let light = read_frame(&mut door, &mut decoder);
    assert_eq!(light, vec![server_type::LIGHT_BAR, 9, 0, 0, 0x40]);

    // The device's creation reached "uhid": CREATE2 (11), the DS4's name, our phys.
    let written = std::fs::read(&uhid).unwrap();
    assert_eq!(u32::from_ne_bytes(written[..4].try_into().unwrap()), 11);
    assert!(written[4..132].starts_with(b"Sony Interactive Entertainment Wireless Controller\0"));
    let uid = nix::unistd::getuid().as_raw();
    assert!(written[132..196].starts_with(format!("miragerdp/{uid}/0\0").as_bytes()));

    // A state reaches the device as an input report (INPUT2, 12).
    let mut state = vec![client_type::STATE, 9, 0, 0, 0, 0, 1, 0, 0, 0];
    state.extend_from_slice(&[0; 12]);
    door.write_all(&encode_frame(&state)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let written = std::fs::read(&uhid).unwrap();
        let events: Vec<u32> = written
            .chunks(miragerdp_gamepad_helper::uhid::EVENT_SIZE)
            .map(|e| u32::from_ne_bytes(e[..4].try_into().unwrap()))
            .collect();
        if events.contains(&12) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no input report: {events:?}");
        std::thread::sleep(Duration::from_millis(10));
    }

    // The user logs out: the channel goes.
    notify_logout(&to_service, uid).unwrap();
    let mut rest = Vec::new();
    door.read_to_end(&mut rest).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
