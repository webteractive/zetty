//! Protocol versions and session names.

use std::ops::RangeInclusive;

use crate::msg::Msg;

pub const PROTOCOL: u16 = 1;
pub const SUPPORTED: RangeInclusive<u16> = 1..=1;

/// The highest version both sides speak, or the refusal to send back.
pub fn negotiate(peer_min: u16, peer_max: u16) -> Result<u16, Msg> {
    let (ours_min, ours_max) = (*SUPPORTED.start(), *SUPPORTED.end());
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
