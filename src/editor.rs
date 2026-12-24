//! The console's own line editor at `inbox> ` (the prompt after a `*` notice, v0.2.1).
//!
//! At the interactive command line only, the terminal is read as it is typed, without
//! the driver's echo, and the line is kept here: what is shown on the last `inbox> ` line
//! is exactly this editor's line, and Return sends exactly that. Pure logic: bytes in,
//! what to write to the screen and what was submitted out. The terminal itself is in
//! `cli`.
//!
//! Two ways to draw a line (review-security, 12-21 07:28Z and #271):
//!
//! - **In place**, only while every character of the line is in [`narrow`] (one column
//!   on every terminal), the window's size is known, the line was drawn from a known
//!   place since the last resize, and the prompt and line fit the window with rows to
//!   spare ([`IN_PLACE_MARGIN`]): Backspace and Ctrl-U erase and redraw in place, and a
//!   line that fills its row exactly moves the cursor down itself.
//! - **Append only**, in every other case: no width is ever relied on. Typing is echoed
//!   at the cursor and nothing else; any other change (Backspace, Ctrl-U, a notice, a
//!   resize, a refusal, a message) starts a fresh row and the terminal draws `inbox> `
//!   and the whole line again from the exact bytes. Nothing on the screen is erased or
//!   overwritten. A fresh draw decides again.
//!
//! Either way the line stays within the window: counting every character outside
//! [`narrow`] as two columns, `inbox> ` and the line must fit the window's rows less one
//! ([`Window::UNKNOWN`] when its size is not known). An addition past that is refused
//! and the line kept ([`TOO_WIDE`]), so the start of a command never scrolls away.
//!
//! Keys: printable text, Backspace (one character, the last: a combining mark or a joiner
//! is removed alone, and the line is drawn again), Ctrl-U, Ctrl-D on an empty line,
//! Return, and the Escape key alone ([`ESCAPE_CLEARS`]). The arrow keys, Home, End and
//! Delete do nothing but say, once a session, [`KEYS_HINT`]; Insert, Page Up and Down,
//! F1 to F12 and Tab do nothing. Alt with a letter or a digit, and a control key, are
//! ignored with [`KEY_IGNORED`] and the line kept ([`IGNORE_SINGLE_KEYS`]). Nothing else
//! is a key: any other, malformed, incomplete or timed-out sequence refuses the line, and
//! all input is dropped until it pauses ([`QUIET_WAIT`]), so no tail of it is read as
//! text. A character that is invisible or misleading ([`refused`]), invalid UTF-8 and a
//! line over [`MAX_COMMAND`] refuse the whole line. A marked paste is refused whole too,
//! except as the words of a question ([`paste_allowed`]).

use std::time::Duration;

/// The prompt itself.
pub const PROMPT: &str = "inbox> ";
/// The longest command line, in bytes.
pub const MAX_COMMAND: usize = 16 * 1024;
/// design-ux's line for a refused paste.
pub const PASTE_REFUSED: &str = "Pasting is not accepted here. Type your command.";
/// design-ux's line for a key that is ignored, the line kept.
pub const KEY_IGNORED: &str = "That key cannot be used here. Your line is unchanged.";
/// design-ux's line for the Escape key alone: it clears the line.
pub const ESCAPE_CLEARS: &str = "Escape clears the line. Nothing was sent.";
/// design-ux's hint, once a session, for an arrow, Home, End or Delete.
pub const KEYS_HINT: &str =
    "Arrow keys are not used here. Backspace corrects; Ctrl-U or Escape clears the line.";
/// design-ux's line for a refused key or character: the line was cleared.
pub const NOT_TYPABLE: &str = "That key or character cannot be used here. Your line was cleared and nothing was sent. Type it again.";
/// design-ux's line for a line past [`MAX_COMMAND`].
pub const TOO_LONG: &str =
    "That line is too long. It was cleared and nothing was sent. Type a shorter one.";
/// design-ux's line for a write to the screen that did not arrive in full.
pub const NOT_SHOWN: &str = "Your terminal did not show the whole line, so it was cleared and nothing was sent. Type it again.";
/// A line whose pasted parts cannot be told from its typed ones (fail closed; the
/// failed-display style, words to be confirmed by design-ux).
pub const PASTE_UNKNOWN: &str = "Your inbox lost track of which parts of this line were pasted, so it was cleared and nothing was sent.\r\n  Type or paste it again.";
/// design-ux's line for an addition that would take the line past what the window shows
/// whole: nothing is added, and the line is kept.
pub const TOO_WIDE: &str = "This line has reached the longest this window can show whole. Press Return to send it, or Backspace to shorten it.";
/// design-ux's line for a line on the screen that can no longer be shown whole (the
/// window got smaller): it is cleared, and nothing is sent.
pub const NO_LONGER_SHOWN: &str = "This line is too long to show whole in this window, so it was not sent and was cleared. Make the window larger, or type a shorter line.";

/// The one switch for a single key that arrives whole and is on the allow-list of keys
/// with no use here (Alt with a letter or a digit, a control key): `true` ignores it and
/// keeps the line, with [`KEY_IGNORED`]; `false` refuses the line, as a malformed
/// sequence does.
pub const IGNORE_SINGLE_KEYS: bool = true;
/// The one switch for combining marks and joiners (ZWJ, variation selectors, tags) after
/// a visible character, which the editor has no rendering profile for: `true` hands the
/// line to the terminal's own line mode, to be typed again there ([`Output::legacy`]);
/// `false` refuses them as [`refused`] characters are.
pub const CLUSTERS_TO_LINE_MODE: bool = true;
/// design-ux's line when a line is handed to the terminal's own line mode for its
/// characters (outside the editor's profile, or a cluster it has none for).
pub const LEGACY_CHARACTERS: &str = "This line has characters this window may not show exactly, so it was not sent.\n  Type it again here, then press Return:";
/// design-ux's line when a line is handed to it because the window's size could not be
/// read.
pub const LEGACY_WINDOW: &str = "This window's size could not be read, so your line was not sent.\n  Type it again here, then press Return:";

/// Why a line was handed to the terminal's own line mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Legacy {
    Characters,
    WindowSize,
}

impl Legacy {
    /// design-ux's line for it.
    pub fn said(self) -> &'static str {
        match self {
            Legacy::Characters => LEGACY_CHARACTERS,
            Legacy::WindowSize => LEGACY_WINDOW,
        }
    }
}

/// The marks a terminal puts around pasted text once bracketed paste is on.
pub const PASTE_START: &[u8] = b"\x1b[200~";
pub const PASTE_END: &[u8] = b"\x1b[201~";
/// The longest key sequence (CSI) taken as one key.
const MAX_SEQUENCE: usize = 32;
/// How long a key sequence or a character may stay incomplete.
pub const KEY_WAIT: Duration = Duration::from_millis(100);
/// How long a paste may pause before its end is given up on.
pub const PASTE_WAIT: Duration = Duration::from_secs(1);
/// After a malformed sequence, all input is dropped until it pauses this long.
pub const QUIET_WAIT: Duration = Duration::from_millis(300);
/// In place, the prompt and line leave at least this many rows of the window free.
pub const IN_PLACE_MARGIN: usize = 3;

/// The window as the editor draws for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub cols: usize,
    pub rows: usize,
    /// The terminal said its size. Without it, nothing is edited in place.
    pub known: bool,
}

impl Window {
    /// The size assumed when the terminal does not say: 80 columns by 24 rows, the
    /// smallest common terminal, for the visible bound only.
    pub const UNKNOWN: Window = Window {
        cols: 80,
        rows: 24,
        known: false,
    };

    /// The window the terminal says it is: known only if it is at least [`MIN_COLS`] by
    /// [`MIN_ROWS`]. A smaller one is not attested against (nothing the editor draws in it
    /// could be shown whole with a message); its lines go to the terminal's own line mode,
    /// as with no size at all.
    pub fn known(cols: usize, rows: usize) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            known: cols >= MIN_COLS && rows >= MIN_ROWS,
        }
    }
}

/// The narrowest window the editor draws in: the prompt (7 columns), a command and a
/// contact on its first row, and every message of the editor wrapping to a few rows.
pub const MIN_COLS: usize = 20;
/// The lowest: a row for the line, the row the cursor may go on, and a row for a notice
/// or a message, so that the line can be drawn again below it whole.
pub const MIN_ROWS: usize = 3;

/// What a Return or Ctrl-D gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Submitted {
    /// The line, exactly as shown, and the byte ranges of it that came from a paste
    /// (in order, apart, on character boundaries), for the parser's question boundaries.
    Line(String, Vec<(usize, usize)>),
    /// Ctrl-D on an empty line: the owner's input ended.
    End,
}

/// The result of input or a timeout.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// What to write to the screen, in order.
    pub display: String,
    pub submitted: Option<Submitted>,
    /// Discard the terminal's waiting input once `display` is written: nothing that
    /// arrived before the fresh prompt may count as typed at it.
    pub discard_input: bool,
    /// The editor cannot attest how this line would be shown (a character outside its
    /// profile, or a window that does not say its size): the line was dropped, and is to
    /// be typed again in the terminal's own line mode, for this reason.
    pub legacy: Option<Legacy>,
}

enum Mode {
    Typing,
    /// Inside a marked paste: what came so far (bounded; `overflow` once past it).
    Paste {
        got: Vec<u8>,
        overflow: bool,
    },
    /// A paste whose end did not come: everything is dropped until its end mark, or
    /// until the input pauses.
    Draining {
        tail: Vec<u8>,
    },
    /// After a malformed sequence: everything is dropped until the input pauses.
    Quiet,
}

/// How the line is drawn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMode {
    InPlace,
    AppendOnly,
}

/// The line at `inbox> ` and where it is drawn.
pub struct LineEditor {
    line: String,
    /// How many characters of the line are not [`narrow`].
    wide: usize,
    /// The bytes of the line that came from a paste, as ranges.
    pasted: Vec<(usize, usize)>,
    /// Input not handled yet: an incomplete sequence, or what followed a Return.
    input: Vec<u8>,
    mode: Mode,
    /// The window the line was drawn for.
    window: Window,
    /// The prompt and line are on the screen, with the cursor after the line.
    drawn: bool,
    /// Drawn append only, whatever the line holds (decided at each fresh draw, and from
    /// a resize or a line past the in-place bound until the next).
    forced: bool,
    /// A write to the screen failed: what is shown is not known.
    uncertain: bool,
    /// [`KEYS_HINT`] was shown this session.
    hinted: bool,
    /// [`TOO_WIDE`] was said for this line, and it has not got shorter since.
    at_bound: bool,
    /// The terminal was found to draw [`ambiguous`] characters one column wide: they are
    /// then edited in place too. Never set yet: pending review-security's ruling on how
    /// that may be found out.
    pub ambiguous_is_narrow: bool,
}

impl Default for LineEditor {
    fn default() -> Self {
        Self {
            line: String::new(),
            wide: 0,
            pasted: Vec::new(),
            input: Vec::new(),
            mode: Mode::Typing,
            window: Window::UNKNOWN,
            drawn: false,
            forced: true,
            uncertain: false,
            hinted: false,
            at_bound: false,
            ambiguous_is_narrow: false,
        }
    }
}

