//! The console's own line editor at `inbox> ` (the prompt after a `*` notice, v0.2.1).
//!
//! At the interactive command line only, the terminal is read as it is typed, without
//! the driver's echo, and the line is kept here: what is shown on the last `inbox> ` line
//! is exactly this editor's line, and Return sends exactly that. Pure logic: bytes in,
//! what to write to the screen and what was submitted out. The terminal itself is in
//! `cli`.
//!
//! Two modes, by what the line holds (review-security, 12-21 07:28Z):
//!
//! - **In place** ([`LineMode::InPlace`]), while every character of the line is in
//!   [`narrow`], the set shown one column wide on every terminal: Backspace and Ctrl-U
//!   erase and redraw in place, and a line that fills its row exactly moves the cursor
//!   down itself, so that where the line is never depends on the terminal.
//! - **Append only** ([`LineMode::AppendOnly`]), as soon as the line holds any other
//!   visible character (CJK, emoji and their sequences, combining marks, variation
//!   selectors, other scripts): no width is ever estimated. Typing is echoed at the
//!   cursor and nothing else; any other change (Backspace, Ctrl-U, a notice, a resize, a
//!   refusal) starts a fresh row and the terminal draws `inbox> ` and the whole line
//!   again from the exact bytes. Nothing on the screen is erased or overwritten. When
//!   the line is narrow again, the fresh row puts it back in place.
//!
//! Keys: printable text, Backspace (one character, the last: a combining mark or a joiner
//! is removed alone, and the line is drawn again), Ctrl-U, Ctrl-D on an empty line, and
//! Return. The arrow keys, Home, End and Delete do nothing but say, once a session,
//! [`KEYS_HINT`]; Insert, Page Up and Down, F1 to F12 and Tab do nothing. The Escape key
//! alone clears the line ([`ESCAPE_CLEARS`]). Another key that arrives whole (a complete sequence, a control key) is
//! ignored with [`KEY_IGNORED`] and the line kept ([`IGNORE_SINGLE_KEYS`]). A malformed,
//! incomplete or timed-out sequence, a character that is invisible or misleading
//! ([`refused`]), invalid UTF-8 and a line over [`MAX_COMMAND`] refuse the whole line:
//! it is cleared, said, a fresh prompt follows, and whatever else had arrived is dropped.
//! A marked paste is refused whole too, except as the words of a question
//! ([`paste_allowed`]).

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

/// The one switch for a single key that arrives whole but has no use here (a complete
/// sequence this editor does not use, a control key): `true` ignores it and keeps the
/// line, with [`KEY_IGNORED`]; `false` refuses the line, as a malformed sequence does.
pub const IGNORE_SINGLE_KEYS: bool = true;

/// The marks a terminal puts around pasted text once bracketed paste is on.
pub const PASTE_START: &[u8] = b"\x1b[200~";
pub const PASTE_END: &[u8] = b"\x1b[201~";
/// The longest key sequence (CSI) taken as one key.
const MAX_SEQUENCE: usize = 32;
/// How long a key sequence or a character may stay incomplete.
pub const KEY_WAIT: Duration = Duration::from_millis(100);
/// How long a paste may pause before its end is given up on.
pub const PASTE_WAIT: Duration = Duration::from_secs(1);

/// What a Return or Ctrl-D gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Submitted {
    /// The line, exactly as shown.
    Line(String),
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
}

/// How the line is drawn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMode {
    /// Every character is [`narrow`]: edited in place.
    InPlace,
    /// Some character is not: appended only, drawn again on a fresh row for any change.
    AppendOnly,
}

/// The line at `inbox> ` and where it is drawn.
pub struct LineEditor {
    line: String,
    /// How many characters of the line are not [`narrow`].
    wide: usize,
    /// Input not handled yet: an incomplete sequence, or what followed a Return.
    input: Vec<u8>,
    mode: Mode,
    /// The width the line was drawn for.
    cols: usize,
    /// The prompt and line are on the screen, with the cursor after the line.
    drawn: bool,
    /// The terminal was resized since the line was drawn: where it is is not known.
    resized: bool,
    /// A write to the screen failed: what is shown is not known.
    uncertain: bool,
    /// [`KEYS_HINT`] was shown this session.
    hinted: bool,
}

