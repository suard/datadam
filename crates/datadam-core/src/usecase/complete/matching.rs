//! How well typed letters fit a name.

use std::collections::HashSet;
use std::ops::Range;

/// From good to poor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// The whole name.
    Exact,
    /// Its start.
    Prefix,
    /// The starts of its parts: `cid` in `customer_id`.
    Parts,
    /// Somewhere inside it.
    Inside,
    /// All letters in order, with others in between.
    Scattered,
}

impl Fit {
    /// Good enough to go before everything of a later kind.
    pub fn is_good(self) -> bool {
        self <= Fit::Parts
    }
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Finds `typed` in `name`, in any case. Also gives the parts of `name` that
/// match, in bytes.
pub fn find(typed: &str, name: &str) -> Option<(Fit, Vec<Range<usize>>)> {
    if typed.is_empty() {
        return Some((Fit::Prefix, Vec::new()));
    }
    // Most names stop here.
    let mut rest = name.chars();
    if !typed.chars().all(|t| rest.any(|n| same(t, n))) {
        return None;
    }
    let typed: Vec<char> = typed.chars().collect();
    let letters: Vec<(usize, char)> = name.char_indices().collect();
    let starts_at = |at: usize| {
        letters.len() >= at + typed.len()
            && typed
                .iter()
                .zip(&letters[at..])
                .all(|(t, (_, n))| same(*t, *n))
    };
    let run = |at: usize| (at..at + typed.len()).collect::<Vec<_>>();
    let (fit, at) = if starts_at(0) {
        let whole = letters.len() == typed.len();
        (if whole { Fit::Exact } else { Fit::Prefix }, run(0))
    } else if let Some(at) = by_parts(&typed, &letters) {
        (Fit::Parts, at)
    } else if let Some(at) = (typed.len() > 1)
        .then(|| (1..letters.len()).find(|at| starts_at(*at)))
        .flatten()
    {
        (Fit::Inside, run(at))
    } else if typed.len() > 2 && same(typed[0], letters[0].1) {
        (Fit::Scattered, scattered(&typed, &letters))
    } else {
        return None;
    };
    Some((fit, ranges(&at, &letters)))
}

/// Whether a part of the name starts here: after a `_`, or at a capital.
fn is_start(letters: &[(usize, char)], at: usize) -> bool {
    let c = letters[at].1;
    let Some(before) = at.checked_sub(1).map(|i| letters[i].1) else {
        return true;
    };
    c.is_alphanumeric() && !before.is_alphanumeric() || c.is_uppercase() && before.is_lowercase()
}

/// Every letter either goes on where the last one was, or starts a part.
fn by_parts(typed: &[char], letters: &[(usize, char)]) -> Option<Vec<usize>> {
    fn go(
        typed: &[char],
        letters: &[(usize, char)],
        from: usize,
        found: &mut Vec<usize>,
        failed: &mut HashSet<(usize, usize)>,
    ) -> bool {
        let Some(t) = typed.get(found.len()) else {
            return true;
        };
        let key = (found.len(), from);
        if failed.contains(&key) {
            return false;
        }
        for at in from..letters.len() {
            let goes_on = at == from && !found.is_empty();
            if same(*t, letters[at].1) && (goes_on || is_start(letters, at)) {
                found.push(at);
                if go(typed, letters, at + 1, found, failed) {
                    return true;
                }
                found.pop();
            }
        }
        failed.insert(key);
        false
    }
    let mut found = Vec::new();
    go(typed, letters, 0, &mut found, &mut HashSet::new()).then_some(found)
}

fn scattered(typed: &[char], letters: &[(usize, char)]) -> Vec<usize> {
    let mut typed = typed.iter().peekable();
    let hits = letters.iter().enumerate().filter(|(_, (_, n))| {
        let hit = typed.peek().is_some_and(|t| same(**t, *n));
        if hit {
            typed.next();
        }
        hit
    });
    hits.map(|(i, _)| i).collect()
}

fn ranges(at: &[usize], letters: &[(usize, char)]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (start, c) in at.iter().map(|i| letters[*i]) {
        let end = start + c.len_utf8();
        match out.last_mut() {
            Some(last) if last.end == start => last.end = end,
            _ => out.push(start..end),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(typed: &str, name: &str) -> Option<(Fit, String)> {
        let (fit, parts) = find(typed, name)?;
        let mut out = name.to_string();
        for part in parts.iter().rev() {
            out.insert(part.end, ']');
            out.insert(part.start, '[');
        }
        Some((fit, out))
    }

    #[test]
    fn finds_names_and_shows_where() {
        let is = |typed, name, fit, out: &str| {
            assert_eq!(shown(typed, name), Some((fit, out.into())), "{typed}");
        };
        is("ID", "id", Fit::Exact, "[id]");
        is("cust", "customer_id", Fit::Prefix, "[cust]omer_id");
        is("cid", "customer_id", Fit::Parts, "[c]ustomer_[id]");
        is("id", "customer_id", Fit::Parts, "customer_[id]");
        is("ca", "createdAt", Fit::Parts, "[c]reated[A]t");
        is("coco", "country_code", Fit::Parts, "[co]untry_[co]de");
        is("tome", "customer_id", Fit::Inside, "cus[tome]r_id");
        is("ctmr", "customer_id", Fit::Scattered, "[c]us[t]o[m]e[r]_id");
        is("é", "État_é", Fit::Prefix, "[É]tat_é");
    }

    #[test]
    fn leaves_out_what_does_not_fit() {
        assert_eq!(shown("x", "customer_id"), None);
        assert_eq!(shown("dic", "customer_id"), None);
        // One letter in the middle, or two apart, are found in almost anything.
        assert_eq!(shown("o", "customer_id"), None);
        assert_eq!(shown("cm", "customer_id"), None);
    }

    #[test]
    fn nothing_typed_fits_everything() {
        assert_eq!(shown("", "a"), Some((Fit::Prefix, "a".into())));
    }

    #[test]
    fn a_hopeless_name_does_not_take_long() {
        let name = "a_".repeat(200);
        assert!(find(&format!("{}b", "a".repeat(60)), &name).is_none());
        assert!(find(&"a".repeat(150), &name).is_some());
    }
}
