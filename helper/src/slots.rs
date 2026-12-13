// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! One user's player slots. A slot is a virtual device that lives until the user logs out:
//! when a connection ends, its slots are released (the devices stay, idle), and the next
//! connection's controllers take free slots in order, player 1 first. A controller of another
//! model takes a free slot by replacing its device. Pure: no devices, only the rules.

use crate::protocol::Model;

/// The most controllers one user has at once.
pub const MAX_SLOTS_PER_USER: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub model: Model,
    /// Held by a controller of a connection now.
    pub in_use: bool,
    /// The game's last light bar, sent again to the controller that takes the slot.
    pub light_bar: Option<(u8, u8, u8)>,
    /// The game's last rumble (heavy, light), likewise.
    pub rumble: (u16, u16),
}

/// How a controller got its slot; the index is the player number less one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// A free slot of the same model: its device is taken over as it is.
    Reused(usize),
    /// A free slot of another model: its device is replaced, the game's feedback forgotten.
    Replaced(usize),
    /// A new slot, with a new device.
    Added(usize),
}

impl Claim {
    pub fn index(self) -> usize {
        match self {
            Claim::Reused(i) | Claim::Replaced(i) | Claim::Added(i) => i,
        }
    }
}

#[derive(Clone, Debug)]
pub struct UserSlots {
    max: usize,
    slots: Vec<Slot>,
}

impl Default for UserSlots {
    fn default() -> Self {
        Self::new(MAX_SLOTS_PER_USER)
    }
}

impl UserSlots {
    pub fn new(max: usize) -> Self {
        UserSlots { max, slots: Vec::new() }
    }

    pub fn max(&self) -> usize {
        self.max
    }

    pub fn get(&self, index: usize) -> Option<&Slot> {
        self.slots.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Slot> {
        self.slots.get_mut(index)
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// A slot for a controller of `model`: the lowest free one, else a new one, else `None`
    /// (all taken).
    pub fn claim(&mut self, model: Model) -> Option<Claim> {
        if let Some(index) = self.slots.iter().position(|s| !s.in_use) {
            let slot = &mut self.slots[index];
            slot.in_use = true;
            if slot.model == model {
                return Some(Claim::Reused(index));
            }
            *slot = Slot { model, in_use: true, light_bar: None, rumble: (0, 0) };
            return Some(Claim::Replaced(index));
        }
        if self.slots.len() < self.max {
            self.slots.push(Slot { model, in_use: true, light_bar: None, rumble: (0, 0) });
            return Some(Claim::Added(self.slots.len() - 1));
        }
        None
    }

    /// The controller holding the slot left (removed, or its connection ended). The device
    /// and the game's feedback stay for the next controller.
    pub fn release(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.in_use = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DS4: Model = Model::DualShock4V2;

    #[test]
    fn slots_fill_in_order_up_to_the_cap() {
        let mut slots = UserSlots::new(2);
        assert_eq!(slots.claim(DS4), Some(Claim::Added(0)));
        assert_eq!(slots.claim(DS4), Some(Claim::Added(1)));
        assert_eq!(slots.claim(DS4), None);
        assert_eq!(slots.len(), 2);
    }

    #[test]
    fn a_takeover_takes_the_slots_in_order() {
        let mut slots = UserSlots::new(4);
        for _ in 0..3 {
            slots.claim(DS4);
        }
        slots.get_mut(1).unwrap().light_bar = Some((0, 0, 255));
        // The connection ends: all three released, the devices kept.
        for i in 0..3 {
            slots.release(i);
        }
        assert_eq!(slots.len(), 3);
        // The next connection brings two: players 1 and 2, the same devices.
        assert_eq!(slots.claim(DS4), Some(Claim::Reused(0)));
        assert_eq!(slots.claim(DS4), Some(Claim::Reused(1)));
        assert_eq!(slots.get(1).unwrap().light_bar, Some((0, 0, 255)), "the game's colour kept");
        assert!(!slots.get(2).unwrap().in_use);
    }

    #[test]
    fn a_removed_controllers_slot_goes_to_the_next_arrival() {
        let mut slots = UserSlots::new(4);
        slots.claim(DS4);
        slots.claim(DS4);
        slots.release(0);
        assert_eq!(slots.claim(DS4), Some(Claim::Reused(0)));
        assert_eq!(slots.claim(DS4), Some(Claim::Added(2)));
    }

    #[test]
    fn releasing_twice_or_out_of_range_is_harmless() {
        let mut slots = UserSlots::new(1);
        slots.claim(DS4);
        slots.release(0);
        slots.release(0);
        slots.release(7);
        assert_eq!(slots.claim(DS4), Some(Claim::Reused(0)));
    }
}
