// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The `MirageRDP::Gamepad` protocol, version 1.0 (doc/protocol.md): the client's
//! messages parsed, the server's encoded. Pure: no I/O.

pub const MAJOR: u8 = 1;
pub const MINOR: u8 = 0;

/// The largest message either side may send (the protocol's limit, an RDP client's usual one).
pub const MAX_MESSAGE_SIZE: usize = 64 * 1024;

/// The highest controller id a client may use; 255 is reserved.
pub const MAX_CONTROLLER_ID: u8 = 254;

/// The most fingers a `Touch` message carries.
pub const MAX_FINGERS: usize = 2;

pub mod client_type {
    pub const HELLO: u8 = 0x01;
    pub const ARRIVAL: u8 = 0x10;
    pub const REMOVAL: u8 = 0x11;
    pub const STATE: u8 = 0x12;
    pub const MOTION: u8 = 0x13;
    pub const TOUCH: u8 = 0x14;
    pub const BATTERY: u8 = 0x15;
}

pub mod server_type {
    pub const HELLO: u8 = 0x81;
    pub const ATTACHED: u8 = 0x90;
    pub const REFUSED: u8 = 0x91;
    pub const RUMBLE: u8 = 0x92;
    pub const LIGHT_BAR: u8 = 0x93;
}

/// `Arrival`'s capability bits; `Attached`'s feedback uses bits 0 and 1.
pub mod capability {
    pub const RUMBLE: u32 = 1 << 0;
    pub const LIGHT_BAR: u32 = 1 << 1;
    pub const TOUCHPAD: u32 = 1 << 2;
    pub const GYRO: u32 = 1 << 3;
    pub const ACCEL: u32 = 1 << 4;
    pub const BATTERY: u32 = 1 << 5;
    pub const ANALOG_TRIGGERS: u32 = 1 << 6;
}

/// `State`'s button bits, by position (SDL 3's numbering).
pub mod button {
    pub const SOUTH: u32 = 1 << 0;
    pub const EAST: u32 = 1 << 1;
    pub const WEST: u32 = 1 << 2;
    pub const NORTH: u32 = 1 << 3;
    pub const BACK: u32 = 1 << 4;
    pub const GUIDE: u32 = 1 << 5;
    pub const START: u32 = 1 << 6;
    pub const LEFT_STICK: u32 = 1 << 7;
    pub const RIGHT_STICK: u32 = 1 << 8;
    pub const LEFT_SHOULDER: u32 = 1 << 9;
    pub const RIGHT_SHOULDER: u32 = 1 << 10;
    pub const DPAD_UP: u32 = 1 << 11;
    pub const DPAD_DOWN: u32 = 1 << 12;
    pub const DPAD_LEFT: u32 = 1 << 13;
    pub const DPAD_RIGHT: u32 = 1 << 14;
    pub const MISC1: u32 = 1 << 15;
    pub const TOUCHPAD: u32 = 1 << 20;
}

/// The emulated models, as `Attached` names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    DualShock4V2 = 1,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arrival {
    pub id: u8,
    pub vendor: u16,
    pub product: u16,
    pub capabilities: u32,
    pub name: String,
}

