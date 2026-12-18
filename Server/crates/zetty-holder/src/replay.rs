//! What a replayed screen may contain: text and SGR colours, nothing else.
//! Every other escape sequence (modes such as the alternate screen, mouse
//! reporting or bracketed paste, titles, queries, device controls) is
//! dropped, so a saved screen cannot change how the new session behaves.

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
/// The 8-bit string terminator.
const ST8: u8 = 0x9c;

pub fn text_and_colours(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == ESC {
            i = match input.get(i + 1) {
                None => input.len(),
                Some(b'[') => skip_csi(input, i + 2, i, &mut out),
                // OSC, DCS, SOS, PM, APC.
                Some(b']' | b'P' | b'X' | b'^' | b'_') => skip_string(input, i + 2),
                // An escape with an intermediate byte, such as ESC ( B.
                Some(0x20..=0x2f) => (i + 3).min(input.len()),
                Some(_) => i + 2,
            };
            continue;
        }
        if lone_c1(input, i) {
            // 8-bit forms of CSI and the control strings: drop the whole
            // sequence, not just its introducer.
            i = match b {
                0x9b => skip_csi(input, i + 1, i, &mut Vec::new()),
                0x90 | 0x98 | 0x9d | 0x9e | 0x9f => skip_string(input, i + 1),
                _ => i + 1,
            };
            continue;
        }
        if matches!(b, b'\r' | b'\n' | b'\t' | 0x08) || b >= 0x20 && b != 0x7f {
            out.push(b);
        }
        i += 1;
    }
    out
}

/// A byte in 0x80-0x9f that is not part of a UTF-8 character is an 8-bit
/// control (0x9b starts a CSI); inside one it is a continuation byte.
fn lone_c1(input: &[u8], i: usize) -> bool {
    if !(0x80..0xa0).contains(&input[i]) {
        return false;
    }
    let mut j = i;
    while j > 0 && (0x80..0xc0).contains(&input[j - 1]) && i - j < 3 {
        j -= 1;
    }
    !(j > 0 && input[j - 1] >= 0xc0)
}

/// Skips a CSI whose parameters start at `params`; copies it (from `start`)
/// to `out` when it is a plain SGR. Returns the index after it.
fn skip_csi(input: &[u8], params: usize, start: usize, out: &mut Vec<u8>) -> usize {
    let mut j = params;
    while j < input.len() && !(0x40..=0x7e).contains(&input[j]) {
        j += 1;
    }
    if j >= input.len() {
        return input.len();
    }
    let plain = input[params..j]
        .iter()
        .all(|c| c.is_ascii_digit() || *c == b';' || *c == b':');
    if input[j] == b'm' && plain && input[start] == ESC {
        out.extend_from_slice(&input[start..=j]);
    }
    j + 1
}

/// Skips a control string to its BEL or string terminator (ESC \ or 0x9c).
fn skip_string(input: &[u8], from: usize) -> usize {
    let mut j = from;
    while j < input.len() {
        match input[j] {
            BEL | ST8 => return j + 1,
            ESC if input.get(j + 1) == Some(&b'\\') => return j + 2,
            _ => j += 1,
        }
    }
    input.len()
}

#[cfg(test)]
mod tests {
    use super::text_and_colours;

    #[test]
    fn keeps_text_newlines_and_sgr() {
        let s = b"a\x1b[1;31mb\x1b[0m\r\nc\xe2\x94\x80";
        assert_eq!(text_and_colours(s), s.to_vec());
    }

    #[test]
    fn drops_modes_titles_and_device_strings() {
        let s = b"\x1b[?1049h\x1b[?2004h\x1b]0;t\x07\x1bP+q\x1b\\\x1b(Bx\x1b[2J\x1b[5;5Hy\x9b2Jz\x9d0;t\x9c";
        assert_eq!(text_and_colours(s), b"xyz".to_vec());
    }

    #[test]
    fn a_truncated_sequence_ends_quietly() {
        assert_eq!(text_and_colours(b"ok\x1b[31"), b"ok".to_vec());
        assert_eq!(text_and_colours(b"ok\x1b]0;never ends"), b"ok".to_vec());
        assert_eq!(text_and_colours(b"ok\x1b"), b"ok".to_vec());
    }
}
