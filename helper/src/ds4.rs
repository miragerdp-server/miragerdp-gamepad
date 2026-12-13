// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! A virtual DualShock 4, second version, on USB (`054c:09cc`), as Linux's `hid-playstation`
//! reads it: every input report built from parsed fields, the feature reports it asks at probe
//! answered with the helper's own calibration, the game's output reports read back into rumble
//! and light bar. Pure: no I/O. Layouts from `hid-playstation.c` (Linux 7.0), read, not copied.

use crate::protocol::{BatteryStatus, Finger, MAX_FINGERS, MotionSample, PadState, button};

pub const VENDOR: u16 = 0x054c;
pub const PRODUCT: u16 = 0x09cc;
pub const NAME: &str = "Sony Interactive Entertainment Wireless Controller";

pub const INPUT_REPORT_ID: u8 = 0x01;
pub const INPUT_REPORT_SIZE: usize = 64;
pub const OUTPUT_REPORT_ID: u8 = 0x05;
pub const FEATURE_CALIBRATION: u8 = 0x02;
pub const FEATURE_CALIBRATION_SIZE: usize = 37;
pub const FEATURE_PAIRING_INFO: u8 = 0x12;
pub const FEATURE_PAIRING_INFO_SIZE: usize = 16;
pub const FEATURE_FIRMWARE_INFO: u8 = 0xa3;
pub const FEATURE_FIRMWARE_INFO_SIZE: usize = 49;

pub const TOUCHPAD_WIDTH: u32 = 1920;
pub const TOUCHPAD_HEIGHT: u32 = 942;

/// The report descriptor: the reports' ids and sizes only, as vendor bytes. `hid-playstation`
/// starts the device with `HID_CONNECT_HIDRAW` and reads the reports at fixed offsets, so no
/// field needs describing; HID's core needs each report id declared, at its size.
#[rustfmt::skip]
pub const REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x05,             // Usage (Game Pad)
    0xa1, 0x01,             // Collection (Application)
    0x06, 0x00, 0xff,       //   Usage Page (Vendor 0xFF00)
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xff, 0x00,       //   Logical Maximum (255)
    0x75, 0x08,             //   Report Size (8)
    0x85, 0x01,             //   Report ID (0x01): the input report
    0x09, 0x20,             //   Usage (0x20)
    0x95, 0x3f,             //   Report Count (63)
    0x81, 0x02,             //   Input (Data, Variable, Absolute)
    0x85, 0x05,             //   Report ID (0x05): the output report
    0x09, 0x21,             //   Usage (0x21)
    0x95, 0x1f,             //   Report Count (31)
    0x91, 0x02,             //   Output (Data, Variable, Absolute)
    0x85, 0x02,             //   Report ID (0x02): calibration
    0x09, 0x24,             //   Usage (0x24)
    0x95, 0x24,             //   Report Count (36)
    0xb1, 0x02,             //   Feature (Data, Variable, Absolute)
    0x85, 0x12,             //   Report ID (0x12): pairing information, the MAC
    0x09, 0x25,             //   Usage (0x25)
    0x95, 0x0f,             //   Report Count (15)
    0xb1, 0x02,             //   Feature
    0x85, 0xa3,             //   Report ID (0xA3): firmware information
    0x09, 0x26,             //   Usage (0x26)
    0x95, 0x30,             //   Report Count (48)
    0xb1, 0x02,             //   Feature
    0xc0,                   // End Collection
];

// The helper's calibration. The gyroscope's counts are 1/16 °/s (±2048 °/s in an i16, about a
// real DS4's resolution), the accelerometer's 1/8192 g (±4 g), so the drivers' arithmetic is
// exact: `hid-playstation` scales the gyroscope by speed_2x × 1024 / (plus − minus) = 64, to its
// 1/1024 °/s, and the accelerometer by 2 × 8192 / (plus − minus) = 1, around a bias of 0.
pub const GYRO_COUNTS_PER_DEG_S: f32 = 16.0;
pub const ACCEL_COUNTS_PER_G: f32 = 8192.0;
const GYRO_SPEED: i16 = 540;
const GYRO_PLUS: i16 = GYRO_SPEED * 16;
const ACCEL_PLUS: i16 = 8192;
pub const STANDARD_GRAVITY: f32 = 9.80665;

/// A MAC address for a virtual controller, as it is written (`02:…`): locally administered,
/// unique per user and slot, since `hid-playstation` refuses a second device with the same.
pub fn mac_address(uid: u32, slot: u8) -> [u8; 6] {
    let u = uid.to_be_bytes();
    [0x02, 0x4d, u[1], u[2], u[3], slot]
}

