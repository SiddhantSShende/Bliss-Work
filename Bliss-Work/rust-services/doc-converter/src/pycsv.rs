//! A port of CPython's `csv` module, default ("excel") dialect, as the original
//! service uses it: `csv.reader(f)` over a file opened with `newline=""` and
//! `errors="replace"`, and `csv.writer(out, lineterminator="\n")`.
//!
//! The `csv` crate is not used because its parsing and quoting differ from
//! CPython's in exactly the places that matter for byte-identical output (blank
//! lines, stray quotes, a lone `\r`, an unterminated quote at EOF, single empty
//! fields). The state machine below follows `Modules/_csv.c`; it is tested against
//! hundreds of cases computed by the real interpreter.

use std::io::{self, BufRead, Read};

const DELIM: char = ',';
const QUOTE: char = '"';

#[derive(Debug)]
pub enum ReadError {
    /// `csv.Error`: a field larger than the limit (the only error the default,
    /// non-strict dialect can raise on text input).
    Csv,
    Io(io::Error),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    StartRecord,
    StartField,
    InField,
    InQuotedField,
    QuoteInQuotedField,
    EatCrnl,
}

/// Splits a byte stream into lines the way `TextIOWrapper(newline="")` does: on
/// `\n`, `\r` and `\r\n`, terminators kept, nothing translated. Each line is then
/// decoded with replacement characters for invalid UTF-8 (`errors="replace"`).
/// Splitting before decoding is safe: `\r` and `\n` can never be part of a
/// multi-byte sequence, and neither decoder lets an invalid sequence swallow one.
struct Lines<R: Read> {
    rd: io::BufReader<R>,
    line: Vec<u8>,
    after_cr: bool,
    done: bool,
}

impl<R: Read> Lines<R> {
    fn new(r: R) -> Self {
        Self {
            rd: io::BufReader::with_capacity(64 * 1024, r),
            line: Vec::new(),
            after_cr: false,
            done: false,
        }
    }

    fn take(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned()
    }

    fn next_line(&mut self) -> io::Result<Option<String>> {
        if self.done {
            return Ok(None);
        }
        loop {
            let buf = self.rd.fill_buf()?;
            if buf.is_empty() {
                self.done = true;
                return Ok((!self.line.is_empty()).then(|| self.take()));
            }
            let mut consumed = 0;
            for &b in buf {
                if self.after_cr {
                    self.after_cr = false;
                    if b == b'\n' {
                        // "\r\n" is one terminator.
                        self.line.push(b);
                        self.rd.consume(consumed + 1);
                        return Ok(Some(self.take()));
                    }
                    // The line ended at the "\r"; this byte starts the next one.
                    self.rd.consume(consumed);
                    return Ok(Some(self.take()));
                }
                self.line.push(b);
                consumed += 1;
                if b == b'\n' {
                    self.rd.consume(consumed);
                    return Ok(Some(self.take()));
                }
                if b == b'\r' {
                    self.after_cr = true;
                }
            }
            self.rd.consume(consumed);
        }
    }
}

pub struct Reader<R: Read> {
    lines: Lines<R>,
    field_limit: usize,
    state: State,
    fields: Vec<String>,
    field: String,
    field_len: usize,
}

impl<R: Read> Reader<R> {
    /// `field_limit` is `csv.field_size_limit()`: a field may hold at most this
    /// many characters.
    pub fn new(r: R, field_limit: usize) -> Self {
        Self {
            lines: Lines::new(r),
            field_limit,
            state: State::StartRecord,
            fields: Vec::new(),
            field: String::new(),
            field_len: 0,
        }
    }

    fn add_char(&mut self, c: char) -> Result<(), ReadError> {
        if self.field_len >= self.field_limit {
            return Err(ReadError::Csv);
        }
        self.field.push(c);
        self.field_len += 1;
        Ok(())
    }

    fn save_field(&mut self) {
        self.fields.push(std::mem::take(&mut self.field));
        self.field_len = 0;
    }