impl Default for LineEditor {
    fn default() -> Self {
        Self {
            line: String::new(),
            wide: 0,
            input: Vec::new(),
            mode: Mode::Typing,
            cols: 80,
            drawn: false,
            resized: false,
            uncertain: false,
            hinted: false,
        }
    }
}

/// The characters edited in place: printable ASCII and the letters and signs of the
/// Latin, Greek and Cyrillic blocks, punctuation and currency signs, each shown one
/// column wide on every terminal. No control, invisible, combining, formatting or wide
/// character.
pub fn narrow(c: char) -> bool {
    matches!(c,
        ' '..='~'
        | '\u{A1}'..='\u{AC}'
        | '\u{AE}'..='\u{24F}'
        | '\u{386}'
        | '\u{388}'..='\u{38A}'
        | '\u{38C}'
        | '\u{38E}'..='\u{3A1}'
        | '\u{3A3}'..='\u{3CE}'
        | '\u{400}'..='\u{482}'
        | '\u{48A}'..='\u{4FF}'
        | '\u{2010}'..='\u{2027}'
        | '\u{20A0}'..='\u{20BF}')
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

/// Whether `c` is refused, as invisible or misleading, after `previous` (the line's last
/// character, if any): every control character (C0, DEL, C1); the bidirectional controls;
/// the invisible format characters (soft hyphen, zero width space and non-joiner, word
/// joiner and the invisible operators, the byte order mark, the interlinear annotation
/// marks, the Arabic, Syriac, Kaithi, Egyptian and shorthand format characters, the
/// musical format controls, the language tag), the invisible fillers (Hangul fillers,
/// combining grapheme joiner, Khmer inherent vowels, Mongolian free variation selectors);
/// the line and paragraph separators; noncharacters; and a [`joiner`] with no visible
/// character before it. Everything else is visible text.
pub fn refused(c: char, previous: Option<char>) -> bool {
    if joiner(c) {
        return !previous.is_some_and(|p| !p.is_whitespace() && !joiner(p));
    }
    let n = c as u32;
    c.is_control()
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
            | '\u{2028}' | '\u{2029}')
}

