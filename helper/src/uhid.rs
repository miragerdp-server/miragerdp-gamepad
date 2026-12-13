// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! Linux's `uhid` (`<linux/uhid.h>`): the events written to `/dev/uhid` and read from it, as
//! bytes of `struct uhid_event` (packed), so no `unsafe`; then `Device`, a virtual HID device.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// `sizeof (struct uhid_event)`: the type, then the largest request, `uhid_create2_req`.
pub const EVENT_SIZE: usize = 4 + 128 + 64 + 64 + 2 + 2 + 4 * 4 + 4096;
pub const DATA_MAX: usize = 4096;

const DESTROY: u32 = 1;
const START: u32 = 2;
const STOP: u32 = 3;
const OPEN: u32 = 4;
const CLOSE: u32 = 5;
const OUTPUT: u32 = 6;
const GET_REPORT: u32 = 9;
const GET_REPORT_REPLY: u32 = 10;
const CREATE2: u32 = 11;
const INPUT2: u32 = 12;
const SET_REPORT: u32 = 13;
const SET_REPORT_REPLY: u32 = 14;

pub const BUS_USB: u16 = 0x03;
pub const FEATURE_REPORT: u8 = 0;
pub const OUTPUT_REPORT: u8 = 1;

/// `EIO`, for a report the device doesn't have.
pub const EIO: u16 = 5;

/// What a new device says it is.
#[derive(Clone, Debug)]
pub struct Identity<'a> {
    pub name: &'a str,
    /// The udev rules recognise our devices by it.
    pub phys: &'a str,
    pub uniq: &'a str,
    pub bus: u16,
    pub vendor: u32,
    pub product: u32,
    pub version: u32,
    pub descriptor: &'a [u8],
}

fn event(kind: u32) -> Vec<u8> {
    let mut e = vec![0u8; EVENT_SIZE];
    e[..4].copy_from_slice(&kind.to_ne_bytes());
    e
}

/// Copies a string into a fixed field, cut to leave its terminating zero.
fn put_str(field: &mut [u8], text: &str) {
    let n = text.len().min(field.len() - 1);
    field[..n].copy_from_slice(&text.as_bytes()[..n]);
}

pub fn create2(identity: &Identity) -> io::Result<Vec<u8>> {
    if identity.descriptor.len() > DATA_MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "report descriptor too large"));
    }
    let mut e = event(CREATE2);
    let r = &mut e[4..];
    put_str(&mut r[0..128], identity.name);
    put_str(&mut r[128..192], identity.phys);
    put_str(&mut r[192..256], identity.uniq);
    r[256..258].copy_from_slice(&(identity.descriptor.len() as u16).to_ne_bytes());
    r[258..260].copy_from_slice(&identity.bus.to_ne_bytes());
    r[260..264].copy_from_slice(&identity.vendor.to_ne_bytes());
    r[264..268].copy_from_slice(&identity.product.to_ne_bytes());
    r[268..272].copy_from_slice(&identity.version.to_ne_bytes());
    // 272..276: the country, 0.
    r[276..276 + identity.descriptor.len()].copy_from_slice(identity.descriptor);
    Ok(e)
}

pub fn input2(report: &[u8]) -> Vec<u8> {
    let mut e = event(INPUT2);
    let n = report.len().min(DATA_MAX);
    e[4..6].copy_from_slice(&(n as u16).to_ne_bytes());
    e[6..6 + n].copy_from_slice(&report[..n]);
    e
}

pub fn destroy() -> Vec<u8> {
    event(DESTROY)
}

/// The answer to a `GET_REPORT`: the report, or an error number.
pub fn get_report_reply(id: u32, reply: Result<&[u8], u16>) -> Vec<u8> {
    let mut e = event(GET_REPORT_REPLY);
    e[4..8].copy_from_slice(&id.to_ne_bytes());
    match reply {
        Ok(data) => {
            let n = data.len().min(DATA_MAX);
            e[10..12].copy_from_slice(&(n as u16).to_ne_bytes());
            e[12..12 + n].copy_from_slice(&data[..n]);
        }
        Err(errno) => e[8..10].copy_from_slice(&errno.to_ne_bytes()),
    }
    e
}

pub fn set_report_reply(id: u32, errno: u16) -> Vec<u8> {
    let mut e = event(SET_REPORT_REPLY);
    e[4..8].copy_from_slice(&id.to_ne_bytes());
    e[8..10].copy_from_slice(&errno.to_ne_bytes());
    e
}

/// An event the kernel sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Start,
    Stop,
    Open,
    Close,
    Output { data: Vec<u8>, report_type: u8 },
    GetReport { id: u32, report_number: u8, report_type: u8 },
    SetReport { id: u32, report_number: u8, report_type: u8, data: Vec<u8> },
    Other(u32),
}

fn ne_u16(b: &[u8], at: usize) -> u16 {
    u16::from_ne_bytes([b[at], b[at + 1]])
}

