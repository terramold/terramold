//! The machine port: the USB host port, or the 3.3 V serial header.

use std::io;
use std::time::Duration;

use esp_idf_svc::hal::delay::TickType;
use esp_idf_svc::hal::uart::UartDriver;
use esp_idf_svc::sys::terramold_usb;
use terramold_driver_serial::Port;

/// How long one read waits before the sender looks at its commands again,
/// as on a computer.
const READ_TIMEOUT: Duration = Duration::from_millis(50);

/// Collects bytes into lines.
#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn take(&mut self) -> Option<String> {
        let end = self.0.iter().position(|b| *b == b'\n')?;
        let line: Vec<u8> = self.0.drain(..=end).collect();
        Some(
            String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_owned(),
        )
    }
}

/// The 3.3 V serial header, for controller boards with a UART connector.
pub struct UartPort {
    uart: UartDriver<'static>,
    lines: Lines,
}

impl UartPort {
    /// Wraps an open UART.
    pub fn new(uart: UartDriver<'static>) -> Self {
        Self {
            uart,
            lines: Lines::default(),
        }
    }
}

impl Port for UartPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = self.uart.write(rest).map_err(io::Error::other)?;
            rest = &rest[n..];
        }
        Ok(())
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        if let Some(line) = self.lines.take() {
            return Ok(Some(line));
        }
        let mut buf = [0u8; 256];
        let ticks = TickType::from(READ_TIMEOUT).ticks();
        let n = self.uart.read(&mut buf, ticks).map_err(io::Error::other)?;
        self.lines.0.extend_from_slice(&buf[..n]);
        Ok(self.lines.take())
    }
}

/// The USB host port, for the USB serial chip on most controller boards.
pub struct UsbPort {
    lines: Lines,
}

impl UsbPort {
    /// Starts the USB host. Call once at boot.
    pub fn start() -> io::Result<()> {
        // SAFETY: called once, before any other function of the component.
        let code = unsafe { terramold_usb::tm_usb_start() };
        (code == 0)
            .then_some(())
            .ok_or_else(|| io::Error::other("the USB host did not start"))
    }

    /// Waits for a machine on the USB port and opens it.
    pub fn open(baud_rate: u32, wait: Duration) -> io::Result<Self> {
        let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the component was started; it keeps its own state.
        let code = unsafe { terramold_usb::tm_usb_open(baud_rate, ms) };
        if code == 0 {
            Ok(Self {
                lines: Lines::default(),
            })
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no machine on the USB port",
            ))
        }
    }
}

impl Port for UsbPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        // SAFETY: the pointer and length come from a live slice.
        let code = unsafe { terramold_usb::tm_usb_write(bytes.as_ptr(), bytes.len()) };
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the machine left the USB port",
            ))
        }
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        if let Some(line) = self.lines.take() {
            return Ok(Some(line));
        }
        let mut buf = [0u8; 256];
        let ms = u32::try_from(READ_TIMEOUT.as_millis()).unwrap_or(50);
        // SAFETY: the pointer and length come from a live buffer.
        let n = unsafe { terramold_usb::tm_usb_read(buf.as_mut_ptr(), buf.len(), ms) };
        let Ok(n) = usize::try_from(n) else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the machine left the USB port",
            ));
        };
        self.lines.0.extend_from_slice(&buf[..n]);
        Ok(self.lines.take())
    }
}

/// Whichever port the machine is on.
pub enum MachinePort {
    /// The USB host port.
    Usb(UsbPort),
    /// The serial header.
    Uart(UartPort),
}

impl Port for MachinePort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Usb(p) => p.write(bytes),
            Self::Uart(p) => p.write(bytes),
        }
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        match self {
            Self::Usb(p) => p.read_line(),
            Self::Uart(p) => p.read_line(),
        }
    }
}
