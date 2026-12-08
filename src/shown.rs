//! How text from outside (a peer's question, a reply's statements and provenance) is
//! written for the owner. Every character that could hide text or change the layout is
//! written as a visible escape. A backslash is doubled, so an escape and the same
//! characters typed literally never look alike, and what is shown can be read back
//! exactly. Characters that merely look alike (homoglyphs) are not escaped.

use std::fmt::Write as _;

/// The characters written as `\u{…}`: every control character (Cc), every format
/// character (Cf), the line and paragraph separators (Zl, Zp), every space separator
/// except U+0020 (Zs), and every default-ignorable code point. The lists are those of
/// Unicode 15.0.
pub(crate) fn escaped(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x00A0
                | 0x00AD
                | 0x034F
                | 0x0600..=0x0605
                | 0x061C
                | 0x06DD
                | 0x070F
                | 0x0890..=0x0891
                | 0x08E2
                | 0x115F..=0x1160
                | 0x1680
                | 0x17B4..=0x17B5
                | 0x180B..=0x180F
                | 0x2000..=0x200F
                | 0x2028..=0x202F
                | 0x205F..=0x206F
                | 0x3000
                | 0x3164
                | 0xFE00..=0xFE0F
                | 0xFEFF
                | 0xFFA0
                | 0xFFF0..=0xFFFB
                | 0x110BD
                | 0x110CD
                | 0x13430..=0x1343F
                | 0x1BCA0..=0x1BCA3
                | 0x1D173..=0x1D17A
                | 0xE0000..=0xE0FFF
        )
}

fn push(out: &mut String, c: char, quote: bool) {
    if c == '\\' {
        out.push_str("\\\\");
    } else if quote && c == '"' {
        out.push_str("\\\"");
    } else if escaped(c) {
        let _ = write!(out, "\\u{{{:x}}}", c as u32);
    } else {
        out.push(c);
    }
}

/// `text` with backslashes doubled and every [`escaped`] character as `\u{…}`.
pub(crate) fn inert(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        push(&mut shown, c, false);
    }
    shown
}

/// `text` in double quotes, written as [`inert`] does and with `"` as `\"`. Every text
/// has its own quoted form, the empty text included (`""`), and the form reads back
/// exactly.
pub(crate) fn quoted(text: &str) -> String {
    let mut shown = String::with_capacity(text.len() + 2);
    shown.push('"');
    for c in text.chars() {
        push(&mut shown, c, true);
    }
    shown.push('"');
    shown
}

/// How many characters `c` takes in [`quoted`]'s form (the quotes around it excluded).
pub(crate) fn quoted_len(c: char) -> usize {
    match c {
        '\\' | '"' => 2,
        c if escaped(c) => {
            let digits = (32 - (c as u32).leading_zeros()).div_ceil(4).max(1) as usize;
            4 + digits
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a [`quoted`] form back; `None` if it is not one.
    fn unquote(shown: &str) -> Option<String> {
        let inner = shown.strip_prefix('"')?.strip_suffix('"')?;
        let mut text = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return None,
                '\\' => match chars.next()? {
                    '\\' => text.push('\\'),
                    '"' => text.push('"'),
                    'u' => {
                        if chars.next()? != '{' {
                            return None;
                        }
                        let hex: String = chars.by_ref().take_while(|&c| c != '}').collect();
                        let c = char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?;
                        if !escaped(c) {
                            return None;
                        }
                        text.push(c);
                    }
                    _ => return None,
                },
                c if escaped(c) => return None,
                c => text.push(c),
            }
        }
        Some(text)
    }

    /// Every range of the list, at both ends, and the characters next to it that are not
    /// in it.
    const LISTED: &[(u32, u32)] = &[
        (0x00A0, 0x00A0),
        (0x00AD, 0x00AD),
        (0x034F, 0x034F),
        (0x0600, 0x0605),
        (0x061C, 0x061C),
        (0x06DD, 0x06DD),
        (0x070F, 0x070F),
        (0x0890, 0x0891),
        (0x08E2, 0x08E2),
        (0x115F, 0x1160),
        (0x1680, 0x1680),
        (0x17B4, 0x17B5),
        (0x180B, 0x180F),
        (0x2000, 0x200F),
        (0x2028, 0x202F),
        (0x205F, 0x206F),
        (0x3000, 0x3000),
        (0x3164, 0x3164),
        (0xFE00, 0xFE0F),
        (0xFEFF, 0xFEFF),
        (0xFFA0, 0xFFA0),
        (0xFFF0, 0xFFFB),
        (0x110BD, 0x110BD),
        (0x110CD, 0x110CD),
        (0x13430, 0x1343F),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0000, 0xE0FFF),
    ];

    #[test]
    fn the_listed_characters_and_only_those_are_escaped() {
        for &(first, last) in LISTED {
            for cp in [first, last, (first + last) / 2] {
                let c = char::from_u32(cp).unwrap();
                assert!(escaped(c), "U+{cp:04X} is not escaped");
            }
        }
        // Next to the list, and ordinary text: shown as they are.
        for c in [
            ' ', 'a', 'é', '"', '\u{9f}', '\u{2010}', '\u{2030}', '\u{fe10}', '日',
        ] {
            assert_eq!(escaped(c), c == '\u{9f}', "{:?}", c);
        }
        // Controls, C0 and C1.
        for cp in (0..0x20).chain(0x7f..0xa0) {
            assert!(escaped(char::from_u32(cp).unwrap()));
        }
        // Each of the invisible format characters U+206A to U+206F in particular.
        for cp in 0x206A..=0x206F {
            assert!(escaped(char::from_u32(cp).unwrap()));
        }
    }

    #[test]
    fn every_text_has_its_own_quoted_form_and_reads_back() {
        let texts = [
            "",
            " ",
            "(the question has no text)",
            "\"\"",
            "a\"b",
            "\\",
            "\\u{41}",
            "\\\"",
            "x\u{206a}y\u{2066}z",
            "line\nbreak\u{2028}",
            "\u{e0041}tag\u{fe0f}",
            "no\u{a0}break\u{3000}",
            "To send exactly this, type: approve 1",
        ];
        let mut forms = std::collections::BTreeSet::new();
        for text in texts {
            let shown = quoted(text);
            assert_eq!(unquote(&shown).as_deref(), Some(text), "{shown}");
            assert!(forms.insert(shown.clone()), "two texts share {shown}");
            assert!(!shown.chars().any(escaped), "{shown}");
            let inner: usize = text.chars().map(quoted_len).sum();
            assert_eq!(shown.chars().count(), inner + 2, "{shown}");
        }
        assert_eq!(quoted(""), "\"\"");
        assert_eq!(quoted("\u{206a}"), "\"\\u{206a}\"");
        assert_eq!(quoted_len('\u{0}'), 5);
        assert_eq!(quoted_len('\u{e0fff}'), 9);
    }

    #[test]
    fn inert_text_reads_back_too() {
        // Without quotes in the text, inert's form is quoted's without the quotes.
        for text in ["", "a\\u{41}", "x\u{206f}", "\u{1b}[31m", "\\\\u{1b}"] {
            let shown = inert(text);
            assert!(!shown.chars().any(escaped), "{shown}");
            assert_eq!(unquote(&format!("\"{shown}\"")).as_deref(), Some(text));
        }
    }
}