fn ne_u32(b: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Reads an event; a short one is extended with zeros, as `<linux/uhid.h>` says.
pub fn parse_event(bytes: &[u8]) -> Option<Event> {
    if bytes.len() < 4 {
        return None;
    }
    let mut e = [0u8; EVENT_SIZE];
    let n = bytes.len().min(EVENT_SIZE);
    e[..n].copy_from_slice(&bytes[..n]);
    let r = &e[4..];
    Some(match ne_u32(&e, 0) {
        START => Event::Start,
        STOP => Event::Stop,
        OPEN => Event::Open,
        CLOSE => Event::Close,
        OUTPUT => {
            let size = (ne_u16(r, DATA_MAX) as usize).min(DATA_MAX);
            Event::Output { data: r[..size].to_vec(), report_type: r[DATA_MAX + 2] }
        }
        GET_REPORT => {
            Event::GetReport { id: ne_u32(r, 0), report_number: r[4], report_type: r[5] }
        }
        SET_REPORT => {
            let size = (ne_u16(r, 6) as usize).min(DATA_MAX);
            Event::SetReport {
                id: ne_u32(r, 0),
                report_number: r[4],
                report_type: r[5],
                data: r[8..8 + size].to_vec(),
            }
        }
        other => Event::Other(other),
    })
}

/// A virtual HID device: an open `/dev/uhid`. Dropping it destroys the device.
pub struct Device {
    file: File,
}

impl Device {
    pub fn create(uhid: &Path, identity: &Identity) -> io::Result<Device> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC)
            .open(uhid)?;
        let mut device = Device { file };
        device.write(&create2(identity)?)?;
        Ok(device)
    }

    fn write(&mut self, event: &[u8]) -> io::Result<()> {
        let written = self.file.write(event)?;
        if written != event.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "short uhid write"));
        }
        Ok(())
    }

    pub fn input(&mut self, report: &[u8]) -> io::Result<()> {
        self.write(&input2(report))
    }

    pub fn reply_get_report(&mut self, id: u32, reply: Result<&[u8], u16>) -> io::Result<()> {
        self.write(&get_report_reply(id, reply))
    }

    pub fn reply_set_report(&mut self, id: u32, errno: u16) -> io::Result<()> {
        self.write(&set_report_reply(id, errno))
    }

    /// The next event, `None` when there is none now.
    pub fn read_event(&mut self) -> io::Result<Option<Event>> {
        let mut buffer = [0u8; EVENT_SIZE];
        match self.file.read(&mut buffer) {
            Ok(n) => Ok(parse_event(&buffer[..n])),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Closing destroys it too; saying so first is the documented way.
        let _ = self.write(&destroy());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_size_is_the_kernels() {
        assert_eq!(EVENT_SIZE, 4376);
    }

    #[test]
    fn create2_fields() {
        let e = create2(&Identity {
            name: "pad",
            phys: "miragerdp/1000/0",
            uniq: "02:4d:00:03:e8:00",
            bus: BUS_USB,
            vendor: 0x054c,
            product: 0x09cc,
            version: 0x0100,
            descriptor: &[0x05, 0x01],
        })
        .unwrap();
        assert_eq!(ne_u32(&e, 0), CREATE2);
        assert_eq!(&e[4..8], b"pad\0");
        assert_eq!(&e[132..149], b"miragerdp/1000/0\0");
        assert_eq!(ne_u16(&e, 260), 2, "rd_size");
        assert_eq!(ne_u16(&e, 262), BUS_USB);
        assert_eq!(ne_u32(&e, 264), 0x054c);
        assert_eq!(ne_u32(&e, 268), 0x09cc);
        assert_eq!(&e[280..282], &[0x05, 0x01]);
    }

    #[test]
    fn long_names_keep_their_terminating_zero() {
        let name = "x".repeat(300);
        let e = create2(&Identity {
            name: &name,
            phys: "",
            uniq: "",
            bus: 0,
            vendor: 0,
            product: 0,
            version: 0,
            descriptor: &[],
        })
        .unwrap();
        assert_eq!(e[4 + 127], 0);
        assert_eq!(e[4 + 126], b'x');
    }

    #[test]
    fn input2_and_replies() {
        let e = input2(&[1, 2, 3]);
        assert_eq!((ne_u32(&e, 0), ne_u16(&e, 4)), (INPUT2, 3));
        assert_eq!(&e[6..9], &[1, 2, 3]);
        let e = get_report_reply(77, Ok(&[0x02, 9]));
        assert_eq!((ne_u32(&e, 0), ne_u32(&e, 4), ne_u16(&e, 8), ne_u16(&e, 10)), (GET_REPORT_REPLY, 77, 0, 2));
        assert_eq!(&e[12..14], &[0x02, 9]);
        let e = get_report_reply(78, Err(EIO));
        assert_eq!((ne_u16(&e, 8), ne_u16(&e, 10)), (EIO, 0));
        let e = set_report_reply(5, EIO);
        assert_eq!((ne_u32(&e, 0), ne_u32(&e, 4), ne_u16(&e, 8)), (SET_REPORT_REPLY, 5, EIO));
    }

    #[test]
    fn parses_the_kernels_events() {
        let mut e = event(GET_REPORT);
        e[4..8].copy_from_slice(&9u32.to_ne_bytes());
        e[8] = 0x12;
        e[9] = FEATURE_REPORT;
        assert_eq!(
            parse_event(&e),
            Some(Event::GetReport { id: 9, report_number: 0x12, report_type: FEATURE_REPORT })
        );
        let mut e = event(OUTPUT);
        e[4..6].copy_from_slice(&[0x05, 0x03]);
        e[4 + DATA_MAX..6 + DATA_MAX].copy_from_slice(&2u16.to_ne_bytes());
        e[6 + DATA_MAX] = OUTPUT_REPORT;
        assert_eq!(
            parse_event(&e),
            Some(Event::Output { data: vec![0x05, 0x03], report_type: OUTPUT_REPORT })
        );
        assert_eq!(parse_event(&OPEN.to_ne_bytes()), Some(Event::Open), "a short event");
        assert_eq!(parse_event(&[1, 2]), None);
        let mut e = event(OUTPUT);
        e[4 + DATA_MAX..6 + DATA_MAX].copy_from_slice(&u16::MAX.to_ne_bytes());
        assert!(matches!(parse_event(&e), Some(Event::Output { data, .. }) if data.len() == DATA_MAX));
    }
}
