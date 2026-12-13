// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The `phys` each virtual device carries, `miragerdp/<uid>/<slot>`: the udev rules recognise
//! our devices by it and give each to its user, through `--udev-owner`. Pure.

const PREFIX: &str = "miragerdp/";

pub fn format(uid: u32, slot: usize) -> String {
    format!("{PREFIX}{uid}/{slot}")
}

/// Plain decimal digits only: no sign, no spaces, no leading zeros, nothing after.
fn number(text: &str) -> Option<u64> {
    let valid = !text.is_empty()
        && text.len() <= 10
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if valid { text.parse().ok() } else { None }
}

/// The user and slot of one of our devices' `phys`, or `None` for anything else.
pub fn parse(phys: &str) -> Option<(u32, usize)> {
    let rest = phys.strip_prefix(PREFIX)?;
    let (uid, slot) = rest.split_once('/')?;
    let uid = u32::try_from(number(uid)?).ok()?;
    let slot = usize::try_from(number(slot)?).ok()?;
    Some((uid, slot))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        assert_eq!(format(1000, 2), "miragerdp/1000/2");
        assert_eq!(parse(&format(1000, 2)), Some((1000, 2)));
        assert_eq!(parse(&format(u32::MAX, 0)), Some((u32::MAX, 0)));
    }

    #[test]
    fn anything_else_is_refused() {
        for phys in [
            "",
            "miragerdp/",
            "miragerdp/1000",
            "miragerdp/1000/",
            "miragerdp//0",
            "miragerdp/1000/0/1",
            "miragerdp/+1000/0",
            "miragerdp/ 1000/0",
            "miragerdp/01000/0",
            "miragerdp/4294967296/0",
            "miragerdp/1000/0;id",
            "usb-0000:00:14.0-1/input0",
            "Miragerdp/1000/0",
        ] {
            assert_eq!(parse(phys), None, "{phys:?}");
        }
    }
}
