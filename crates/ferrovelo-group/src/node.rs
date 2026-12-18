//! One rider's side of the protocol: when to send, what was heard, who is
//! where. Pure state, driven by GNSS time in milliseconds: the firmware
//! calls [`Node::tick`] often, sends what [`Node::beacon`] gives at the
//! time [`Node::next_transmission`] names, and hands every received packet
//! to [`Node::receive`]. The simulator drives several nodes the same way.

use ferrovelo_core::geo::LatLon;
use ferrovelo_core::ui::group::{GroupView, RiderMark};

use crate::beacon::{self, Beacon, Flags};
use crate::crypto::GroupKey;
use crate::{FRAME_MS, SLOT_MS, SLOTS, TX_OFFSET_MS};

/// Most riders remembered at once.
pub const MAX_PEERS: usize = 24;
/// A peer is forgotten after this long unheard.
pub const PEER_TIMEOUT_MS: u64 = 10 * 60 * 1000;
/// A peer unheard for this long is drawn as stale.
pub const STALE_MS: u64 = 60 * 1000;
/// A slot counts as taken while heard within this many frames.
const OCCUPIED_FRAMES: u64 = 3;
/// Frames in which riders who hear others did not hear us, before we
/// assume a collision and move.
const MISSES_TO_MOVE: u8 = 2;
/// Frames without hearing anyone, before we move anyway: two riders alone
/// in the same slot cannot tell otherwise.
const ALONE_TO_MOVE: u8 = 3;
/// Reports from peers weaker than this are not trusted to judge whether
/// we are heard: a far peer may miss us without any collision (dBm).
const REPORT_RSSI: i16 = -115;

/// This rider's own state, for the next beacon.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub position: Option<LatLon>,
    pub speed_mps: f32,
    pub heading_deg: f32,
    /// [`Flags::SOS`] and [`Flags::WAIT`].
    pub flags: u8,
    pub battery_pct: u8,
}

/// Another rider, as last heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peer {
    pub rider: u16,
    pub name: [u8; 3],
    pub slot: u8,
    pub position: Option<LatLon>,
    pub speed_mps: f32,
    pub heading_deg: f32,
    pub flags: Flags,
    pub battery_pct: u8,
    /// GNSS time of the last beacon, ms.
    pub heard_ms: u64,
    pub rssi_dbm: i16,
    last_frame: u32,
}

impl Peer {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name).unwrap_or("???")
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    key: GroupKey,
    rider: u16,
    name: [u8; 3],
    /// Since when we listen without a slot.
    listening_since: u64,
    slot: Option<u8>,
    /// Slot choices so far: varies the preferred slot after each move.
    attempt: u32,
    frame: u32,
    sent_frame: Option<u32>,
    /// The frame sent in before `sent_frame`: peers later in the frame
    /// report on it after we have sent again.
    sent_before: Option<u32>,
    /// Slots heard in this and the last frame.
    heard_now: u32,
    heard_last: u32,
    /// Frame in which each slot was last heard.
    slot_heard: [Option<u32>; SLOTS],
    /// This frame: peers that reported hearing us / reported missing us.
    confirmed: bool,
    missed: bool,
    misses: u8,
    alone: u8,
    peers: [Option<Peer>; MAX_PEERS],
}

impl Node {
    /// A rider joining the group at `now_ms`. `rider` should be unique in
    /// the group (the firmware takes it from the chip's MAC address).
    pub fn new(key: GroupKey, rider: u16, name: &str, now_ms: u64) -> Self {
        let mut n = [b' '; 3];
        for (d, s) in n.iter_mut().zip(name.bytes().filter(u8::is_ascii_graphic)) {
            *d = s.to_ascii_uppercase();
        }
        Node {
            key,
            rider,
            name: n,
            listening_since: now_ms,
            slot: None,
            attempt: 0,
            frame: frame_of(now_ms),
            sent_frame: None,
            sent_before: None,
            heard_now: 0,
            heard_last: 0,
            slot_heard: [None; SLOTS],
            confirmed: false,
            missed: false,
            misses: 0,
            alone: 0,
            peers: [None; MAX_PEERS],
        }
    }

    pub fn slot(&self) -> Option<u8> {
        self.slot
    }

    pub fn rider(&self) -> u16 {
        self.rider
    }

    /// Riders heard within [`PEER_TIMEOUT_MS`].
    pub fn peers(&self) -> impl Iterator<Item = &Peer> {
        self.peers.iter().flatten()
    }

