//! A buffered pipe reader that erases consumed bytes immediately. Ordinary
//! BufReader keeps the last transfer until the next buffer refill.
use std::io::{self, BufRead, Read};
use zeroize::{Zeroize, Zeroizing};

pub struct Reader<R> {
    inner: R,
    bytes: Zeroizing<Vec<u8>>,
    start: usize,
    end: usize,
}

impl<R: Read> Reader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            bytes: Zeroizing::new(vec![0; 8192]),
            start: 0,
            end: 0,
        }
    }
}

impl<R: Read> BufRead for Reader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.start == self.end {
            self.end = self.inner.read(&mut self.bytes)?;
            self.start = 0;
        }
        Ok(&self.bytes[self.start..self.end])
    }

    fn consume(&mut self, n: usize) {
        let next = self.start + n.min(self.end - self.start);
        self.bytes[self.start..next].zeroize();
        self.start = next;
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        // Never bounce a pixel buffer through the command buffer.
        if self.start == self.end && out.len() >= self.bytes.len() {
            return self.inner.read(out);
        }
        let count = self.fill_buf()?.read(out)?;
        self.consume(count);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_ahead_does_not_retain_a_consumed_value() -> io::Result<()> {
        let mut reader = Reader::new(&b"header\nfixtureafter"[..]);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        assert_eq!(line, "header\n");
        reader.read_exact(&mut [0; 7])?;
        assert!(reader.bytes[..14].iter().all(|byte| *byte == 0));
        assert_eq!(reader.fill_buf()?, b"after");
        drop(reader);
        Ok(())
    }
}
