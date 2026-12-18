//! `GROUP.TXT` on the SD card: joins the board to a group ride.
//!
//! ```text
//! # Everyone in the group uses the same passphrase.
//! passphrase sunday coffee ride from the bakery
//! name ann
//! ```
//!
//! Without the file (or without a passphrase in it) the radio stays off.

/// What `GROUP.TXT` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings<'a> {
    pub passphrase: &'a str,
    /// Up to three letters, shown to the others; empty if not given.
    pub name: &'a str,
}

/// Passphrases shorter than this are easy to guess from a captured beacon.
pub const MIN_PASSPHRASE: usize = 12;

pub fn parse(text: &str) -> Option<Settings<'_>> {
    let mut passphrase = None;
    let mut name = "";
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match key {
            "passphrase" => passphrase = Some(value.trim()).filter(|p| !p.is_empty()),
            "name" => name = value.trim(),
            _ => {}
        }
    }
    Some(Settings {
        passphrase: passphrase?,
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_passphrase_and_name() {
        let s = parse("# group\npassphrase  sunday coffee ride \r\nname ann\n").unwrap();
        assert_eq!(s.passphrase, "sunday coffee ride");
        assert_eq!(s.name, "ann");
    }

    #[test]
    fn needs_a_passphrase() {
        assert_eq!(parse("name ann\n"), None);
        assert_eq!(parse("passphrase\nname x"), None);
        assert_eq!(parse("").map(|s| s.name), None);
        assert_eq!(parse("passphrase abc").unwrap().name, "");
    }
}