/// A controller's whole state, as `State` carries it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u32,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
    pub left_trigger: u16,
    pub right_trigger: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MotionSample {
    /// rad/s, SDL's axes.
    pub gyro: [f32; 3],
    /// m/s², gravity included, SDL's axes.
    pub accel: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finger {
    pub finger: u8,
    /// 0 (left edge) to 65535 (right edge).
    pub x: u16,
    /// 0 (top edge) to 65535 (bottom edge).
    pub y: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryStatus {
    Unknown,
    Discharging,
    Charging,
    Full,
    WiredWithoutBattery,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClientMessage {
    Hello { major: u8, minor: u8, name: String },
    Arrival(Arrival),
    Removal { id: u8 },
    State { id: u8, timestamp: u32, state: PadState },
    Motion { id: u8, timestamp: u32, sample: MotionSample },
    Touch { id: u8, timestamp: u32, fingers: Vec<Finger> },
    /// `level` is 0 to 100, or `None` when unknown.
    Battery { id: u8, status: BatteryStatus, level: Option<u8> },
    /// A type this version doesn't know: ignored, not an error (a newer minor version).
    Unknown { message_type: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    Empty,
    TooLarge { size: usize },
    /// A message shorter than its fields.
    TooShort { message_type: u8 },
    /// An id above `MAX_CONTROLLER_ID` (255 is reserved).
    ReservedId { message_type: u8 },
    TooManyFingers { count: u8 },
    /// A server-to-client type sent by the client.
    WrongDirection { message_type: u8 },
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "an empty message"),
            Self::TooLarge { size } => write!(f, "a message of {size} bytes, over the limit"),
            Self::TooShort { message_type } => {
                write!(f, "message 0x{message_type:02x} shorter than its fields")
            }
            Self::ReservedId { message_type } => {
                write!(f, "message 0x{message_type:02x} for the reserved controller id 255")
            }
            Self::TooManyFingers { count } => write!(f, "a touch with {count} fingers"),
            Self::WrongDirection { message_type } => {
                write!(f, "message 0x{message_type:02x} is the server's to send")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

/// Reads little-endian fields; every read checks the bounds.
struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
    message_type: u8,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], ProtocolError> {
        let end = self.position.checked_add(count);
        match end.and_then(|end| self.bytes.get(self.position..end)) {
            Some(slice) => {
                self.position += count;
                Ok(slice)
            }
            None => Err(ProtocolError::TooShort { message_type: self.message_type }),
        }
    }

    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtocolError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn i16(&mut self) -> Result<i16, ProtocolError> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, ProtocolError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A non-finite value reads as 0 (the protocol says so).
    fn f32(&mut self) -> Result<f32, ProtocolError> {
        let value = f32::from_bits(self.u32()?);
        Ok(if value.is_finite() { value } else { 0.0 })
    }

    /// A `u8` length, then UTF-8; invalid sequences are replaced, not refused.
    fn string(&mut self) -> Result<String, ProtocolError> {
        let length = self.u8()? as usize;
        Ok(String::from_utf8_lossy(self.take(length)?).into_owned())
    }

    fn id(&mut self) -> Result<u8, ProtocolError> {
        let id = self.u8()?;
        if id > MAX_CONTROLLER_ID {
            return Err(ProtocolError::ReservedId { message_type: self.message_type });
        }
        Ok(id)
    }
}

/// Parses one client message. Bytes past the fields this version knows are ignored.
pub fn parse_client_message(bytes: &[u8]) -> Result<ClientMessage, ProtocolError> {
    if bytes.len() > MAX_MESSAGE_SIZE {
        return Err(ProtocolError::TooLarge { size: bytes.len() });
    }
    let (&message_type, _) = bytes.split_first().ok_or(ProtocolError::Empty)?;
    let mut r = Reader { bytes, position: 1, message_type };
    let message = match message_type {
        client_type::HELLO => ClientMessage::Hello {
            major: r.u8()?,
            minor: r.u8()?,
            name: r.string()?,
        },
        client_type::ARRIVAL => ClientMessage::Arrival(Arrival {
            id: r.id()?,
            vendor: r.u16()?,
            product: r.u16()?,
            capabilities: r.u32()?,
            name: r.string()?,
        }),
        client_type::REMOVAL => ClientMessage::Removal { id: r.id()? },
        client_type::STATE => ClientMessage::State {
            id: r.id()?,
            timestamp: r.u32()?,
            state: PadState {
                buttons: r.u32()?,
                left_x: r.i16()?,
                left_y: r.i16()?,
                right_x: r.i16()?,
                right_y: r.i16()?,
                left_trigger: r.u16()?,
                right_trigger: r.u16()?,
            },
        },
        client_type::MOTION => ClientMessage::Motion {
            id: r.id()?,
            timestamp: r.u32()?,
            sample: MotionSample {
                gyro: [r.f32()?, r.f32()?, r.f32()?],
                accel: [r.f32()?, r.f32()?, r.f32()?],
            },
        },
        client_type::TOUCH => {
            let id = r.id()?;
            let timestamp = r.u32()?;
            let count = r.u8()?;
            if count as usize > MAX_FINGERS {
                return Err(ProtocolError::TooManyFingers { count });
            }
            let mut fingers = Vec::with_capacity(count as usize);
            for _ in 0..count {
                fingers.push(Finger { finger: r.u8()?, x: r.u16()?, y: r.u16()? });
            }
            ClientMessage::Touch { id, timestamp, fingers }
        }
        client_type::BATTERY => {
            let id = r.id()?;
            let status = match r.u8()? {
                1 => BatteryStatus::Discharging,
                2 => BatteryStatus::Charging,
                3 => BatteryStatus::Full,
                4 => BatteryStatus::WiredWithoutBattery,
                _ => BatteryStatus::Unknown,
            };
            let level = match r.u8()? {
                level @ 0..=100 => Some(level),
                _ => None,
            };
            ClientMessage::Battery { id, status, level }
        }
        0x81..=0xff => return Err(ProtocolError::WrongDirection { message_type }),
        _ => ClientMessage::Unknown { message_type },
    };
    Ok(message)
}

/// Why `Refused` refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason {
    Other = 0,
    NoFreeSlot = 1,
    CantCreateDevices = 2,
    NotAllowed = 3,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ServerMessage {
    Hello { max_controllers: u8, name: String },
    Attached { id: u8, slot: u8, model: Model, feedback: u32, name: String },
    Refused { id: u8, reason: RefusalReason, message: String },
    Rumble { id: u8, low: u16, high: u16 },
    LightBar { id: u8, red: u8, green: u8, blue: u8 },
}

/// A `string`: a `u8` length, then UTF-8, cut at a character boundary to fit 255 bytes.
fn push_string(out: &mut Vec<u8>, text: &str) {
    let mut end = text.len().min(255);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push(end as u8);
    out.extend_from_slice(&text.as_bytes()[..end]);
}

impl ServerMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16);
        match self {
            Self::Hello { max_controllers, name } => {
                out.extend_from_slice(&[server_type::HELLO, MAJOR, MINOR, *max_controllers]);
                push_string(&mut out, name);
            }
            Self::Attached { id, slot, model, feedback, name } => {
                out.extend_from_slice(&[server_type::ATTACHED, *id, *slot, *model as u8]);
                out.extend_from_slice(&feedback.to_le_bytes());
                push_string(&mut out, name);
            }
            Self::Refused { id, reason, message } => {
                out.extend_from_slice(&[server_type::REFUSED, *id, *reason as u8]);
                push_string(&mut out, message);
            }
            Self::Rumble { id, low, high } => {
                out.extend_from_slice(&[server_type::RUMBLE, *id]);
                out.extend_from_slice(&low.to_le_bytes());
                out.extend_from_slice(&high.to_le_bytes());
            }
            Self::LightBar { id, red, green, blue } => {
                out.extend_from_slice(&[server_type::LIGHT_BAR, *id, *red, *green, *blue]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_bytes() -> Vec<u8> {
        let mut b = vec![client_type::STATE, 3];
        b.extend_from_slice(&1_000_000u32.to_le_bytes());
        b.extend_from_slice(&(button::SOUTH | button::DPAD_UP).to_le_bytes());
        for v in [-32768i16, 32767, 0, -1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&65535u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b
    }

    #[test]
    fn parses_hello() {
        let mut b = vec![client_type::HELLO, 1, 0, 3];
        b.extend_from_slice(b"Mac");
        assert_eq!(
            parse_client_message(&b),
            Ok(ClientMessage::Hello { major: 1, minor: 0, name: "Mac".into() })
        );
    }

    #[test]
    fn parses_arrival() {
        let mut b = vec![client_type::ARRIVAL, 7, 0x4c, 0x05, 0xcc, 0x09];
        b.extend_from_slice(&(capability::RUMBLE | capability::GYRO).to_le_bytes());
        b.push(19);
        b.extend_from_slice(b"Wireless Controller");
        assert_eq!(
            parse_client_message(&b),
            Ok(ClientMessage::Arrival(Arrival {
                id: 7,
                vendor: 0x054c,
                product: 0x09cc,
                capabilities: capability::RUMBLE | capability::GYRO,
                name: "Wireless Controller".into(),
            }))
        );
    }

    #[test]
    fn parses_state() {
        assert_eq!(
            parse_client_message(&state_bytes()),
            Ok(ClientMessage::State {
                id: 3,
                timestamp: 1_000_000,
                state: PadState {
                    buttons: button::SOUTH | button::DPAD_UP,
                    left_x: -32768,
                    left_y: 32767,
                    right_x: 0,
                    right_y: -1,
                    left_trigger: 65535,
                    right_trigger: 0,
                },
            })
        );
    }

    #[test]
    fn ignores_trailing_bytes_of_a_newer_minor_version() {
        let mut b = state_bytes();
        let expected = parse_client_message(&b).unwrap();
        b.extend_from_slice(&[1, 2, 3]);
        assert_eq!(parse_client_message(&b), Ok(expected));
    }

    #[test]
    fn refuses_every_truncation() {
        let b = state_bytes();
        for length in 1..b.len() {
            assert_eq!(
                parse_client_message(&b[..length]),
                Err(ProtocolError::TooShort { message_type: client_type::STATE }),
                "length {length}"
            );
        }
    }

    #[test]
    fn refuses_a_string_longer_than_the_message() {
        let b = [client_type::HELLO, 1, 0, 10, b'a'];
        assert_eq!(
            parse_client_message(&b),
            Err(ProtocolError::TooShort { message_type: client_type::HELLO })
        );
    }

    #[test]
    fn replaces_invalid_utf8() {
        let b = [client_type::HELLO, 1, 0, 2, 0xff, b'a'];
        assert_eq!(
            parse_client_message(&b),
            Ok(ClientMessage::Hello { major: 1, minor: 0, name: "\u{fffd}a".into() })
        );
    }

    #[test]
    fn unknown_types_are_ignored_and_server_types_refused() {
        assert_eq!(
            parse_client_message(&[0x42, 1, 2]),
            Ok(ClientMessage::Unknown { message_type: 0x42 })
        );
        assert_eq!(
            parse_client_message(&[server_type::RUMBLE, 0, 0, 0, 0, 0]),
            Err(ProtocolError::WrongDirection { message_type: server_type::RUMBLE })
        );
    }

    #[test]
    fn refuses_empty_oversized_and_reserved_id() {
        assert_eq!(parse_client_message(&[]), Err(ProtocolError::Empty));
        let big = vec![client_type::REMOVAL; MAX_MESSAGE_SIZE + 1];
        assert_eq!(
            parse_client_message(&big),
            Err(ProtocolError::TooLarge { size: MAX_MESSAGE_SIZE + 1 })
        );
        assert_eq!(
            parse_client_message(&[client_type::REMOVAL, 255]),
            Err(ProtocolError::ReservedId { message_type: client_type::REMOVAL })
        );
    }

    #[test]
    fn motion_reads_non_finite_as_zero() {
        let mut b = vec![client_type::MOTION, 0];
        b.extend_from_slice(&5u32.to_le_bytes());
        for v in [1.5f32, f32::NAN, f32::INFINITY, -2.0, 9.80665, f32::NEG_INFINITY] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(
            parse_client_message(&b),
            Ok(ClientMessage::Motion {
                id: 0,
                timestamp: 5,
                sample: MotionSample { gyro: [1.5, 0.0, 0.0], accel: [-2.0, 9.80665, 0.0] },
            })
        );
    }

    #[test]
    fn touch_fingers_and_their_limit() {
        let mut b = vec![client_type::TOUCH, 1];
        b.extend_from_slice(&9u32.to_le_bytes());
        b.extend_from_slice(&[2, 4, 0x34, 0x12, 0xff, 0xff, 5, 0, 0, 0, 0]);
        assert_eq!(
            parse_client_message(&b),
            Ok(ClientMessage::Touch {
                id: 1,
                timestamp: 9,
                fingers: vec![
                    Finger { finger: 4, x: 0x1234, y: 0xffff },
                    Finger { finger: 5, x: 0, y: 0 },
                ],
            })
        );
        b[6] = 3;
        assert_eq!(parse_client_message(&b), Err(ProtocolError::TooManyFingers { count: 3 }));
    }

    #[test]
    fn battery_unknown_values() {
        assert_eq!(
            parse_client_message(&[client_type::BATTERY, 2, 9, 255]),
            Ok(ClientMessage::Battery { id: 2, status: BatteryStatus::Unknown, level: None })
        );
        assert_eq!(
            parse_client_message(&[client_type::BATTERY, 2, 2, 40]),
            Ok(ClientMessage::Battery { id: 2, status: BatteryStatus::Charging, level: Some(40) })
        );
    }

    #[test]
    fn encodes_server_messages() {
        assert_eq!(
            ServerMessage::Hello { max_controllers: 4, name: "r".into() }.encode(),
            vec![0x81, 1, 0, 4, 1, b'r']
        );
        assert_eq!(
            ServerMessage::Attached {
                id: 7,
                slot: 2,
                model: Model::DualShock4V2,
                feedback: capability::RUMBLE | capability::LIGHT_BAR,
                name: "DS4".into(),
            }
            .encode(),
            vec![0x90, 7, 2, 1, 3, 0, 0, 0, 3, b'D', b'S', b'4']
        );
        assert_eq!(
            ServerMessage::Refused { id: 1, reason: RefusalReason::NoFreeSlot, message: String::new() }
                .encode(),
            vec![0x91, 1, 1, 0]
        );
        assert_eq!(
            ServerMessage::Rumble { id: 0, low: 0x0102, high: 0xffff }.encode(),
            vec![0x92, 0, 2, 1, 0xff, 0xff]
        );
        assert_eq!(
            ServerMessage::LightBar { id: 3, red: 1, green: 2, blue: 3 }.encode(),
            vec![0x93, 3, 1, 2, 3]
        );
    }

    #[test]
    fn long_strings_are_cut_at_a_character_boundary() {
        let name = "é".repeat(200); // 400 bytes
        let encoded = ServerMessage::Hello { max_controllers: 1, name }.encode();
        assert_eq!(encoded[4], 254);
        assert!(std::str::from_utf8(&encoded[5..]).is_ok());
    }
}
