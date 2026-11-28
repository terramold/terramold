//! Lines read from a byte stream.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};

use terramold_driver_serial::{Port, StreamPort};

/// A stream that hands out chunks, then times out.
struct Chunks {
    chunks: VecDeque<io::Result<Vec<u8>>>,
    written: Vec<u8>,
}

impl Read for Chunks {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.chunks.pop_front() {
            None => Err(io::Error::new(ErrorKind::TimedOut, "timed out")),
            Some(Err(e)) => Err(e),
            Some(Ok(bytes)) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
        }
    }
}

impl Write for Chunks {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.written.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn port(chunks: Vec<io::Result<&[u8]>>) -> StreamPort<Chunks> {
    StreamPort::new(Chunks {
        chunks: chunks.into_iter().map(|c| c.map(<[u8]>::to_vec)).collect(),
        written: Vec::new(),
    })
}

#[test]
fn joins_partial_chunks_into_lines() {
    let mut port = port(vec![Ok(b"o"), Ok(b"k\r\nT:20"), Ok(b".0\n\r\nok\n")]);
    assert_eq!(port.read_line().unwrap(), Some("ok".into()));
    assert_eq!(port.read_line().unwrap(), Some("T:20.0".into()));
    assert_eq!(
        port.read_line().unwrap(),
        Some("ok".into()),
        "blank lines are skipped"
    );
    assert_eq!(port.read_line().unwrap(), None, "a timeout is no line");
}

#[test]
fn a_closed_or_broken_line_is_an_error() {
    let mut closed = port(vec![Ok(b"")]);
    assert!(closed.read_line().is_err());
    let mut broken = port(vec![Err(io::Error::new(
        ErrorKind::BrokenPipe,
        "unplugged",
    ))]);
    assert!(broken.read_line().is_err());
}

#[test]
fn writes_go_straight_to_the_stream() {
    let mut port = port(vec![]);
    port.write(b"M105\n").unwrap();
    port.write(&[0x18]).unwrap();
}