/// The feature report `hid-playstation`, Steam or SDL ask for, or `None` for one a DS4 on USB
/// wouldn't answer here.
pub fn feature_report(report_id: u8, mac: [u8; 6]) -> Option<Vec<u8>> {
    match report_id {
        FEATURE_CALIBRATION => {
            let mut r = vec![0u8; FEATURE_CALIBRATION_SIZE];
            r[0] = FEATURE_CALIBRATION;
            // 1..7: the gyroscope's biases, 0. 7..19, USB's order: pitch, yaw, roll, each plus
            // then minus.
            for (i, v) in [GYRO_PLUS, -GYRO_PLUS].repeat(3).into_iter().enumerate() {
                r[7 + 2 * i..9 + 2 * i].copy_from_slice(&v.to_le_bytes());
            }
            r[19..21].copy_from_slice(&GYRO_SPEED.to_le_bytes());
            r[21..23].copy_from_slice(&GYRO_SPEED.to_le_bytes());
            // 23..35: the accelerometer's x, y, z, each plus then minus.
            for (i, v) in [ACCEL_PLUS, -ACCEL_PLUS].repeat(3).into_iter().enumerate() {
                r[23 + 2 * i..25 + 2 * i].copy_from_slice(&v.to_le_bytes());
            }
            Some(r)
        }
        FEATURE_PAIRING_INFO => {
            let mut r = vec![0u8; FEATURE_PAIRING_INFO_SIZE];
            r[0] = FEATURE_PAIRING_INFO;
            // Least significant byte first: the kernel prints it reversed (`%pMR`).
            for (i, byte) in mac.iter().rev().enumerate() {
                r[1 + i] = *byte;
            }
            Some(r)
        }
        FEATURE_FIRMWARE_INFO => {
            let mut r = vec![0u8; FEATURE_FIRMWARE_INFO_SIZE];
            r[0] = FEATURE_FIRMWARE_INFO;
            let built = b"MirageRDP virtual";
            r[1..1 + built.len()].copy_from_slice(built);
            r[35..37].copy_from_slice(&0x0100u16.to_le_bytes()); // hardware version
            r[41..43].copy_from_slice(&0x0001u16.to_le_bytes()); // firmware version
            Some(r)
        }
        _ => None,
    }
}

/// A stick axis, −32768 to 32767, to the DS4's byte, 128 centred.
fn stick(value: i16) -> u8 {
    ((value as i32 + 32768) >> 8) as u8
}

/// The d-pad's buttons to the DS4's hat: 0 up, clockwise to 7 up-left, 8 centred. Opposite
/// directions held together cancel out.
fn hat(buttons: u32) -> u8 {
    let up = buttons & button::DPAD_UP != 0;
    let down = buttons & button::DPAD_DOWN != 0;
    let left = buttons & button::DPAD_LEFT != 0;
    let right = buttons & button::DPAD_RIGHT != 0;
    let vertical = up as i8 - down as i8;
    let horizontal = right as i8 - left as i8;
    match (vertical, horizontal) {
        (1, 0) => 0,
        (1, 1) => 1,
        (0, 1) => 2,
        (-1, 1) => 3,
        (-1, 0) => 4,
        (-1, -1) => 5,
        (0, -1) => 6,
        (1, -1) => 7,
        _ => 8,
    }
}

