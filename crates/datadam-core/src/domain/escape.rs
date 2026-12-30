//! Writing text with some characters escaped, straight into a buffer. A big
//! export does this for every cell, so it copies whole runs of plain text and
//! makes no strings of its own.

/// How many bytes to look at in one go. The compiler turns a check of this
/// many into a few vector instructions.
const CHUNK: usize = 16;

/// The first byte in `bytes` that `special` picks.
fn find(bytes: &[u8], special: impl Fn(u8) -> bool) -> Option<usize> {
    let (chunks, _) = bytes.as_chunks::<CHUNK>();
    let plain = chunks
        .iter()
        // No early exit in a chunk: that is what lets it look at all bytes at once.
        .take_while(|chunk| !chunk.iter().fold(false, |any, &b| any | special(b)))
        .count();
    let start = plain * CHUNK;
    bytes[start..]
        .iter()
        .position(|&b| special(b))
        .map(|i| start + i)
}

pub(super) fn contains(s: &str, special: impl Fn(u8) -> bool) -> bool {
    find(s.as_bytes(), special).is_some()
}

/// Appends `s` to `out`. For every byte that `special` picks it calls `escape`
/// instead, with that byte and the text after it.
///
/// `special` may only pick ASCII: other bytes can be part of a character.
pub(super) fn push_escaped(
    out: &mut String,
    s: &str,
    special: impl Fn(u8) -> bool,
    escape: impl Fn(&mut String, u8, &str),
) {
    let mut rest = s;
    while let Some(at) = find(rest.as_bytes(), &special) {
        let byte = rest.as_bytes()[at];
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        escape(out, byte, rest);
    }
    out.push_str(rest);
}
