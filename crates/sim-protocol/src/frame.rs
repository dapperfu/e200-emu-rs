/// One framed input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// The bytes of one line, without its terminator.
    Text(Vec<u8>),
    /// A line that was longer than the limit. Its bytes are gone.
    TooLong,
}

/// Splits a byte stream into lines ended by LF or CR LF. Blank lines are skipped.
///
/// Purpose: Bound the memory a peer can use before a request is parsed.
/// Reference: Req: SIL-022, SIL-023, SEC-002, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Framer {
    buf: Vec<u8>,
    start: usize,
    scanned: usize,
    max: usize,
    skipping: bool,
}

impl Framer {
    /// `max` is the longest line in bytes, without its terminator.
    pub fn new(max: usize) -> Self {
        Framer {
            buf: vec![],
            start: 0,
            scanned: 0,
            max,
            skipping: false,
        }
    }
    /// Adds received bytes. Take all lines with `next_line` before adding more.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.buf.drain(..self.start);
        self.scanned -= self.start;
        self.start = 0;
        self.buf.extend_from_slice(bytes);
    }
    pub fn next_line(&mut self) -> Option<Line> {
        loop {
            let found = self.buf[self.scanned..].iter().position(|b| *b == b'\n');
            let Some(at) = found.map(|i| self.scanned + i) else {
                self.scanned = self.buf.len();
                // One more byte is allowed because it can be the CR of the terminator.
                if self.skipping || self.scanned - self.start > self.max + 1 {
                    self.skipping = true;
                    self.start = self.scanned;
                }
                return None;
            };
            let mut line = &self.buf[self.start..at];
            line = line.strip_suffix(b"\r").unwrap_or(line);
            let too_long = std::mem::take(&mut self.skipping) || line.len() > self.max;
            let out = if too_long {
                Some(Line::TooLong)
            } else if line.iter().all(|b| b.is_ascii_whitespace()) {
                None
            } else {
                Some(Line::Text(line.to_vec()))
            };
            self.start = at + 1;
            self.scanned = self.start;
            if out.is_some() {
                return out;
            }
        }
    }
    /// True when the stream ended in the middle of a line.
    pub fn partial(&self) -> bool {
        self.skipping || self.buf.len() > self.start
    }
}