    /// One step of the state machine; `None` is the end-of-line pseudo-character.
    fn step(&mut self, c: Option<char>) -> Result<(), ReadError> {
        let is_nl = matches!(c, Some('\n' | '\r'));
        match self.state {
            State::StartRecord => match c {
                None => {} // an empty line yields an empty record
                Some('\n' | '\r') => self.state = State::EatCrnl,
                Some(_) => {
                    self.state = State::StartField;
                    return self.step(c);
                }
            },
            State::StartField => {
                if is_nl || c.is_none() {
                    self.save_field();
                    self.state = if c.is_none() {
                        State::StartRecord
                    } else {
                        State::EatCrnl
                    };
                } else if c == Some(QUOTE) {
                    self.state = State::InQuotedField;
                } else if c == Some(DELIM) {
                    self.save_field();
                } else if let Some(ch) = c {
                    self.add_char(ch)?;
                    self.state = State::InField;
                }
            }
            State::InField => {
                if is_nl || c.is_none() {
                    self.save_field();
                    self.state = if c.is_none() {
                        State::StartRecord
                    } else {
                        State::EatCrnl
                    };
                } else if c == Some(DELIM) {
                    self.save_field();
                    self.state = State::StartField;
                } else if let Some(ch) = c {
                    self.add_char(ch)?;
                }
            }
            State::InQuotedField => match c {
                None => {} // the line ended inside quotes: the record continues
                Some(QUOTE) => self.state = State::QuoteInQuotedField, // doublequote dialect
                Some(ch) => self.add_char(ch)?,
            },
            State::QuoteInQuotedField => {
                if c == Some(QUOTE) {
                    self.add_char(QUOTE)?; // "" is a literal quote
                    self.state = State::InQuotedField;
                } else if c == Some(DELIM) {
                    self.save_field();
                    self.state = State::StartField;
                } else if is_nl || c.is_none() {
                    self.save_field();
                    self.state = if c.is_none() {
                        State::StartRecord
                    } else {
                        State::EatCrnl
                    };
                } else if let Some(ch) = c {
                    // non-strict: a stray character after the closing quote is kept
                    self.add_char(ch)?;
                    self.state = State::InField;
                }
            }
            State::EatCrnl => {
                if c.is_none() {
                    self.state = State::StartRecord;
                }
                // Lines are split at every terminator, so a non-terminator can never
                // follow one within a line; nothing else to do here.
            }
        }
        Ok(())
    }

    /// The next record, or `None` at end of input (`next(reader)`).
    pub fn next_record(&mut self) -> Result<Option<Vec<String>>, ReadError> {
        self.state = State::StartRecord;
        self.fields.clear();
        self.field.clear();
        self.field_len = 0;
        loop {
            match self.lines.next_line().map_err(ReadError::Io)? {
                None => {
                    // End of input: a partial record survives only inside an open quote.
                    if self.field_len != 0 || self.state == State::InQuotedField {
                        self.save_field();
                        return Ok(Some(std::mem::take(&mut self.fields)));
                    }
                    return Ok(None);
                }
                Some(line) => {
                    for c in line.chars() {
                        self.step(Some(c))?;
                    }
                    self.step(None)?;
                    if self.state == State::StartRecord {
                        return Ok(Some(std::mem::take(&mut self.fields)));
                    }
                }
            }
        }
    }
}

