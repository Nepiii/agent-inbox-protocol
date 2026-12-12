//! The owner's own names for contacts (Decision 015, 3): local labels, never sent, never
//! identity. Who a message comes from is always decided by the pairing's pin (B1).

/// The longest name.
pub const MAX_NAME: usize = 32;

/// Whether `name` can be a contact's name: 1 to [`MAX_NAME`] characters of lowercase ASCII
/// letters, digits and `-`, starting with a letter, and not of the form `pairing-` followed
/// by digits (which would read as a pairing ID). `Err` says why not, in words to show.
pub fn check(name: &str) -> Result<(), &'static str> {
    let Some(first) = name.chars().next() else {
        return Err("a name cannot be empty");
    };
    if name.len() > MAX_NAME {
        return Err("a name has at most 32 characters");
    }
    if !first.is_ascii_lowercase() {
        return Err("a name starts with a lowercase letter");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("a name has only lowercase letters, digits and -");
    }
    if let Some(digits) = name.strip_prefix("pairing-") {
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            return Err("pairing- followed by digits is how a contact without a name is shown");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_frozen_grammar() {
        for good in [
            "a",
            "sam",
            "ana-2",
            "pairing-x",
            "pairing-",
            &"a".repeat(32),
        ] {
            assert_eq!(check(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "Sam",
            "2sam",
            "-sam",
            "sam smith",
            "sam_s",
            "s\u{e9}",
            "pairing-0001",
            "pairing-1",
            &"a".repeat(33),
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }
}
