// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The framing on a handed-over socket (doc/handover.md), gnome-remote-desktop's channel door's:
//! a 32-bit big-endian length, then the message. Pure.

use crate::protocol::MAX_MESSAGE_SIZE;

#[derive(Debug, PartialEq, Eq)]
pub struct FrameTooLarge(pub usize);

/// Accumulates bytes read from the channel's socket and cuts them into messages.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole message, `None` until one is complete.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameTooLarge> {
        let Some(header) = self.buffer.get(..4) else {
            return Ok(None);
        };
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if length > MAX_MESSAGE_SIZE {
            return Err(FrameTooLarge(length));
        }
        if self.buffer.len() < 4 + length {
            return Ok(None);
        }
        let frame = self.buffer[4..4 + length].to_vec();
        self.buffer.drain(..4 + length);
        Ok(Some(frame))
    }

    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }
}

pub fn encode_frame(message: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + message.len());
    out.extend_from_slice(&(message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_anywhere_come_out_whole() {
        let mut stream = encode_frame(b"abc");
        stream.extend(encode_frame(b""));
        stream.extend(encode_frame(&[7; 300]));
        for split in 0..stream.len() {
            let mut d = FrameDecoder::default();
            let mut frames = Vec::new();
            for part in [&stream[..split], &stream[split..]] {
                d.push(part);
                while let Some(f) = d.next_frame().unwrap() {
                    frames.push(f);
                }
            }
            assert_eq!(frames, vec![b"abc".to_vec(), vec![], vec![7; 300]], "split {split}");
            assert_eq!(d.buffered(), 0);
        }
    }

    #[test]
    fn a_frame_over_the_limit_is_refused_from_its_header() {
        let mut d = FrameDecoder::default();
        d.push(&((MAX_MESSAGE_SIZE + 1) as u32).to_be_bytes());
        assert_eq!(d.next_frame(), Err(FrameTooLarge(MAX_MESSAGE_SIZE + 1)));
    }
}