/// The one place that says where a marked paste is taken at `inbox>` (review-security's
/// ruling, 12-21): only as the words of a question, after `ask <contact>` typed by the
/// owner, and only if no pasted word could be read as the command, the contact, an option
/// or an option's value (`ask` reads `--type`, `--project` and `--minutes` anywhere after
/// the contact). `pasted` is already validated and its line ends made spaces; it is
/// appended to `before`, the line as typed.
pub fn paste_allowed(before: &str, pasted: &str) -> bool {
    let full = format!("{before}{pasted}");
    let mut words: Vec<(usize, &str)> = Vec::new();
    let mut start = None;
    for (i, c) in full.char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                words.push((s, &full[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        words.push((s, &full[s..]));
    }
    // A word reaching past what was typed holds pasted text.
    let pasted_in = |(s, w): (usize, &str)| s + w.len() > before.len();
    let [command, contact, rest @ ..] = &words[..] else {
        return false;
    };
    if command.1 != "ask" || pasted_in(*command) || pasted_in(*contact) {
        return false;
    }
    let mut rest = rest.iter();
    while let Some(word) = rest.next() {
        if pasted_in(*word) && word.1.starts_with("--") {
            return false;
        }
        if matches!(word.1, "--type" | "--project" | "--minutes") {
            if let Some(value) = rest.next() {
                if pasted_in(*value) {
                    return false;
                }
            }
        }
    }
    true
}

/// A key sequence at the start of `input` (which starts with ESC).
enum Sequence {
    Incomplete,
    /// A key this editor knows (arrows, Home, End, Insert, Delete, Page Up and Down, F1 to
    /// F12), this many bytes: it does nothing.
    /// `true` for an arrow, Home, End or Delete: keys that move or delete elsewhere.
    Known(usize, bool),
    /// A complete sequence this editor has no use for, this many bytes.
    Other(usize),
    PasteStart(usize),
    /// Not a sequence this editor knows the end of: it refuses the line.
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
                        let (params, last) = (&input[2..i], b);
                        return if &input[..n] == PASTE_START {
                            Sequence::PasteStart(n)
                        } else {
                            match known_csi(params, last) {
                                Some(moves) => Sequence::Known(n, moves),
                                None => Sequence::Other(n),
                            }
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
            Some(0x40..=0x7e) => Sequence::Other(3),
            Some(_) => Sequence::Invalid,
        },
        // Alt with a printable key.
        0x20..=0x7e => Sequence::Other(2),
        _ => Sequence::Invalid,
    }
}

/// Arrows, Home, End (with any modifiers), and the `~` keys: Home, Insert, Delete, End,
/// Page Up, Page Down, F1 to F12.
/// `Some(true)` for a key that moves or deletes in other editors (an arrow, Home, End,
/// Delete), `Some(false)` for another known key, `None` for an unknown one.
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

impl LineEditor {
    /// The line as it is now.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// How the line is drawn now.
    pub fn line_mode(&self) -> LineMode {
        if self.wide == 0 {
            LineMode::InPlace
        } else {
            LineMode::AppendOnly
        }
    }

    fn append_only(&self) -> bool {
        self.wide > 0
    }

    fn push(&mut self, text: &str) {
        self.wide += text.chars().filter(|c| !narrow(*c)).count();
        self.line.push_str(text);
    }

    fn pop(&mut self) {
        if let Some(c) = self.line.pop() {
            if !narrow(c) {
                self.wide -= 1;
            }
        }
    }

    fn clear_line(&mut self) {
        self.line.clear();
        self.wide = 0;
    }

    /// Columns taken by the prompt and the line, in place (every character one column).
    fn width(&self) -> usize {
        PROMPT.len() + self.line.chars().count()
    }

    /// In place, the cursor is at the start of a row below the prompt: the line filled
    /// the row before exactly, and the cursor was moved down (no terminal is left to wrap
    /// it).
    fn at_row_start(&self) -> bool {
        !self.append_only() && self.width().is_multiple_of(self.cols)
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

    /// Draws the prompt and the line from the start of a fresh row on the screen.
    pub fn draw(&mut self, cols: usize) -> String {
        self.cols = cols.max(1);
        self.drawn = true;
        self.resized = false;
        format!("{PROMPT}{}{}", self.line, self.edge())
    }

    /// From the end of the line to the start of the row below it. In place, the cursor's
    /// place is known; append only, or resized, a new row is always started.
    fn below(&self) -> &'static str {
        if !self.drawn || (!self.resized && self.at_row_start()) {
            ""
        } else {
            "\r\n"
        }
    }

    /// What goes before the line is drawn again: in place (and not resized), the prompt
    /// and line as drawn are erased, leaving the cursor where they started; otherwise a
    /// fresh row is started below, and nothing on the screen is erased.
    fn erase(&self) -> String {
        if !self.drawn {
            return String::new();
        }
        if self.resized || self.append_only() {
            return self.below().to_owned();
        }
        let rows = self.width() / self.cols;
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
        let cols = self.cols;
        erase + self.draw(cols).as_str()
    }

    /// What is written before the first line put on the screen below the prompt (a
    /// notice): with nothing typed, the empty prompt is replaced; otherwise the line stays
    /// and the notice starts on the row below it. The caller then draws the prompt again,
    /// with the whole line, on a fresh row.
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
        let cols = self.cols;
        out.display.push_str(&self.draw(cols));
        out.discard_input = true;
    }

    /// A key that arrived whole and has no use here: ignored, said below the line, and the
    /// prompt and the same line drawn again on a fresh row. Or, without
    /// [`IGNORE_SINGLE_KEYS`], refused as a malformed sequence is.
    fn ignore(&mut self, out: &mut Output) {
        if !IGNORE_SINGLE_KEYS {
            return self.refuse(NOT_TYPABLE, out);
        }
        self.say_below(KEY_IGNORED, out);
    }

    /// `text` said below the line, and the prompt and the same line drawn again on a fresh
    /// row: the line is unchanged.
    fn say_below(&mut self, text: &str, out: &mut Output) {
        out.display.push_str(self.below());
        out.display.push_str(text);
        out.display.push_str("\r\n");
        let cols = self.cols;
        out.display.push_str(&self.draw(cols));
    }

    /// The width now. Append only, a change of width is a change: the line is drawn again
    /// on a fresh row.
    fn resize(&mut self, cols: usize, out: &mut Output) {
        let cols = cols.max(1);
        if cols == self.cols {
            return;
        }
        if self.drawn && self.append_only() {
            out.display.push_str("\r\n");
            out.display.push_str(&self.draw(cols));
        } else {
            self.cols = cols;
            self.resized = true;
        }
    }

    /// The input stopped in the middle of something: a key sequence or a character that
    /// did not end refuses the line (the Escape key alone among them); a paste that did
    /// not end is refused.
    pub fn timeout(&mut self, cols: usize) -> Output {
        let mut out = Output::default();
        self.resize(cols, &mut out);
        match std::mem::replace(&mut self.mode, Mode::Typing) {
            Mode::Typing => {
                if self.input == [0x1b] {
                    // The Escape key alone: it clears the line.
                    self.refuse(ESCAPE_CLEARS, &mut out);
                } else if !self.input.is_empty() {
                    self.refuse(NOT_TYPABLE, &mut out);
                }
            }
            Mode::Paste { .. } => {
                self.mode = Mode::Draining { tail: Vec::new() };
                self.refuse(PASTE_REFUSED, &mut out);
            }
            Mode::Draining { .. } => {}
        }
        out
    }

    /// Takes `bytes` from the terminal; `cols` is its width now.
    pub fn feed(&mut self, bytes: &[u8], cols: usize) -> Output {
        let mut out = Output::default();
        self.resize(cols, &mut out);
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
                out.display.push_str(self.below());
                self.drawn = false;
                let line = std::mem::take(&mut self.line);
                self.wide = 0;
                out.submitted = Some(Submitted::Line(line));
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
                Sequence::Other(n) => {
                    take(self, n);
                    self.ignore(out);
                }
                Sequence::PasteStart(n) => {
                    take(self, n);
                    self.mode = Mode::Paste {
                        got: Vec::new(),
                        overflow: false,
                    };
                }
                Sequence::Invalid => self.refuse(NOT_TYPABLE, out),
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

    /// Appends checked text to the line and shows it: at the cursor (in place, then the
    /// edge; append only, nothing else), or, when where the line is is not known
    /// (resized, in place), with the line drawn again on a fresh row.
    fn append(&mut self, text: &str, out: &mut Output) {
        if self.resized && !self.append_only() {
            let redraw = self.redraw_after(|editor| editor.push(text));
            out.display.push_str(&redraw);
            return;
        }
        let was_in_place = !self.append_only();
        self.push(text);
        out.display.push_str(text);
        if was_in_place {
            out.display.push_str(self.edge());
        }
    }

    /// A marked paste ended: taken as typed text only where [`paste_allowed`] says, whole
    /// and checked first, character by character as typing is; otherwise refused whole.
    /// Either way, the input that came with it is dropped, so that a Return queued with
    /// the paste never sends it.
    fn pasted(&mut self, got: &[u8], overflow: bool, out: &mut Output) {
        self.input.clear();
        out.discard_input = true;
        let last = self.line.chars().next_back();
        let text = (!overflow)
            .then(|| std::str::from_utf8(got).ok())
            .flatten()
            .map(|text| text.replace("\r\n", " ").replace(['\r', '\n'], " "))
            .filter(|text| {
                let mut previous = last;
                text.chars().all(|c| {
                    let ok = !refused(c, previous);
                    previous = Some(c);
                    ok
                })
            })
            .filter(|text| self.line.len() + text.len() <= MAX_COMMAND)
            .filter(|text| paste_allowed(&self.line, text));
        let Some(text) = text else {
            self.refuse(PASTE_REFUSED, out);
            return;
        };
        self.append(&text, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(editor: &mut LineEditor, bytes: &[u8]) -> Output {
        editor.feed(bytes, 80)
    }

    fn drawn() -> LineEditor {
        let mut editor = LineEditor::default();
        assert_eq!(editor.draw(80), "inbox> ");
        editor
    }

    fn line(text: &str) -> Option<Submitted> {
        Some(Submitted::Line(text.to_owned()))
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
        editor.hinted = true;
        let out = typed(
            &mut editor,
            b"he\x1b[A\x1b[D\x1b[1;5C\tl\x1bOP\x1b[3~\x1b[15~\x1b[Hl\x1bOFo",
        );
        assert_eq!(out.display, "hello");
        assert_eq!(editor.line(), "hello");
    }

    #[test]
    fn arrows_home_end_and_delete_say_once_what_works_here() {
        // Tab, Page Up and Down, Insert and the F-keys: silent from the start.
        let mut editor = drawn();
        let out = typed(
            &mut editor,
            b"ab\t\x1b[5~\x1b[6~\x1b[2~\x1bOP\x1b[15~\x1b[24~",
        );
        assert_eq!(out.display, "ab");
        for key in [
            &b"\x1b[D"[..],
            b"\x1b[H",
            b"\x1b[F",
            b"\x1b[3~",
            b"\x1bOA",
            b"\x1b[1;5C",
        ] {
            let mut editor = drawn();
            typed(&mut editor, b"ab");
            let out = typed(&mut editor, key);
            assert_eq!(
                out.display,
                format!("\r\n{KEYS_HINT}\r\ninbox> ab"),
                "{key:?}"
            );
            assert!(!out.discard_input);
            // Then silent, also after a command (the session goes on).
            assert_eq!(typed(&mut editor, b"\x1b[A\x1b[3~c").display, "c");
            assert_eq!(typed(&mut editor, b"\r").submitted, line("abc"));
            editor.clear();
            editor.draw(80);
            assert_eq!(typed(&mut editor, b"\x1b[C").display, "");
        }
        // Append only: on a fresh row, nothing erased, the line unchanged.
        let mut editor = drawn();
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
            let out = editor.timeout(80);
            assert_eq!(out.display, refused_with(ESCAPE_CLEARS));
            assert_eq!(editor.line(), "");
            assert_eq!(out.submitted, None);
        }
        // A sequence that never finished is not the Escape key.
        let mut editor = drawn();
        typed(&mut editor, b"ab\x1b[");
        assert_eq!(editor.timeout(80).display, refused_with(NOT_TYPABLE));
    }

    #[test]
    fn a_single_unused_key_is_ignored_and_the_line_kept() {
        for key in [
            &b"\x1bx"[..],
            b"\x01",
            b"\x1a",
            b"\x1b[200x",
            b"\x1bOx",
            b"\x1b[99~",
        ] {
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

    #[test]
    fn a_sequence_split_across_reads_is_one_key() {
        let mut editor = drawn();
        editor.hinted = true;
        assert_eq!(typed(&mut editor, b"a\x1b").display, "a");
        assert_eq!(editor.wants_timeout(), Some(KEY_WAIT));
        assert_eq!(typed(&mut editor, b"[").display, "");
        assert_eq!(typed(&mut editor, b"1;5Cb").display, "b");
        assert_eq!(editor.line(), "ab");
        assert_eq!(editor.wants_timeout(), None);
    }

    #[test]
    fn incomplete_or_malformed_framing_refuses_the_line() {
        // Timed out: a sequence or a character that did not end.
        for start in [&b"\x1b[1;"[..], b"\x1bO", b"\xe2\x82"] {
            let mut editor = drawn();
            typed(&mut editor, b"ab");
            typed(&mut editor, start);
            let out = editor.timeout(80);
            assert_eq!(out.display, refused_with(NOT_TYPABLE), "{start:?}");
            assert_eq!(editor.line(), "");
        }
        // Malformed: nothing of it, or after it, reaches the text.
        for bad in [
            &b"\x1b[1\x01"[..],
            b"\x1b[999999999999999999999999999999999999",
            b"\x1b\x1b",
            b"\x1bO\x01",
            b"\xff",
            b"\xc3(",
            b"\xed\xa0\x80",
        ] {
            let mut editor = drawn();
            typed(&mut editor, b"revoke ana");
            let out = typed(&mut editor, &[bad, b"x\r"].concat());
            assert_eq!(out.display, refused_with(NOT_TYPABLE), "{bad:?}");
            assert_eq!(out.submitted, None, "{bad:?}");
            assert!(out.discard_input);
            assert_eq!(editor.line(), "");
        }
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
        let out = typed(&mut editor, "ask józef ¿Cuándo? Ωμέγα привет €".as_bytes());
        assert_eq!(out.display, "ask józef ¿Cuándo? Ωμέγα привет €");
        assert_eq!(editor.line_mode(), LineMode::InPlace);
        for text in [
            "明日は晴れ？",
            "😀",
            "👩\u{200d}💻",
            "e\u{301}",
            "❤\u{fe0f}",
            "👍🏽",
            "🇯🇵",
            "\u{a0}",
            "\u{3000}",
            "\u{e000}",
        ] {
            let mut editor = drawn();
            typed(&mut editor, b"ask sam ");
            let out = typed(&mut editor, text.as_bytes());
            assert_eq!(out.display, text, "{text:?}: append only, at the cursor");
            assert_eq!(editor.line_mode(), LineMode::AppendOnly, "{text:?}");
            let out = typed(&mut editor, b"\r");
            assert_eq!(out.display, "\r\n");
            assert_eq!(out.submitted, line(&format!("ask sam {text}")));
        }
        // Split across reads.
        let mut editor = drawn();
        let e = "日".as_bytes();
        assert_eq!(typed(&mut editor, &e[..2]).display, "");
        assert_eq!(typed(&mut editor, &e[2..]).display, "日");
    }

    #[test]
    fn append_only_any_other_change_starts_a_fresh_row() {
        let mut editor = drawn();
        typed(&mut editor, "ask sam 明日".as_bytes());
        // Typing: at the cursor, nothing else, whatever the width.
        assert_eq!(typed(&mut editor, "は".as_bytes()).display, "は");
        // Backspace: one character off, the whole line again on a fresh row.
        let out = typed(&mut editor, b"\x7f");
        assert_eq!(out.display, "\r\ninbox> ask sam 明日");
        assert!(!out.display.contains('\x1b'), "nothing erased");
        // A combining mark goes alone.
        typed(&mut editor, "e\u{301}".as_bytes());
        let out = typed(&mut editor, b"\x7f");
        assert_eq!(out.display, "\r\ninbox> ask sam 明日e");
        // A notice: under the line, then the whole line on a fresh row.
        assert_eq!(editor.lead(), "\r\n");
        editor.left();
        assert_eq!(editor.draw(80), "inbox> ask sam 明日e");
        // A resize: the whole line again on a fresh row.
        let out = editor.feed(b"", 40);
        assert_eq!(out.display, "\r\ninbox> ask sam 明日e");
        // An ignored key, a refusal: on fresh rows.
        let out = editor.feed(b"\x01", 40);
        assert_eq!(
            out.display,
            format!("\r\n{KEY_IGNORED}\r\ninbox> ask sam 明日e")
        );
        // Back to in place once the line is narrow again.
        let out = editor.feed(b"\x7f\x7f\x7f", 40);
        assert_eq!(
            out.display,
            "\r\ninbox> ask sam 明日\r\ninbox> ask sam 明\r\ninbox> ask sam "
        );
        assert_eq!(editor.line_mode(), LineMode::InPlace);
        let out = editor.feed(b"x\x7f", 40);
        assert_eq!(out.display, "x\r\x1b[Kinbox> ask sam ");
        // Ctrl-U clears it on a fresh row.
        editor.feed("日".as_bytes(), 40);
        let out = editor.feed(b"\x15", 40);
        assert_eq!(out.display, "\r\ninbox> ");
        assert_eq!(editor.line_mode(), LineMode::InPlace);
    }

    #[test]
    fn append_only_never_assumes_a_width_at_the_edge() {
        // 20 columns: the in-place edge is written for narrow text only.
        let mut editor = LineEditor::default();
        editor.draw(20);
        let out = editor.feed(b"abcdefghijkl", 20);
        assert_eq!(out.display, "abcdefghijkl");
        // A wide character at the last column: the terminal places it; nothing follows it.
        let out = editor.feed("日".as_bytes(), 20);
        assert_eq!(out.display, "日");
        let out = editor.feed("本語".as_bytes(), 20);
        assert_eq!(out.display, "本語");
        assert_eq!(editor.lead(), "\r\n");
        let out = editor.feed(b"\x7f\x7f\x7f", 20);
        assert_eq!(
            out.display,
            "\r\ninbox> abcdefghijkl日本\r\ninbox> abcdefghijkl日\r\ninbox> abcdefghijkl"
        );
        assert_eq!(editor.line_mode(), LineMode::InPlace);
    }

    #[test]
    fn an_overlong_line_is_refused_whole() {
        let mut editor = drawn();
        let out = typed(&mut editor, &vec![b'a'; MAX_COMMAND]);
        assert_eq!(out.submitted, None);
        assert_eq!(editor.line().len(), MAX_COMMAND);
        let out = typed(&mut editor, b"a\n");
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
        let out = editor.draw(80);
        assert_eq!(out, "inbox> ");
        let out = typed(&mut editor, b"");
        assert_eq!(out.display, "peers\r\n");
        assert_eq!(out.submitted, line("peers"));
        // Cleared (a question opened): nothing of it remains.
        let mut editor = drawn();
        typed(&mut editor, b"review\ny\n");
        editor.clear();
        editor.draw(80);
        assert_eq!(typed(&mut editor, b"").submitted, None);
        assert_eq!(editor.line(), "");
    }

    #[test]
    fn a_notice_replaces_an_empty_prompt_and_goes_under_a_typed_line() {
        let mut editor = drawn();
        assert_eq!(editor.lead(), "\r\x1b[K");
        editor.left();
        assert_eq!(editor.draw(80), "inbox> ");
        typed(&mut editor, b"ask sam When is the se");
        assert_eq!(editor.lead(), "\r\n");
        editor.left();
        assert_eq!(editor.draw(80), "inbox> ask sam When is the se");
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line("ask sam When is the se")
        );
    }

    #[test]
    fn wrapping_never_leaves_an_editable_tail_unseen() {
        // 20 columns: the prompt takes 7.
        let mut editor = LineEditor::default();
        editor.draw(20);
        let out = editor.feed(b"abcdefghijklm", 20);
        assert_eq!(
            out.display, "abcdefghijklm\r\n",
            "the edge moves the cursor down"
        );
        assert_eq!(editor.lead(), "", "already at the start of a row");
        let out = editor.feed(b"n", 20);
        assert_eq!(out.display, "n");
        assert_eq!(editor.lead(), "\r\n");
        // Backspace across the edge: the whole drawing is erased from its first row.
        let out = editor.feed(b"\x7f", 20);
        assert_eq!(out.display, "\x1b[1A\r\x1b[Jinbox> abcdefghijklm\r\n");
        let out = editor.feed(b"\x7f", 20);
        assert_eq!(out.display, "\x1b[1A\r\x1b[Jinbox> abcdefghijkl");
        // An empty prompt longer than the screen.
        let mut narrow = LineEditor::default();
        assert_eq!(narrow.draw(5), "inbox> ");
        assert_eq!(narrow.lead(), "\x1b[1A\r\x1b[J");
        // Resized: drawn again on a fresh row, never over a place not known.
        let out = editor.feed(b"\x7f", 40);
        assert_eq!(out.display, "\r\ninbox> abcdefghijk");
        let out = editor.feed(b"x", 40);
        assert_eq!(out.display, "x");
    }

    #[test]
    fn a_failed_write_clears_the_line_at_the_next_key() {
        for mode in ["revoke ana", "ask sam 明日"] {
            let mut editor = drawn();
            typed(&mut editor, mode.as_bytes());
            editor.set_uncertain();
            let out = typed(&mut editor, b"\r");
            assert_eq!(out.submitted, None, "{mode}");
            assert_eq!(out.display, refused_with(NOT_SHOWN));
            assert!(out.discard_input);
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
            ("ask sam ", "--project x When?"),
            ("ask sam When ", "--minutes 5"),
            ("ask sam --project ", "x When?"),
            ("ask sam --", "project x"),
            ("revoke ", "ana"),
            ("ask sam ", "tab\there"),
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
            editor.line(),
            "ask sam When is the seed order due? And held yes "
        );
        // Only a fresh Return sends it.
        assert_eq!(
            typed(&mut editor, b"\r").submitted,
            line("ask sam When is the seed order due? And held yes ")
        );
        // After typed words and options; a command-looking body is only words.
        for (first, pasted) in [
            ("ask sam --project farm ", "When?"),
            ("ask sam When ", "is it?"),
            ("ask sam Wh", "en is it?"),
            ("ask sam", "\nquit"),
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
        // A question in other scripts and emoji: taken, and the line is append only.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(&mut editor, &paste("明日は\n晴れ？👩\u{200d}💻"));
        assert_eq!(out.display, "明日は 晴れ？👩\u{200d}💻");
        assert_eq!(editor.line_mode(), LineMode::AppendOnly);
    }

    #[test]
    fn a_paste_split_across_reads_waits_for_its_end() {
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let whole = paste("When\nis it?");
        for chunk in whole.chunks(3) {
            let out = typed(&mut editor, chunk);
            assert!(!out.display.contains(PASTE_REFUSED));
        }
        assert_eq!(editor.line(), "ask sam When is it?");
        assert_eq!(editor.wants_timeout(), None);
    }

    #[test]
    fn a_truncated_or_oversized_paste_never_leaks() {
        // Truncated: its end never comes. After the wait, refused, and what follows is
        // dropped until the end mark or a pause.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let out = typed(&mut editor, &[PASTE_START, b"When is\n"].concat());
        assert_eq!(out.display, "");
        assert_eq!(editor.wants_timeout(), Some(PASTE_WAIT));
        let out = editor.timeout(80);
        assert_eq!(out.display, format!("\r\n{PASTE_REFUSED}\r\ninbox> "));
        assert!(out.discard_input);
        let out = typed(&mut editor, b"the rest\ny\n");
        assert_eq!(out, Output::default());
        let out = typed(&mut editor, &[b"more", PASTE_END, b"y\n"].concat());
        assert_eq!(out.submitted, None);
        assert!(out.discard_input);
        assert_eq!(editor.line(), "");
        assert_eq!(typed(&mut editor, b"held").display, "held");
        // Or a pause ends the drain.
        let mut editor = drawn();
        typed(&mut editor, PASTE_START);
        editor.timeout(80);
        typed(&mut editor, b"tail");
        assert_eq!(editor.timeout(80), Output::default());
        assert_eq!(typed(&mut editor, b"held").display, "held");

        // Oversized: bounded while it comes, refused whole at its end.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        typed(&mut editor, PASTE_START);
        for _ in 0..(3 * MAX_COMMAND / 4096) {
            typed(&mut editor, &[b'a'; 4096]);
        }
        let out = typed(&mut editor, &[PASTE_END, b"\r"].concat());
        assert!(out
            .display
            .ends_with(&format!("{PASTE_REFUSED}\r\ninbox> ")));
        assert_eq!(out.submitted, None);
        assert_eq!(editor.line(), "");
        // Just within the bound is taken.
        let mut editor = drawn();
        typed(&mut editor, b"ask sam ");
        let body = "a".repeat(MAX_COMMAND - "ask sam ".len());
        let out = typed(&mut editor, &paste(&body));
        assert!(!out.display.contains(PASTE_REFUSED));
        let out = typed(&mut editor, &paste("b"));
        assert!(out.display.contains(PASTE_REFUSED));
    }

    #[test]
    fn the_paste_rule_is_one_function() {
        assert!(paste_allowed("ask sam ", "When?"));
        assert!(paste_allowed("  ask  sam  ", "When?"));
        assert!(!paste_allowed("", "anything"));
        assert!(!paste_allowed("ask sam ", "--type x"));
        assert!(!paste_allowed("ask sam --type", " x"));
        assert!(!paste_allowed("held ", "x"));
        assert!(!paste_allowed("ask", " sam x"));
    }

    #[test]
    fn the_classes_are_as_documented() {
        for c in ['a', '~', 'é', 'Ω', 'ж', '€', '—'] {
            assert!(narrow(c) && !refused(c, None), "{c:?}");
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
    }
}