    /// The riders with a position, as the ride screen's map shows them
    /// from `me`: the nearest, if there are more than fit.
    pub fn view(
        &self,
        me: LatLon,
        now_ms: u64,
        metres_per_pixel: f32,
        bearing_deg: f32,
    ) -> GroupView {
        let mut marks: [Option<(f32, RiderMark)>; MAX_PEERS] = [None; MAX_PEERS];
        for (m, p) in marks.iter_mut().zip(self.peers()) {
            let Some(pos) = p.position else { continue };
            let (east_m, north_m) = me.offset_m(pos);
            *m = Some((
                east_m * east_m + north_m * north_m,
                RiderMark {
                    name: p.name,
                    east_m,
                    north_m,
                    sos: p.flags.has(Flags::SOS),
                    wait: p.flags.has(Flags::WAIT),
                    stale: now_ms.saturating_sub(p.heard_ms) > STALE_MS,
                    heard_s: (now_ms.saturating_sub(p.heard_ms) / 1000).min(u16::MAX as u64) as u16,
                },
            ));
        }
        marks.sort_unstable_by(|a, b| {
            let d = |m: &Option<(f32, RiderMark)>| m.map_or(f32::MAX, |m| m.0);
            d(a).total_cmp(&d(b))
        });
        let mut view = GroupView::new(metres_per_pixel, bearing_deg);
        for (_, m) in marks.iter().flatten() {
            view.push(*m);
        }
        view
    }

    /// Advances to `now_ms`: frame bookkeeping, slot choice and moves.
    pub fn tick(&mut self, now_ms: u64) {
        let frame = frame_of(now_ms);
        if frame != self.frame {
            self.end_frame();
            self.frame = frame;
        }
        if self.slot.is_none() && now_ms >= self.listening_since + FRAME_MS {
            self.slot = self.free_slot();
        }
        for p in self.peers.iter_mut() {
            if p.is_some_and(|p| now_ms.saturating_sub(p.heard_ms) > PEER_TIMEOUT_MS) {
                *p = None;
            }
        }
    }

    fn end_frame(&mut self) {
        self.heard_last = self.heard_now;
        self.heard_now = 0;
        if self.slot.is_some() && self.sent_frame.is_some() {
            if self.missed && !self.confirmed {
                self.misses += 1;
            } else if self.confirmed {
                self.misses = 0;
            }
            if self.heard_last == 0 {
                self.alone += 1;
            } else {
                self.alone = 0;
            }
            if self.misses >= MISSES_TO_MOVE || self.alone >= ALONE_TO_MOVE {
                self.move_slot();
            }
        }
        self.confirmed = false;
        self.missed = false;
    }

    /// Gives up the slot and picks another at once, avoiding the old one.
    fn move_slot(&mut self) {
        let old = self.slot.take();
        self.attempt += 1;
        self.misses = 0;
        self.alone = 0;
        self.slot = self.free_slot_except(old);
    }

    fn free_slot(&self) -> Option<u8> {
        self.free_slot_except(None)
    }

    /// The first free slot from this rider's preferred one onwards.
    fn free_slot_except(&self, avoid: Option<u8>) -> Option<u8> {
        let start = (mix(self.rider as u32, self.attempt ^ (self.key.tag as u32) << 8)
            % SLOTS as u32) as usize;
        (0..SLOTS).map(|i| ((start + i) % SLOTS) as u8).find(|&s| {
            Some(s) != avoid
                && self.slot_heard[s as usize]
                    .is_none_or(|f| self.frame.wrapping_sub(f) as u64 > OCCUPIED_FRAMES)
        })
    }

    /// When to send next (GNSS ms), once a slot is ours.
    pub fn next_transmission(&self, now_ms: u64) -> Option<u64> {
        let slot = self.slot? as u64;
        let at = |frame: u64| frame * FRAME_MS + slot * SLOT_MS + TX_OFFSET_MS;
        let frame = now_ms / FRAME_MS;
        let this = at(frame);
        Some(if this >= now_ms && self.sent_frame != Some(frame as u32) {
            this
        } else {
            at(frame + 1)
        })
    }

    /// The beacon to send now, if it is our turn: within our slot, once per
    /// frame. Call at [`next_transmission`](Self::next_transmission).
    pub fn beacon(&mut self, now_ms: u64, status: &Status) -> Option<[u8; beacon::LEN]> {
        self.tick(now_ms);
        let slot = self.slot?;
        let frame = frame_of(now_ms);
        let in_frame = now_ms % FRAME_MS;
        let start = slot as u64 * SLOT_MS;
        if self.sent_frame == Some(frame) || !(start..start + SLOT_MS).contains(&in_frame) {
            return None;
        }
        self.sent_before = self.sent_frame.replace(frame);
        let b = Beacon {
            rider: self.rider,
            slot,
            frame,
            position: status.position,
            speed: (status.speed_mps / 0.2 + 0.5).clamp(0.0, 255.0) as u8,
            // Wraps to 0..256 through the integer cast of a non-negative value.
            heading: ((status.heading_deg % 360.0 + 360.0) * 256.0 / 360.0 + 0.5) as u32 as u8,
            flags: Flags(status.flags & (Flags::SOS | Flags::WAIT)),
            battery_pct: status.battery_pct,
            heard: self.heard_last,
            name: self.name,
        };
        Some(b.encode(&self.key))
    }

