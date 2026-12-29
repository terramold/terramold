//! The link to a real printer: one WebSocket at `ws://{host}:18188` for
//! status, commands and files. Each request waits for its answer; a lost
//! connection is opened again on the next request.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::{Link, LinkError, PasswordError, token, upload_key};

/// How long to wait for an answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for the printer to take a file part.
const PART_TIMEOUT: Duration = Duration::from_secs(60);
/// The size of one file part.
const PART_BYTES: usize = 1 << 20;

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// A HALOT printer on the local network.
pub struct HalotLink {
    url: String,
    password: String,
    second_block: bool,
    socket: Option<Socket>,
}

impl std::fmt::Debug for HalotLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HalotLink")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

fn lost(e: impl ToString) -> LinkError {
    LinkError::Lost(e.to_string())
}

impl HalotLink {
    /// A link to the printer at `host` (port 18188, or `host:port`) with
    /// the network `password` shown on its screen.
    pub fn new(host: &str, password: &str) -> Result<Self, PasswordError> {
        token(password, false)?;
        let address = if host.contains(':') {
            host.to_owned()
        } else {
            format!("{host}:18188")
        };
        Ok(Self {
            url: format!("ws://{address}"),
            password: password.to_owned(),
            second_block: false,
            socket: None,
        })
    }

    fn socket(&mut self) -> Result<&mut Socket, LinkError> {
        if self.socket.is_none() {
            let (mut socket, _) = tungstenite::connect(&self.url)
                .map_err(|e| LinkError::Unreachable(e.to_string()))?;
            if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
                stream
                    .set_read_timeout(Some(Duration::from_millis(500)))
                    .map_err(|e| LinkError::Unreachable(e.to_string()))?;
            }
            self.socket = Some(socket);
        }
        self.socket
            .as_mut()
            .ok_or_else(|| LinkError::Unreachable("no connection".into()))
    }

    fn send(&mut self, message: Message) -> Result<(), LinkError> {
        let result = self.socket()?.send(message);
        result.map_err(|e| {
            self.socket = None;
            LinkError::NotDelivered(e.to_string())
        })
    }

    /// Waits for an answer whose `cmd` is one of `commands`.
    fn receive(&mut self, commands: &[&str], timeout: Duration) -> Result<Value, LinkError> {
        let started = Instant::now();
        while started.elapsed() < timeout {
            let read = self.socket()?.read();
            match read {
                Ok(Message::Text(text)) => {
                    if let Ok(answer) = serde_json::from_str::<Value>(text.as_str())
                        && commands.contains(&answer["cmd"].as_str().unwrap_or_default())
                    {
                        return Ok(answer);
                    }
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => {
                    self.socket = None;
                    return Err(lost(e));
                }
            }
        }
        Err(lost("the printer did not answer in time"))
    }

    fn signed(&self, mut command: Value) -> Value {
        if let Ok(token) = token(&self.password, self.second_block) {
            command["token"] = json!(token);
        }
        command
    }

    fn ask(&mut self, command: Value) -> Result<Value, LinkError> {
        let cmd = command["cmd"].as_str().unwrap_or_default().to_owned();
        self.send(Message::text(self.signed(command).to_string()))?;
        self.receive(&[&cmd], ANSWER_TIMEOUT)
    }
}

impl Link for HalotLink {
    fn status(&mut self) -> Result<Value, LinkError> {
        let ask = json!({ "cmd": "GET_PRINT_STATUS" });
        let mut answer = self.ask(ask.clone()).map_err(|e| match e {
            LinkError::Lost(m) | LinkError::NotDelivered(m) => LinkError::Unreachable(m),
            other @ LinkError::Unreachable(_) => other,
        })?;
        if answer["printStatus"] == "TOKEN_ERROR" && self.password.len() > 4 {
            // The other firmware's form of the token.
            self.second_block = !self.second_block;
            answer = self
                .ask(ask)
                .map_err(|e| LinkError::Unreachable(e.to_string()))?;
        }
        if answer["printStatus"] == "TOKEN_ERROR" {
            return Err(LinkError::Unreachable(
                "the printer refused the password; check the one on its screen".into(),
            ));
        }
        Ok(answer)
    }

