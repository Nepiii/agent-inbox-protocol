//! One line of input, read only up to a byte limit: for every line this program reads
//! from another process (an agent harness, the owner process, a pasted pairing line).

use std::io::BufRead;

/// What [`read_line_within`] read.
#[derive(Debug, PartialEq, Eq)]
pub enum LineRead {
    /// A line of at most the limit, without its newline (the last line may have none).
    Line(String),
    /// More than the limit without a newline. Reading stopped there: the rest of the line
    /// is still unread.
    TooLong,
    /// Within the limit, but not UTF-8.
    NotText,
    /// The input ended before anything was read.
    End,
}

/// Reads one line of at most `max` bytes (not counting its newline). It never holds more
/// than `max` bytes of the line, plus what one read of `input` returns.
pub fn read_line_within(input: &mut impl BufRead, max: usize) -> std::io::Result<LineRead> {
    let mut line = Vec::new();
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(LineRead::End);
            }
            break;
        }
        let (taken, done) = match available.iter().position(|b| *b == b'\n') {
            Some(i) => (i, true),
            None => (available.len(), false),
        };
        if line.len() + taken > max {
            return Ok(LineRead::TooLong);
        }
        line.extend_from_slice(&available[..taken]);
        input.consume(taken + usize::from(done));
        if done {
            break;
        }
    }
    Ok(match String::from_utf8(line) {
        Ok(text) => LineRead::Line(text),
        Err(_) => LineRead::NotText,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mutation (#49): the bounded reader never panics and never returns a line over its
    /// limit.
    #[test]
    fn mutated_input_is_read_within_the_limit() {
        use crate::mutate::{each_case, mutate_bytes};
        each_case(
            "lines::read_line_within",
            0xE7,
            std::time::Duration::from_secs(1),
            |rng, n| {
                let max = 1 + n % 64;
                let bytes = mutate_bytes(rng, b"{\"id\":1}\nsecond line\n");
                let mut input = &bytes[..];
                for _ in 0..4 {
                    match read_line_within(&mut input, max).unwrap() {
                        LineRead::Line(line) => assert!(line.len() <= max),
                        LineRead::End => break,
                        _ => {}
                    }
                }
            },
        );
    }
    use std::io::{BufReader, Read};

    /// An input without end that counts what was taken from it.
    struct Endless {
        served: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.fill(b'x');
            self.served.set(self.served.get() + buf.len());
            Ok(buf.len())
        }
    }

    #[test]
    fn a_line_is_read_only_up_to_its_limit() {
        let read = |text: &[u8], max| read_line_within(&mut &text[..], max).unwrap();
        assert_eq!(read(b"abc\nrest", 3), LineRead::Line("abc".into()));
        assert_eq!(read(b"abc", 3), LineRead::Line("abc".into()));
        assert_eq!(read(b"abcd\n", 3), LineRead::TooLong);
        assert_eq!(read(b"abcd", 3), LineRead::TooLong);
        assert_eq!(read(b"", 3), LineRead::End);
        assert_eq!(read(b"\n", 3), LineRead::Line(String::new()));
        assert_eq!(read(b"\xff\n", 3), LineRead::NotText);

        // Line by line: the next read starts after the newline.
        let mut input = &b"one\ntwo\n"[..];
        assert_eq!(
            read_line_within(&mut input, 8).unwrap(),
            LineRead::Line("one".into())
        );
        assert_eq!(
            read_line_within(&mut input, 8).unwrap(),
            LineRead::Line("two".into())
        );
        assert_eq!(read_line_within(&mut input, 8).unwrap(), LineRead::End);

        // An input without end: refused once past the limit, having taken no more than
        // the limit and one buffer from it.
        let served = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut endless = BufReader::with_capacity(
            4096,
            Endless {
                served: served.clone(),
            },
        );
        assert_eq!(
            read_line_within(&mut endless, 64 * 1024).unwrap(),
            LineRead::TooLong
        );
        assert!(
            served.get() <= 64 * 1024 + 4096,
            "{} bytes taken",
            served.get()
        );
    }
}
