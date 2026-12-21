//! The console's own line editor at `inbox> ` (the prompt after a `*` notice, v0.2.1).
//!
//! At the interactive command line only, the terminal is read as it is typed, without
//! the driver's echo, and the line is kept here: what is shown after `inbox> ` is exactly
//! this editor's line, and Return sends exactly that. Pure logic: bytes in, what to write
//! to the screen and what was submitted out. The terminal itself is in `cli`.
//!
//! The editor is small on purpose: printable characters it can show (each one column
//! wide), Backspace, Ctrl-U (clears the line), Ctrl-D on an empty line (ends the input),
//! and Return. Tab, the arrow keys and the other recognised key sequences do nothing.
//! Anything it cannot show faithfully (another control key, an unknown or malformed
//! sequence, invalid UTF-8, a character outside [`typable`], a line over
//! [`MAX_COMMAND`]) refuses the whole line: it is cleared, said, and a fresh prompt
//! follows, and whatever else had already arrived is dropped. A marked paste is refused
//! whole too, except as the words of a question ([`paste_allowed`]).

use std::time::Duration;

/// The prompt itself.
pub const PROMPT: &str = "inbox> ";
/// The longest command line, in bytes.
pub const MAX_COMMAND: usize = 16 * 1024;
/// design-ux's line for a refused paste.
pub const PASTE_REFUSED: &str = "Pasting is not accepted here. Type your command.";
/// A key or character the editor cannot show refused the line.
pub const NOT_TYPABLE: &str = "That key or character cannot be used here, so the line was cleared.";
/// The line grew past [`MAX_COMMAND`].
pub const TOO_LONG: &str = "That line is too long, so it was cleared.";
/// Something written to the screen did not arrive in full: the line is not sent.
pub const NOT_SHOWN: &str = "The line could not be shown in full, so it was not sent.";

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

/// The line at `inbox> ` and where it is drawn.
pub struct LineEditor {
    line: String,
    /// Input not handled yet: an incomplete sequence, or what followed a Return.
    input: Vec<u8>,
    mode: Mode,
    /// The width the line was drawn for.
    cols: usize,
    /// The prompt and line are on the screen, with the cursor after the line.
    drawn: bool,
    /// The terminal was resized since the line was drawn: where it is is not known.
    resized: bool,
    /// A write to the screen failed: what is shown is not known, so Return sends nothing.
    uncertain: bool,
}

impl Default for LineEditor {
    fn default() -> Self {
        Self {
            line: String::new(),
            input: Vec::new(),
            mode: Mode::Typing,
            cols: 80,
            drawn: false,
            resized: false,
            uncertain: false,
        }
    }
}

/// Whether `c` can be typed at `inbox>`: printable ASCII and the letters and signs of
/// the Latin, Greek and Cyrillic blocks, punctuation and currency signs, each shown one
/// column wide on every terminal. No control, invisible, combining, formatting or wide
/// character.
pub fn typable(c: char) -> bool {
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
    /// A key, this many bytes: it does nothing.
    Key(usize),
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
                        return if &input[..n] == PASTE_START {
                            Sequence::PasteStart(n)
                        } else {
                            Sequence::Key(n)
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
            Some(0x40..=0x7e) => Sequence::Key(3),
            Some(_) => Sequence::Invalid,
        },
        // Alt with a key.
        0x20..=0x7e => Sequence::Key(2),
        _ => Sequence::Invalid,
    }
}