fn clamp_i16(value: f32) -> i16 {
    value.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

/// rad/s to the helper's gyroscope counts.
pub fn gyro_counts(rad_per_s: f32) -> i16 {
    clamp_i16(rad_per_s.to_degrees() * GYRO_COUNTS_PER_DEG_S)
}

/// m/s² to the helper's accelerometer counts.
pub fn accel_counts(m_per_s2: f32) -> i16 {
    clamp_i16(m_per_s2 / STANDARD_GRAVITY * ACCEL_COUNTS_PER_G)
}

/// A touch coordinate, 0 to 65535, to the pad's 0 to `size` − 1.
fn touch_coordinate(value: u16, size: u32) -> u16 {
    ((value as u32 * (size - 1) + 32767) / 65535) as u16
}

/// One virtual DS4's current state, from which every input report is built.
#[derive(Clone, Debug)]
pub struct Ds4 {
    state: PadState,
    gyro: [i16; 3],
    accel: [i16; 3],
    fingers: Vec<Finger>,
    battery: (BatteryStatus, Option<u8>),
    /// Microseconds, the client's clock: the latest message's.
    timestamp_us: u32,
    /// The input report's 6-bit counter.
    report_counter: u8,
    /// The touch report's counter.
    touch_counter: u8,
}

impl Default for Ds4 {
    fn default() -> Self {
        Self::new()
    }
}

impl Ds4 {
    pub fn new() -> Self {
        Ds4 {
            state: PadState::default(),
            gyro: [0; 3],
            accel: Self::at_rest(),
            fingers: Vec::new(),
            battery: (BatteryStatus::Unknown, None),
            timestamp_us: 0,
            report_counter: 0,
            touch_counter: 0,
        }
    }

    /// Held flat and still: gravity on y.
    fn at_rest() -> [i16; 3] {
        [0, ACCEL_COUNTS_PER_G as i16, 0]
    }

    pub fn set_state(&mut self, state: PadState, timestamp_us: u32) {
        self.state = state;
        self.timestamp_us = timestamp_us;
    }

    pub fn set_motion(&mut self, sample: MotionSample, timestamp_us: u32) {
        self.gyro = sample.gyro.map(gyro_counts);
        self.accel = sample.accel.map(accel_counts);
        self.timestamp_us = timestamp_us;
    }

    pub fn set_touch(&mut self, fingers: &[Finger], timestamp_us: u32) {
        self.fingers = fingers.iter().take(MAX_FINGERS).copied().collect();
        self.timestamp_us = timestamp_us;
    }

    pub fn set_battery(&mut self, status: BatteryStatus, level: Option<u8>) {
        self.battery = (status, level);
    }

    /// Everything released (a connection gone): sticks centred, buttons up, triggers at rest,
    /// still, no finger on the pad.
    pub fn release(&mut self) {
        self.state = PadState::default();
        self.gyro = [0; 3];
        self.accel = Self::at_rest();
        self.fingers.clear();
    }

    /// The battery byte: capacity in tenths, the cable's bit when charging or wired.
    fn status0(&self) -> u8 {
        const CABLE: u8 = 0x10;
        const FULL: u8 = 11;
        let tenths = |level: Option<u8>| level.map_or(10, |l| (l / 10).min(10));
        match self.battery {
            (BatteryStatus::Discharging, level) => tenths(level),
            (BatteryStatus::Charging, level) => CABLE | tenths(level),
            (BatteryStatus::Full | BatteryStatus::WiredWithoutBattery | BatteryStatus::Unknown, _) => {
                CABLE | FULL
            }
        }
    }

    /// The next input report (USB, id 0x01, 64 bytes); each call advances the counters.
    pub fn input_report(&mut self) -> [u8; INPUT_REPORT_SIZE] {
        let s = &self.state;
        let b = s.buttons;
        let bit = |mask: u32, value: u8| if b & mask != 0 { value } else { 0 };
        let mut r = [0u8; INPUT_REPORT_SIZE];
        r[0] = INPUT_REPORT_ID;
        r[1] = stick(s.left_x);
        r[2] = stick(s.left_y);
        r[3] = stick(s.right_x);
        r[4] = stick(s.right_y);
        let left_trigger = (s.left_trigger >> 8) as u8;
        let right_trigger = (s.right_trigger >> 8) as u8;
        r[5] = hat(b)
            | bit(button::WEST, 1 << 4)
            | bit(button::SOUTH, 1 << 5)
            | bit(button::EAST, 1 << 6)
            | bit(button::NORTH, 1 << 7);
        r[6] = bit(button::LEFT_SHOULDER, 1 << 0)
            | bit(button::RIGHT_SHOULDER, 1 << 1)
            | if left_trigger > 0 { 1 << 2 } else { 0 }
            | if right_trigger > 0 { 1 << 3 } else { 0 }
            | bit(button::BACK, 1 << 4)
            | bit(button::START, 1 << 5)
            | bit(button::LEFT_STICK, 1 << 6)
            | bit(button::RIGHT_STICK, 1 << 7);
        r[7] = bit(button::GUIDE, 1 << 0) | bit(button::TOUCHPAD, 1 << 1) | (self.report_counter << 2);
        self.report_counter = (self.report_counter + 1) & 0x3f;
        r[8] = left_trigger;
        r[9] = right_trigger;
        // The sensors' timestamp, in units of 16/3 µs.
        let sensor_time = ((self.timestamp_us as u64 * 3) / 16) as u16;
        r[10..12].copy_from_slice(&sensor_time.to_le_bytes());
        for i in 0..3 {
            r[13 + 2 * i..15 + 2 * i].copy_from_slice(&self.gyro[i].to_le_bytes());
            r[19 + 2 * i..21 + 2 * i].copy_from_slice(&self.accel[i].to_le_bytes());
        }
        r[30] = self.status0();
        // One touch report: its counter, then two points, each a contact byte (bit 7 set when
        // no finger, else the finger's id) and 12-bit x and y.
        r[33] = 1;
        r[34] = self.touch_counter;
        self.touch_counter = self.touch_counter.wrapping_add(1);
        for point in 0..MAX_FINGERS {
            let p = 35 + 4 * point;
            match self.fingers.get(point) {
                Some(f) => {
                    let x = touch_coordinate(f.x, TOUCHPAD_WIDTH);
                    let y = touch_coordinate(f.y, TOUCHPAD_HEIGHT);
                    r[p] = f.finger & 0x7f;
                    r[p + 1] = x as u8;
                    r[p + 2] = ((x >> 8) as u8 & 0x0f) | ((y as u8 & 0x0f) << 4);
                    r[p + 3] = (y >> 4) as u8;
                }
                None => r[p] = 0x80,
            }
        }
        r
    }
}

/// What a game's output report asks for; each part only when the report's flags say so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputUpdate {
    /// The heavy (left) and light (right) motors, 0 to 65535, as the protocol's `Rumble`.
    pub rumble: Option<(u16, u16)>,
    pub light_bar: Option<(u8, u8, u8)>,
}

