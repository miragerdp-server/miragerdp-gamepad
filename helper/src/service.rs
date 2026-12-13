// SPDX-FileCopyrightText: 2026 Javier Sastre
// SPDX-License-Identifier: GPL-2.0-or-later
//! The helper's event loop: one thread owns every user's state and waits on all its descriptors
//! with `poll`: the helper's socket, handovers on their way, each channel, each device, and the
//! logind watcher's logouts. Glue: the rules it applies are `user.rs`'s, tested there.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};

use crate::ds4;
use crate::framing::{FrameDecoder, encode_frame};
use crate::handover::receive_channel;
use crate::protocol::{Model, ServerMessage};
use crate::rate::{BURST, MESSAGES_PER_SECOND, TokenBucket};
use crate::slots::MAX_SLOTS_PER_USER;
use crate::uhid::{self, Device, Event, Identity};
use crate::user::{Action, ConnectionId, User};

/// Channels one user may have open at once (connections of one account are one at a time;
/// a takeover overlaps two briefly).
pub const MAX_CHANNELS_PER_USER: usize = 4;
/// Handovers a user may have under way, and how long one may take.
const MAX_PENDING_PER_USER: usize = 4;
const PENDING_TIMEOUT: Duration = Duration::from_secs(2);
/// Bytes waiting for a client that doesn't read before its channel is closed.
const MAX_UNSENT: usize = 1024 * 1024;
/// Events read from one device per wake-up, so one device can't starve the rest.
const MAX_EVENTS_PER_WAKE: usize = 64;

pub struct Config {
    pub uhid: PathBuf,
}

struct Channel {
    uid: u32,
    stream: UnixStream,
    decoder: FrameDecoder,
    unsent: Vec<u8>,
    bucket: TokenBucket,
}

struct Pending {
    uid: u32,
    stream: UnixStream,
    since: Instant,
}

struct VirtualDevice {
    device: Device,
    mac: [u8; 6],
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Listener,
    Logouts,
    Pending(u64),
    Channel(ConnectionId),
    Device(u32, usize),
}

pub struct Service {
    config: Config,
    listener: UnixListener,
    logouts: UnixStream,
    logout_bytes: Vec<u8>,
    users: HashMap<u32, User>,
    pending: BTreeMap<u64, Pending>,
    channels: BTreeMap<ConnectionId, Channel>,
    devices: BTreeMap<(u32, usize), VirtualDevice>,
    next_id: u64,
}

fn log(message: impl AsRef<str>) {
    eprintln!("{}", message.as_ref());
}

/// The controller id a server message is about, if any.
fn message_id(message: &ServerMessage) -> Option<u8> {
    match message {
        ServerMessage::Hello { .. } => None,
        ServerMessage::Attached { id, .. }
        | ServerMessage::Refused { id, .. }
        | ServerMessage::Rumble { id, .. }
        | ServerMessage::LightBar { id, .. } => Some(*id),
    }
}

