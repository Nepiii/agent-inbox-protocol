//! `run`'s line editor at `inbox> ` (v0.2.1), with the built program on a pseudo-terminal
//! that shows typing, as a person's terminal does (tests/support/pty_editor.py), against a
//! real relay: what a notice does to the screen mid-line and at the edge of the window,
//! edited and non-ASCII input, marked pastes, type-ahead around a question, and the
//! terminal's mode after the session. The screen is checked as a terminal would show it
//! (a small emulator below), and what the program wrote is checked byte for byte where
//! that matters. Synthetic data only. Input written to the terminal shows that it arrived
//! there, not that a person typed it.

mod common;

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::process::{repo, DevRelay, Running};

#[path = "support/owners.rs"]
#[allow(dead_code)]
mod owners;
use owners::*;

const WAITING: &str = "* A reply is waiting for you. Type:  review";
const PASTE_REFUSED: &str = "Pasting is not accepted here. Type your command.";
const NOT_TYPABLE: &str = "That key or character cannot be used here. Your line was cleared and nothing was sent. Type it again.";
const KEYS_HINT: &str =
    "Arrow keys are not used here. Backspace corrects; Ctrl-U or Escape clears the line.";
const CJK_FACT: &str = "請求書は月末に届きます 🧾";
const CJK_QUESTION: &str = "請求書\u{3000}はいつ届きますか？😀";
/// It, as the review screen writes it (an ideographic space as its escape).
const CJK_QUESTION_SHOWN: &str = "請求書\\u{3000}はいつ届きますか？😀";
const LEGACY_CHARACTERS: &str = "This line has characters this window may not show exactly, so it was not sent.\n  Type it again here, then press Return:";
const TOO_WIDE: &str = "This line has reached the longest this window can show whole. Press Return to send it, or Backspace to shorten it.";
const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// A terminal screen, as much of one as the program's output needs: printable text with
/// wrapping at the right edge (the cursor waits there until the next character), carriage
/// return, line feed, backspace, and the sequences for erasing (`K`, `J`) and moving up
/// (`A`). Other sequences change nothing on it. No scrolling limit: every row is kept.
struct Screen {
    cols: usize,
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
    /// The cursor is past the last column: the next character starts a new row.
    wrap: bool,
}

impl Screen {
    fn new(cols: usize) -> Self {
        Self {
            cols,
            rows: vec![Vec::new()],
            row: 0,
            col: 0,
            wrap: false,
        }
    }

    fn at(&mut self, row: usize) -> &mut Vec<char> {
        while self.rows.len() <= row {
            self.rows.push(Vec::new());
        }
        &mut self.rows[row]
    }