/// The characters edited in place: one column wide on every terminal. Printable ASCII
/// and the letters and signs of the Latin, Greek and Cyrillic blocks, punctuation and
/// currency signs, without any character whose East Asian Width is Ambiguous (Unicode
/// 15.0.0, EastAsianWidth.txt, as Python's unicodedata 15.0.0 gives it): such a
/// character is one column on some terminals and two on others. No control, invisible,
/// combining, formatting or wide character.
pub fn narrow(c: char) -> bool {
    matches!(c,
        '\u{20}'..='\u{7E}' | '\u{A2}'..='\u{A3}' | '\u{A5}'..='\u{A6}' | '\u{A9}'
        | '\u{AB}'..='\u{AC}' | '\u{AF}' | '\u{B5}' | '\u{BB}' | '\u{C0}'..='\u{C5}'
        | '\u{C7}'..='\u{CF}' | '\u{D1}'..='\u{D6}' | '\u{D9}'..='\u{DD}'
        | '\u{E2}'..='\u{E5}' | '\u{E7}' | '\u{EB}' | '\u{EE}'..='\u{EF}' | '\u{F1}'
        | '\u{F4}'..='\u{F6}' | '\u{FB}' | '\u{FD}' | '\u{FF}'..='\u{100}'
        | '\u{102}'..='\u{110}' | '\u{112}' | '\u{114}'..='\u{11A}' | '\u{11C}'..='\u{125}'
        | '\u{128}'..='\u{12A}' | '\u{12C}'..='\u{130}' | '\u{134}'..='\u{137}'
        | '\u{139}'..='\u{13E}' | '\u{143}' | '\u{145}'..='\u{147}' | '\u{14C}'
        | '\u{14E}'..='\u{151}' | '\u{154}'..='\u{165}' | '\u{168}'..='\u{16A}'
        | '\u{16C}'..='\u{1CD}' | '\u{1CF}' | '\u{1D1}' | '\u{1D3}' | '\u{1D5}' | '\u{1D7}'
        | '\u{1D9}' | '\u{1DB}' | '\u{1DD}'..='\u{24F}' | '\u{386}' | '\u{388}'..='\u{38A}'
        | '\u{38C}' | '\u{38E}'..='\u{390}' | '\u{3AA}'..='\u{3B0}' | '\u{3C2}'
        | '\u{3CA}'..='\u{3CE}' | '\u{400}' | '\u{402}'..='\u{40F}' | '\u{450}'
        | '\u{452}'..='\u{482}' | '\u{48A}'..='\u{4FF}' | '\u{2011}'..='\u{2012}' | '\u{2017}'
        | '\u{201A}'..='\u{201B}' | '\u{201E}'..='\u{201F}' | '\u{2023}'
        | '\u{20A0}'..='\u{20A8}' | '\u{20AA}'..='\u{20AB}' | '\u{20AD}'..='\u{20BF}')
}

/// Characters that are invisible alone but visible text after a visible character: the
/// zero width joiner (inside an emoji sequence), the variation selectors and the tag
/// characters (of a flag sequence).
fn joiner(c: char) -> bool {
    matches!(c,
        '\u{200D}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{E0020}'..='\u{E007F}'
        | '\u{E0100}'..='\u{E01EF}')
}

/// A character two columns wide on every terminal: East Asian Wide or Fullwidth (Unicode
/// 15.0.0, as Python's unicodedata 15.0.0 gives it), not a mark, format, control,
/// private-use or unassigned code point, and not an emoji modifier (which joins the emoji
/// before it).
pub fn wide(c: char) -> bool {
    in_table(WIDE, c)
}

/// The editor's rendering profile: [`narrow`] (one column), [`ambiguous`] (one or two)
/// and [`wide`] (two). Anything else visible is handed to the terminal's own line mode.
pub fn supported(c: char) -> bool {
    narrow(c) || ambiguous(c) || wide(c)
}

