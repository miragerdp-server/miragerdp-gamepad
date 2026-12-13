// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! One user's controllers: the protocol's state machine over all the user's connections, its
//! slots and their virtual devices. Pure: it takes events (a connection opened, a message, a
//! connection closed, a device's output report) and returns actions for the I/O to carry out.

use std::collections::{BTreeMap, HashMap};

use crate::ds4::{self, Ds4, INPUT_REPORT_SIZE};
use crate::protocol::{
    self, ClientMessage, Model, RefusalReason, ServerMessage, capability, parse_client_message,
};
use crate::slots::{Claim, UserSlots};

/// The I/O's name for one channel (one RDP connection's `MirageRDP::Gamepad`).
pub type ConnectionId = u64;

pub const SERVER_NAME: &str = concat!("miragerdp-gamepad-helper ", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Send { connection: ConnectionId, message: ServerMessage },
    /// Close the channel: a protocol error or an incompatible version.
    Close { connection: ConnectionId, reason: String },
    /// Create the slot's virtual device.
    CreateDevice { slot: usize, model: Model },
    /// Destroy the slot's device (before creating one of another model).
    DestroyDevice { slot: usize },
    /// Hand an input report to the slot's device.
    Input { slot: usize, report: [u8; INPUT_REPORT_SIZE] },
}

/// A controller of a connection, as its `Arrival` described it.
#[derive(Clone, Copy, Debug)]
struct Controller {
    slot: usize,
    capabilities: u32,
}

#[derive(Debug, Default)]
struct Connection {
    hello: bool,
    controllers: BTreeMap<u8, Controller>,
}

/// A slot's device and who holds it now.
#[derive(Debug)]
struct Device {
    pad: Ds4,
    holder: Option<(ConnectionId, u8)>,
    /// Its creation failed: the next controller to take the slot creates it again.
    missing: bool,
}

/// PS4's player colours, as `hid-playstation` sets them.
const PLAYER_COLOURS: [(u8, u8, u8); 4] =
    [(0x00, 0x00, 0x40), (0x40, 0x00, 0x00), (0x00, 0x40, 0x00), (0x20, 0x00, 0x20)];

pub struct User {
    slots: UserSlots,
    devices: Vec<Device>,
    connections: HashMap<ConnectionId, Connection>,
}

impl User {
    pub fn new(max_slots: usize) -> Self {
        User { slots: UserSlots::new(max_slots), devices: Vec::new(), connections: HashMap::new() }
    }