impl Service {
    /// `listener` and `logouts` (uids, 4 native-endian bytes each) set non-blocking here.
    pub fn new(config: Config, listener: UnixListener, logouts: UnixStream) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        logouts.set_nonblocking(true)?;
        Ok(Service {
            config,
            listener,
            logouts,
            logout_bytes: Vec::new(),
            users: HashMap::new(),
            pending: BTreeMap::new(),
            channels: BTreeMap::new(),
            devices: BTreeMap::new(),
            next_id: 1,
        })
    }

    pub fn run(&mut self) -> io::Result<()> {
        loop {
            let now = Instant::now();
            let ids: Vec<ConnectionId> = self.channels.keys().copied().collect();
            for id in ids {
                self.pump(id, now);
            }
            self.expire_pending(now);
            let ready = self.wait(now)?;
            for (source, flags) in ready {
                self.handle(source, flags);
            }
        }
    }

    /// Polls every descriptor; returns the ready ones.
    fn wait(&mut self, now: Instant) -> io::Result<Vec<(Source, PollFlags)>> {
        let mut sources = Vec::new();
        let mut fds: Vec<PollFd> = Vec::new();
        let mut timeout: Option<Duration> = None;
        fn shorten(t: Duration, timeout: &mut Option<Duration>) {
            *timeout = Some(timeout.map_or(t, |current| current.min(t)));
        }
        sources.push(Source::Listener);
        fds.push(PollFd::new(self.listener.as_fd(), PollFlags::POLLIN));
        sources.push(Source::Logouts);
        fds.push(PollFd::new(self.logouts.as_fd(), PollFlags::POLLIN));
        for (id, p) in &self.pending {
            sources.push(Source::Pending(*id));
            fds.push(PollFd::new(p.stream.as_fd(), PollFlags::POLLIN));
            shorten((p.since + PENDING_TIMEOUT).saturating_duration_since(now), &mut timeout);
        }
        for (id, c) in self.channels.iter_mut() {
            let mut flags = PollFlags::empty();
            match c.bucket.ready(now) {
                // Over its rate, a channel isn't read until its next token: no message is
                // dropped, and the door closes a channel whose client keeps flooding it.
                Ok(()) => flags |= PollFlags::POLLIN,
                Err(wait) => shorten(wait, &mut timeout),
            }
            if !c.unsent.is_empty() {
                flags |= PollFlags::POLLOUT;
            }
            sources.push(Source::Channel(*id));
            fds.push(PollFd::new(c.stream.as_fd(), flags));
        }
        for ((uid, slot), d) in &self.devices {
            sources.push(Source::Device(*uid, *slot));
            fds.push(PollFd::new(d.device.fd(), PollFlags::POLLIN));
        }
        let timeout = match timeout {
            None => PollTimeout::NONE,
            Some(t) => {
                // Rounded up, so a wait shorter than a millisecond doesn't spin.
                let ms = t.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
                PollTimeout::try_from(ms.max(1)).unwrap_or(PollTimeout::MAX)
            }
        };
        match poll(&mut fds, timeout) {
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        }
        Ok(sources
            .into_iter()
            .zip(fds.iter())
            .filter_map(|(s, fd)| fd.revents().filter(|r| !r.is_empty()).map(|r| (s, r)))
            .collect())
    }

    fn handle(&mut self, source: Source, flags: PollFlags) {
        match source {
            Source::Listener => self.accept(),
            Source::Logouts => self.read_logouts(),
            Source::Pending(id) => self.receive(id),
            Source::Channel(id) => {
                if flags.contains(PollFlags::POLLOUT) {
                    self.flush(id);
                }
                if flags.intersects(PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR) {
                    self.read_channel(id);
                    self.pump(id, Instant::now());
                }
            }
            Source::Device(uid, slot) => self.read_device(uid, slot),
        }
    }

    fn accept(&mut self) {
        loop {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) => return log(format!("accepting a relay failed: {e}")),
            };
            let uid = match getsockopt(&stream, PeerCredentials) {
                Ok(credentials) => credentials.uid(),
                Err(e) => {
                    log(format!("a relay's credentials unreadable: {e}"));
                    continue;
                }
            };
            if self.pending.values().filter(|p| p.uid == uid).count() >= MAX_PENDING_PER_USER {
                log(format!("user {uid}: too many handovers under way, one refused"));
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            let id = self.take_id();
            self.pending.insert(id, Pending { uid, stream, since: Instant::now() });
        }
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn expire_pending(&mut self, now: Instant) {
        self.pending.retain(|_, p| {
            let alive = now.duration_since(p.since) < PENDING_TIMEOUT;
            if !alive {
                log(format!("user {}: a handover timed out", p.uid));
            }
            alive
        });
    }

    fn receive(&mut self, id: u64) {
        let Some(p) = self.pending.remove(&id) else {
            return;
        };
        let handover = match receive_channel(&p.stream) {
            Ok(handover) => handover,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                self.pending.insert(id, p);
                return;
            }
            Err(e) => return log(format!("user {}: a handover refused: {e}", p.uid)),
        };
        let uid = handover.uid;
        let user = self.users.entry(uid).or_insert_with(|| User::new(MAX_SLOTS_PER_USER));
        if user.connection_count() >= MAX_CHANNELS_PER_USER {
            return log(format!("user {uid}: too many channels, one refused"));
        }
        if let Err(e) = handover.channel.set_nonblocking(true) {
            return log(format!("user {uid}: a channel unusable: {e}"));
        }
        let actions = user.open_connection(id);
        self.channels.insert(
            id,
            Channel {
                uid,
                stream: handover.channel,
                decoder: FrameDecoder::default(),
                unsent: Vec::new(),
                bucket: TokenBucket::new(MESSAGES_PER_SECOND, BURST, Instant::now()),
            },
        );
        log(format!("user {uid}: channel {id} opened"));
        self.execute(uid, actions);
    }

    fn read_channel(&mut self, id: ConnectionId) {
        let Some(c) = self.channels.get_mut(&id) else {
            return;
        };
        let mut buffer = [0u8; 16 * 1024];
        match c.stream.read(&mut buffer) {
            Ok(0) => self.close_channel(id, "closed"),
            Ok(n) => c.decoder.push(&buffer[..n]),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            Err(e) => self.close_channel(id, &format!("read failed: {e}")),
        }
    }

    /// Hands the channel's whole messages to its user, as its rate allows.
    fn pump(&mut self, id: ConnectionId, now: Instant) {
        loop {
            let Some(c) = self.channels.get_mut(&id) else {
                return;
            };
            if c.bucket.ready(now).is_err() {
                return;
            }
            let frame = match c.decoder.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => return,
                Err(e) => return self.close_channel(id, &format!("a frame of {} bytes", e.0)),
            };
            let _ = c.bucket.take(now);
            let uid = c.uid;
            let Some(user) = self.users.get_mut(&uid) else {
                return;
            };
            let actions = user.message(id, &frame);
            self.execute(uid, actions);
        }
    }

    fn send(&mut self, id: ConnectionId, message: &[u8]) {
        let Some(c) = self.channels.get_mut(&id) else {
            return;
        };
        c.unsent.extend_from_slice(&encode_frame(message));
        if c.unsent.len() > MAX_UNSENT {
            return self.close_channel(id, "the client doesn't read");
        }
        self.flush(id);
    }

    fn flush(&mut self, id: ConnectionId) {
        let Some(c) = self.channels.get_mut(&id) else {
            return;
        };
        while !c.unsent.is_empty() {
            match c.stream.write(&c.unsent) {
                Ok(0) => return self.close_channel(id, "write closed"),
                Ok(n) => {
                    c.unsent.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return self.close_channel(id, &format!("write failed: {e}")),
            }
        }
    }

    /// The channel ends: its controllers' slots are released.
    fn close_channel(&mut self, id: ConnectionId, reason: &str) {
        let Some(c) = self.channels.remove(&id) else {
            return;
        };
        log(format!("user {}: channel {id} {reason}", c.uid));
        if let Some(user) = self.users.get_mut(&c.uid) {
            let actions = user.close_connection(id);
            self.execute(c.uid, actions);
        }
    }

    fn execute(&mut self, uid: u32, actions: Vec<Action>) {
        let mut queue: VecDeque<Action> = actions.into();
        // Controllers refused after their device failed: what followed its creation is dropped.
        let mut refused: HashSet<(ConnectionId, u8)> = HashSet::new();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Send { connection, message } => {
                    let skip = !matches!(message, ServerMessage::Refused { .. })
                        && message_id(&message).is_some_and(|i| refused.contains(&(connection, i)));
                    if !skip {
                        self.send(connection, &message.encode());
                    }
                }
                Action::Close { connection, reason } => self.close_channel(connection, &reason),
                Action::CreateDevice { slot, model } => {
                    if let Err(e) = self.create_device(uid, slot, model) {
                        log(format!("user {uid}: player {} not created: {e}", slot + 1));
                        let Some(user) = self.users.get_mut(&uid) else {
                            continue;
                        };
                        for a in user.device_failed(slot).into_iter().rev() {
                            if let Action::Send { connection, message: ServerMessage::Refused { id, .. } } = &a {
                                refused.insert((*connection, *id));
                            }
                            queue.push_front(a);
                        }
                    }
                }
                Action::DestroyDevice { slot } => {
                    self.devices.remove(&(uid, slot));
                }
                Action::Input { slot, report } => {
                    if let Some(d) = self.devices.get_mut(&(uid, slot)) {
                        if let Err(e) = d.device.input(&report) {
                            log(format!("user {uid}: player {} input failed: {e}", slot + 1));
                        }
                    }
                }
            }
        }
    }

    fn create_device(&mut self, uid: u32, slot: usize, model: Model) -> io::Result<()> {
        let Model::DualShock4V2 = model;
        let mac = ds4::mac_address(uid, slot as u8);
        let uniq = mac.map(|b| format!("{b:02x}")).join(":");
        let phys = crate::phys::format(uid, slot);
        let device = Device::create(
            &self.config.uhid,
            &Identity {
                name: ds4::NAME,
                phys: &phys,
                uniq: &uniq,
                bus: uhid::BUS_USB,
                vendor: ds4::VENDOR as u32,
                product: ds4::PRODUCT as u32,
                version: 0x0100,
                descriptor: ds4::REPORT_DESCRIPTOR,
            },
        )?;
        self.devices.insert((uid, slot), VirtualDevice { device, mac });
        log(format!("user {uid}: player {} created ({phys})", slot + 1));
        Ok(())
    }

    fn read_device(&mut self, uid: u32, slot: usize) {
        for _ in 0..MAX_EVENTS_PER_WAKE {
            let Some(d) = self.devices.get_mut(&(uid, slot)) else {
                return;
            };
            let event = match d.device.read_event() {
                Ok(Some(event)) => event,
                Ok(None) => return,
                Err(e) => return log(format!("user {uid}: player {} unreadable: {e}", slot + 1)),
            };
            match event {
                Event::GetReport { id, report_number, report_type } => {
                    let report = (report_type == uhid::FEATURE_REPORT)
                        .then(|| ds4::feature_report(report_number, d.mac))
                        .flatten();
                    let reply = report.as_deref().ok_or(uhid::EIO);
                    if let Err(e) = d.device.reply_get_report(id, reply) {
                        log(format!("user {uid}: player {} report reply failed: {e}", slot + 1));
                    }
                }
                Event::SetReport { id, .. } => {
                    let _ = d.device.reply_set_report(id, uhid::EIO);
                }
                Event::Output { data, .. } => {
                    if let Some(user) = self.users.get_mut(&uid) {
                        let actions = user.output_report(slot, &data);
                        self.execute(uid, actions);
                    }
                }
                Event::Start | Event::Stop | Event::Open | Event::Close | Event::Other(_) => {}
            }
        }
    }

    fn read_logouts(&mut self) {
        let mut buffer = [0u8; 256];
        loop {
            match self.logouts.read(&mut buffer) {
                Ok(0) => {
                    log("the logind watcher stopped");
                    return;
                }
                Ok(n) => self.logout_bytes.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return log(format!("reading logouts failed: {e}")),
            }
        }
        let whole = self.logout_bytes.len() / 4 * 4;
        let uids: Vec<u32> = self.logout_bytes[..whole]
            .chunks_exact(4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        self.logout_bytes.drain(..whole);
        for uid in uids {
            self.logout(uid);
        }
    }

    /// The user logged out: their devices go, and anything of theirs still open.
    fn logout(&mut self, uid: u32) {
        let had = self.users.remove(&uid).map_or(0, |u| u.device_count());
        self.channels.retain(|_, c| c.uid != uid);
        self.pending.retain(|_, p| p.uid != uid);
        self.devices.retain(|(owner, _), _| *owner != uid);
        if had > 0 {
            log(format!("user {uid}: logged out, {had} controllers removed"));
        }
    }
}

/// Writes logouts to the service; `uid`s as 4 native-endian bytes.
pub fn notify_logout(mut to_service: &UnixStream, uid: u32) -> io::Result<()> {
    to_service.write_all(&uid.to_ne_bytes())
}