    fn feed(&mut self, text: &str) {
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    self.col = 0;
                    self.wrap = false;
                }
                '\n' => {
                    self.row += 1;
                    self.wrap = false;
                    self.at(self.row);
                }
                '\x08' => {
                    self.col = self.col.saturating_sub(1);
                    self.wrap = false;
                }
                '\x1b' => {
                    if chars.peek() != Some(&'[') {
                        chars.next();
                        continue;
                    }
                    chars.next();
                    let mut params = String::new();
                    let mut last = '\0';
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            last = c;
                            break;
                        }
                        params.push(c);
                    }
                    let n: usize = params.parse().unwrap_or(1).max(1);
                    let (row, col) = (self.row, self.col);
                    match last {
                        'K' => self.at(row).truncate(col),
                        'J' => {
                            self.at(row).truncate(col);
                            self.rows.truncate(row + 1);
                        }
                        'A' => self.row = self.row.saturating_sub(n),
                        _ => {}
                    }
                    self.wrap = false;
                }
                c if c < ' ' => {}
                c => {
                    let width = width(c);
                    if width == 0 {
                        continue;
                    }
                    if self.wrap || self.col + width > self.cols {
                        // A wide character never starts in the last column: it wraps early.
                        self.row += 1;
                        self.col = 0;
                        self.wrap = false;
                    }
                    let (row, col) = (self.row, self.col);
                    let line = self.at(row);
                    while line.len() < col + width {
                        line.push(' ');
                    }
                    line[col] = c;
                    if width == 2 {
                        line[col + 1] = '\0';
                    }
                    if self.col + width == self.cols {
                        self.col = self.cols - 1;
                        self.wrap = true;
                    } else {
                        self.col += width;
                    }
                }
            }
        }
    }

    fn lines(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|r| {
                r.iter()
                    .filter(|c| **c != '\0')
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// The last rows, up to the cursor's.
    fn last(&self, n: usize) -> Vec<String> {
        let lines = self.lines();
        let end = (self.row + 1).min(lines.len());
        lines[end.saturating_sub(n)..end].to_vec()
    }
}

/// The columns a terminal gives `c`, for the characters these tests type: wide for CJK
/// and emoji, none for combining marks, joiners and variation selectors. An assumption
/// of the emulator only (what a real terminal draws is proved natively); the program
/// itself assumes no width for these.
fn width(c: char) -> usize {
    match c {
        '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' => 0,
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{1f300}'..='\u{1f64f}'
        | '\u{1f900}'..='\u{1f9ff}' => 2,
        _ => 1,
    }
}

/// The program on pty_editor.py: what it wrote, and the helper's own lines.
struct OnTerminal {
    child: Child,
    stdin: ChildStdin,
    raw: Arc<Mutex<Vec<u8>>>,
    meta: Arc<Mutex<Vec<String>>>,
    cols: usize,
}

impl OnTerminal {
    fn start(command: &Command, cols: usize) -> Self {
        let mut helper = Command::new("python3");
        helper
            .arg("-I")
            .arg(repo().join("tests/support/pty_editor.py"))
            .arg(cols.to_string())
            .arg(command.get_program())
            .args(command.get_args())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                helper.env(key, value);
            }
        }
        let mut child = helper
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let (raw, meta) = (
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
        );
        let (r, m) = (raw.clone(), meta.clone());
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match line.strip_prefix("R ") {
                    Some(hex) => r.lock().unwrap().extend(unhex(hex)),
                    None => m.lock().unwrap().push(line),
                }
            }
        });
        Self {
            child,
            stdin,
            raw,
            meta,
            cols,
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        writeln!(self.stdin, "W {}", hex(bytes)).unwrap();
        self.stdin.flush().unwrap();
    }

    fn typed(&mut self, text: &str) {
        self.write(text.as_bytes());
    }

    fn resize(&mut self, cols: usize) {
        writeln!(self.stdin, "C {cols}").unwrap();
        self.stdin.flush().unwrap();
        self.cols = cols;
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned()
    }

    fn screen(&self) -> Screen {
        let mut screen = Screen::new(self.cols);
        screen.feed(&self.output());
        screen
    }

    /// Waits until `ready` holds for the screen and what was written since `from`.
    fn wait(&self, what: &str, ready: impl Fn(&Screen, &str) -> bool) {
        let start = Instant::now();
        loop {
            let (screen, out) = (self.screen(), self.output());
            if ready(&screen, &out) {
                return;
            }
            assert!(
                start.elapsed() < common::process::WAIT,
                "{what}: not on the screen after {:?}:\n{}\n--- written:\n{out:?}",
                start.elapsed(),
                screen.lines().join("\n")
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits until the last rows of the screen, up to the cursor, are `rows`.
    /// A line longer than the window is expected on as many rows as it takes (plain
    /// text, one column a character).
    fn wait_rows(&self, rows: &[&str]) {
        let cols = self.cols;
        let rows: Vec<String> = rows
            .iter()
            .flat_map(|row| {
                let chars: Vec<char> = row.chars().collect();
                if chars.is_empty() {
                    return vec![String::new()];
                }
                chars
                    .chunks(cols)
                    .map(|c| c.iter().collect::<String>().trim_end().to_owned())
                    .collect()
            })
            .collect();
        self.wait(&format!("{rows:?}"), |screen, _| {
            screen.last(rows.len()) == rows
        });
    }

    /// Waits until the program wrote `text` `n` times in all.
    fn wait_count(&self, text: &str, n: usize) {
        self.wait(&format!("{text:?} x{n}"), |_, out| {
            out.matches(text).count() >= n
        });
    }

    fn count(&self, text: &str) -> usize {
        self.output().matches(text).count()
    }

    /// Waits for the program to end; returns the helper's lines (its mode and status).
    fn ended(mut self) -> Vec<String> {
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < common::process::WAIT, "it did not end");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(200));
        let meta = self.meta.lock().unwrap().clone();
        meta
    }
}