    /// Takes a received packet; returns the beacon if it was one of ours.
    pub fn receive(&mut self, now_ms: u64, packet: &[u8], rssi_dbm: i16) -> Option<Beacon> {
        self.tick(now_ms);
        let b = Beacon::decode(packet, &self.key)?;
        // Only current beacons: a recorded one replayed later is ignored.
        if b.frame.abs_diff(self.frame) > 1 || b.rider == self.rider || b.slot as usize >= SLOTS {
            return None;
        }
        let known = self.peers.iter().flatten().find(|p| p.rider == b.rider);
        if known.is_some_and(|p| b.frame <= p.last_frame) {
            return None;
        }
        self.heard_now |= 1 << b.slot;
        self.slot_heard[b.slot as usize] = Some(self.frame);

        // Did this peer hear our beacon? It reports on the frame before the
        // one it sends in: our last one if its slot is before ours, else
        // the one before.
        let reported = Some(b.frame.wrapping_sub(1));
        if let Some(mine) = self.slot
            && (self.sent_frame == reported || self.sent_before == reported)
            && b.heard & !(1 << b.slot) != 0
            && rssi_dbm >= REPORT_RSSI
        {
            if b.heard & (1 << mine) != 0 {
                self.confirmed = true;
            } else {
                self.missed = true;
            }
        }
        // A slot we hold, used by someone else (we joined into theirs).
        if self.slot == Some(b.slot) {
            self.move_slot();
        }

        let peer = Peer {
            rider: b.rider,
            name: b.name,
            slot: b.slot,
            position: b.position,
            speed_mps: b.speed_mps(),
            heading_deg: b.heading_deg(),
            flags: b.flags,
            battery_pct: b.battery_pct,
            heard_ms: now_ms,
            rssi_dbm,
            last_frame: b.frame,
        };
        let index = self
            .peers
            .iter()
            .position(|p| p.is_some_and(|p| p.rider == b.rider))
            .or_else(|| self.peers.iter().position(Option::is_none))
            .or_else(|| {
                // Full: replace the longest unheard.
                (0..MAX_PEERS).min_by_key(|&i| self.peers[i].map_or(0, |p| p.heard_ms))
            })?;
        self.peers[index] = Some(peer);
        Some(b)
    }
}

fn frame_of(ms: u64) -> u32 {
    (ms / FRAME_MS) as u32
}

