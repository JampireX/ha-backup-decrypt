//! Pipeline stages: a reader moved onto its own thread, handing chunks over a bounded channel.
//!
//! Decryption, gzip decompression and tar parsing each take a full core on large backups.
//! Running them as separate stages lets them overlap instead of taking turns.

use std::io::{self, Read};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::Scope;

/// Bytes handed from one stage to the next in one message.
const CHUNK: usize = 1024 * 1024;
/// Chunks a stage may run ahead of its consumer.
const DEPTH: usize = 4;

enum Message {
    Data(Vec<u8>),
    Failed(io::Error),
    End,
}

/// The consuming end of a stage. Dropping it stops the producing thread.
pub struct StageReader {
    rx: Receiver<Message>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl Read for StageReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Message::Data(data)) => {
                    self.buf = data;
                    self.pos = 0;
                }
                Ok(Message::Failed(error)) => {
                    self.done = true;
                    return Err(error);
                }
                Ok(Message::End) => self.done = true,
                // The producer stopped without saying so: it panicked. Never pass that off as end of data.
                Err(_) => {
                    self.done = true;
                    return Err(io::Error::other("a processing thread stopped unexpectedly"));
                }
            }
        }
        let count = (self.buf.len() - self.pos).min(out.len());
        out[..count].copy_from_slice(&self.buf[self.pos..self.pos + count]);
        self.pos += count;
        Ok(count)
    }
}

/// Fills `buf` as far as the reader allows; returns the number of bytes read (0 at end).
fn read_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

fn produce<R: Read>(mut reader: R, tx: SyncSender<Message>) {
    loop {
        let mut buf = vec![0u8; CHUNK];
        let message = match read_full(&mut reader, &mut buf) {
            Ok(0) => Message::End,
            Ok(read) => {
                buf.truncate(read);
                Message::Data(buf)
            }
            Err(error) => Message::Failed(error),
        };
        let last = !matches!(message, Message::Data(_));
        // A send error means the consumer is gone (finished or aborted): stop quietly.
        if tx.send(message).is_err() || last {
            return;
        }
    }
}

/// Runs `reader` on a new thread of `scope`; the returned reader yields the same bytes.
pub fn spawn<'scope, 'env, R>(scope: &'scope Scope<'scope, 'env>, reader: R) -> StageReader
where
    R: Read + Send + 'scope,
{
    let (tx, rx) = sync_channel(DEPTH);
    scope.spawn(move || produce(reader, tx));
    StageReader { rx, buf: Vec::new(), pos: 0, done: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Failing(usize);

    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "boom"));
            }
            let count = self.0.min(buf.len());
            buf[..count].fill(7);
            self.0 -= count;
            Ok(count)
        }
    }

    #[test]
    fn passes_bytes_through() {
        let data: Vec<u8> = (0..5 * CHUNK + 123).map(|i| (i % 251) as u8).collect();
        std::thread::scope(|scope| {
            let mut out = Vec::new();
            spawn(scope, &data[..]).read_to_end(&mut out).unwrap();
            assert_eq!(out, data);
        });
    }

    #[test]
    fn passes_errors_through() {
        std::thread::scope(|scope| {
            let mut out = Vec::new();
            let error = spawn(scope, Failing(CHUNK + 10)).read_to_end(&mut out).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(out.len(), CHUNK);
        });
    }

    #[test]
    fn dropping_the_reader_stops_the_producer() {
        std::thread::scope(|scope| {
            let mut reader = spawn(scope, io::repeat(1));
            let mut buf = [0u8; 10];
            reader.read_exact(&mut buf).unwrap();
            drop(reader);
        });
    }
}
