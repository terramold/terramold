//! The serial line to a machine.

use std::io::{self, ErrorKind, Read, Write};
use std::time::Duration;

/// A line-oriented connection to a machine's firmware.
pub trait Port: Send + 'static {
    /// Writes bytes: a newline-terminated line or a real-time command.
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Reads one line without its line ending, or `None` when nothing
    /// complete arrived within the port's short read timeout.
    fn read_line(&mut self) -> io::Result<Option<String>>;
}

/// A [`Port`] over any byte stream whose reads time out, such as a serial
/// device opened with [`open`].
#[derive(Debug)]
pub struct StreamPort<S> {
    stream: S,
    buffer: Vec<u8>,
}

/// How long one read waits for bytes before the sender looks at its
/// commands again.
const READ_TIMEOUT: Duration = Duration::from_millis(50);

/// Opens a serial device, such as `/dev/ttyUSB0` or `COM3`, at a baud rate.
#[cfg(feature = "system-ports")]
pub fn open(path: &str, baud_rate: u32) -> io::Result<StreamPort<Box<dyn serialport::SerialPort>>> {
    let port = serialport::new(path, baud_rate)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(io::Error::from)?;
    Ok(StreamPort::new(port))
}

/// How long to wait for a controller on the network to accept.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Connects to a controller that serves its serial lines over TCP, such as
/// FluidNC (port 23), grblHAL over Ethernet or an ESP3D bridge.
pub fn connect(host: &str, port: u16) -> io::Result<StreamPort<std::net::TcpStream>> {
    use std::net::ToSocketAddrs;
    let address = (host, port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, format!("{host} has no address")))?;
    let stream = std::net::TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_nodelay(true)?;
    Ok(StreamPort::new(stream))
}

impl<S> StreamPort<S> {
    /// Wraps a byte stream.
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
        }
    }

    fn take_line(&mut self) -> Option<String> {
        let end = self.buffer.iter().position(|&b| b == b'\n')?;
        let line: Vec<u8> = self.buffer.drain(..=end).collect();
        let text = String::from_utf8_lossy(&line);
        Some(text.trim_end_matches(['\r', '\n']).to_owned())
    }
}

impl<S: Read + Write + Send + 'static> Port for StreamPort<S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)?;
        self.stream.flush()
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        loop {
            if let Some(line) = self.take_line() {
                if line.is_empty() {
                    continue;
                }
                return Ok(Some(line));
            }
            let mut chunk = [0u8; 256];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(io::Error::new(ErrorKind::UnexpectedEof, "line closed")),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    return Ok(None);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}