    /// Slots with a device, for the I/O's logs and for a logout.
    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    /// The user's open channels.
    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }

    /// A channel opened: the server speaks first.
    pub fn open_connection(&mut self, connection: ConnectionId) -> Vec<Action> {
        self.connections.insert(connection, Connection::default());
        vec![Action::Send {
            connection,
            message: ServerMessage::Hello {
                max_controllers: self.slots.max().min(u8::MAX as usize) as u8,
                name: SERVER_NAME.into(),
            },
        }]
    }

    /// The channel closed (either side, or the RDP connection ended): its controllers'
    /// slots are released, their devices left idle.
    pub fn close_connection(&mut self, connection: ConnectionId) -> Vec<Action> {
        let Some(state) = self.connections.remove(&connection) else {
            return Vec::new();
        };
        state.controllers.values().map(|c| self.release(c.slot)).collect()
    }

    /// One message from the connection's client.
    pub fn message(&mut self, connection: ConnectionId, bytes: &[u8]) -> Vec<Action> {
        if !self.connections.contains_key(&connection) {
            return Vec::new();
        }
        match parse_client_message(bytes) {
            Ok(message) => self.handle(connection, message),
            Err(error) => self.fail(connection, error.to_string()),
        }
    }

    /// An output report a game (or the kernel) wrote to the slot's device.
    pub fn output_report(&mut self, slot: usize, report: &[u8]) -> Vec<Action> {
        let Some(update) = ds4::parse_output_report(report) else {
            return Vec::new();
        };
        let Some(state) = self.slots.get_mut(slot) else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        if let Some(rumble) = update.rumble {
            if state.rumble != rumble {
                state.rumble = rumble;
                changed.push((capability::RUMBLE, Feedback::Rumble(rumble)));
            }
        }
        if let Some(colour) = update.light_bar {
            if state.light_bar != Some(colour) {
                state.light_bar = Some(colour);
                changed.push((capability::LIGHT_BAR, Feedback::LightBar(colour)));
            }
        }
        let Some((connection, id)) = self.devices.get(slot).and_then(|d| d.holder) else {
            return Vec::new();
        };
        let Some(controller) =
            self.connections.get(&connection).and_then(|c| c.controllers.get(&id))
        else {
            return Vec::new();
        };
        changed
            .into_iter()
            .filter(|(needs, _)| controller.capabilities & needs != 0)
            .map(|(_, feedback)| Action::Send { connection, message: feedback.message(id) })
            .collect()
    }

    /// The I/O couldn't create the slot's device: its controller is refused instead (the I/O
    /// drops the `Attached` that followed the creation), and the slot is free again.
    pub fn device_failed(&mut self, slot: usize) -> Vec<Action> {
        let Some(device) = self.devices.get_mut(slot) else {
            return Vec::new();
        };
        device.missing = true;
        self.slots.release(slot);
        let Some((connection, id)) = device.holder.take() else {
            return Vec::new();
        };
        if let Some(state) = self.connections.get_mut(&connection) {
            state.controllers.remove(&id);
        }
        vec![Action::Send {
            connection,
            message: ServerMessage::Refused {
                id,
                reason: RefusalReason::CantCreateDevices,
                message: "The server can't create controllers now".into(),
            },
        }]
    }

    fn fail(&mut self, connection: ConnectionId, reason: String) -> Vec<Action> {
        let mut actions = vec![Action::Close { connection, reason }];
        actions.extend(self.close_connection(connection));
        actions
    }

    fn handle(&mut self, connection: ConnectionId, message: ClientMessage) -> Vec<Action> {
        let hello = self.connections[&connection].hello;
        match message {
            ClientMessage::Hello { major, .. } if !hello => {
                if major != protocol::MAJOR {
                    return self.fail(
                        connection,
                        format!("protocol version {major} where {} is spoken", protocol::MAJOR),
                    );
                }
                self.connections.get_mut(&connection).unwrap().hello = true;
                Vec::new()
            }
            // Nothing counts before the client's hello; a second hello is ignored.
            _ if !hello => Vec::new(),
            ClientMessage::Hello { .. } | ClientMessage::Unknown { .. } => Vec::new(),
            ClientMessage::Arrival(arrival) => self.arrive(connection, arrival),
            ClientMessage::Removal { id } => {
                let state = self.connections.get_mut(&connection).unwrap();
                match state.controllers.remove(&id) {
                    Some(controller) => vec![self.release(controller.slot)],
                    None => Vec::new(),
                }
            }
            ClientMessage::State { id, timestamp, state } => {
                self.update(connection, id, |pad| pad.set_state(state, timestamp))
            }
            ClientMessage::Motion { id, timestamp, sample } => {
                self.update(connection, id, |pad| pad.set_motion(sample, timestamp))
            }
            ClientMessage::Touch { id, timestamp, fingers } => {
                self.update(connection, id, |pad| pad.set_touch(&fingers, timestamp))
            }
            ClientMessage::Battery { id, status, level } => {
                self.update(connection, id, |pad| pad.set_battery(status, level))
            }
        }
    }

    fn arrive(&mut self, connection: ConnectionId, arrival: protocol::Arrival) -> Vec<Action> {
        let id = arrival.id;
        if self.connections[&connection].controllers.contains_key(&id) {
            return self.fail(connection, format!("controller {id} arrived twice"));
        }
        // Version 1.0 makes a DualShock 4 of every controller.
        let model = Model::DualShock4V2;
        let Some(claim) = self.slots.claim(model) else {
            return vec![Action::Send {
                connection,
                message: ServerMessage::Refused {
                    id,
                    reason: RefusalReason::NoFreeSlot,
                    message: format!("All {} players are taken", self.slots.max()),
                },
            }];
        };
        let slot = claim.index();
        let mut actions = Vec::new();
        match claim {
            Claim::Added(_) => {
                self.devices.push(Device { pad: Ds4::new(), holder: None, missing: false });
                actions.push(Action::CreateDevice { slot, model });
            }
            Claim::Replaced(_) => {
                self.devices[slot].pad = Ds4::new();
                actions.push(Action::DestroyDevice { slot });
                actions.push(Action::CreateDevice { slot, model });
            }
            Claim::Reused(_) if self.devices[slot].missing => {
                self.devices[slot].missing = false;
                actions.push(Action::CreateDevice { slot, model });
            }
            Claim::Reused(_) => {}
        }
        self.devices[slot].holder = Some((connection, id));
        let capabilities = arrival.capabilities;
        self.connections
            .get_mut(&connection)
            .unwrap()
            .controllers
            .insert(id, Controller { slot, capabilities });
        let feedback = capabilities & (capability::RUMBLE | capability::LIGHT_BAR);
        actions.push(Action::Send {
            connection,
            message: ServerMessage::Attached {
                id,
                slot: (slot + 1) as u8,
                model,
                feedback,
                name: "Sony DualShock 4 (virtual)".into(),
            },
        });
        // A new slot's colour is its player's, until the kernel or a game sets one: kept, so
        // the kernel's own default, the same colour, isn't sent again.
        let state = self.slots.get_mut(slot).unwrap();
        let colour = *state.light_bar.get_or_insert(PLAYER_COLOURS[slot % PLAYER_COLOURS.len()]);
        if feedback & capability::LIGHT_BAR != 0 {
            actions.push(Action::Send { connection, message: Feedback::LightBar(colour).message(id) });
        }
        if feedback & capability::RUMBLE != 0 && state.rumble != (0, 0) {
            actions.push(Action::Send {
                connection,
                message: Feedback::Rumble(state.rumble).message(id),
            });
        }
        actions
    }

    /// Applies a change to a known controller's device, and hands over the new report.
    fn update(&mut self, connection: ConnectionId, id: u8, change: impl FnOnce(&mut Ds4)) -> Vec<Action> {
        // Messages for an unknown id can cross a removal: ignored.
        let Some(controller) = self.connections[&connection].controllers.get(&id) else {
            return Vec::new();
        };
        let slot = controller.slot;
        let pad = &mut self.devices[slot].pad;
        change(pad);
        vec![Action::Input { slot, report: pad.input_report() }]
    }

    /// Frees the slot and hands its device a released report.
    fn release(&mut self, slot: usize) -> Action {
        self.slots.release(slot);
        let device = &mut self.devices[slot];
        device.holder = None;
        device.pad.release();
        Action::Input { slot, report: device.pad.input_report() }
    }
}

