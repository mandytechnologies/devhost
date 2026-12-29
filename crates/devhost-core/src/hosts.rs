//! Managing DevHost's block inside `/etc/hosts`.
//!
//! Each domain gets an IPv4 and an IPv6 entry. The IPv6 line avoids the slow
//! lookups macOS can do for `.local` names (Bonjour/mDNS).

pub const BEGIN: &str = "# >>> devhost >>>";
pub const END: &str = "# <<< devhost <<<";

pub fn block(domains: &[String]) -> String {
    if domains.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(BEGIN);
    out.push('\n');
    out.push_str("# Managed by DevHost. Edits inside this block are overwritten.\n");
    for d in domains {
        out.push_str(&format!("127.0.0.1 {d}\n"));
        out.push_str(&format!("::1 {d}\n"));
    }
    out.push_str(END);
    out.push('\n');
    out
}

/// Replace DevHost's block in `existing` (or add one) and return the new file.
/// Everything outside the block is left exactly as it was.
pub fn apply(existing: &str, domains: &[String]) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in existing.lines() {
        let t = line.trim();
        if t == BEGIN {
            inside = true;
            continue;
        }
        if inside {
            if t == END {
                inside = false;
            }
            continue;
        }
        kept.push(line);
    }
    let mut out = kept.join("\n");
    while out.ends_with('\n') {
        out.pop();
    }
    if !domains.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&block(domains));
        return out;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "127.0.0.1 localhost\n255.255.255.255 broadcasthost\n::1 localhost\n";

    #[test]
    fn appends_block_and_keeps_existing_lines() {
        let out = apply(BASE, &["avc.local".to_string()]);
        assert!(out.starts_with(BASE.trim_end()));
        assert!(out.contains("127.0.0.1 avc.local"));
        assert!(out.contains("::1 avc.local"));
        assert!(out.ends_with(&format!("{END}\n")));
    }

    #[test]
    fn is_idempotent() {
        let once = apply(BASE, &["avc.local".to_string()]);
        let twice = apply(&once, &["avc.local".to_string()]);
        assert_eq!(once, twice);
    }

    #[test]
    fn replaces_and_removes_the_block() {
        let once = apply(BASE, &["avc.local".to_string(), "shop.local".to_string()]);
        let smaller = apply(&once, &["shop.local".to_string()]);
        assert!(!smaller.contains("avc.local"));
        assert!(smaller.contains("shop.local"));
        let none = apply(&smaller, &[]);
        assert_eq!(none, BASE);
    }
}