/// The character at the start of `input`: `None` while incomplete, `Err` for invalid
/// UTF-8 (the bytes to drop).
fn character(input: &[u8]) -> Option<Result<(char, usize), usize>> {
    let len = match input[0] {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Some(Err(1)),
    };
    let available = input.len().min(len);
    if input[1..available]
        .iter()
        .any(|b| !(0x80..=0xbf).contains(b))
    {
        return Some(Err(available));
    }
    if input.len() < len {
        return None;
    }
    match std::str::from_utf8(&input[..len]) {
        Ok(s) => Some(Ok((s.chars().next().expect("one character"), len))),
        Err(_) => Some(Err(len)),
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

    /// Columns taken by the prompt and the line.
    fn width(&self) -> usize {
        PROMPT.len() + self.line.chars().count()
    }

    /// The cursor is at the start of a row below the prompt: the line filled the row
    /// before exactly, and the cursor was moved down (no terminal is left to wrap it).
    fn at_row_start(&self) -> bool {
        self.width().is_multiple_of(self.cols)
    }

    /// After writing up to the end of the line: the cursor moved to the next row when the
    /// line ends exactly at the edge, so that where it is never depends on the terminal.
    fn edge(&self) -> &'static str {
        if self.at_row_start() {
            "\r\n"
        } else {
            ""
        }
    }

    /// Draws the prompt and the line from the start of a fresh line on the screen.
    pub fn draw(&mut self, cols: usize) -> String {
        self.cols = cols.max(1);
        self.drawn = true;
        self.resized = false;
        format!("{PROMPT}{}{}", self.line, self.edge())
    }

    /// Erases the prompt and the line as drawn, leaving the cursor where they started; if
    /// where they are is not known (resized), starts a fresh line below instead.
    fn erase(&self) -> String {
        if !self.drawn {
            return String::new();
        }
        if self.resized {
            return self.below().to_owned();
        }
        let rows = self.width() / self.cols;
        if rows == 0 {
            "\r\x1b[K".to_owned()
        } else {
            format!("\x1b[{rows}A\r\x1b[J")
        }
    }

    /// Changes the line with `edit`, then erases what was drawn and draws it again.
    fn redraw_after(&mut self, edit: impl FnOnce(&mut String)) -> String {
        let erase = self.erase();
        edit(&mut self.line);
        let cols = self.cols;
        erase + self.draw(cols).as_str()
    }

    /// From the end of the line to the start of the row below it.
    fn below(&self) -> &'static str {
        if !self.drawn || (!self.resized && self.at_row_start()) {
            ""
        } else {
            "\r\n"
        }
    }

    /// What is written before the first line put on the screen below the prompt (a
    /// notice): with nothing typed, the empty prompt is replaced; otherwise the line stays
    /// and the notice starts on the row below it. The caller then draws the prompt again.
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

    /// What was shown may not be what the line holds.
    pub fn set_uncertain(&mut self) {
        self.uncertain = true;
    }

    /// Forgets the line and any input not handled yet: nothing of it may reach another
    /// prompt.
    pub fn clear(&mut self) {
        self.line.clear();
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
        self.line.clear();
        self.input.clear();
        self.uncertain = false;
        let cols = self.cols;
        out.display.push_str(&self.draw(cols));
        out.discard_input = true;
    }

    fn resize(&mut self, cols: usize) {
        let cols = cols.max(1);
        if cols != self.cols {
            self.cols = cols;
            self.resized = true;
        }
    }

    /// The input stopped in the middle of something.
    pub fn timeout(&mut self, cols: usize) -> Output {
        self.resize(cols);
        let mut out = Output::default();
        match std::mem::replace(&mut self.mode, Mode::Typing) {
            Mode::Typing => {
                if self.input == [0x1b] {
                    // The Escape key alone: nothing.
                    self.input.clear();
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
        self.resize(cols);
        self.input.extend_from_slice(bytes);
        let mut out = Output::default();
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
                if self.uncertain {
                    self.refuse(NOT_SHOWN, out);
                    return true;
                }
                out.display.push_str(self.below());
                self.drawn = false;
                out.submitted = Some(Submitted::Line(std::mem::take(&mut self.line)));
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
                    let redraw = self.redraw_after(|line| {
                        line.pop();
                    });
                    out.display.push_str(&redraw);
                }
            }
            0x15 => {
                take(self, 1);
                if !self.line.is_empty() {
                    let redraw = self.redraw_after(String::clear);
                    out.display.push_str(&redraw);
                }
            }
            b'\t' => take(self, 1),
            0x1b => match sequence(&self.input) {
                Sequence::Incomplete => return false,
                Sequence::Key(n) => take(self, n),
                Sequence::PasteStart(n) => {
                    take(self, n);
                    self.mode = Mode::Paste {
                        got: Vec::new(),
                        overflow: false,
                    };
                }
                Sequence::Invalid => self.refuse(NOT_TYPABLE, out),
            },
            0x00..=0x1f => self.refuse(NOT_TYPABLE, out),
            _ => match character(&self.input) {
                None => return false,
                Some(Err(_)) => self.refuse(NOT_TYPABLE, out),
                Some(Ok((c, n))) => {
                    take(self, n);
                    if !typable(c) {
                        self.refuse(NOT_TYPABLE, out);
                    } else if self.line.len() + n > MAX_COMMAND {
                        self.refuse(TOO_LONG, out);
                    } else {
                        if self.resized {
                            // Where the line is is not known: drawn again below.
                            let redraw = self.redraw_after(|line| line.push(c));
                            out.display.push_str(&redraw);
                        } else {
                            self.line.push(c);
                            out.display.push(c);
                            out.display.push_str(self.edge());
                        }
                    }
                }
            },
        }
        true
    }

    /// A marked paste ended: taken as typed text only where [`paste_allowed`] says, whole
    /// and validated first; otherwise refused whole. Either way, the input that came with
    /// it is dropped, so that a Return queued with the paste never sends it.
    fn pasted(&mut self, got: &[u8], overflow: bool, out: &mut Output) {
        self.input.clear();
        out.discard_input = true;
        let text = (!overflow)
            .then(|| std::str::from_utf8(got).ok())
            .flatten()
            .map(|text| text.replace("\r\n", " ").replace(['\r', '\n'], " "))
            .filter(|text| text.chars().all(typable))
            .filter(|text| self.line.len() + text.len() <= MAX_COMMAND)
            .filter(|text| paste_allowed(&self.line, text));
        let Some(text) = text else {
            self.refuse(PASTE_REFUSED, out);
            return;
        };
        if self.resized {
            let redraw = self.redraw_after(|line| line.push_str(&text));
            out.display.push_str(&redraw);
        } else {
            self.line.push_str(&text);
            out.display.push_str(&text);
            out.display.push_str(self.edge());
        }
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
    fn arrows_tab_and_alt_keys_do_nothing_visibly() {
        let mut editor = drawn();
        let out = typed(&mut editor, b"he\x1b[A\x1b[D\tl\x1bOP\x1bxl\x1b[3~o");
        assert_eq!(out.display, "hello");
        assert_eq!(editor.line(), "hello");
        assert!(!out.display.contains('\x1b'));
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
    fn the_escape_key_alone_does_nothing_after_its_wait() {
        let mut editor = drawn();
        typed(&mut editor, b"ab\x1b");
        assert_eq!(editor.timeout(80), Output::default());
        assert_eq!(typed(&mut editor, b"c").display, "c");
        assert_eq!(editor.line(), "abc");
    }

    #[test]
    fn unknown_controls_and_sequences_refuse_the_whole_line() {
        for bad in [
            &b"\x01"[..],
            b"\x1b[1\x01",
            b"\x1b[999999999999999999999999999999999999",
            b"\x1b\x1b",
            b"\x1bO\x01",
        ] {
            let mut editor = drawn();
            typed(&mut editor, b"revoke ana");
            let mut input = bad.to_vec();
            input.extend_from_slice(b"\r");
            let out = typed(&mut editor, &input);
            assert_eq!(
                out.display,
                format!("\r\n{NOT_TYPABLE}\r\ninbox> "),
                "{bad:?}"
            );
            assert_eq!(out.submitted, None, "{bad:?}: nothing after it is run");
            assert!(out.discard_input);
            assert_eq!(editor.line(), "");
        }
    }

    #[test]
    fn non_ascii_is_echoed_faithfully_or_refused_visibly() {
        let mut editor = drawn();
        let out = typed(&mut editor, "ask józef ¿Cuándo? Ωμέγα привет €".as_bytes());
        assert_eq!(out.display, "ask józef ¿Cuándo? Ωμέγα привет €");
        assert_eq!(
            typed(&mut editor, b"\n").submitted,
            line("ask józef ¿Cuándo? Ωμέγα привет €")
        );
        // Split across reads.
        let mut editor = drawn();
        let e = "é".as_bytes();
        assert_eq!(typed(&mut editor, &e[..1]).display, "");
        assert_eq!(typed(&mut editor, &e[1..]).display, "é");
        // Invisible, combining, wide, bidi, invalid and incomplete input.
        for bad in [
            "a\u{200b}b".as_bytes(),
            "e\u{301}".as_bytes(),
            "\u{4e2d}".as_bytes(),
            "\u{202e}x".as_bytes(),
            "\u{a0}".as_bytes(),
            b"\xff",
            b"\xc3(",
            b"\xed\xa0\x80",
        ] {
            let mut editor = drawn();
            let out = typed(&mut editor, bad);
            assert!(
                out.display.ends_with(&format!("{NOT_TYPABLE}\r\ninbox> ")),
                "{bad:?}"
            );
            assert_eq!(editor.line(), "", "{bad:?}");
        }
        let mut editor = drawn();
        typed(&mut editor, b"x\xe2\x82");
        let out = editor.timeout(80);
        assert_eq!(out.display, format!("\r\n{NOT_TYPABLE}\r\ninbox> "));
    }

    #[test]
    fn an_overlong_line_is_refused_whole() {
        let mut editor = drawn();
        let out = typed(&mut editor, &vec![b'a'; MAX_COMMAND]);
        assert_eq!(out.submitted, None);
        assert_eq!(editor.line().len(), MAX_COMMAND);
        let out = typed(&mut editor, b"a\n");
        assert!(out.display.ends_with(&format!("{TOO_LONG}\r\ninbox> ")));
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
        typed(&mut editor, b"x");
        let mut editor2 = drawn();
        typed(&mut editor2, b"review\ny\n");
        editor2.clear();
        editor2.draw(80);
        assert_eq!(typed(&mut editor2, b"").submitted, None);
        assert_eq!(editor2.line(), "");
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
    fn a_failed_write_means_return_sends_nothing() {
        let mut editor = drawn();
        typed(&mut editor, b"revoke ana");
        editor.set_uncertain();
        let out = typed(&mut editor, b"\r");
        assert_eq!(out.submitted, None);
        assert_eq!(out.display, format!("\r\n{NOT_SHOWN}\r\ninbox> "));
        assert!(out.discard_input);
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
}
