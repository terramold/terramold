//! A controller on the network, such as FluidNC or grblHAL over Wi-Fi or
//! Ethernet, speaks the same lines as over USB.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use terramold_driver_serial::{Port, connect};

#[test]
fn lines_travel_over_a_network_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let controller = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut asked = [0u8; 1];
        stream.read_exact(&mut asked).unwrap();
        assert_eq!(&asked, b"?");
        stream
            .write_all(b"<Idle|MPos:0.000,0.000,0.000>\r\n")
            .unwrap();
        // Keep the connection open until the client is done.
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
    });

    let mut port = connect(&address.ip().to_string(), address.port()).unwrap();
    port.write(b"?").unwrap();
    let mut line = None;
    for _ in 0..50 {
        line = port.read_line().unwrap();
        if line.is_some() {
            break;
        }
    }
    assert_eq!(line.as_deref(), Some("<Idle|MPos:0.000,0.000,0.000>"));
    assert_eq!(port.read_line().unwrap(), None, "a quiet line times out");
    drop(port);
    controller.join().unwrap();
}

#[test]
fn an_address_nobody_answers_is_an_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    assert!(connect("127.0.0.1", port).is_err());
}