    fn command(&mut self, command: Value) -> Result<Value, LinkError> {
        self.ask(command)
    }

    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError> {
        let failed = |e: LinkError| LinkError::NotDelivered(e.to_string());
        let key = upload_key(bytes);
        let start = json!({
            "cmd": "START_FILE", "filename": name, "key": key,
            "offset": "0", "size": bytes.len().to_string()
        });
        self.send(Message::text(start.to_string()))?;
        let answer = self
            .receive(&["START_FILE"], PART_TIMEOUT)
            .map_err(failed)?;
        if answer["errorcode"].as_i64().unwrap_or(0) != 0 {
            return Err(LinkError::NotDelivered(format!(
                "the printer refused the file: {answer}"
            )));
        }
        if answer["compress"] == json!(true) || answer["compress"] == json!("true") {
            return Err(LinkError::NotDelivered(
                "the printer asks for compressed parts, which this driver does not send yet".into(),
            ));
        }
        let mut answer = answer;
        for part in bytes.chunks(PART_BYTES) {
            self.send(Message::binary(part.to_vec()))?;
            answer = self
                .receive(&["START_DATA", "CHECK_DATA"], PART_TIMEOUT)
                .map_err(failed)?;
            if answer["cmd"] == "CHECK_DATA" {
                break;
            }
            if answer["errorcode"].as_i64().unwrap_or(0) != 0 {
                return Err(LinkError::NotDelivered(format!("upload error: {answer}")));
            }
        }
        if answer["cmd"] != "CHECK_DATA" {
            answer = self
                .receive(&["CHECK_DATA"], PART_TIMEOUT)
                .map_err(failed)?;
        }
        match answer["checkstate"].as_i64() {
            Some(0 | 1) => Ok(()),
            _ => Err(LinkError::NotDelivered(format!(
                "the printer rejected the file: {answer}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A printer that answers a status, takes a two-part file and a start.
    #[test]
    fn a_printer_is_heard_sent_a_file_and_started() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let printer = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let ask: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(ask["cmd"], "GET_PRINT_STATUS");
            assert_eq!(ask["token"], token("1234", false).unwrap());
            let reply = |s: &mut tungstenite::WebSocket<std::net::TcpStream>, v: Value| {
                s.send(Message::text(v.to_string())).unwrap()
            };
            reply(
                &mut socket,
                json!({ "cmd": "GET_PRINT_STATUS", "printStatus": "PRINT_GENERAL" }),
            );

            let start: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(start["cmd"], "START_FILE");
            assert_eq!(start["size"], (PART_BYTES + 3).to_string());
            reply(&mut socket, json!({ "cmd": "START_FILE", "errorcode": 0 }));
            let mut received = 0;
            for _ in 0..2 {
                received += socket.read().unwrap().into_data().len();
                if received < PART_BYTES + 3 {
                    reply(
                        &mut socket,
                        json!({ "cmd": "START_DATA", "received": received }),
                    );
                }
            }
            reply(&mut socket, json!({ "cmd": "CHECK_DATA", "checkstate": 1 }));

            let print: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(print["cmd"], "START_PRINT");
            assert!(print["token"].is_string());
            reply(&mut socket, json!({ "cmd": "START_PRINT" }));
            received
        });

        let mut link = HalotLink::new(&address.to_string(), "1234").unwrap();
        assert_eq!(link.status().unwrap()["printStatus"], "PRINT_GENERAL");
        let file = vec![7u8; PART_BYTES + 3];
        link.upload("tm-a.cxdlpv4", &file).unwrap();
        link.command(json!({ "cmd": "START_PRINT", "filename": "tm-a.cxdlpv4" }))
            .unwrap();
        assert_eq!(printer.join().unwrap(), PART_BYTES + 3);
    }

    #[test]
    fn a_password_the_printer_cannot_hold_is_refused_at_once() {
        assert!(HalotLink::new("192.168.0.60", "").is_err());
        assert!(HalotLink::new("192.168.0.60", "too-long-password").is_err());
    }
}