fn in_table(table: &[(u32, u32)], c: char) -> bool {
    let n = c as u32;
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < n {
                std::cmp::Ordering::Less
            } else if lo > n {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// A combining mark (general category Mn, Mc or Me, Unicode 15.0.0).
fn mark(c: char) -> bool {
    in_table(MARKS, c)
}

/// Whether `c` is refused, as invisible or misleading, after `previous` (the line's last
/// character, if any): every control character (C0, DEL, C1); the bidirectional controls;
/// the invisible format characters (soft hyphen, zero width space and non-joiner, word
/// joiner and the invisible operators, the byte order mark, the interlinear annotation
/// marks, the Arabic, Syriac, Kaithi, Egyptian and shorthand format characters, the
/// musical format controls, the language tag), the invisible fillers (Hangul fillers,
/// combining grapheme joiner, Khmer inherent vowels, Mongolian free variation selectors);
/// the line and paragraph separators; noncharacters; a [`joiner`] with no visible
/// character before it; and, without [`CLUSTERS_TO_LINE_MODE`], every combining mark and
/// joiner. Everything else is visible text.
pub fn refused(c: char, previous: Option<char>) -> bool {
    if joiner(c) {
        return !CLUSTERS_TO_LINE_MODE
            || !previous.is_some_and(|p| !p.is_whitespace() && !joiner(p));
    }
    let n = c as u32;
    let invisible = c.is_control()
        || (n & 0xFFFE) == 0xFFFE
        || (0xFDD0..=0xFDEF).contains(&n)
        || matches!(c,
            // Bidirectional controls.
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            // Invisible format characters.
            | '\u{00AD}' | '\u{0600}'..='\u{0605}' | '\u{06DD}' | '\u{070F}'
            | '\u{0890}'..='\u{0891}' | '\u{08E2}' | '\u{180E}' | '\u{200B}' | '\u{200C}'
            | '\u{2060}'..='\u{2064}' | '\u{206A}'..='\u{206F}' | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}' | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0001}'
            // Invisible fillers.
            | '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180D}' | '\u{180F}' | '\u{3164}' | '\u{FFA0}'
            // Line and paragraph separators.
            | '\u{2028}' | '\u{2029}');
    invisible || (!CLUSTERS_TO_LINE_MODE && mark(c))
}

/// Whether `pasted` are byte ranges of `line` that can be relied on: each non-empty, on
/// character boundaries, within the line, in order and apart.
fn ranges_hold(line: &str, pasted: &[(usize, usize)]) -> bool {
    let mut end = 0;
    pasted.iter().all(|&(s, e)| {
        let ok = end <= s
            && s < e
            && e <= line.len()
            && line.is_char_boundary(s)
            && line.is_char_boundary(e);
        end = e;
        ok
    })
}

/// The one place that says where pasted text may be at `inbox>` (review-security's
/// rulings, 12-21, and #271): `pasted` are the byte ranges of `line` that came from a
/// paste. Only as the words of a question, read by the parser's own grammar (in
/// `askline`): the line starts with `ask` and a contact typed by the owner,
/// then whitespace typed by the owner before the first pasted byte; no word holding a
/// pasted byte starts with `--`; an option, its value and the whitespace on either side
/// of them are typed (`ask` reads `--type`, `--project` and `--minutes` anywhere after the
/// contact). Pasted `"` stay text: the parser drops a pair of enclosing quotes only when
/// both were typed ([`Submitted::Line`] carries the pasted ranges to it). Checked when a
/// paste is taken and again when the line is sent.
pub fn paste_allowed(line: &str, pasted: &[(usize, usize)]) -> bool {
    use crate::askline::{parts, words, Part};
    let Some(first) = pasted.iter().map(|r| r.0).min() else {
        return true;
    };
    let words = words(line);
    let holds_paste = |(s, e): (usize, usize)| pasted.iter().any(|&(ps, pe)| ps < e && s < pe);
    let [command, contact, rest @ ..] = &words[..] else {
        return false;
    };
    if &line[command.0..command.1] != "ask" || contact.1 > first {
        return false;
    }
    // The space after the contact was typed.
    if !line[contact.1..first].contains(char::is_whitespace) {
        return false;
    }
    if rest
        .iter()
        .any(|&w| holds_paste(w) && line[w.0..w.1].starts_with("--"))
    {
        return false;
    }
    let parts = parts(line, rest);
    for part in &parts {
        let Part::Option { name, value } = *part else {
            continue;
        };
        // From the end of the word before the option to the start of the word after its
        // value: the separators, the option and its value, all typed.
        let end = value.unwrap_or(name).1;
        let before = rest
            .iter()
            .rev()
            .find(|w| w.1 <= name.0)
            .map_or(contact.1, |w| w.1);
        let after = rest.iter().find(|w| w.0 >= end).map_or(line.len(), |w| w.0);
        if holds_paste((before, after)) {
            return false;
        }
    }
    true
}

/// A key sequence at the start of `input` (which starts with ESC).
enum Sequence {
    Incomplete,
    /// A key this editor knows, this many bytes: `true` for an arrow, Home, End or Delete
    /// (they move or delete elsewhere), `false` for Insert, Page Up and Down and F1 to
    /// F12. It does nothing.
    Known(usize, bool),
    /// Alt with a letter or a digit, two bytes: on the allow-list of keys ignored.
    Alt,
    PasteStart(usize),
    /// Anything else: not a key here. It refuses the line.
    Invalid,
}

fn sequence(input: &[u8]) -> Sequence {
    let Some(&second) = input.get(1) else {
        return Sequence::Incomplete;
    };
    match second {
        b'[' => {
            for (i, &b) in input.iter().enumerate().skip(2) {
                if i >= MAX_SEQUENCE {
                    return Sequence::Invalid;
                }
                match b {
                    0x20..=0x3f => {}
                    0x40..=0x7e => {
                        let n = i + 1;
                        if &input[..n] == PASTE_START {
                            return Sequence::PasteStart(n);
                        }
                        return match known_csi(&input[2..i], b) {
                            Some(moves) => Sequence::Known(n, moves),
                            None => Sequence::Invalid,
                        };
                    }
                    _ => return Sequence::Invalid,
                }
            }
            if input.len() >= MAX_SEQUENCE {
                Sequence::Invalid
            } else {
                Sequence::Incomplete
            }
        }
        b'O' => match input.get(2) {
            None => Sequence::Incomplete,
            Some(b'A'..=b'D' | b'H' | b'F') => Sequence::Known(3, true),
            Some(b'P'..=b'S') => Sequence::Known(3, false),
            Some(_) => Sequence::Invalid,
        },
        // Alt with a letter or a digit. Not an upper-case letter or a sign: ESC P, ESC ],
        // ESC _, ESC ^, ESC X, ESC N and their kind open control strings.
        b'a'..=b'z' | b'0'..=b'9' => Sequence::Alt,
        _ => Sequence::Invalid,
    }
}

/// `Some(true)` for a key that moves or deletes in other editors (an arrow, Home, End,
/// Delete), `Some(false)` for another known key, `None` for anything else.
fn known_csi(params: &[u8], last: u8) -> Option<bool> {
    let digits_and_semicolons = params.iter().all(|b| b.is_ascii_digit() || *b == b';');
    if !digits_and_semicolons {
        return None;
    }
    match last {
        b'A'..=b'D' | b'H' | b'F' => Some(true),
        b'~' => {
            let first = params.split(|b| *b == b';').next().unwrap_or_default();
            match std::str::from_utf8(first)
                .ok()
                .and_then(|n| n.parse::<u8>().ok())
            {
                Some(1 | 3 | 4 | 7 | 8) => Some(true),
                Some(2 | 5 | 6 | 11..=15 | 17..=21 | 23 | 24) => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The character at the start of `input`: `None` while incomplete, `Err` for invalid
/// UTF-8.
fn character(input: &[u8]) -> Option<Result<(char, usize), ()>> {
    let len = match input[0] {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Some(Err(())),
    };
    let available = input.len().min(len);
    if input[1..available]
        .iter()
        .any(|b| !(0x80..=0xbf).contains(b))
    {
        return Some(Err(()));
    }
    if input.len() < len {
        return None;
    }
    match std::str::from_utf8(&input[..len]) {
        Ok(s) => Some(Ok((s.chars().next().expect("one character"), len))),
        Err(_) => Some(Err(())),
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The characters of the Latin, Greek and Cyrillic blocks, punctuation and currency
/// signs whose East Asian Width is Ambiguous (Unicode 15.0.0, as Python's unicodedata
/// 15.0.0 gives it): one column on most terminals, two on some (a CJK locale or setting).
/// They are drawn append only unless [`LineEditor::ambiguous_is_narrow`] was established.
pub fn ambiguous(c: char) -> bool {
    matches!(c,
        '\u{A1}' | '\u{A4}' | '\u{A7}'..='\u{A8}' | '\u{AA}' | '\u{AE}' | '\u{B0}'..='\u{B4}' | '\u{B6}'..='\u{BA}' | '\u{BC}'..='\u{BF}' | '\u{C6}' | '\u{D0}' | '\u{D7}'..='\u{D8}' | '\u{DE}'..='\u{E1}' | '\u{E6}' | '\u{E8}'..='\u{EA}' | '\u{EC}'..='\u{ED}' | '\u{F0}' | '\u{F2}'..='\u{F3}' | '\u{F7}'..='\u{FA}' | '\u{FC}' | '\u{FE}' | '\u{101}' | '\u{111}' | '\u{113}' | '\u{11B}' | '\u{126}'..='\u{127}' | '\u{12B}' | '\u{131}'..='\u{133}' | '\u{138}' | '\u{13F}'..='\u{142}' | '\u{144}' | '\u{148}'..='\u{14B}' | '\u{14D}' | '\u{152}'..='\u{153}' | '\u{166}'..='\u{167}' | '\u{16B}' | '\u{1CE}' | '\u{1D0}' | '\u{1D2}' | '\u{1D4}' | '\u{1D6}' | '\u{1D8}' | '\u{1DA}' | '\u{1DC}' | '\u{391}'..='\u{3A1}' | '\u{3A3}'..='\u{3A9}' | '\u{3B1}'..='\u{3C1}' | '\u{3C3}'..='\u{3C9}' | '\u{401}' | '\u{410}'..='\u{44F}' | '\u{451}' | '\u{2010}' | '\u{2013}'..='\u{2016}' | '\u{2018}'..='\u{2019}' | '\u{201C}'..='\u{201D}' | '\u{2020}'..='\u{2022}' | '\u{2024}'..='\u{2027}' | '\u{20AC}')
}

impl LineEditor {
    /// The line as it is now.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// How the line is drawn now.
    pub fn line_mode(&self) -> LineMode {
        if self.in_place() {
            LineMode::InPlace
        } else {
            LineMode::AppendOnly
        }
    }

    fn in_place(&self) -> bool {
        self.wide == 0 && !self.forced
    }

    /// Rows `inbox> ` and `line` take at most, with the cursor's row after them, as a
    /// terminal wraps them: a character that does not fit the columns left in a row
    /// starts the next one (a wide character with one column left leaves that column
    /// empty), and a line that fills its last row exactly puts the cursor on the next.
    /// Each character counts as many columns as it can take: one if
    /// [`LineEditor::narrow_here`], two otherwise.
    fn rows_for(&self, line: &str) -> usize {
        let cols = self.window.cols.max(1);
        let mut rows = 1 + PROMPT.len() / cols;
        let mut col = PROMPT.len() % cols;
        for c in line.chars() {
            let width = if self.narrow_here(c) { 1 } else { 2 };
            if col + width > cols {
                rows += 1;
                col = 0;
            }
            col += width;
        }
        if col == cols {
            rows += 1;
        }
        rows
    }

    /// `line` stays within the window, its size known.
    fn visible(&self, line: &str) -> bool {
        self.window.known && self.rows_for(line) <= self.window.rows.saturating_sub(1).max(1)
    }

    /// `line` may be edited in place.
    fn fits_in_place(&self, line: &str) -> bool {
        self.window.known && self.rows_for(line) + IN_PLACE_MARGIN <= self.window.rows
    }

    /// One column on this terminal, for sure: [`narrow`], or [`ambiguous`] once that was
    /// established.
    fn narrow_here(&self, c: char) -> bool {
        narrow(c) || (self.ambiguous_is_narrow && ambiguous(c))
    }

    fn push(&mut self, text: &str) {
        self.wide += text.chars().filter(|c| !self.narrow_here(*c)).count();
        self.line.push_str(text);
    }

    fn pop(&mut self) {
        self.at_bound = false;
        if let Some(c) = self.line.pop() {
            if !self.narrow_here(c) {
                self.wide -= 1;
            }
        }
        let len = self.line.len();
        self.pasted.retain(|r| r.0 < len);
        for range in &mut self.pasted {
            range.1 = range.1.min(len);
        }
    }

    fn clear_line(&mut self) {
        self.at_bound = false;
        self.line.clear();
        self.wide = 0;
        self.pasted.clear();
    }

    /// Columns taken by the prompt and the line, in place (every character one column).
    fn width(&self) -> usize {
        PROMPT.len() + self.line.chars().count()
    }

    /// In place, the cursor is at the start of a row below the prompt: the line filled
    /// the row before exactly, and the cursor was moved down.
    fn at_row_start(&self) -> bool {
        self.in_place() && self.width().is_multiple_of(self.window.cols)
    }

    /// After writing up to the end of the line in place: the cursor moved to the next row
    /// when the line ends exactly at the edge, so that where it is never depends on the
    /// terminal. Append only: nothing, no width is assumed.
    fn edge(&self) -> &'static str {
        if self.at_row_start() {
            "\r\n"
        } else {
            ""
        }
    }

    /// Draws the prompt and the line from the start of a fresh row on the screen, for
    /// `window`, and decides again how the line is drawn.
    pub fn draw(&mut self, window: Window) -> String {
        self.window = window;
        self.drawn = true;
        self.forced = !self.fits_in_place(&self.line.clone());
        format!("{PROMPT}{}{}", self.line, self.edge())
    }

    /// From the end of the line to the start of the row below it.
    fn below(&self) -> &'static str {
        if !self.drawn || self.at_row_start() {
            ""
        } else {
            "\r\n"
        }
    }

    /// What goes before the line is drawn again: in place, the prompt and line as drawn
    /// are erased, leaving the cursor where they started; otherwise a fresh row is
    /// started below, and nothing on the screen is erased.
    fn erase(&self) -> String {
        if !self.drawn {
            return String::new();
        }
        if !self.in_place() {
            return self.below().to_owned();
        }
        let rows = self.width() / self.window.cols;
        if rows == 0 {
            "\r\x1b[K".to_owned()
        } else {
            format!("\x1b[{rows}A\r\x1b[J")
        }
    }

    /// Changes the line with `edit`, then draws it again: in place over what was drawn,
    /// or on a fresh row ([`LineEditor::erase`], decided by the line before the change).
    fn redraw_after(&mut self, edit: impl FnOnce(&mut Self)) -> String {
        let erase = self.erase();
        edit(self);
        let window = self.window;
        erase + self.draw(window).as_str()
    }

    /// What is written before the first line put on the screen below the prompt (a
    /// notice): with nothing typed, the empty prompt is replaced (in place); otherwise the
    /// line stays and the notice starts on the row below it. The caller then draws the
    /// prompt again, with the whole line, on a fresh row.
    pub fn lead(&self) -> String {
        if self.line.is_empty() {
            self.erase()
        } else {
            self.below().to_owned()
        }
    }

    /// Lines were written below the prompt (after [`LineEditor::lead`]): the prompt is
    /// drawn again before anything else.
    pub fn left(&mut self) {
        self.drawn = false;
    }

    /// What was shown may not be what the line holds: the line is cleared at the next
    /// input, and nothing of it is sent.
    pub fn set_uncertain(&mut self) {
        self.uncertain = true;
    }

    /// A write failed: the line is cleared now and nothing of it is sent; what to write.
    pub fn display_failed(&mut self) -> Output {
        let mut out = Output::default();
        self.refuse(NOT_SHOWN, &mut out);
        out
    }

    /// Forgets the line and any input not handled yet: nothing of it may reach another
    /// prompt.
    pub fn clear(&mut self) {
        self.clear_line();
        self.input.clear();
        self.mode = Mode::Typing;
        self.drawn = false;
        self.uncertain = false;
    }

    /// The input waits for more: an incomplete sequence or paste times out after this.
    pub fn wants_timeout(&self) -> Option<Duration> {
        match self.mode {
            Mode::Typing if self.input.is_empty() => None,
            Mode::Typing => Some(KEY_WAIT),
            Mode::Paste { .. } | Mode::Draining { .. } => Some(PASTE_WAIT),
            Mode::Quiet => Some(QUIET_WAIT),
        }
    }

    /// The line is refused whole: said below it, cleared, and a fresh prompt drawn; the
    /// input not handled yet is dropped.
    fn refuse(&mut self, why: &str, out: &mut Output) {
        out.display.push_str(self.below());
        out.display.push_str(why);
        out.display.push_str("\r\n");
        self.clear_line();
        self.input.clear();
        self.uncertain = false;
        let window = self.window;
        out.display.push_str(&self.draw(window));
        out.discard_input = true;
    }

    /// A malformed or unknown sequence: the line is refused, and everything is dropped
    /// until the input pauses, so that no tail of it is read.
    fn refuse_framing(&mut self, out: &mut Output) {
        self.refuse(NOT_TYPABLE, out);
        self.mode = Mode::Quiet;
    }

    /// A key on the allow-list of keys with no use here: ignored, and the line kept. Or,
    /// without [`IGNORE_SINGLE_KEYS`], refused as a malformed sequence is.
    fn ignore(&mut self, out: &mut Output) {
        if !IGNORE_SINGLE_KEYS {
            return self.refuse_framing(out);
        }
        self.say_below(KEY_IGNORED, out);
    }

    /// `text` said below the line, and the prompt and the same line drawn again on a fresh
    /// row: the line is unchanged.
    fn say_below(&mut self, text: &str, out: &mut Output) {
        out.display.push_str(self.below());
        out.display.push_str(text);
        out.display.push_str("\r\n");
        let window = self.window;
        out.display.push_str(&self.draw(window));
    }

    /// The window now. A change of size is a change: the line is drawn again on a fresh
    /// row, or cleared if it no longer fits. `true` if anything was done: then the input
    /// that came with it is dropped too.
    fn resize(&mut self, window: Window, out: &mut Output) -> bool {
        if window == self.window {
            return false;
        }
        if !self.drawn {
            self.window = window;
            return false;
        }
        // Where the line is is not known any more.
        self.forced = true;
        self.window = window;
        if self.line.is_empty() {
            return false;
        }
        if !self.visible(&self.line.clone()) {
            self.refuse(NO_LONGER_SHOWN, out);
            return true;
        }
        out.display.push_str("\r\n");
        out.display.push_str(&self.draw(window));
        // A Return that came with this input was typed before the line was drawn again:
        // it does not count, and a fresh one is needed.
        self.input.clear();
        out.discard_input = true;
        true
    }

    /// The line cannot be attested here: dropped, with the input not handled yet, and
    /// handed to the terminal's own line mode, to be typed again there.
    fn switch_to_line_mode(&mut self, why: Legacy, out: &mut Output) {
        out.display.push_str(self.below());
        self.clear_line();
        self.input.clear();
        self.mode = Mode::Typing;
        self.drawn = false;
        self.uncertain = false;
        out.legacy = Some(why);
        out.discard_input = true;
    }

    /// The input stopped in the middle of something: the Escape key alone clears the
    /// line; another sequence or a character that did not end refuses it; a paste that
    /// did not end is refused.
    pub fn timeout(&mut self, window: Window) -> Output {
        let mut out = Output::default();
        if !window.known {
            self.switch_to_line_mode(Legacy::WindowSize, &mut out);
            return out;
        }
        if self.resize(window, &mut out) {
            return out;
        }
        match std::mem::replace(&mut self.mode, Mode::Typing) {
            Mode::Typing => {
                if self.input == [0x1b] {
                    self.refuse(ESCAPE_CLEARS, &mut out);
                } else if !self.input.is_empty() {
                    self.refuse_framing(&mut out);
                }
            }
            Mode::Paste { .. } => {
                self.mode = Mode::Draining { tail: Vec::new() };
                self.refuse(PASTE_REFUSED, &mut out);
            }
            Mode::Draining { .. } | Mode::Quiet => {}
        }
        out
    }

    /// Takes `bytes` from the terminal; `window` is its size now.
    pub fn feed(&mut self, bytes: &[u8], window: Window) -> Output {
        let mut out = Output::default();
        if !window.known {
            // Without the window's size, nothing the editor shows can be attested.
            self.switch_to_line_mode(Legacy::WindowSize, &mut out);
            return out;
        }
        if self.resize(window, &mut out) {
            return out;
        }
        self.input.extend_from_slice(bytes);
        if self.uncertain && !self.input.is_empty() {
            // The screen cannot be trusted: cleared, and typed again.
            self.refuse(NOT_SHOWN, &mut out);
            return out;
        }
        while out.submitted.is_none() {
            match &mut self.mode {
                Mode::Paste { got, overflow } => {
                    got.append(&mut self.input);
                    if let Some(end) = find(got, PASTE_END) {
                        got.truncate(end);
                        let (got, overflow) = (std::mem::take(got), *overflow);
                        self.mode = Mode::Typing;
                        self.pasted(&got, overflow, &mut out);
                    } else if got.len() > MAX_COMMAND + PASTE_END.len() {
                        got.drain(..got.len() - (PASTE_END.len() - 1));
                        *overflow = true;
                    }
                    break;
                }
                Mode::Draining { tail } => {
                    tail.append(&mut self.input);
                    if find(tail, PASTE_END).is_some() {
                        self.mode = Mode::Typing;
                        out.discard_input = true;
                    } else if tail.len() >= PASTE_END.len() {
                        tail.drain(..tail.len() - (PASTE_END.len() - 1));
                    }
                    break;
                }
                Mode::Quiet => {
                    self.input.clear();
                    out.discard_input = true;
                    break;
                }
                Mode::Typing => {
                    if !self.typed(&mut out) {
                        break;
                    }
                }
            }
        }
        out
    }

    /// Handles one key from the input; `false` if it is empty or incomplete.
    fn typed(&mut self, out: &mut Output) -> bool {
        let Some(&first) = self.input.first() else {
            return false;
        };
        let take = |editor: &mut Self, n: usize| {
            editor.input.drain(..n);
        };
        match first {
            b'\r' | b'\n' => {
                let n = if first == b'\r' && self.input.get(1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                take(self, n);
                // The pasted parts must still be known exactly: they go with the line.
                if !ranges_hold(&self.line, &self.pasted) {
                    self.refuse(PASTE_UNKNOWN, out);
                    return true;
                }
                // Pasted text may have gained a meaning since it was taken.
                if !paste_allowed(&self.line, &self.pasted) {
                    self.refuse(PASTE_REFUSED, out);
                    return true;
                }
                out.display.push_str(self.below());
                self.drawn = false;
                let line = std::mem::take(&mut self.line);
                let pasted = std::mem::take(&mut self.pasted);
                self.clear_line();
                out.submitted = Some(Submitted::Line(line, pasted));
            }
            0x04 => {
                take(self, 1);
                if self.line.is_empty() {
                    out.display.push_str(self.below());
                    self.drawn = false;
                    out.submitted = Some(Submitted::End);
                }
            }
            0x7f | 0x08 => {
                take(self, 1);
                if !self.line.is_empty() {
                    let redraw = self.redraw_after(Self::pop);
                    out.display.push_str(&redraw);
                }
            }
            0x15 => {
                take(self, 1);
                if !self.line.is_empty() {
                    let redraw = self.redraw_after(Self::clear_line);
                    out.display.push_str(&redraw);
                }
            }
            b'\t' => take(self, 1),
            0x1b => match sequence(&self.input) {
                Sequence::Incomplete => return false,
                Sequence::Known(n, moves) => {
                    take(self, n);
                    if moves && !self.hinted {
                        // Once a session: what corrects and clears here instead.
                        self.hinted = true;
                        self.say_below(KEYS_HINT, out);
                    }
                }
                Sequence::Alt => {
                    take(self, 2);
                    self.ignore(out);
                }
                Sequence::PasteStart(n) => {
                    take(self, n);
                    self.mode = Mode::Paste {
                        got: Vec::new(),
                        overflow: false,
                    };
                }
                Sequence::Invalid => self.refuse_framing(out),
            },
            // Another control key: one byte, a whole key.
            0x00..=0x1f => {
                take(self, 1);
                self.ignore(out);
            }
            _ => match character(&self.input) {
                None => return false,
                Some(Err(())) => self.refuse(NOT_TYPABLE, out),
                Some(Ok((c, n))) => {
                    take(self, n);
                    let mut text = [0u8; 4];
                    let text: &str = c.encode_utf8(&mut text);
                    if refused(c, self.line.chars().next_back()) {
                        self.refuse(NOT_TYPABLE, out);
                    } else if !supported(c) {
                        self.switch_to_line_mode(Legacy::Characters, out);
                    } else if self.line.len() + n > MAX_COMMAND {
                        self.refuse(TOO_LONG, out);
                    } else {
                        self.append(text, out);
                    }
                }
            },
        }
        true
    }

    /// Appends checked text to the line and shows it, if the line stays within the
    /// window; otherwise the addition is refused and the line kept. In place (and still
    /// fitting there), the text and then the edge; otherwise the text at the cursor and
    /// nothing else, and the line is append only from here.
    fn append(&mut self, text: &str, out: &mut Output) -> bool {
        let next = format!("{}{text}", self.line);
        if !self.visible(&next) {
            // Said once; nothing more is shown or added until the line is shorter.
            if !std::mem::replace(&mut self.at_bound, true) {
                self.say_below(TOO_WIDE, out);
            }
            return false;
        }
        let was_in_place = self.in_place();
        if was_in_place && !self.fits_in_place(&next) {
            self.forced = true;
        }
        self.push(text);
        out.display.push_str(text);
        if was_in_place {
            out.display.push_str(self.edge());
        }
        true
    }

    /// A marked paste ended: taken as typed text only where [`paste_allowed`] says, whole
    /// and checked first, character by character as typing is; otherwise refused whole.
    /// A pasted line break (CR LF, CR or LF) or tab becomes one space first; the Tab key
    /// itself still does nothing, and every other control character is refused. Either
    /// way, the input that came with it is dropped, so that a Return queued with the paste
    /// never sends it.
    fn pasted(&mut self, got: &[u8], overflow: bool, out: &mut Output) {
        self.input.clear();
        out.discard_input = true;
        let last = self.line.chars().next_back();
        let start = self.line.len();
        let text = (!overflow)
            .then(|| std::str::from_utf8(got).ok())
            .flatten()
            .map(|text| text.replace("\r\n", " ").replace(['\r', '\n', '\t'], " "))
            .filter(|text| {
                let mut previous = last;
                text.chars().all(|c| {
                    let ok = !refused(c, previous);
                    previous = Some(c);
                    ok
                })
            })
            .filter(|text| self.line.len() + text.len() <= MAX_COMMAND)
            .filter(|text| {
                let mut ranges = self.pasted.clone();
                ranges.push((start, start + text.len()));
                paste_allowed(&format!("{}{text}", self.line), &ranges)
            });
        let Some(text) = text else {
            self.refuse(PASTE_REFUSED, out);
            return;
        };
        if !text.chars().all(supported) {
            self.switch_to_line_mode(Legacy::Characters, out);
            return;
        }
        if self.append(&text, out) {
            self.pasted.push((start, start + text.len()));
        }
    }
}

/// The combining marks of Unicode 15.0.0 (general categories Mn, Mc, Me), as ranges of
/// code points, generated from Python's unicodedata 15.0.0.
#[rustfmt::skip]
const MARKS: &[(u32, u32)] = &[
    (0x300, 0x36F), (0x483, 0x489), (0x591, 0x5BD), (0x5BF, 0x5BF), (0x5C1, 0x5C2),
    (0x5C4, 0x5C5), (0x5C7, 0x5C7), (0x610, 0x61A), (0x64B, 0x65F), (0x670, 0x670),
    (0x6D6, 0x6DC), (0x6DF, 0x6E4), (0x6E7, 0x6E8), (0x6EA, 0x6ED), (0x711, 0x711),
    (0x730, 0x74A), (0x7A6, 0x7B0), (0x7EB, 0x7F3), (0x7FD, 0x7FD), (0x816, 0x819),
    (0x81B, 0x823), (0x825, 0x827), (0x829, 0x82D), (0x859, 0x85B), (0x898, 0x89F),
    (0x8CA, 0x8E1), (0x8E3, 0x903), (0x93A, 0x93C), (0x93E, 0x94F), (0x951, 0x957),
    (0x962, 0x963), (0x981, 0x983), (0x9BC, 0x9BC), (0x9BE, 0x9C4), (0x9C7, 0x9C8),
    (0x9CB, 0x9CD), (0x9D7, 0x9D7), (0x9E2, 0x9E3), (0x9FE, 0x9FE), (0xA01, 0xA03),
    (0xA3C, 0xA3C), (0xA3E, 0xA42), (0xA47, 0xA48), (0xA4B, 0xA4D), (0xA51, 0xA51),
    (0xA70, 0xA71), (0xA75, 0xA75), (0xA81, 0xA83), (0xABC, 0xABC), (0xABE, 0xAC5),
    (0xAC7, 0xAC9), (0xACB, 0xACD), (0xAE2, 0xAE3), (0xAFA, 0xAFF), (0xB01, 0xB03),
    (0xB3C, 0xB3C), (0xB3E, 0xB44), (0xB47, 0xB48), (0xB4B, 0xB4D), (0xB55, 0xB57),
    (0xB62, 0xB63), (0xB82, 0xB82), (0xBBE, 0xBC2), (0xBC6, 0xBC8), (0xBCA, 0xBCD),
    (0xBD7, 0xBD7), (0xC00, 0xC04), (0xC3C, 0xC3C), (0xC3E, 0xC44), (0xC46, 0xC48),
    (0xC4A, 0xC4D), (0xC55, 0xC56), (0xC62, 0xC63), (0xC81, 0xC83), (0xCBC, 0xCBC),
    (0xCBE, 0xCC4), (0xCC6, 0xCC8), (0xCCA, 0xCCD), (0xCD5, 0xCD6), (0xCE2, 0xCE3),
    (0xCF3, 0xCF3), (0xD00, 0xD03), (0xD3B, 0xD3C), (0xD3E, 0xD44), (0xD46, 0xD48),
    (0xD4A, 0xD4D), (0xD57, 0xD57), (0xD62, 0xD63), (0xD81, 0xD83), (0xDCA, 0xDCA),
    (0xDCF, 0xDD4), (0xDD6, 0xDD6), (0xDD8, 0xDDF), (0xDF2, 0xDF3), (0xE31, 0xE31),
    (0xE34, 0xE3A), (0xE47, 0xE4E), (0xEB1, 0xEB1), (0xEB4, 0xEBC), (0xEC8, 0xECE),
    (0xF18, 0xF19), (0xF35, 0xF35), (0xF37, 0xF37), (0xF39, 0xF39), (0xF3E, 0xF3F),
    (0xF71, 0xF84), (0xF86, 0xF87), (0xF8D, 0xF97), (0xF99, 0xFBC), (0xFC6, 0xFC6),
    (0x102B, 0x103E), (0x1056, 0x1059), (0x105E, 0x1060), (0x1062, 0x1064), (0x1067, 0x106D),
    (0x1071, 0x1074), (0x1082, 0x108D), (0x108F, 0x108F), (0x109A, 0x109D), (0x135D, 0x135F),
    (0x1712, 0x1715), (0x1732, 0x1734), (0x1752, 0x1753), (0x1772, 0x1773), (0x17B4, 0x17D3),
    (0x17DD, 0x17DD), (0x180B, 0x180D), (0x180F, 0x180F), (0x1885, 0x1886), (0x18A9, 0x18A9),
    (0x1920, 0x192B), (0x1930, 0x193B), (0x1A17, 0x1A1B), (0x1A55, 0x1A5E), (0x1A60, 0x1A7C),
    (0x1A7F, 0x1A7F), (0x1AB0, 0x1ACE), (0x1B00, 0x1B04), (0x1B34, 0x1B44), (0x1B6B, 0x1B73),
    (0x1B80, 0x1B82), (0x1BA1, 0x1BAD), (0x1BE6, 0x1BF3), (0x1C24, 0x1C37), (0x1CD0, 0x1CD2),
    (0x1CD4, 0x1CE8), (0x1CED, 0x1CED), (0x1CF4, 0x1CF4), (0x1CF7, 0x1CF9), (0x1DC0, 0x1DFF),
    (0x20D0, 0x20F0), (0x2CEF, 0x2CF1), (0x2D7F, 0x2D7F), (0x2DE0, 0x2DFF), (0x302A, 0x302F),
    (0x3099, 0x309A), (0xA66F, 0xA672), (0xA674, 0xA67D), (0xA69E, 0xA69F), (0xA6F0, 0xA6F1),
    (0xA802, 0xA802), (0xA806, 0xA806), (0xA80B, 0xA80B), (0xA823, 0xA827), (0xA82C, 0xA82C),
    (0xA880, 0xA881), (0xA8B4, 0xA8C5), (0xA8E0, 0xA8F1), (0xA8FF, 0xA8FF), (0xA926, 0xA92D),
    (0xA947, 0xA953), (0xA980, 0xA983), (0xA9B3, 0xA9C0), (0xA9E5, 0xA9E5), (0xAA29, 0xAA36),
    (0xAA43, 0xAA43), (0xAA4C, 0xAA4D), (0xAA7B, 0xAA7D), (0xAAB0, 0xAAB0), (0xAAB2, 0xAAB4),
    (0xAAB7, 0xAAB8), (0xAABE, 0xAABF), (0xAAC1, 0xAAC1), (0xAAEB, 0xAAEF), (0xAAF5, 0xAAF6),
    (0xABE3, 0xABEA), (0xABEC, 0xABED), (0xFB1E, 0xFB1E), (0xFE00, 0xFE0F), (0xFE20, 0xFE2F),
    (0x101FD, 0x101FD), (0x102E0, 0x102E0), (0x10376, 0x1037A), (0x10A01, 0x10A03), (0x10A05, 0x10A06),
    (0x10A0C, 0x10A0F), (0x10A38, 0x10A3A), (0x10A3F, 0x10A3F), (0x10AE5, 0x10AE6), (0x10D24, 0x10D27),
    (0x10EAB, 0x10EAC), (0x10EFD, 0x10EFF), (0x10F46, 0x10F50), (0x10F82, 0x10F85), (0x11000, 0x11002),
    (0x11038, 0x11046), (0x11070, 0x11070), (0x11073, 0x11074), (0x1107F, 0x11082), (0x110B0, 0x110BA),
    (0x110C2, 0x110C2), (0x11100, 0x11102), (0x11127, 0x11134), (0x11145, 0x11146), (0x11173, 0x11173),
    (0x11180, 0x11182), (0x111B3, 0x111C0), (0x111C9, 0x111CC), (0x111CE, 0x111CF), (0x1122C, 0x11237),
    (0x1123E, 0x1123E), (0x11241, 0x11241), (0x112DF, 0x112EA), (0x11300, 0x11303), (0x1133B, 0x1133C),
    (0x1133E, 0x11344), (0x11347, 0x11348), (0x1134B, 0x1134D), (0x11357, 0x11357), (0x11362, 0x11363),
    (0x11366, 0x1136C), (0x11370, 0x11374), (0x11435, 0x11446), (0x1145E, 0x1145E), (0x114B0, 0x114C3),
    (0x115AF, 0x115B5), (0x115B8, 0x115C0), (0x115DC, 0x115DD), (0x11630, 0x11640), (0x116AB, 0x116B7),
    (0x1171D, 0x1172B), (0x1182C, 0x1183A), (0x11930, 0x11935), (0x11937, 0x11938), (0x1193B, 0x1193E),
    (0x11940, 0x11940), (0x11942, 0x11943), (0x119D1, 0x119D7), (0x119DA, 0x119E0), (0x119E4, 0x119E4),
    (0x11A01, 0x11A0A), (0x11A33, 0x11A39), (0x11A3B, 0x11A3E), (0x11A47, 0x11A47), (0x11A51, 0x11A5B),
    (0x11A8A, 0x11A99), (0x11C2F, 0x11C36), (0x11C38, 0x11C3F), (0x11C92, 0x11CA7), (0x11CA9, 0x11CB6),
    (0x11D31, 0x11D36), (0x11D3A, 0x11D3A), (0x11D3C, 0x11D3D), (0x11D3F, 0x11D45), (0x11D47, 0x11D47),
    (0x11D8A, 0x11D8E), (0x11D90, 0x11D91), (0x11D93, 0x11D97), (0x11EF3, 0x11EF6), (0x11F00, 0x11F01),
    (0x11F03, 0x11F03), (0x11F34, 0x11F3A), (0x11F3E, 0x11F42), (0x13440, 0x13440), (0x13447, 0x13455),
    (0x16AF0, 0x16AF4), (0x16B30, 0x16B36), (0x16F4F, 0x16F4F), (0x16F51, 0x16F87), (0x16F8F, 0x16F92),
    (0x16FE4, 0x16FE4), (0x16FF0, 0x16FF1), (0x1BC9D, 0x1BC9E), (0x1CF00, 0x1CF2D), (0x1CF30, 0x1CF46),
    (0x1D165, 0x1D169), (0x1D16D, 0x1D172), (0x1D17B, 0x1D182), (0x1D185, 0x1D18B), (0x1D1AA, 0x1D1AD),
    (0x1D242, 0x1D244), (0x1DA00, 0x1DA36), (0x1DA3B, 0x1DA6C), (0x1DA75, 0x1DA75), (0x1DA84, 0x1DA84),
    (0x1DA9B, 0x1DA9F), (0x1DAA1, 0x1DAAF), (0x1E000, 0x1E006), (0x1E008, 0x1E018), (0x1E01B, 0x1E021),
    (0x1E023, 0x1E024), (0x1E026, 0x1E02A), (0x1E08F, 0x1E08F), (0x1E130, 0x1E136), (0x1E2AE, 0x1E2AE),
    (0x1E2EC, 0x1E2EF), (0x1E4EC, 0x1E4EF), (0x1E8D0, 0x1E8D6), (0x1E944, 0x1E94A), (0xE0100, 0xE01EF),
];

/// The wide characters of [`wide`], as ranges of code points, generated from Python's
/// unicodedata 15.0.0.
#[rustfmt::skip]
const WIDE: &[(u32, u32)] = &[
    (0x1100, 0x115F), (0x231A, 0x231B), (0x2329, 0x232A), (0x23E9, 0x23EC), (0x23F0, 0x23F0),
    (0x23F3, 0x23F3), (0x25FD, 0x25FE), (0x2614, 0x2615), (0x2648, 0x2653), (0x267F, 0x267F),
    (0x2693, 0x2693), (0x26A1, 0x26A1), (0x26AA, 0x26AB), (0x26BD, 0x26BE), (0x26C4, 0x26C5),
    (0x26CE, 0x26CE), (0x26D4, 0x26D4), (0x26EA, 0x26EA), (0x26F2, 0x26F3), (0x26F5, 0x26F5),
    (0x26FA, 0x26FA), (0x26FD, 0x26FD), (0x2705, 0x2705), (0x270A, 0x270B), (0x2728, 0x2728),
    (0x274C, 0x274C), (0x274E, 0x274E), (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2B1B, 0x2B1C), (0x2B50, 0x2B50), (0x2B55, 0x2B55),
    (0x2E80, 0x2E99), (0x2E9B, 0x2EF3), (0x2F00, 0x2FD5), (0x2FF0, 0x2FFB), (0x3000, 0x3029),
    (0x3030, 0x303E), (0x3041, 0x3096), (0x309B, 0x30FF), (0x3105, 0x312F), (0x3131, 0x318E),
    (0x3190, 0x31E3), (0x31F0, 0x321E), (0x3220, 0x3247), (0x3250, 0x4DBF), (0x4E00, 0xA48C),
    (0xA490, 0xA4C6), (0xA960, 0xA97C), (0xAC00, 0xD7A3), (0xF900, 0xFA6D), (0xFA70, 0xFAD9),
    (0xFE10, 0xFE19), (0xFE30, 0xFE52), (0xFE54, 0xFE66), (0xFE68, 0xFE6B), (0xFF01, 0xFF60),
    (0xFFE0, 0xFFE6), (0x16FE0, 0x16FE3), (0x17000, 0x187F7), (0x18800, 0x18CD5), (0x18D00, 0x18D08),
    (0x1AFF0, 0x1AFF3), (0x1AFF5, 0x1AFFB), (0x1AFFD, 0x1AFFE), (0x1B000, 0x1B122), (0x1B132, 0x1B132),
    (0x1B150, 0x1B152), (0x1B155, 0x1B155), (0x1B164, 0x1B167), (0x1B170, 0x1B2FB), (0x1F004, 0x1F004),
    (0x1F0CF, 0x1F0CF), (0x1F18E, 0x1F18E), (0x1F191, 0x1F19A), (0x1F200, 0x1F202), (0x1F210, 0x1F23B),
    (0x1F240, 0x1F248), (0x1F250, 0x1F251), (0x1F260, 0x1F265), (0x1F300, 0x1F320), (0x1F32D, 0x1F335),
    (0x1F337, 0x1F37C), (0x1F37E, 0x1F393), (0x1F3A0, 0x1F3CA), (0x1F3CF, 0x1F3D3), (0x1F3E0, 0x1F3F0),
    (0x1F3F4, 0x1F3F4), (0x1F3F8, 0x1F3FA), (0x1F400, 0x1F43E), (0x1F440, 0x1F440), (0x1F442, 0x1F4FC),
    (0x1F4FF, 0x1F53D), (0x1F54B, 0x1F54E), (0x1F550, 0x1F567), (0x1F57A, 0x1F57A), (0x1F595, 0x1F596),
    (0x1F5A4, 0x1F5A4), (0x1F5FB, 0x1F64F), (0x1F680, 0x1F6C5), (0x1F6CC, 0x1F6CC), (0x1F6D0, 0x1F6D2),
    (0x1F6D5, 0x1F6D7), (0x1F6DC, 0x1F6DF), (0x1F6EB, 0x1F6EC), (0x1F6F4, 0x1F6FC), (0x1F7E0, 0x1F7EB),
    (0x1F7F0, 0x1F7F0), (0x1F90C, 0x1F93A), (0x1F93C, 0x1F945), (0x1F947, 0x1F9FF), (0x1FA70, 0x1FA7C),
    (0x1FA80, 0x1FA88), (0x1FA90, 0x1FABD), (0x1FABF, 0x1FAC5), (0x1FACE, 0x1FADB), (0x1FAE0, 0x1FAE8),
    (0x1FAF0, 0x1FAF8), (0x20000, 0x2A6DF), (0x2A700, 0x2B739), (0x2B740, 0x2B81D), (0x2B820, 0x2CEA1),
    (0x2CEB0, 0x2EBE0), (0x2F800, 0x2FA1D), (0x30000, 0x3134A), (0x31350, 0x323AF),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 80 columns by 24 rows, as the terminal says.
    const W: Window = Window {
        cols: 80,
        rows: 24,
        known: true,
    };

    fn typed(editor: &mut LineEditor, bytes: &[u8]) -> Output {
        editor.feed(bytes, W)
    }

    fn drawn() -> LineEditor {
        let mut editor = LineEditor::default();
        assert_eq!(editor.draw(W), "inbox> ");
        editor.hinted = true;
        editor
    }

    fn line(text: &str) -> Option<Submitted> {
        Some(Submitted::Line(text.to_owned(), Vec::new()))
    }

    /// A submitted line whose `pasted` part (found once in it) came from a paste.
    fn line_pasted(text: &str, pasted: &[&str]) -> Option<Submitted> {
        let ranges = pasted
            .iter()
            .map(|p| {
                let s = text.find(p).unwrap();
                (s, s + p.len())
            })
            .collect();
        Some(Submitted::Line(text.to_owned(), ranges))
    }

    fn refused_with(why: &str) -> String {
        format!("\r\n{why}\r\ninbox> ")
    }

    #[test]
    fn typing_is_echoed_and_return_sends_exactly_the_line() {
        let mut editor = drawn();
        let out = typed(&mut editor, b"held");
        assert_eq!(out.display, "held");
        assert_eq!(out.submitted, None);
        let out = typed(&mut editor, b"\r");
        assert_eq!(out.display, "\r\n");
        assert_eq!(out.submitted, line("held"));
        assert!(!out.discard_input);
    }

    #[test]
    fn backspace_and_ctrl_u_redraw_the_line() {
        let mut editor = drawn();
        typed(&mut editor, b"helx");
        let out = typed(&mut editor, b"\x7f");
        assert_eq!(out.display, "\r\x1b[Kinbox> hel");
        assert_eq!(editor.line(), "hel");
        let out = typed(&mut editor, b"\x08\x08\x08\x08");
        assert_eq!(editor.line(), "");
        assert_eq!(
            out.display.matches("\r\x1b[K").count(),
            3,
            "nothing past empty"
        );
        typed(&mut editor, b"ask sam");
        let out = typed(&mut editor, b"\x15");
        assert_eq!(out.display, "\r\x1b[Kinbox> ");
        assert_eq!(typed(&mut editor, b"\n").submitted, line(""));
    }

    #[test]
    fn known_keys_and_tab_do_nothing() {
        let mut editor = drawn();
        let out = typed(
            &mut editor,
            b"he\x1b[A\x1b[D\x1b[1;5C\tl\x1bOP\x1b[3~\x1b[15~\x1b[Hl\x1bOFo",
        );
        assert_eq!(out.display, "hello");
        assert_eq!(editor.line(), "hello");
    }

    #[test]
    fn arrows_home_end_and_delete_say_once_what_works_here() {
        let mut editor = drawn();
        editor.hinted = false;
        let out = typed(
            &mut editor,
            b"ab\t\x1b[5~\x1b[6~\x1b[2~\x1bOP\x1b[15~\x1b[24~",
        );
        assert_eq!(out.display, "ab", "silent from the start");
        for key in [
            &b"\x1b[D"[..],
            b"\x1b[H",
            b"\x1b[F",
            b"\x1b[3~",
            b"\x1bOA",
            b"\x1b[1;5C",
        ] {
            let mut editor = drawn();
            editor.hinted = false;
            typed(&mut editor, b"ab");
            let out = typed(&mut editor, key);
            assert_eq!(
                out.display,
                format!("\r\n{KEYS_HINT}\r\ninbox> ab"),
                "{key:?}"
            );
            assert!(!out.discard_input);
            assert_eq!(typed(&mut editor, b"\x1b[A\x1b[3~c").display, "c");
            assert_eq!(typed(&mut editor, b"\r").submitted, line("abc"));
            editor.clear();
            editor.draw(W);
            assert_eq!(typed(&mut editor, b"\x1b[C").display, "");
        }
        let mut editor = drawn();
        editor.hinted = false;
        typed(&mut editor, "ask sam 明日".as_bytes());
        let out = typed(&mut editor, b"\x1b[D");
        assert_eq!(
            out.display,
            format!("\r\n{KEYS_HINT}\r\ninbox> ask sam 明日")
        );
        assert_eq!(editor.line(), "ask sam 明日");
    }

    #[test]
    fn the_escape_key_alone_clears_the_line() {
        for first in ["revoke ana", "ask sam 明日"] {
            let mut editor = drawn();
            typed(&mut editor, first.as_bytes());
            assert_eq!(typed(&mut editor, b"\x1b").display, "");
            let out = editor.timeout(W);
            assert_eq!(out.display, refused_with(ESCAPE_CLEARS));
            assert_eq!(editor.line(), "");
            assert_eq!(out.submitted, None);
        }
        let mut editor = drawn();
        typed(&mut editor, b"ab\x1b[");
        assert_eq!(editor.timeout(W).display, refused_with(NOT_TYPABLE));
    }

    #[test]
    fn only_allow_listed_keys_are_ignored_with_the_line_kept() {
        for key in [&b"\x1bx"[..], b"\x1b7", b"\x01", b"\x1a"] {
            let mut editor = drawn();
            typed(&mut editor, b"revoke ana");
            let out = typed(&mut editor, key);
            assert_eq!(
                out.display,
                format!("\r\n{KEY_IGNORED}\r\ninbox> revoke ana"),
                "{key:?}"
            );
            assert!(!out.discard_input);
            assert_eq!(typed(&mut editor, b"\r").submitted, line("revoke ana"));
        }
    }

    /// #271: every control-string introducer, and any sequence off the allow-list,
    /// refuses the line, and nothing after it is read until the input pauses.
    #[test]
    fn other_framing_refuses_the_line_and_its_tail_is_never_read() {
        for introducer in [
            &b"\x1bP"[..],
            b"\x1b]",
            b"\x1b_",
            b"\x1b^",
            b"\x1bX",
            b"\x1bN",
            b"\x1bOx",
            b"\x1bO\x01",
            b"\x1b[200x",
            b"\x1b[99~",
            b"\x1b[?1;2c",
            b"\x1b[1\x01",
            b"\x1b\x1b",
            b"\x1bA",
            b"\x1b-",
        ] {
            let mut editor = drawn();
            typed(&mut editor, b"revoke ana");
            let out = typed(&mut editor, &[introducer, b"held\r"].concat());
            assert_eq!(out.display, refused_with(NOT_TYPABLE), "{introducer:?}");
            assert_eq!(out.submitted, None, "{introducer:?}");
            assert!(out.discard_input);
            // Its tail, arriving later, is dropped too, until a pause.
            let out = typed(&mut editor, b"more text\x07\x1b\\yes\r");
            assert_eq!(out.display, "", "{introducer:?}");
            assert_eq!(out.submitted, None);
            assert_eq!(editor.wants_timeout(), Some(QUIET_WAIT));
            assert_eq!(editor.timeout(W), Output::default());
            assert_eq!(typed(&mut editor, b"held\r").submitted, line("held"));
        }
        // Timed out.
        for start in [&b"\x1b[1;"[..], b"\x1bO", b"\xe2\x82"] {
            let mut editor = drawn();
            typed(&mut editor, b"ab");
            typed(&mut editor, start);
            assert_eq!(
                editor.timeout(W).display,
                refused_with(NOT_TYPABLE),
                "{start:?}"
            );
            assert_eq!(editor.line(), "");
        }
        // Invalid UTF-8.
        for bad in [&b"\xff"[..], b"\xc3(", b"\xed\xa0\x80"] {
            let mut editor = drawn();
            typed(&mut editor, b"revoke ana");
            let out = typed(&mut editor, &[bad, b"x\r"].concat());
            assert_eq!(out.display, refused_with(NOT_TYPABLE), "{bad:?}");
            assert_eq!(out.submitted, None);
        }
    }

    #[test]
    fn a_sequence_split_across_reads_is_one_key() {
        let mut editor = drawn();
        assert_eq!(typed(&mut editor, b"a\x1b").display, "a");
        assert_eq!(editor.wants_timeout(), Some(KEY_WAIT));
        assert_eq!(typed(&mut editor, b"[").display, "");
        assert_eq!(typed(&mut editor, b"1;5Cb").display, "b");
        assert_eq!(editor.line(), "ab");
        assert_eq!(editor.wants_timeout(), None);
    }

    #[test]
    fn invisible_or_misleading_characters_refuse_the_line() {
        for bad in [
            "\u{85}",
            "\u{9b}",
            "\u{200b}",
            "\u{200c}",
            "\u{200e}",
            "\u{202e}",
            "\u{2066}",
            "\u{2060}",
            "\u{feff}",
            "\u{ad}",
            "\u{2028}",
            "\u{3164}",
            "\u{e0001}",
            "\u{fffe}",
            "\u{200d}",
            " \u{200d}",
            "\u{fe0f}",
            " \u{e0067}",
        ] {
            let mut editor = drawn();
            let out = typed(&mut editor, bad.as_bytes());
            assert!(
                out.display.ends_with(&refused_with(NOT_TYPABLE)),
                "{bad:?}: {:?}",
                out.display
            );
            assert_eq!(editor.line(), "", "{bad:?}");
        }
    }

    #[test]
    fn narrow_text_is_edited_in_place_and_other_text_appended_only() {
        let mut editor = drawn();
        let out = typed(&mut editor, "ask Ana ¿Cuándo? Ωμέγα привет € ü".as_bytes());
        assert_eq!(out.display, "ask Ana ¿Cuándo? Ωμέγα привет € ü");
        assert_eq!(editor.line_mode(), LineMode::AppendOnly, "á is Ambiguous");
        let mut editor = drawn();
        typed(&mut editor, "ask Ana Ä Ğ ô ç ñ ў".as_bytes());
        assert_eq!(editor.line_mode(), LineMode::InPlace);
        // The profile: wide and ambiguous characters, append only.
        for text in ["明日は晴れ？", "😀", "\u{3000}", "é", "α", "б", "한국어"] {
            let mut editor = drawn();
            typed(&mut editor, b"ask sam ");
            let out = typed(&mut editor, text.as_bytes());
            assert_eq!(out.display, text, "{text:?}: append only, at the cursor");
            assert_eq!(editor.line_mode(), LineMode::AppendOnly, "{text:?}");
            let out = typed(&mut editor, b"\r");
            assert_eq!(out.display, "\r\n");
            assert_eq!(
                out.submitted,
                line(&format!("ask sam {text}")),
                "kept as typed"
            );
        }
        let mut editor = drawn();
        let e = "日".as_bytes();
        assert_eq!(typed(&mut editor, &e[..2]).display, "");
        assert_eq!(typed(&mut editor, &e[2..]).display, "日");
    }

    /// #271: a line with a character outside the editor's profile (a cluster, another
    /// script, private use, a modifier) is not shown or sent by the editor: dropped, with
    /// the input after it, and handed to the terminal's own line mode, to be typed again.
    #[test]
    fn outside_the_profile_the_line_goes_to_the_terminal_s_line_mode() {
        for text in [
            "e\u{301}",
            "👩\u{200d}💻",
            "❤\u{fe0f}",
            "👍🏽",
            "🇯🇵",
            "\u{a0}",
            "\u{e000}",
            "ภาษาไทย",
            "שלום",
        ] {
            let mut editor = drawn();
            typed(&mut editor, b"ask sam ");
            let out = typed(&mut editor, &[text.as_bytes(), b"\r"].concat());
            assert_eq!(out.legacy, Some(Legacy::Characters), "{text:?}");
            assert_eq!(out.submitted, None, "{text:?}");
            assert!(out.discard_input);
            assert!(
                out.display.ends_with("\r\n") && !out.display.contains(PROMPT),
                "{text:?}: the old line is not shown again as pending"
            );
            assert_eq!(editor.line(), "");
            // A paste with it: the same.
            let mut editor = drawn();
            typed(&mut editor, b"ask sam ");
            let out = typed(&mut editor, &paste(text));
            assert_eq!(out.legacy, Some(Legacy::Characters), "{text:?}");
        }
        // A window that does not say its size: the same, for that cause.
        let mut editor = drawn();
        typed(&mut editor, b"held");
        let out = editor.feed(b"\r", Window::UNKNOWN);
        assert_eq!(out.legacy, Some(Legacy::WindowSize));
        assert_eq!(out.submitted, None);
        assert_eq!(editor.line(), "");
        assert_eq!(Legacy::WindowSize.said(), LEGACY_WINDOW);
        assert_eq!(Legacy::Characters.said(), LEGACY_CHARACTERS);
    }

    #[test]
    fn append_only_any_other_change_starts_a_fresh_row() {
        let mut editor = drawn();
        typed(&mut editor, "ask sam 明日".as_bytes());
        assert_eq!(typed(&mut editor, "は".as_bytes()).display, "は");
        let out = typed(&mut editor, b"\x7f");
        assert_eq!(out.display, "\r\ninbox> ask sam 明日");
        assert!(!out.display.contains('\x1b'), "nothing erased");
        assert_eq!(editor.lead(), "\r\n");
        editor.left();
        assert_eq!(editor.draw(W), "inbox> ask sam 明日");
        let out = editor.feed(b"", Window::known(40, 24));
        assert_eq!(out.display, "\r\ninbox> ask sam 明日");
        let out = editor.feed(b"\x01", Window::known(40, 24));
        assert_eq!(
            out.display,
            format!("\r\n{KEY_IGNORED}\r\ninbox> ask sam 明日")
        );
        let out = editor.feed(b"\x7f\x7f", Window::known(40, 24));
        assert_eq!(out.display, "\r\ninbox> ask sam 明\r\ninbox> ask sam ");
        assert_eq!(editor.line_mode(), LineMode::InPlace);
        let out = editor.feed(b"x\x7f", Window::known(40, 24));
        assert_eq!(out.display, "x\r\x1b[Kinbox> ask sam ");
        editor.feed("日".as_bytes(), Window::known(40, 24));
        let out = editor.feed(b"\x15", Window::known(40, 24));
        assert_eq!(out.display, "\r\ninbox> ");
        assert_eq!(editor.line_mode(), LineMode::InPlace);
    }

    /// #271: a window narrower than 20 columns or lower than 3 rows is not drawn in: its
    /// lines go to the terminal's own line mode, as with no size at all.
    #[test]
    fn a_tiny_window_is_not_attested_against() {
        assert!(Window::known(MIN_COLS, MIN_ROWS).known);
        for (cols, rows) in [(1, 24), (2, 24), (19, 24), (80, 2), (80, 1)] {
            let window = Window::known(cols, rows);
            assert!(!window.known, "{cols}x{rows}");
            let mut editor = drawn();
            typed(&mut editor, b"held");
            let out = editor.feed(b"\r", window);
            assert_eq!(out.legacy, Some(Legacy::WindowSize), "{cols}x{rows}");
            assert_eq!(out.submitted, None);
        }
    }

    /// #271: a resize draws the line again on a fresh row, and a Return that came with it
    /// does not send it: a fresh one is needed.
    #[test]
    fn after_a_resize_only_a_fresh_return_sends() {
        for first in ["held", "ask sam 明日"] {
            let mut editor = drawn();
            typed(&mut editor, first.as_bytes());
            let out = editor.feed(b"\r", Window::known(60, 24));
            assert_eq!(out.display, format!("\r\ninbox> {first}"));
            assert_eq!(out.submitted, None, "{first}");
            assert!(out.discard_input);
            let out = editor.feed(b"\r", Window::known(60, 24));
            assert_eq!(out.submitted, line(first));
        }
    }

    /// #271: in place only with the window's size known, after a fresh draw, and with
    /// rows to spare.
    #[test]
    fn in_place_only_where_the_line_s_start_is_surely_on_the_screen() {
        let mut editor = drawn();
        typed(&mut editor, b"held");
        let out = editor.feed(b"", Window::known(60, 24));
        assert_eq!(out.display, "\r\ninbox> held");
        assert_eq!(
            editor.line_mode(),
            LineMode::InPlace,
            "drawn on a fresh row"
        );
        // Past the margin: append only from there on.
        let small = Window::known(20, 5);
        let mut editor = LineEditor::default();
        editor.draw(small);
        let out = editor.feed(b"abcdefghijklm", small);
        assert_eq!(
            out.display, "abcdefghijklm\r\n",
            "two rows: in place, the edge"
        );
        assert_eq!(editor.line_mode(), LineMode::InPlace);
        let out = editor.feed(&[b'n'; 20], small);
        assert_eq!(
            out.display,
            "n".repeat(20),
            "a third row is past the margin"
        );
        assert_eq!(editor.line_mode(), LineMode::AppendOnly);
        let out = editor.feed(b"\x7f", small);
        assert_eq!(
            out.display,
            format!("\r\ninbox> abcdefghijklm{}", "n".repeat(19))
        );
        // Without the window's size, nothing is edited at all (see the line mode test).
        let mut editor = LineEditor::default();
        editor.draw(Window::UNKNOWN);
        assert_eq!(editor.line_mode(), LineMode::AppendOnly);
    }

    /// #271: the line never grows past the window, rows counted as a terminal wraps them
    /// (a wide character with one column left starts the next row); an addition past it
    /// is refused once, said once, and the line kept.
    #[test]
    fn the_line_stays_within_the_window() {
        let small = Window::known(20, 4);
        // Three rows, the cursor's included: 52 columns after the prompt.
        let mut editor = LineEditor::default();
        editor.draw(small);
        let out = editor.feed(&[b'a'; 52], small);
        assert!(!out.display.contains(TOO_WIDE));
        let out = editor.feed(b"b", small);
        assert_eq!(
            out.display,
            format!("\r\n{TOO_WIDE}\r\ninbox> {}", "a".repeat(52))
        );
        assert_eq!(editor.line().len(), 52);
        // Said once: more keys there show nothing, until the line is shorter.
        let out = editor.feed(&[b'b'; 1000], small);
        assert_eq!(out.display, "");
        assert_eq!(editor.line().len(), 52);
        let out = editor.feed(b"\x7fcd", small);
        assert_eq!(
            out.display.matches(TOO_WIDE).count(),
            1,
            "again, after Backspace"
        );
        assert_eq!(
            editor.feed(b"\r", small).submitted,
            line(&format!("{}c", "a".repeat(51)))
        );
        // Wide text: 6 on the prompt's row (its last column left empty), then 10 a row;
        // the 26th would put the cursor on a fourth row.
        let mut editor = LineEditor::default();
        editor.draw(small);
        let out = editor.feed("日".repeat(30).as_bytes(), small);
        assert_eq!(editor.line().chars().count(), 25);
        assert_eq!(out.display.matches(TOO_WIDE).count(), 1);
        // A window that shrinks below the line: cleared, nothing sent.
        let mut editor = drawn();
        typed(&mut editor, "明日".repeat(20).as_bytes());
        let out = editor.feed(b"\r", Window::known(20, 4));
        assert_eq!(out.submitted, None);
        assert!(out.display.contains(NO_LONGER_SHOWN));
        assert_eq!(editor.line(), "");
    }

    #[test]
    fn an_overlong_line_is_refused_whole() {
        let big = Window::known(1000, 1000);
        let mut editor = LineEditor::default();
        editor.draw(big);
        let out = editor.feed(&vec![b'a'; MAX_COMMAND], big);
        assert_eq!(out.submitted, None);
        assert_eq!(editor.line().len(), MAX_COMMAND);
        let out = editor.feed(b"a\n", big);
        assert!(out.display.ends_with(&refused_with(TOO_LONG)));
        assert_eq!(out.submitted, None);
        assert_eq!(editor.line(), "");
    }

    #[test]
    fn ctrl_d_ends_only_on_an_empty_line() {
        let mut editor = drawn();
        typed(&mut editor, b"he");
        let out = typed(&mut editor, b"\x04");
        assert_eq!(out.submitted, None);
        assert_eq!(out.display, "");
        typed(&mut editor, b"\x15");
        let out = typed(&mut editor, b"\x04");
        assert_eq!(out.submitted, Some(Submitted::End));
    }

    #[test]
    fn what_follows_a_return_waits_for_the_next_prompt() {
        let mut editor = drawn();
        let out = typed(&mut editor, b"held\npeers\n");
        assert_eq!(out.submitted, line("held"));
        assert_eq!(out.display, "held\r\n");
        assert_eq!(editor.draw(W), "inbox> ");
        let out = typed(&mut editor, b"");
        assert_eq!(out.display, "peers\r\n");
        assert_eq!(out.submitted, line("peers"));
        let mut editor = drawn();
        typed(&mut editor, b"review\ny\n");
        editor.clear();
        editor.draw(W);
        assert_eq!(typed(&mut editor, b"").submitted, None);
        assert_eq!(editor.line(), "");
    }

    #[test]
    fn a_notice_replaces_an_empty_prompt_and_goes_under_a_typed_line() {
        let mut editor = drawn();
        assert_eq!(editor.lead(), "\r\x1b[K");
        editor.left();
        assert_eq!(editor.draw(W), "inbox> ");
        typed(&mut editor, b"ask sam When is the se");
        assert_eq!(editor.lead(), "\r\n");
        editor.left();
        assert_eq!(editor.draw(W), "inbox> ask sam When is the se");
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line("ask sam When is the se")
        );
    }

    #[test]
    fn wrapping_never_leaves_an_editable_tail_unseen() {
        let w = Window::known(20, 24);
        let mut editor = LineEditor::default();
        editor.draw(w);
        let out = editor.feed(b"abcdefghijklm", w);
        assert_eq!(
            out.display, "abcdefghijklm\r\n",
            "the edge moves the cursor down"
        );
        assert_eq!(editor.lead(), "", "already at the start of a row");
        let out = editor.feed(b"n", w);
        assert_eq!(out.display, "n");
        assert_eq!(editor.lead(), "\r\n");
        let out = editor.feed(b"\x7f", w);
        assert_eq!(out.display, "\x1b[1A\r\x1b[Jinbox> abcdefghijklm\r\n");
        let out = editor.feed(b"\x7f", w);
        assert_eq!(out.display, "\x1b[1A\r\x1b[Jinbox> abcdefghijkl");
    }

    #[test]
    fn a_failed_write_clears_the_line() {
        for mode in ["revoke ana", "ask sam 明日"] {
            let mut editor = drawn();
            typed(&mut editor, mode.as_bytes());
            editor.set_uncertain();
            let out = typed(&mut editor, b"\r");
            assert_eq!(out.submitted, None, "{mode}");
            assert_eq!(out.display, refused_with(NOT_SHOWN));
            assert!(out.discard_input);
            assert_eq!(editor.line(), "");
            // Or at once, when a submitted line's own write failed.
            let mut editor = drawn();
            typed(&mut editor, mode.as_bytes());
            let out = editor.display_failed();
            assert_eq!(out.display, refused_with(NOT_SHOWN));
            assert_eq!(editor.line(), "");
        }
    }

    fn paste(text: &str) -> Vec<u8> {
        [PASTE_START, text.as_bytes(), PASTE_END].concat()
    }

    #[test]
    fn a_paste_is_refused_whole_except_as_a_question() {
        let refused = format!("{PASTE_REFUSED}\r\ninbox> ");
        for (typed_first, pasted) in [
            ("", "held"),
            ("", "ask sam When?\n"),
            ("", "y\nyes\n"),
            ("", "明日"),
            ("a", "sk sam When?"),
            ("ask ", "sam When?"),
            ("ask sa", "m When?"),
            // #271: the space after the contact must be typed.
            ("ask sam", " When?"),
            ("ask sam", "\nquit"),
            ("ask sam ", "--project x When?"),
            ("ask sam When ", "--minutes 5"),
            ("ask sam --project ", "x When?"),
            ("ask sam --", "project x"),
            ("revoke ", "ana"),
            // The separators of an option are typed too: a pasted space would end its
            // value, or part it from the question.
            ("ask sam --project x", " When?"),
            ("ask sam --project", " x When?"),
            ("ask sam When --type t", "  "),
            // A tab is a space here, so it does not hide a separator either.
            ("ask sam --project x", "\tWhen?"),
            ("ask sam ", "esc\x1b[31m"),
            ("ask sam ", "bidi\u{202e}"),
            ("ask sam ", "zero\u{200b}width"),
            ("ask sam ", "\u{200d}joiner first"),
        ] {
            let mut editor = drawn();
            typed(&mut editor, typed_first.as_bytes());
            let out = typed(&mut editor, &paste(pasted));
            assert!(
                out.display.ends_with(&refused),
                "{typed_first:?} + {pasted:?}"
            );
            assert_eq!(out.submitted, None);
            assert!(out.discard_input);
            assert_eq!(editor.line(), "", "{typed_first:?} + {pasted:?}");
        }
    }

    #[test]
    fn a_multiline_question_is_taken_as_typed_words_never_sent_by_itself() {
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(
            &mut editor,
            &[
                &paste("When is the seed order due?\r\nAnd held\nyes\r")[..],
                b"\r",
            ]
            .concat(),
        );
        assert_eq!(out.display, "When is the seed order due? And held yes ");
        assert_eq!(
            out.submitted, None,
            "the Return that came with it is dropped"
        );
        assert!(out.discard_input);
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line_pasted(
                "ask sam When is the seed order due? And held yes ",
                &["When is the seed order due? And held yes "]
            )
        );
        for (first, pasted) in [
            ("ask sam --project farm ", "When?"),
            ("ask sam When ", "is it?"),
            ("ask sam Wh", "en is it?"),
            ("ask sam ", "revoke ana; y"),
        ] {
            let mut editor = drawn();
            typed(&mut editor, first.as_bytes());
            let out = typed(&mut editor, &paste(pasted));
            assert!(
                !out.display.contains(PASTE_REFUSED),
                "{first:?} + {pasted:?}"
            );
            assert!(editor.line().starts_with(first));
        }
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(&mut editor, &paste("明日は\n晴れ？😀"));
        assert_eq!(out.display, "明日は 晴れ？😀");
        assert_eq!(editor.line_mode(), LineMode::AppendOnly);
        // A pasted tab becomes one space, as a pasted line break does; the review screen
        // and the refused characters are unchanged.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(&mut editor, &paste("tab\there\t"));
        assert_eq!(out.display, "tab here ");
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line_pasted("ask sam tab here ", &["tab here "])
        );
        // Quotes, typed or pasted, and options typed around a pasted body: taken, with
        // the pasted ranges sent along (the parser keeps pasted quotes as text).
        for (first, pasted, then) in [
            ("ask sam \"", "When?", "\""),
            ("ask sam ", "say \"hi\"", ""),
            ("ask sam ", "\"When?\"", ""),
            ("ask sam \"", "When?\"", ""),
            ("ask sam ", "\"When?", "\""),
            ("ask sam --project farm ", "When?", " --minutes 5"),
        ] {
            let mut editor = drawn();
            typed(&mut editor, first.as_bytes());
            let out = typed(&mut editor, &paste(pasted));
            assert!(
                !out.display.contains(PASTE_REFUSED),
                "{first:?} + {pasted:?}"
            );
            typed(&mut editor, then.as_bytes());
            let whole = format!("{first}{pasted}{then}");
            let at = first.len();
            assert_eq!(
                typed(&mut editor, b"\r").submitted,
                Some(Submitted::Line(whole, vec![(at, at + pasted.len())]))
            );
        }
    }

    /// #271: pasted bytes are tracked; when the line is sent, no pasted byte may have
    /// become part of the command, the contact, an option or an option's value.
    #[test]
    fn pasted_text_never_gains_a_meaning_before_it_is_sent() {
        let refused = refused_with(PASTE_REFUSED);
        for (first, pasted, then) in [
            // Typed onto a pasted word, it becomes an option.
            ("ask sam ", "When -", "-project x"),
            // An option typed after the paste takes nothing pasted: the paste ends the
            // line, so this one stays text. A typed option before a pasted value:
            ("ask sam When --type ", "x", ""),
            // A pasted space before a typed option: the paste would part it from the
            // question.
            ("ask sam ", "When ", "--project x"),
        ] {
            let mut editor = drawn();
            typed(&mut editor, first.as_bytes());
            let out = typed(&mut editor, &paste(pasted));
            if out.display.contains(PASTE_REFUSED) {
                continue;
            }
            typed(&mut editor, then.as_bytes());
            let out = typed(&mut editor, b"\r");
            assert_eq!(out.submitted, None, "{first:?} {pasted:?} {then:?}");
            assert!(out.display.ends_with(&refused));
        }
        // Edited back into the typed part: the pasted bytes are gone with it, and what is
        // typed again is typed.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        typed(&mut editor, &paste("When"));
        typed(&mut editor, &[0x7f; 6]);
        assert_eq!(editor.line(), "ask sa");
        typed(&mut editor, b"m --project x When");
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line("ask sam --project x When")
        );
        // Typed words after a pasted body stay as typed.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        typed(&mut editor, &paste("When is it"));
        typed(&mut editor, b" due?");
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line_pasted("ask sam When is it due?", &["When is it"])
        );
        assert!(paste_allowed("ask sam When", &[(8, 12)]));
        assert!(!paste_allowed("ask sam --When", &[(8, 14)]));
        assert!(!paste_allowed("ask sam When --type x", &[(20, 21)]));
        assert!(!paste_allowed("ask sam When", &[(4, 12)]));
        assert!(!paste_allowed("ask samWhen", &[(7, 11)]));
        assert!(
            !paste_allowed("ask sam When", &[(7, 12)]),
            "the space was pasted"
        );
        assert!(paste_allowed("ask sam When", &[]));
    }

    /// review-security, 12-19Z: pasted ranges that cannot be relied on are never sent
    /// with a line: it is refused, and cleared.
    #[test]
    fn a_line_whose_pasted_parts_are_not_known_is_not_sent() {
        for broken in [
            vec![(8, 40)],
            vec![(8, 8)],
            vec![(10, 12), (8, 11)],
            vec![(9, 12)],
        ] {
            let mut editor = drawn();
            typed(&mut editor, "ask sam 明日 x".as_bytes());
            editor.pasted = broken.clone();
            let out = typed(&mut editor, b"\r");
            assert_eq!(out.submitted, None, "{broken:?}");
            assert_eq!(out.display, refused_with(PASTE_UNKNOWN), "{broken:?}");
            assert_eq!(editor.line(), "");
        }
        assert!(ranges_hold("ask sam 明日 x", &[(8, 14), (15, 16)]));
    }

    #[test]
    fn a_paste_split_across_reads_waits_for_its_end() {
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        for chunk in paste("When\nis it?").chunks(3) {
            let out = typed(&mut editor, chunk);
            assert!(!out.display.contains(PASTE_REFUSED));
        }
        assert_eq!(editor.line(), "ask sam When is it?");
        assert_eq!(editor.wants_timeout(), None);
    }

    #[test]
    fn a_truncated_or_oversized_paste_never_leaks() {
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(&mut editor, &[PASTE_START, b"When is\n"].concat());
        assert_eq!(out.display, "");
        assert_eq!(editor.wants_timeout(), Some(PASTE_WAIT));
        let out = editor.timeout(W);
        assert_eq!(out.display, refused_with(PASTE_REFUSED));
        assert!(out.discard_input);
        assert_eq!(typed(&mut editor, b"the rest\ny\n"), Output::default());
        let out = typed(&mut editor, &[b"more", PASTE_END, b"y\n"].concat());
        assert_eq!(out.submitted, None);
        assert!(out.discard_input);
        assert_eq!(editor.line(), "");
        assert_eq!(typed(&mut editor, b"held").display, "held");
        let mut editor = drawn();
        typed(&mut editor, PASTE_START);
        editor.timeout(W);
        typed(&mut editor, b"tail");
        assert_eq!(editor.timeout(W), Output::default());
        assert_eq!(typed(&mut editor, b"held").display, "held");

        let big = Window::known(1000, 1000);
        let mut editor = LineEditor::default();
        editor.draw(big);
        editor.feed(b"ask sam ", big);
        editor.feed(PASTE_START, big);
        for _ in 0..(3 * MAX_COMMAND / 4096) {
            editor.feed(&[b'a'; 4096], big);
        }
        let out = editor.feed(&[PASTE_END, b"\r"].concat(), big);
        assert!(out.display.ends_with(&refused_with(PASTE_REFUSED)));
        assert_eq!(out.submitted, None);
        let mut editor = LineEditor::default();
        editor.draw(big);
        editor.feed(b"ask sam ", big);
        let body = "a".repeat(MAX_COMMAND - "ask sam ".len());
        assert!(!editor
            .feed(&paste(&body), big)
            .display
            .contains(PASTE_REFUSED));
        assert!(editor
            .feed(&paste("b"), big)
            .display
            .contains(PASTE_REFUSED));
        // Past the window: the addition is refused, the line kept.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(&mut editor, &paste(&"a".repeat(2000)));
        assert!(out.display.contains(TOO_WIDE));
        assert_eq!(editor.line(), "ask sam ");
    }

    /// Pending review-security: once the terminal is found to draw Ambiguous characters
    /// one column wide, they are edited in place.
    #[test]
    fn ambiguous_characters_go_in_place_only_once_established() {
        let mut editor = drawn();
        typed(&mut editor, "ask Ana é".as_bytes());
        assert_eq!(editor.line_mode(), LineMode::AppendOnly);
        let mut editor = LineEditor {
            ambiguous_is_narrow: true,
            ..LineEditor::default()
        };
        editor.draw(W);
        editor.feed("ask Ana é α б".as_bytes(), W);
        assert_eq!(editor.line_mode(), LineMode::InPlace);
        assert_eq!(
            editor.feed(b"\x7f", W).display,
            "\r\x1b[Kinbox> ask Ana é α "
        );
    }

    #[test]
    fn the_classes_are_as_documented() {
        for c in ['a', '~', 'Ğ', 'ô', 'ç', 'ñ', 'Ä', 'ў'] {
            assert!(narrow(c) && !ambiguous(c) && !refused(c, None), "{c:?}");
        }
        // East Asian Ambiguous: not narrow (append only), never refused.
        for c in [
            'é', 'á', 'ü', 'ß', 'α', 'Ω', 'б', 'ш', 'ё', '—', '‘', '°', '×', '§', '€',
        ] {
            assert!(!narrow(c) && ambiguous(c) && !refused(c, None), "{c:?}");
        }
        for c in [
            '日',
            '😀',
            '\u{301}',
            '\u{a0}',
            '\u{3000}',
            '\u{e000}',
            '\u{1f3fd}',
        ] {
            assert!(!narrow(c) && !refused(c, Some('a')), "{c:?}");
        }
        for c in ['\u{200d}', '\u{fe0f}', '\u{e0067}', '\u{e0100}'] {
            assert!(!refused(c, Some('😀')), "{c:?} after a visible character");
            assert!(refused(c, None) && refused(c, Some(' ')), "{c:?} alone");
            assert!(refused(c, Some('\u{200d}')), "{c:?} after a joiner");
        }
        for c in ['\u{301}', '\u{20dd}', '\u{93f}', '\u{1ab0}', '\u{e0100}'] {
            assert!(mark(c), "{c:?}");
        }
        for c in ['a', '日', '\u{200d}'] {
            assert!(!mark(c), "{c:?}");
        }
        const { assert!(CLUSTERS_TO_LINE_MODE) };
    }
}