enum Feedback {
    Rumble((u16, u16)),
    LightBar((u8, u8, u8)),
}

impl Feedback {
    fn message(self, id: u8) -> ServerMessage {
        match self {
            Feedback::Rumble((low, high)) => ServerMessage::Rumble { id, low, high },
            Feedback::LightBar((red, green, blue)) => ServerMessage::LightBar { id, red, green, blue },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{button, client_type};

    const A: ConnectionId = 1;
    const B: ConnectionId = 2;
    const ALL: u32 = capability::RUMBLE | capability::LIGHT_BAR;

    fn hello() -> Vec<u8> {
        vec![client_type::HELLO, protocol::MAJOR, 0, 0]
    }

    fn arrival(id: u8, capabilities: u32) -> Vec<u8> {
        let mut b = vec![client_type::ARRIVAL, id, 0x4c, 0x05, 0xcc, 0x09];
        b.extend_from_slice(&capabilities.to_le_bytes());
        b.push(0);
        b
    }

    fn state(id: u8, buttons: u32) -> Vec<u8> {
        let mut b = vec![client_type::STATE, id];
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&buttons.to_le_bytes());
        b.extend_from_slice(&[0; 12]);
        b
    }

    /// A user with connection `A` past its hello.
    fn ready() -> User {
        let mut user = User::new(4);
        user.open_connection(A);
        assert!(user.message(A, &hello()).is_empty());
        user
    }

    fn output(rumble: (u8, u8), colour: (u8, u8, u8)) -> Vec<u8> {
        let mut r = vec![0u8; 32];
        r[0] = 0x05;
        r[1] = 0x03;
        r[4] = rumble.1;
        r[5] = rumble.0;
        r[6..9].copy_from_slice(&[colour.0, colour.1, colour.2]);
        r
    }

    fn attached(actions: &[Action]) -> Option<(u8, u8)> {
        actions.iter().find_map(|a| match a {
            Action::Send { message: ServerMessage::Attached { id, slot, .. }, .. } => Some((*id, *slot)),
            _ => None,
        })
    }

    #[test]
    fn the_server_speaks_first() {
        let mut user = User::new(4);
        assert_eq!(
            user.open_connection(A),
            vec![Action::Send {
                connection: A,
                message: ServerMessage::Hello { max_controllers: 4, name: SERVER_NAME.into() },
            }]
        );
    }

    #[test]
    fn nothing_counts_before_the_hello() {
        let mut user = User::new(4);
        user.open_connection(A);
        assert!(user.message(A, &arrival(0, ALL)).is_empty());
        assert_eq!(user.device_count(), 0);
    }

    #[test]
    fn another_major_version_closes() {
        let mut user = User::new(4);
        user.open_connection(A);
        let actions = user.message(A, &[client_type::HELLO, 2, 0, 0]);
        assert!(matches!(actions.as_slice(), [Action::Close { connection: A, .. }]));
        assert!(user.message(A, &hello()).is_empty(), "the connection is gone");
    }

    #[test]
    fn an_arrival_creates_a_device_and_attaches() {
        let mut user = ready();
        let actions = user.message(A, &arrival(7, ALL));
        assert_eq!(actions[0], Action::CreateDevice { slot: 0, model: Model::DualShock4V2 });
        assert_eq!(attached(&actions), Some((7, 1)));
        assert!(actions.contains(&Action::Send {
            connection: A,
            message: ServerMessage::LightBar { id: 7, red: 0, green: 0, blue: 0x40 },
        }));
        assert_eq!(actions.len(), 3, "no rumble to restore");
        // The kernel's default for player 1, the same blue, isn't sent again.
        assert!(user.output_report(0, &output((0, 0), (0, 0, 0x40))).is_empty());
    }

    #[test]
    fn feedback_follows_the_capabilities() {
        let mut user = ready();
        let actions = user.message(A, &arrival(0, capability::GYRO));
        assert!(matches!(
            actions[1],
            Action::Send { message: ServerMessage::Attached { feedback: 0, .. }, .. }
        ));
        assert_eq!(actions.len(), 2, "no light bar for a controller without one");
        assert!(user.output_report(0, &output((255, 0), (1, 2, 3))).is_empty());
    }

    #[test]
    fn state_becomes_an_input_report() {
        let mut user = ready();
        user.message(A, &arrival(3, 0));
        let actions = user.message(A, &state(3, button::SOUTH));
        let [Action::Input { slot: 0, report }] = actions.as_slice() else {
            panic!("{actions:?}");
        };
        assert_eq!(report[5] & 0x20, 0x20, "cross");
        assert!(user.message(A, &state(9, button::SOUTH)).is_empty(), "an unknown id is ignored");
    }

    #[test]
    fn the_games_feedback_reaches_the_holder_once() {
        let mut user = ready();
        user.message(A, &arrival(5, ALL));
        let actions = user.output_report(0, &output((200, 10), (9, 8, 7)));
        assert_eq!(
            actions,
            vec![
                Action::Send {
                    connection: A,
                    message: ServerMessage::Rumble { id: 5, low: 200 * 257, high: 10 * 257 },
                },
                Action::Send {
                    connection: A,
                    message: ServerMessage::LightBar { id: 5, red: 9, green: 8, blue: 7 },
                },
            ]
        );
        assert!(user.output_report(0, &output((200, 10), (9, 8, 7))).is_empty(), "unchanged");
        assert!(user.output_report(3, &output((1, 1), (1, 1, 1))).is_empty(), "no such slot");
    }

    #[test]
    fn a_removal_releases_and_the_next_arrival_takes_the_slot_back() {
        let mut user = ready();
        user.message(A, &arrival(1, ALL));
        user.message(A, &state(1, button::SOUTH));
        let actions = user.message(A, &[client_type::REMOVAL, 1]);
        let [Action::Input { slot: 0, report }] = actions.as_slice() else {
            panic!("{actions:?}");
        };
        assert_eq!(report[5], 8, "released");
        let actions = user.message(A, &arrival(2, ALL));
        assert!(!actions.iter().any(|a| matches!(a, Action::CreateDevice { .. })), "the same device");
        assert_eq!(attached(&actions), Some((2, 1)));
    }

    #[test]
    fn a_takeover_keeps_the_slots_and_the_games_feedback() {
        let mut user = ready();
        user.message(A, &arrival(0, ALL));
        user.message(A, &arrival(1, ALL));
        user.output_report(1, &output((50, 0), (0x40, 0, 0)));
        // Connection A ends with both controllers held.
        let actions = user.close_connection(A);
        assert_eq!(actions.len(), 2);
        assert!(actions.iter().all(|a| matches!(a, Action::Input { .. })));
        // B brings two controllers: players 1 and 2 again, on the same devices.
        user.open_connection(B);
        user.message(B, &hello());
        assert_eq!(attached(&user.message(B, &arrival(4, ALL))), Some((4, 1)));
        let actions = user.message(B, &arrival(6, ALL));
        assert_eq!(attached(&actions), Some((6, 2)));
        assert!(actions.contains(&Action::Send {
            connection: B,
            message: ServerMessage::LightBar { id: 6, red: 0x40, green: 0, blue: 0 },
        }));
        assert!(actions.contains(&Action::Send {
            connection: B,
            message: ServerMessage::Rumble { id: 6, low: 50 * 257, high: 0 },
        }));
        assert_eq!(user.device_count(), 2);
        assert!(user.output_report(0, &output((9, 9), (9, 9, 9))).iter().all(
            |a| matches!(a, Action::Send { connection: B, .. })
        ));
    }

    #[test]
    fn a_full_house_refuses_and_frees_the_id() {
        let mut user = User::new(1);
        user.open_connection(A);
        user.message(A, &hello());
        user.message(A, &arrival(0, ALL));
        let actions = user.message(A, &arrival(1, ALL));
        assert!(matches!(
            actions.as_slice(),
            [Action::Send { message: ServerMessage::Refused { id: 1, reason: RefusalReason::NoFreeSlot, .. }, .. }]
        ));
        assert!(user.message(A, &state(1, 0)).is_empty());
        user.message(A, &[client_type::REMOVAL, 0]);
        assert_eq!(attached(&user.message(A, &arrival(1, ALL))), Some((1, 1)));
    }

    #[test]
    fn protocol_errors_close_and_release() {
        let mut user = ready();
        user.message(A, &arrival(0, ALL));
        let actions = user.message(A, &arrival(0, ALL));
        assert!(matches!(actions[0], Action::Close { connection: A, .. }));
        assert!(matches!(actions[1], Action::Input { slot: 0, .. }));
        user.open_connection(B);
        user.message(B, &hello());
        let actions = user.message(B, &[client_type::STATE, 0]);
        assert!(matches!(actions.as_slice(), [Action::Close { connection: B, .. }]));
    }

    #[test]
    fn a_device_that_fails_refuses_its_controller_and_is_tried_again() {
        let mut user = ready();
        user.message(A, &arrival(3, ALL));
        let actions = user.device_failed(0);
        assert!(matches!(
            actions.as_slice(),
            [Action::Send {
                connection: A,
                message: ServerMessage::Refused { id: 3, reason: RefusalReason::CantCreateDevices, .. },
            }]
        ));
        assert!(user.message(A, &state(3, 0)).is_empty(), "no longer attached");
        let actions = user.message(A, &arrival(3, ALL));
        assert_eq!(actions[0], Action::CreateDevice { slot: 0, model: Model::DualShock4V2 });
        assert_eq!(attached(&actions), Some((3, 1)));
        assert!(user.device_failed(9).is_empty());
    }

    #[test]
    fn unknown_types_and_second_hellos_are_ignored() {
        let mut user = ready();
        assert!(user.message(A, &[0x30, 1, 2, 3]).is_empty());
        assert!(user.message(A, &hello()).is_empty());
        assert!(user.message(99, &hello()).is_empty(), "an unknown connection");
    }
}
