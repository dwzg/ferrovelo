//! A simulated group ride: every rider runs the real protocol
//! ([`ferrovelo_group::Node`]) over an ideal radio channel where only
//! overlapping transmissions are lost. The first rider is "us".

use ferrovelo_core::geo::LatLon;
use ferrovelo_group::{FRAME_MS, Flags, GroupKey, Node, Status};

pub struct Rider {
    pub name: &'static str,
    pub position: LatLon,
    pub flags: u8,
    /// Seconds after our start at which this rider stops sending (out of
    /// range, battery gone): shows as stale.
    pub silent_after_s: Option<u64>,
}

/// Simulated airtime of one beacon (SF9, 250 kHz, 34 bytes: 123 ms).
const AIRTIME_MS: u64 = 125;
const STEP_MS: u64 = 5;
/// A GNSS time to start from.
const T0: u64 = 1_797_000_000_000;

pub struct Outcome {
    pub node: Node,
    pub now_ms: u64,
    pub collisions: usize,
}

/// Runs the ride for `seconds` and returns our node, as it stands then.
pub fn simulate(riders: &[Rider], seconds: u64, sos: Option<usize>) -> Outcome {
    let key = GroupKey::from_passphrase("ferrovelo simulator ride");
    let mut nodes: Vec<Node> = riders
        .iter()
        .enumerate()
        .map(|(i, r)| {
            // Riders switch on a little apart, like in a car park.
            let on = T0 + i as u64 * 1_300;
            Node::new(key.clone(), 0x1000 + i as u16 * 77, r.name, on)
        })
        .collect();
    let end = T0 + seconds * 1000;
    let mut on_air: Vec<(u64, usize, [u8; ferrovelo_group::beacon::LEN])> = Vec::new();
    let mut collisions = 0;
    let mut t = T0;
    while t < end {
        for (i, (node, r)) in nodes.iter_mut().zip(riders).enumerate() {
            if t < T0 + i as u64 * 1_300 {
                continue;
            }
            if r.silent_after_s.is_some_and(|s| t >= T0 + s * 1000) {
                continue;
            }
            let mut flags = r.flags;
            if sos == Some(i) {
                flags |= Flags::SOS;
            }
            let status = Status {
                position: Some(r.position),
                speed_mps: 7.5,
                heading_deg: 40.0,
                flags,
                battery_pct: 70,
            };
            if let Some(p) = node.beacon(t, &status) {
                on_air.push((t, i, p));
            }
        }
        // Packets that end now (starts and airtime are whole steps).
        let done: Vec<_> = on_air
            .iter()
            .filter(|(start, _, _)| start + AIRTIME_MS == t)
            .copied()
            .collect();
        for &(start, from, packet) in &done {
            let overlaps = on_air
                .iter()
                .any(|&(s, f, _)| f != from && s < start + AIRTIME_MS && start < s + AIRTIME_MS);
            if overlaps {
                collisions += 1;
                continue;
            }
            for (i, node) in nodes.iter_mut().enumerate() {
                if i != from && t >= T0 + i as u64 * 1_300 {
                    let d = riders[from].position.distance_m(riders[i].position);
                    // A rough path loss for the RSSI, not used for delivery.
                    let rssi = -60 - (20.0 * (d.max(1.0)).log10()) as i16;
                    node.receive(t, &packet, rssi);
                }
            }
        }
        // Finished packets stay one more airtime: later ones may overlap.
        on_air.retain(|&(s, _, _)| s + 2 * AIRTIME_MS > t);
        for node in nodes.iter_mut() {
            node.tick(t);
        }
        if std::env::var("GROUP_TRACE").is_ok() && (t - T0) % 10_000 == 9_995 {
            let slots: Vec<_> = nodes
                .iter()
                .map(|n| (n.slot(), n.peers().count()))
                .collect();
            eprintln!(
                "t={:>3}s {slots:?} collisions {collisions}",
                (t - T0) / 1000
            );
        }
        t += STEP_MS;
    }
    debug_assert!(end - T0 >= 2 * FRAME_MS, "too short to settle");
    Outcome {
        node: nodes.swap_remove(0),
        now_ms: end,
        collisions,
    }
}