/// Reads an output report (USB, id 0x05) from `hid-playstation`, Steam or SDL. `None` for any
/// other report, or one too short.
pub fn parse_output_report(data: &[u8]) -> Option<OutputUpdate> {
    const MOTOR: u8 = 0x01;
    const LED: u8 = 0x02;
    if data.len() < 9 || data[0] != OUTPUT_REPORT_ID {
        return None;
    }
    let flags = data[1];
    let scale = |v: u8| v as u16 * 257;
    Some(OutputUpdate {
        rumble: (flags & MOTOR != 0).then(|| (scale(data[5]), scale(data[4]))),
        light_bar: (flags & LED != 0).then(|| (data[6], data[7], data[8])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel's `mult_frac (x, numer, denom)`.
    fn mult_frac(x: i64, numer: i64, denom: i64) -> i64 {
        let q = x / denom;
        let r = x % denom;
        q * numer + r * numer / denom
    }

    fn le16(r: &[u8], at: usize) -> i16 {
        i16::from_le_bytes([r[at], r[at + 1]])
    }

    #[test]
    fn descriptor_declares_each_report_at_its_size() {
        // (report id, main item, count) after each Report ID item.
        let d = REPORT_DESCRIPTOR;
        let mut reports = Vec::new();
        let mut i = 0;
        while i < d.len() {
            if d[i] == 0x85 {
                let id = d[i + 1];
                let count = d[i + 5];
                let kind = d[i + 6];
                reports.push((id, kind, count as usize));
            }
            i += 1;
        }
        assert_eq!(
            reports,
            vec![
                (INPUT_REPORT_ID, 0x81, INPUT_REPORT_SIZE - 1),
                (OUTPUT_REPORT_ID, 0x91, 31),
                (FEATURE_CALIBRATION, 0xb1, FEATURE_CALIBRATION_SIZE - 1),
                (FEATURE_PAIRING_INFO, 0xb1, FEATURE_PAIRING_INFO_SIZE - 1),
                (FEATURE_FIRMWARE_INFO, 0xb1, FEATURE_FIRMWARE_INFO_SIZE - 1),
            ]
        );
    }

    #[test]
    fn neutral_report() {
        let r = Ds4::new().input_report();
        assert_eq!(r[0], 0x01);
        assert_eq!(&r[1..5], &[128, 128, 128, 128]);
        assert_eq!(r[5], 8, "hat centred, no face button");
        assert_eq!(&r[6..10], &[0, 0, 0, 0]);
        assert_eq!(le16(&r, 21), 8192, "gravity on y");
        assert_eq!(r[33], 1);
        assert_eq!((r[35], r[39]), (0x80, 0x80), "no finger");
    }

    #[test]
    fn sticks_and_triggers() {
        let mut ds4 = Ds4::new();
        ds4.set_state(
            PadState {
                left_x: -32768,
                left_y: 32767,
                right_x: 255,
                right_y: -256,
                left_trigger: 65535,
                right_trigger: 255,
                ..Default::default()
            },
            0,
        );
        let r = ds4.input_report();
        assert_eq!(&r[1..5], &[0, 255, 128, 127]);
        assert_eq!((r[8], r[9]), (255, 0));
        assert_eq!(r[6] & 0x0c, 0x04, "L2's bit with its trigger, not R2's below one step");
    }

    #[test]
    fn every_button_lands_on_its_bit() {
        let cases: &[(u32, usize, u8)] = &[
            (button::WEST, 5, 1 << 4),
            (button::SOUTH, 5, 1 << 5),
            (button::EAST, 5, 1 << 6),
            (button::NORTH, 5, 1 << 7),
            (button::LEFT_SHOULDER, 6, 1 << 0),
            (button::RIGHT_SHOULDER, 6, 1 << 1),
            (button::BACK, 6, 1 << 4),
            (button::START, 6, 1 << 5),
            (button::LEFT_STICK, 6, 1 << 6),
            (button::RIGHT_STICK, 6, 1 << 7),
            (button::GUIDE, 7, 1 << 0),
            (button::TOUCHPAD, 7, 1 << 1),
        ];
        for &(mask, byte, bit) in cases {
            let mut ds4 = Ds4::new();
            ds4.set_state(PadState { buttons: mask, ..Default::default() }, 0);
            let r = ds4.input_report();
            assert_eq!(r[byte], bit | if byte == 5 { 8 } else { 0 }, "button {mask:#x}");
        }
    }

    #[test]
    fn hat_directions() {
        use button::{DPAD_DOWN as D, DPAD_LEFT as L, DPAD_RIGHT as R, DPAD_UP as U};
        let cases = [
            (0, 8), (U, 0), (U | R, 1), (R, 2), (D | R, 3), (D, 4), (D | L, 5), (L, 6),
            (U | L, 7), (U | D, 8), (L | R, 8), (U | D | L, 6), (U | D | L | R, 8),
        ];
        for (buttons, expected) in cases {
            assert_eq!(hat(buttons), expected, "{buttons:#x}");
        }
    }

    #[test]
    fn counters_advance_and_wrap() {
        let mut ds4 = Ds4::new();
        let first = ds4.input_report();
        let second = ds4.input_report();
        assert_eq!((first[7] >> 2, second[7] >> 2), (0, 1));
        assert_eq!((first[34], second[34]), (0, 1));
        for _ in 0..62 {
            ds4.input_report();
        }
        assert_eq!(ds4.input_report()[7] >> 2, 0);
    }

    #[test]
    fn calibration_makes_the_kernels_arithmetic_exact() {
        let r = feature_report(FEATURE_CALIBRATION, [0; 6]).unwrap();
        assert_eq!((r.len(), r[0]), (37, 0x02));
        // hid-playstation's USB parse, as `dualshock4_get_calibration_data`.
        let bias = [le16(&r, 1), le16(&r, 3), le16(&r, 5)];
        let plus = [le16(&r, 7), le16(&r, 11), le16(&r, 15)];
        let minus = [le16(&r, 9), le16(&r, 13), le16(&r, 17)];
        let speed_2x = le16(&r, 19) as i64 + le16(&r, 21) as i64;
        for axis in 0..3 {
            let numer = speed_2x * 1024;
            let denom = (plus[axis] as i64 - bias[axis] as i64).abs()
                + (minus[axis] as i64 - bias[axis] as i64).abs();
            // 90 °/s in counts, back as 1/1024 °/s.
            let counts = gyro_counts(90f32.to_radians()) as i64;
            assert_eq!(counts, 1440);
            assert_eq!(mult_frac(counts, numer, denom), 90 * 1024);
        }
        for axis in 0..3 {
            let a_plus = le16(&r, 23 + 4 * axis) as i64;
            let a_minus = le16(&r, 25 + 4 * axis) as i64;
            let range_2g = a_plus - a_minus;
            let bias = a_plus - range_2g / 2;
            let counts = accel_counts(-STANDARD_GRAVITY / 2.0) as i64;
            assert_eq!(mult_frac(counts - bias, 2 * 8192, range_2g), -4096, "−½ g");
        }
    }

    #[test]
    fn motion_reaches_the_report_and_clamps() {
        let mut ds4 = Ds4::new();
        let sample = MotionSample {
            gyro: [1.0f32.to_radians(), -1000.0, 0.0],
            accel: [0.0, STANDARD_GRAVITY, 100.0 * STANDARD_GRAVITY],
        };
        ds4.set_motion(sample, 16);
        let r = ds4.input_report();
        assert_eq!([le16(&r, 13), le16(&r, 15), le16(&r, 17)], [16, i16::MIN, 0]);
        assert_eq!([le16(&r, 19), le16(&r, 21), le16(&r, 23)], [0, 8192, i16::MAX]);
        assert_eq!(u16::from_le_bytes([r[10], r[11]]), 3, "16 µs is 3 units of 16/3 µs");
    }

    #[test]
    fn touch_points() {
        let mut ds4 = Ds4::new();
        ds4.set_touch(
            &[Finger { finger: 0x85, x: 65535, y: 65535 }, Finger { finger: 2, x: 0, y: 32768 }],
            0,
        );
        let r = ds4.input_report();
        // 1919 = 0x77f, 941 = 0x3ad.
        assert_eq!(&r[35..39], &[0x05, 0x7f, 0xd7, 0x3a]);
        // x 0; y 471 = 0x1d7.
        assert_eq!(&r[39..43], &[0x02, 0x00, 0x70, 0x1d]);
        ds4.set_touch(&[], 0);
        let r = ds4.input_report();
        assert_eq!((r[35], r[39]), (0x80, 0x80));
    }

    #[test]
    fn battery_byte() {
        let mut ds4 = Ds4::new();
        let mut status0 = |status, level| {
            ds4.set_battery(status, level);
            ds4.input_report()[30]
        };
        assert_eq!(status0(BatteryStatus::Discharging, Some(47)), 4);
        assert_eq!(status0(BatteryStatus::Discharging, Some(100)), 10);
        assert_eq!(status0(BatteryStatus::Charging, Some(5)), 0x10);
        assert_eq!(status0(BatteryStatus::Full, Some(100)), 0x1b);
        assert_eq!(status0(BatteryStatus::Unknown, None), 0x1b);
    }

    #[test]
    fn release_returns_to_neutral_but_keeps_the_battery() {
        let mut ds4 = Ds4::new();
        ds4.set_battery(BatteryStatus::Discharging, Some(30));
        ds4.set_state(PadState { buttons: button::SOUTH, left_x: 9000, left_trigger: 999, ..Default::default() }, 5);
        ds4.set_motion(MotionSample { gyro: [3.0; 3], accel: [1.0; 3] }, 5);
        ds4.set_touch(&[Finger { finger: 1, x: 5, y: 5 }], 5);
        ds4.release();
        let mut neutral = Ds4::new();
        neutral.set_battery(BatteryStatus::Discharging, Some(30));
        let (a, b) = (ds4.input_report(), neutral.input_report());
        assert_eq!(a[1..7], b[1..7]);
        assert_eq!(a[8..10], b[8..10]);
        assert_eq!(a[13..31], b[13..31]);
        assert_eq!(a[35..43], b[35..43]);
    }

    #[test]
    fn pairing_info_carries_the_mac_reversed() {
        let mac = mac_address(1000, 2);
        assert_eq!(mac, [0x02, 0x4d, 0x00, 0x03, 0xe8, 0x02]);
        let r = feature_report(FEATURE_PAIRING_INFO, mac).unwrap();
        assert_eq!(r.len(), 16);
        assert_eq!(&r[..7], &[0x12, 0x02, 0xe8, 0x03, 0x00, 0x4d, 0x02]);
        assert_ne!(mac_address(1000, 1), mac_address(1001, 1));
    }

    #[test]
    fn firmware_info_and_unknown_features() {
        let r = feature_report(FEATURE_FIRMWARE_INFO, [0; 6]).unwrap();
        assert_eq!((r.len(), r[0]), (49, 0xa3));
        assert_eq!(feature_report(0x81, [0; 6]), None);
    }

    #[test]
    fn output_reports() {
        let mut usb = [0u8; 32];
        usb[0] = 0x05;
        usb[1] = 0x03;
        usb[4] = 0x10; // light (right) motor
        usb[5] = 0xff; // heavy (left) motor
        usb[6..9].copy_from_slice(&[1, 2, 3]);
        assert_eq!(
            parse_output_report(&usb),
            Some(OutputUpdate { rumble: Some((65535, 0x1010)), light_bar: Some((1, 2, 3)) })
        );
        usb[1] = 0x02;
        assert_eq!(
            parse_output_report(&usb),
            Some(OutputUpdate { rumble: None, light_bar: Some((1, 2, 3)) })
        );
        usb[0] = 0x11;
        assert_eq!(parse_output_report(&usb), None);
        assert_eq!(parse_output_report(&[0x05, 0x01]), None);
    }
}
