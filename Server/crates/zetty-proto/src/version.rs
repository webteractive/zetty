//! Protocol versions and session names.

use std::ops::RangeInclusive;

use crate::msg::Msg;

/// Raised only for a change an older build cannot read; a new message is
/// not one (an older build answers it `Unsupported`, see `Msg::Unknown`).
pub const PROTOCOL: u16 = 1;
pub const SUPPORTED: RangeInclusive<u16> = supported(PROTOCOL);

/// What a build at `protocol` speaks: its own version and the one before,
/// so a machine one release behind (a Linux box updated by hand) still
/// works with the rest.
pub const fn supported(protocol: u16) -> RangeInclusive<u16> {
    let oldest = if protocol > 1 { protocol - 1 } else { 1 };
    RangeInclusive::new(oldest, protocol)
}

/// What whoever greets a holder offers: every version since the first.
/// Holders outlive the builds that started them (an update never restarts
/// one), so a supervisor any number of bumps on must still reach them;
/// every build keeps speaking each of these to a holder.
pub const HOLDERS: RangeInclusive<u16> = holder_window(PROTOCOL);

/// `HOLDERS` for a build at `protocol`.
pub const fn holder_window(protocol: u16) -> RangeInclusive<u16> {
    RangeInclusive::new(1, protocol)
}

/// The highest version both sides speak, or the refusal to send back.
pub fn negotiate(peer_min: u16, peer_max: u16) -> Result<u16, Msg> {
    negotiate_with(&SUPPORTED, peer_min, peer_max)
}

/// `negotiate` for a side that speaks `ours`.
pub fn negotiate_with(
    ours: &RangeInclusive<u16>,
    peer_min: u16,
    peer_max: u16,
) -> Result<u16, Msg> {
    let (ours_min, ours_max) = (*ours.start(), *ours.end());
    let top = peer_max.min(ours_max);
    if top >= peer_min.max(ours_min) {
        Ok(top)
    } else {
        Err(Msg::Refuse {
            reason: format!(
                "this side speaks protocol {ours_min}..={ours_max}, the other {peer_min}..={peer_max}: update the older one"
            ),
            min: ours_min,
            max: ours_max,
        })
    }
}

/// A session name is safe to use as a file name: 1 to 64 of `A-Z a-z 0-9 . _ -`,
/// and not `.` or `..`.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
