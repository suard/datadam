//! Numbers and sizes for people.

/// `1,234,567`.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// `1 row`, `1,234 rows`.
pub fn count(n: u64, what: &str) -> String {
    format!("{} {}", thousands(n), plural(n, what))
}

/// `what`, or more of it when there is not exactly one.
pub fn plural(n: u64, what: &str) -> String {
    if n == 1 {
        what.into()
    } else {
        format!("{what}s")
    }
}

/// `0 B`, `1023 B`, `1.5 KiB`, `12.4 MiB`: binary units, one decimal above
/// bytes.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1204), "1,204");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(thousands(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn one_row_is_not_rows() {
        assert_eq!(count(0, "row"), "0 rows");
        assert_eq!(count(1, "row"), "1 row");
        assert_eq!(count(1_234, "row"), "1,234 rows");
    }

    #[test]
    fn sizes_in_binary_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(13_002_342), "12.4 MiB");
        assert_eq!(human_size(5 * 1024u64.pow(3)), "5.0 GiB");
        assert_eq!(human_size(3 * 1024u64.pow(4)), "3.0 TiB");
    }
}