/// A test that fails stops the helper: its terminal closes, and the program with it.
impl Drop for OnTerminal {
    /// The helper is asked to end (it kills and reaps the program it started), then, if
    /// it has not, killed; it is reaped here. Only these exact processes are signalled.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            // SAFETY: a signal to the exact child this test started and has not reaped.
            unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
            let end = Instant::now() + Duration::from_secs(5);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A program on the pty bridge that is stopped when the test ends, passed or failed:
/// [`Running`] alone stops it only on a failure.
struct Stopped(Running);

impl std::ops::Deref for Stopped {
    type Target = Running;
    fn deref(&self) -> &Running {
        &self.0
    }
}

impl std::ops::DerefMut for Stopped {
    fn deref_mut(&mut self) -> &mut Running {
        &mut self.0
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        common::process::stop(&mut self.0.child, Duration::from_secs(5));
    }
}

/// The processes whose command line names `folder`: none may outlive the test.
fn processes_in(folder: &Path) -> Vec<String> {
    let folder = folder.to_string_lossy().into_owned();
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.bytes().all(|b| b.is_ascii_digit()) || name == std::process::id().to_string() {
            continue;
        }
        if let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) {
            let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
            if cmdline.contains(&folder) {
                found.push(format!("{name}: {cmdline}"));
            }
        }
    }
    found
}

