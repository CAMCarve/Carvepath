//! The USB serial port as the sender's [`Port`].

use std::io::{self, Read, Write};
use std::time::Duration;

use carvepath_sender::machine::Port;
use serialport::SerialPort;

pub struct Serial(Box<dyn SerialPort>);

impl Serial {
    pub fn open(path: &str, baud: u32) -> Result<Serial, String> {
        serialport::new(path, baud)
            .timeout(Duration::from_millis(10))
            .open()
            .map(Serial)
            .map_err(|e| format!("can't open {path}: {e}"))
    }
}

impl Port for Serial {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)?;
        self.0.flush()
    }
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(e),
        }
    }
}

/// A port to offer: its path and what to call it.
pub struct Found {
    pub path: String,
    pub label: String,
}

/// The serial ports to offer: USB ones (a laser on a cable), or every one with `all`. On macOS
/// only the `/dev/cu.*` paths: their `tty.*` twins wait for a carrier signal.
pub fn ports(all: bool) -> Vec<Found> {
    let mut v: Vec<Found> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .filter_map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(u) => {
                let what = u.product.or(u.manufacturer).unwrap_or_else(|| format!("USB {:04x}:{:04x}", u.vid, u.pid));
                Some(Found { label: format!("{what} ({})", short(&p.port_name)), path: p.port_name })
            }
            _ if all => Some(Found { label: short(&p.port_name).to_string(), path: p.port_name }),
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| a.label.cmp(&b.label));
    v
}

fn short(path: &str) -> &str {
    path.strip_prefix("/dev/").unwrap_or(path)
}