/// A small integer hash (from the splitmix family).
fn mix(a: u32, b: u32) -> u32 {
    let mut x = (a as u64) << 32 | b as u64;
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    x as u32
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::vec::Vec;

    const T0: u64 = 1_797_000_000_000; // a GNSS time in ms, frame-aligned

    #[test]
    fn listens_a_frame_then_sends_once_per_frame_in_its_slot() {
        let mut n = Node::new(GroupKey::from_passphrase("g"), 42, "abc", T0 + 300);
        n.tick(T0 + 5_000);
        assert_eq!(n.slot(), None, "still listening");
        n.tick(T0 + 10_300);
        let slot = n.slot().expect("a slot after a frame") as u64;
        let at = n.next_transmission(T0 + 10_300).unwrap();
        assert_eq!(at % FRAME_MS, slot * SLOT_MS + TX_OFFSET_MS);
        let status = Status::default();
        assert!(n.beacon(at, &status).is_some());
        assert!(n.beacon(at + 10, &status).is_none(), "once per frame");
        assert_eq!(n.next_transmission(at + 10), Some(at + FRAME_MS));
    }

    #[test]
    fn names_are_three_upper_case_letters() {
        let n = Node::new(GroupKey::from_passphrase("g"), 1, "dennis", T0);
        assert_eq!(&n.name, b"DEN");
        let n = Node::new(GroupKey::from_passphrase("g"), 1, "j", T0);
        assert_eq!(&n.name, b"J  ");
    }

    /// A rider in the simulated ride below.
    struct Rider {
        node: Node,
        /// This board's GNSS time error, ms.
        clock_error: i64,
        joins_ms: u64,
    }

    /// A channel without range limits: a packet arrives unless another
    /// overlaps it in time.
    fn ride(riders: &mut [Rider], until_ms: u64) -> Vec<(usize, u64)> {
        let airtime = 140;
        let mut on_air: Vec<(u64, u64, usize, [u8; beacon::LEN])> = Vec::new();
        let mut collisions = Vec::new();
        let mut t = T0;
        while t < until_ms {
            for (i, r) in riders.iter_mut().enumerate() {
                if t < r.joins_ms {
                    continue;
                }
                let local = (t as i64 + r.clock_error) as u64;
                if let Some(p) = r.node.beacon(local, &Status::default()) {
                    on_air.push((t, t + airtime, i, p));
                }
            }
            // Deliver packets that ended now.
            let ended: Vec<_> = on_air.iter().filter(|p| p.1 == t).cloned().collect();
            for (start, end, from, packet) in ended {
                let collided = on_air
                    .iter()
                    .any(|o| o.2 != from && o.0 < end && start < o.1);
                if collided {
                    collisions.push((from, start));
                    continue;
                }
                for (i, r) in riders.iter_mut().enumerate() {
                    // A board cannot hear while it sends.
                    let sending = on_air.iter().any(|o| o.2 == i && o.0 < end && start < o.1);
                    if i != from && t >= r.joins_ms && !sending {
                        let local = (t as i64 + r.clock_error) as u64;
                        r.node.receive(local, &packet, -90);
                    }
                }
            }
            on_air.retain(|p| p.1 > t);
            for r in riders.iter_mut().filter(|r| t >= r.joins_ms) {
                r.node.tick((t as i64 + r.clock_error) as u64);
            }
            t += 5;
        }
        collisions
    }

    fn group(n: usize, joins: impl Fn(usize) -> u64) -> Vec<Rider> {
        let key = GroupKey::from_passphrase("sunday coffee ride");
        (0..n)
            .map(|i| Rider {
                node: Node::new(key.clone(), 1000 + i as u16 * 37, "r", joins(i)),
                clock_error: (i as i64 * 17) % 61 - 30,
                joins_ms: joins(i),
            })
            .collect()
    }

    fn settled(riders: &[Rider], now: u64) {
        let slots: Vec<_> = riders.iter().map(|r| r.node.slot().unwrap()).collect();
        for (i, s) in slots.iter().enumerate() {
            assert!(!slots[i + 1..].contains(s), "slots {slots:?}");
        }
        for r in riders {
            let fresh = r
                .node
                .peers()
                .filter(|p| now - p.heard_ms < 2 * FRAME_MS)
                .count();
            assert_eq!(fresh, riders.len() - 1, "slots {slots:?}");
        }
    }

    #[test]
    fn riders_joining_over_time_settle_into_distinct_slots() {
        let mut riders = group(12, |i| T0 + i as u64 * 4_100);
        let end = T0 + 4 * 60_000;
        ride(&mut riders, end);
        settled(&riders, end);
    }

    #[test]
    fn riders_switched_on_together_settle_too() {
        // Everyone listens the same frame and picks at the same moment.
        let mut riders = group(15, |_| T0 + 200);
        let end = T0 + 5 * 60_000;
        ride(&mut riders, end);
        settled(&riders, end);
    }

    #[test]
    fn two_riders_alone_in_one_slot_move_apart() {
        let key = GroupKey::from_passphrase("g");
        let mut riders: Vec<Rider> = (0..2)
            .map(|i| Rider {
                node: Node::new(key.clone(), 7 + i, "r", T0),
                clock_error: 0,
                joins_ms: T0,
            })
            .collect();
        // Force the collision: both in slot 3.
        for r in riders.iter_mut() {
            r.node.tick(T0 + FRAME_MS);
            r.node.slot = Some(3);
        }
        let end = T0 + 2 * 60_000;
        ride(&mut riders, end);
        settled(&riders, end);
    }

    #[test]
    fn a_collision_is_found_with_only_later_peers() {
        // Three riders share slot 2; the two others send later in the frame.
        let key = GroupKey::from_passphrase("g");
        let mut riders: Vec<Rider> = (0..5)
            .map(|i| Rider {
                node: Node::new(key.clone(), 100 + i, "r", T0),
                clock_error: 0,
                joins_ms: T0,
            })
            .collect();
        for (r, slot) in riders.iter_mut().zip([2, 2, 2, 8, 12]) {
            r.node.tick(T0 + FRAME_MS);
            r.node.slot = Some(slot);
        }
        let end = T0 + 2 * 60_000;
        ride(&mut riders, end);
        settled(&riders, end);
    }

    #[test]
    fn replayed_beacons_are_ignored() {
        let key = GroupKey::from_passphrase("g");
        let mut a = Node::new(key.clone(), 1, "a", T0);
        let mut b = Node::new(key, 2, "b", T0);
        a.tick(T0 + FRAME_MS);
        let at = a.next_transmission(T0 + FRAME_MS).unwrap();
        let packet = a.beacon(at, &Status::default()).unwrap();
        assert!(b.receive(at + 200, &packet, -80).is_some());
        assert!(
            b.receive(at + 300, &packet, -80).is_none(),
            "same frame again"
        );
        assert!(
            b.receive(at + 5 * FRAME_MS, &packet, -80).is_none(),
            "much later"
        );
    }
}