/// What was written, without carriage returns (the terminal adds one before every line
/// feed).
fn plain(out: &str) -> String {
    out.replace('\r', "")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn paste(text: &str) -> String {
    format!("{PASTE_START}{text}{PASTE_END}")
}

/// Alice asks bob a question his rules hold for his review: bob gets a notice.
fn ask_bob(a: &mut Running, at: usize, question: &str) -> usize {
    a.type_terminal("ask pairing-0001 --type billing.question --project example-garden-app");
    a.wait_for(at, "T| Your question (one line):");
    a.type_terminal(question);
    a.wait_for(at, "T| Asked pairing-0001.").1
}

/// Quiet for a moment: what was typed had its time to act.
fn settle() {
    std::thread::sleep(Duration::from_millis(1500));
}

/// The screens of design-ux and the boundary of review-security, at a real terminal.
/// Every process the test started ends with it: none naming its folder remains.
#[test]
fn the_prompt_comes_back_after_a_notice_with_exactly_what_was_typed() {
    let root = common::scratch("cli-editor");
    editor_session(&root);
    let end = Instant::now() + Duration::from_secs(10);
    while !processes_in(&root).is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(processes_in(&root), Vec::<String>::new());
}

fn editor_session(root: &Path) {
    let root = root.to_path_buf();
    let relay = DevRelay::start(&format!("t-{}-editor", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    bob_records(&bob.dir, "pairing-0001");
    // A fact in Japanese with an emoji, for the review of a reply in those scripts.
    let facts_path = bob.dir.join("facts.json");
    let mut facts: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&facts_path).unwrap()).unwrap();
    facts.as_array_mut().unwrap().push(serde_json::json!({
        "id": "fact-cjk", "project": "example-garden-app", "answers": ["billing.question"],
        "statement": CJK_FACT,
        "provenance": { "source": "note:example-009", "recordedAt": "2026-11-02T12:00:00Z" },
        "synonyms": ["請求書"], "reviewed": true
    }));
    std::fs::write(&facts_path, serde_json::to_vec(&facts).unwrap()).unwrap();

    let mut b = OnTerminal::start(&bob.command(&["run"]), 80);
    b.wait_rows(&["Your contacts: pairing-0001 (no name yet).", "inbox>"]);
    assert!(
        b.output().contains("\x1b[?2004hinbox> "),
        "pastes are marked at the prompt"
    );
    let mut a = Stopped(Running::start_separate(alice.command(&["run"])));
    let mut at = a.wait_for(0, "T| agent-inbox is running.").1;
    at = until_active(&mut a, at, true);

    // Edited input: Backspace and Ctrl-U redraw; what is shown is what is sent.
    b.typed("helx\x7fp");
    b.wait_rows(&["inbox> help"]);
    b.typed("\x15ñandú €");
    b.wait_rows(&["inbox> ñandú €"]);
    b.typed("\r");
    b.wait_rows(&["inbox> ñandú €", "Not a command. Type: help", "inbox>"]);
    // Arrow keys and Tab do nothing, visibly.
    // The first arrow says, once, what works here; the line is unchanged. Then silent.
    b.typed("he\x1b[A");
    b.wait_rows(&["inbox> he", KEYS_HINT, "inbox> he"]);
    b.typed("\x1b[D\tld\x1b[H");
    b.wait_rows(&[KEYS_HINT, "inbox> held"]);
    assert_eq!(b.count(KEYS_HINT), 1);
    b.typed("\x15");
    // A character that cannot be shown faithfully refuses the line, visibly.
    b.typed("peers\u{200b}\r");
    b.wait_rows(&["inbox> peers", NOT_TYPABLE, "inbox>"]);
    assert!(!b.output().contains("\u{200b}"));

    // A notice with nothing typed replaces the empty prompt.
    at = ask_bob(&mut a, at, "What is the invoice amount for the seed order?");
    b.wait_rows(&[NOT_TYPABLE, WAITING, "inbox>"]);

    // A notice mid-line: the typed line stays, the notice goes under it, and the prompt
    // comes back with exactly what was typed, the cursor after it.
    b.typed("ask pairing-0001 When is the se");
    b.wait_rows(&["inbox> ask pairing-0001 When is the se"]);
    at = ask_bob(&mut a, at, "What colour is the synthetic barn?");
    b.wait_rows(&[
        "inbox> ask pairing-0001 When is the se",
        WAITING,
        "inbox> ask pairing-0001 When is the se",
    ]);
    let screen = b.screen();
    assert_eq!(screen.col, "inbox> ask pairing-0001 When is the se".len());
    b.typed("\x15");
    b.wait_rows(&[WAITING, "inbox>"]);

    // At the edge of a narrower window: the line fills its row exactly, the notice
    // starts on the next row, with no blank row, and the line is shown again in full.
    b.resize(50);
    let full = "ask pairing-0001 abcdefghijklmnopqrstuvwxyz";
    assert_eq!("inbox> ".len() + full.len(), 50);
    // Typed after a resize: append only (where the line starts is not proved), so the
    // cursor stays where the terminal leaves it at the edge.
    b.typed(full);
    b.wait_rows(&[&format!("inbox> {full}")]);
    at = ask_bob(&mut a, at, "Is the synthetic gate green?");
    b.wait_rows(&[
        &format!("inbox> {full}"),
        WAITING,
        &format!("inbox> {full}"),
        "",
    ]);
    // One more character wraps; Backspace takes it back across the edge.
    b.typed("Q");
    b.wait_rows(&[&format!("inbox> {full}"), "Q"]);
    b.typed("\x7f");
    b.wait_rows(&[&format!("inbox> {full}"), ""]);
    b.typed("\x15");
    b.wait_rows(&["inbox>"]);
    b.resize(80);

    // Marked pastes: refused whole at the empty prompt and in the command, its lines
    // never run, and the empty prompt follows design-ux's line.
    let listed = b.count("1. request");
    b.typed(&paste("held\ny\nquit\n"));
    b.wait_rows(&[PASTE_REFUSED, "inbox>"]);
    b.typed(&format!(
        "ask pairing-0001 {}",
        paste("--project x When?\n")
    ));
    b.wait_count(PASTE_REFUSED, 2);
    b.wait_rows(&[PASTE_REFUSED, "inbox>"]);
    // A multiline question after `ask <contact> `: shown as words on the line, and not
    // sent by the Return that came with it.
    b.typed(&format!(
        "ask pairing-0001 {}\r",
        paste("Is the barn\r\nred?\nyes\nquit\n")
    ));
    b.wait_rows(&["inbox> ask pairing-0001 Is the barn red? yes quit"]);
    settle();
    assert_eq!(b.count("Asked pairing-0001"), 0, "{}", b.output());
    b.typed("\x15");
    // A paste whose end never comes is refused once it pauses; what follows it is not
    // typed into a later prompt.
    b.typed(&format!("{PASTE_START}held\ny\n"));
    b.wait_count(PASTE_REFUSED, 3);
    b.typed(&format!("y\n{PASTE_END}"));
    // The end of that paste discards what waits behind it: the next keys come after.
    settle();
    // An oversized one is refused whole.
    b.typed(&format!("ask pairing-0001 {}", paste(&"a".repeat(20_000))));
    b.wait_count(PASTE_REFUSED, 4);
    b.wait_rows(&[PASTE_REFUSED, "inbox>"]);
    settle();
    assert_eq!(b.count("1. request"), listed, "{}", b.output());
    b.typed("held\r");
    b.wait_count("3. request", 1);

    // Type-ahead around a command that opens a question: the yes typed (or pasted) with
    // it is not the answer.
    b.typed(&format!("review\ry\r{}", paste("y\n")));
    b.wait_count("[y = send / n = refuse it / Return = keep it waiting]", 1);
    settle();
    assert_eq!(b.count("Sent to"), 0, "{}", b.output());
    b.typed("\r");
    b.wait_count("Nothing was decided: it is still waiting.", 1);
    b.wait_rows(&["inbox>"]);
    b.typed("quit\ry\r");
    b.wait_count("or quit anyway? [y = quit / Return = stay]", 1);
    settle();
    assert!(
        b.child.try_wait().unwrap().is_none(),
        "it quit on type-ahead"
    );
    // The question reads lines in the terminal's own mode: echoed by the terminal.
    b.typed("\r");
    b.wait_rows(&["inbox>"]);

    // A notice while a question is asked waits, and comes before the next prompt.
    b.typed("review\r");
    b.wait_count("[y = send / n = refuse it / Return = keep it waiting]", 2);
    let notices = b.count(WAITING);
    at = ask_bob(&mut a, at, "Is the synthetic shed blue?");
    settle();
    assert_eq!(b.count(WAITING), notices, "a notice landed in the question");
    b.typed("\r");
    b.wait_rows(&[
        "Nothing was decided: it is still waiting. Type review to see it again.",
        WAITING,
        "inbox>",
    ]);

    // The fresh Return after a pasted question sends it.
    b.typed(&format!("ask pairing-0001 {}", paste("Is the barn red?")));
    b.wait_rows(&["inbox> ask pairing-0001 Is the barn red?"]);
    b.typed("\r");
    b.wait_count("Asked pairing-0001", 1);

    // Text outside the narrow set: append only. A wide character never fits the last
    // column; the terminal places it, and every other change starts a fresh row with the
    // whole line, so nothing on the screen is erased or overwritten from here on.
    b.resize(30);
    let mark = b.output().len();
    b.typed("ask pairing-0001 aaaaa");
    b.wait_rows(&["inbox> ask pairing-0001 aaaaa"]);
    b.typed("日本");
    b.wait_rows(&["inbox> ask pairing-0001 aaaaa", "日本"]);
    b.typed("\x7f");
    b.wait("a fresh row after Backspace", |_, out| {
        plain(out).ends_with("本\ninbox> ask pairing-0001 aaaaa日")
    });
    b.wait_rows(&["inbox> ask pairing-0001 aaaaa", "日"]);
    at = ask_bob(&mut a, at, "Is the synthetic pond deep?");
    b.wait("the notice under the line, then the line", |_, out| {
        plain(out).ends_with(&format!("日\n{WAITING}\ninbox> ask pairing-0001 aaaaa日"))
    });
    // A resize: the line again on a fresh row; a Return typed with it does not send it.
    b.typed("😀");
    b.wait("the emoji appended", |_, out| plain(out).ends_with("日😀"));
    b.resize(80);
    b.typed("?\r");
    b.wait("a fresh row after the resize", |_, out| {
        plain(out).ends_with("😀\ninbox> ask pairing-0001 aaaaa日😀")
    });
    settle();
    assert!(
        plain(&b.output()).ends_with("inbox> ask pairing-0001 aaaaa日😀"),
        "nothing sent, nothing added"
    );
    let since = b.output()[mark..].to_owned();
    assert!(!since.contains('\x1b'), "erased or moved: {since:?}");
    // Back in place once the line is narrow again.
    b.typed("\x15");
    b.wait("cleared on a fresh row", |_, out| {
        plain(out).ends_with("😀\ninbox> ")
    });
    b.typed("helx\x7f");
    b.wait("edited in place", |_, out| {
        out.ends_with("helx\r\x1b[Kinbox> hel")
    });
    b.typed("\x15");

    // A character the editor has no profile for (a combining mark): the line is not
    // sent; the terminal's own line mode takes it, typed again, then the editor is back.
    b.typed("held e\u{301}\r");
    b.wait("the reason, on two rows", |_, out| {
        plain(out).matches(LEGACY_CHARACTERS).count() == 1
    });
    b.wait("the terminal's own line mode", |_, out| {
        plain(out).ends_with(&format!("{LEGACY_CHARACTERS}\n\x1b[?2004linbox> "))
            || plain(out).ends_with(&format!("\x1b[?2004l{LEGACY_CHARACTERS}\ninbox> "))
    });
    let from = b.output().len();
    let asked = b.count("Asked pairing-0001");
    b.typed("ask pairing-0001 Is the synthetic well dry?\r");
    b.wait_count("Asked pairing-0001", asked + 1);
    b.wait("the editor again", |_, out| {
        out.ends_with("\x1b[?2004hinbox> ")
    });
    let since = b.output()[from..].to_owned();
    assert_eq!(
        since.matches("Is the synthetic well dry?").count(),
        1,
        "the line typed again is shown once: {since:?}"
    );
    // After that line, a notice gets the editor's screen again.
    b.typed("ask pairing-0001 When is the we");
    b.wait_rows(&["inbox> ask pairing-0001 When is the we"]);
    let notices = b.count(WAITING);
    at = ask_bob(&mut a, at, "Is the synthetic fence high?");
    b.wait_count(WAITING, notices + 1);
    b.wait_rows(&[
        "inbox> ask pairing-0001 When is the we",
        WAITING,
        "inbox> ask pairing-0001 When is the we",
    ]);
    b.typed("\x15");

    // At the window's bound, said once, however many keys follow.
    b.typed(&format!("ask pairing-0001 {}", "a".repeat(4000)));
    b.wait_count(TOO_WIDE, 1);
    settle();
    assert_eq!(b.count(TOO_WIDE), 1);
    b.typed("\x15");

    // A question in other scripts, an ideographic space among them: the editor sends the
    // line exactly as shown (U+3000 included). `ask` then joins the words of a question
    // given on its own line with single spaces, as it always has: U+3000 is whitespace
    // to it, so the question goes out with U+0020 there (reported separately; not the
    // editor's doing).
    let question = "明日\u{3000}晴れ？😀";
    b.typed(&format!("ask pairing-0001 {question}\r"));
    b.wait("the line as typed", |_, out| {
        plain(out).contains(&format!("inbox> ask pairing-0001 {question}\n"))
    });
    b.wait_count("Asked pairing-0001", 2);
    b.wait_count("your question \"明日 晴れ？😀\"", 1);

    // The Escape key alone clears the line; help says how a line is corrected.
    b.typed("revoke pairing-0001\x1b");
    b.wait_rows(&[
        "inbox> revoke pairing-0001",
        "Escape clears the line. Nothing was sent.",
        "inbox>",
    ]);
    b.typed("help\r");
    b.wait_rows(&[
        "At inbox>: Backspace corrects, Ctrl-U or Escape clears the line, Return sends.",
        "inbox>",
    ]);
    let lines = b.screen().lines();
    let row = lines
        .iter()
        .rposition(|l| l == "inbox> revoke pairing-0001")
        .unwrap();
    assert_eq!(
        lines[row + 1..row + 4],
        [
            "Escape clears the line. Nothing was sent.",
            "inbox> help",
            "Commands:"
        ],
        "nothing ran in between"
    );

    // A question in Japanese with an emoji, at the answering inbox: its review shows the
    // question and the reply's statement whole. The held replies before it are refused
    // first, so that review shows it.
    let notices = b.count(WAITING);
    ask_bob(&mut a, at, CJK_QUESTION);
    b.wait_count(WAITING, notices + 1);
    let quoted = format!("| \"{CJK_QUESTION_SHOWN}\"");
    for round in 1..=10 {
        b.typed("review\r");
        b.wait_count(
            "[y = send / n = refuse it / Return = keep it waiting]",
            2 + round,
        );
        let lines = b.screen().lines();
        let last = lines.iter().rposition(|l| l.starts_with("From ")).unwrap();
        if lines[last..].iter().any(|l| l.contains(&quoted)) {
            assert!(
                lines[last..].iter().any(|l| l.trim() == CJK_FACT),
                "{}",
                lines[last..].join("\n")
            );
            break;
        }
        assert!(round < 10, "the question never came up for review");
        let refused = b.count("Refused.");
        b.typed("n\r");
        b.wait_count("Refused.", refused + 1);
        b.wait_rows(&["inbox>"]);
    }
    b.typed("\r");
    b.wait_rows(&["inbox>"]);

    // Ctrl-C mid-line stops the session; the terminal is as it was.
    b.typed("hel\x03");
    let meta = b.ended();
    assert!(
        meta.contains(&"MODE icanon=1 echo=1".to_owned()),
        "{meta:?}"
    );

    // Ctrl-D on an empty line ends it too, with the terminal put back.
    let b = OnTerminal::start(&bob.command(&["run"]), 80);
    b.wait_rows(&["Your contacts: pairing-0001 (no name yet).", "inbox>"]);
    let mut b = b;
    b.typed("\x04");
    let raw = b.raw.clone();
    let meta = b.ended();
    let out = String::from_utf8_lossy(&raw.lock().unwrap()).into_owned();
    assert!(
        meta.contains(&"MODE icanon=1 echo=1".to_owned()),
        "{meta:?}"
    );
    assert!(
        out.rfind("\x1b[?2004l") > out.rfind("\x1b[?2004h"),
        "{out:?}"
    );
    drop(a);
    drop(relay);
}