/// `csv.writer(out, lineterminator="\n").writerow(row)` with QUOTE_MINIMAL.
///
/// A field containing `\r` is quoted as well as one containing `\n`: that is what
/// the pinned legacy image (CPython 3.13.14) does, confirmed by differential test.
pub fn write_record(out: &mut String, row: &[String]) {
    // A row of exactly one empty field would otherwise be indistinguishable from a
    // blank line, so the writer emits "" for it.
    if row.len() == 1 && row[0].is_empty() {
        out.push_str("\"\"\n");
        return;
    }
    for (i, field) in row.iter().enumerate() {
        if i > 0 {
            out.push(DELIM);
        }
        let needs_quotes = field
            .chars()
            .any(|c| c == DELIM || c == QUOTE || c == '\n' || c == '\r');
        if needs_quotes {
            out.push(QUOTE);
            for c in field.chars() {
                if c == QUOTE {
                    out.push(QUOTE);
                }
                out.push(c);
            }
            out.push(QUOTE);
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn records(bytes: &[u8], limit: usize) -> Result<Vec<Vec<String>>, ReadError> {
        let mut r = Reader::new(Cursor::new(bytes.to_vec()), limit);
        let mut out = Vec::new();
        while let Some(rec) = r.next_record()? {
            out.push(rec);
        }
        Ok(out)
    }

    fn s(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|r| r.iter().map(|f| (*f).to_owned()).collect())
            .collect()
    }

    #[test]
    fn plain_and_quoted_records() {
        assert_eq!(
            records(b"a,b\r\nc,d\n", 99).unwrap(),
            s(&[&["a", "b"], &["c", "d"]])
        );
        assert_eq!(
            records(b"\"a,b\",\"c\"\"d\"\n", 99).unwrap(),
            s(&[&["a,b", "c\"d"]])
        );
        assert_eq!(
            records(b"\"multi\nline\",x\n", 99).unwrap(),
            s(&[&["multi\nline", "x"]])
        );
    }

    #[test]
    fn blank_lines_are_empty_records_and_count() {
        assert_eq!(records(b"\n\n", 99).unwrap(), s(&[&[], &[]]));
        assert_eq!(records(b"a\n\nb\n", 99).unwrap(), s(&[&["a"], &[], &["b"]]));
    }

    #[test]
    fn a_lone_cr_is_a_line_terminator_but_crlf_is_one() {
        assert_eq!(
            records(b"a,b\rc,d\r", 99).unwrap(),
            s(&[&["a", "b"], &["c", "d"]])
        );
        assert_eq!(records(b"a\r\nb\r\n", 99).unwrap(), s(&[&["a"], &["b"]]));
    }

    #[test]
    fn unterminated_quote_at_eof_keeps_what_was_read() {
        assert_eq!(records(b"\"abc", 99).unwrap(), s(&[&["abc"]]));
        assert_eq!(records(b"x,\"", 99).unwrap(), s(&[&["x", ""]]));
    }

    #[test]
    fn field_limit_is_a_csv_error_only_beyond_the_limit() {
        assert_eq!(records(b"abcde\n", 5).unwrap(), s(&[&["abcde"]]));
        assert!(matches!(records(b"abcdef\n", 5), Err(ReadError::Csv)));
        assert!(matches!(records(b"\"abcdef\"\n", 5), Err(ReadError::Csv)));
    }

    #[test]
    fn invalid_utf8_becomes_replacement_characters() {
        assert_eq!(
            records(b"a\xff,b\n", 99).unwrap(),
            s(&[&["a\u{fffd}", "b"]])
        );
    }

    #[test]
    fn writer_quotes_minimally_and_marks_a_single_empty_field() {
        let mut o = String::new();
        write_record(
            &mut o,
            &[
                "a".into(),
                "b,c".into(),
                "d\"e".into(),
                "f\ng".into(),
                "".into(),
                "h\ri".into(),
            ],
        );
        write_record(&mut o, &["".into()]);
        write_record(&mut o, &[]);
        write_record(&mut o, &["".into(), "".into()]);
        assert_eq!(o, "a,\"b,c\",\"d\"\"e\",\"f\ng\",,\"h\ri\"\n\"\"\n\n,\n");
    }

    #[test]
    fn lines_split_across_buffer_boundaries_are_reassembled() {
        // A CRLF straddling the 64 KiB buffer boundary must still be ONE terminator.
        let mut data = vec![b'x'; 64 * 1024 - 1];
        data.extend_from_slice(b"\r\nnext\n");
        let recs = records(&data, 1_000_000).unwrap();
        assert_eq!(
            recs.len(),
            2,
            "CRLF split across reads produced a spurious blank record"
        );
        assert_eq!(recs[1], vec!["next".to_owned()]);
    }
}
