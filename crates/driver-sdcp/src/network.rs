//! The link to a real printer: UDP discovery on port 3000, the WebSocket at
//! `ws://{host}:3030/websocket` for status and commands, and HTTP uploads to
//! `http://{host}:3030/uploadFile/upload` in 1 MiB parts.

use std::collections::HashMap;
use std::net::{TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};
use serde_json::{Value, json};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::{Link, LinkError};

/// How long to wait for the printer to answer a command.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// How often to tell the printer the connection is alive.
const HEARTBEAT: Duration = Duration::from_secs(10);
/// The size of one upload part.
const PART_BYTES: usize = 1024 * 1024;

/// What a printer says about itself when discovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its address.
    pub host: String,
    /// The mainboard ID, which names its topics.
    pub mainboard_id: String,
    /// Its name.
    pub name: String,
    /// Its model, such as `Saturn 4 Ultra`.
    pub model: String,
}

/// Reads a discovery answer.
pub fn found_from(answer: &Value) -> Option<Found> {
    let data = &answer["Data"];
    let text = |key: &str| data[key].as_str().map(str::to_owned);
    Some(Found {
        host: text("MainboardIP")?,
        mainboard_id: text("MainboardID")?,
        name: text("Name").unwrap_or_default(),
        model: text("MachineName").unwrap_or_default(),
    })
}

/// Asks the printer at `host` who it is.
pub fn discover(host: &str) -> Result<Found, LinkError> {
    let unreachable = |e: std::io::Error| LinkError::Unreachable(e.to_string());
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(unreachable)?;
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(unreachable)?;
    socket
        .send_to(b"M99999", (host, 3000))
        .map_err(unreachable)?;
    let mut buffer = [0u8; 2048];
    let (n, _) = socket.recv_from(&mut buffer).map_err(unreachable)?;
    let answer: Value = serde_json::from_slice(&buffer[..n])
        .map_err(|e| LinkError::Unreachable(format!("unexpected answer: {e}")))?;
    found_from(&answer).ok_or_else(|| LinkError::Unreachable("unexpected answer".into()))
}

/// The message that sends command `cmd` to a mainboard.
pub fn request(mainboard_id: &str, cmd: u32, data: Value, request_id: &str, now: u64) -> Value {
    json!({
        "Id": "",
        "Data": {
            "Cmd": cmd,
            "Data": data,
            "RequestID": request_id,
            "MainboardID": mainboard_id,
            "TimeStamp": now,
            "From": 0
        },
        "Topic": format!("sdcp/request/{mainboard_id}")
    })
}

/// One part of an upload, as a multipart form, with its boundary.
pub fn upload_part(
    name: &str,
    md5: &str,
    upload_id: &str,
    offset: usize,
    total: usize,
    part: &[u8],
) -> (String, Vec<u8>) {
    let boundary = format!("terramold{upload_id}{offset}");
    let mut body = Vec::with_capacity(part.len() + 1024);
    let fields = [
        ("S-File-MD5", md5.to_owned()),
        ("Check", "1".to_owned()),
        ("Offset", offset.to_string()),
        ("Uuid", upload_id.to_owned()),
        ("TotalSize", total.to_string()),
    ];
    for (field, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"File\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(part);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct Shared {
    status: Option<Value>,
    answers: HashMap<String, Value>,
    connected: bool,
    problem: Option<String>,
}

/// A printer on the local network.
#[derive(Debug)]
pub struct SdcpLink {
    /// Host and port of the printer's servers.
    host: String,
    mainboard_id: String,
    outgoing: Sender<String>,
    shared: Arc<Mutex<Shared>>,
    agent: ureq::Agent,
    sequence: u64,
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn open(url: &str, mainboard_id: &str) -> Result<Socket, String> {
    let (mut socket, _) = tungstenite::connect(url).map_err(|e| e.to_string())?;
    if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .map_err(|e| e.to_string())?;
    }
    let refresh = request(mainboard_id, 0, json!({}), "terramold-refresh", now());
    socket
        .send(Message::text(refresh.to_string()))
        .map_err(|e| e.to_string())?;
    Ok(socket)
}

fn listen(url: &str, mainboard_id: &str, outgoing: &Receiver<String>, shared: &Mutex<Shared>) {
    loop {
        let mut socket = match open(url, mainboard_id) {
            Ok(socket) => socket,
            Err(problem) => {
                {
                    let mut state = lock(shared);
                    state.connected = false;
                    state.problem = Some(problem);
                }
                thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        lock(shared).connected = true;
        let mut beat = Instant::now();
        let problem = loop {
            match outgoing.try_recv() {
                Ok(text) => {
                    if let Err(e) = socket.send(Message::text(text)) {
                        break e.to_string();
                    }
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            if beat.elapsed() > HEARTBEAT {
                beat = Instant::now();
                if let Err(e) = socket.send(Message::text("ping")) {
                    break e.to_string();
                }
            }
            match socket.read() {
                Ok(Message::Text(text)) => {
                    let Ok(message) = serde_json::from_str::<Value>(text.as_str()) else {
                        continue;
                    };
                    let topic = message["Topic"].as_str().unwrap_or_default();
                    let mut state = lock(shared);
                    if topic.starts_with("sdcp/status/") {
                        state.status = Some(message);
                    } else if topic.starts_with("sdcp/response/")
                        && let Some(id) = message["Data"]["RequestID"].as_str()
                    {
                        let answer = message["Data"]["Data"].clone();
                        state.answers.insert(id.to_owned(), answer);
                    }
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => break e.to_string(),
            }
        };
        {
            let mut state = lock(shared);
            state.connected = false;
            state.problem = Some(problem);
        }
        thread::sleep(Duration::from_secs(5));
    }
}

impl SdcpLink {
    /// Connects to the printer and keeps listening in the background,
    /// reconnecting when the connection drops.
    pub fn connect(found: &Found) -> Result<Self, LinkError> {
        Self::connect_on(found, 3030)
    }

    /// Like [`SdcpLink::connect`], for a printer whose port 3030 is
    /// forwarded to `port`.
    pub fn connect_on(found: &Found, port: u16) -> Result<Self, LinkError> {
        let (outgoing, queue) = channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let url = format!("ws://{}:{port}/websocket", found.host);
        let (mainboard, background) = (found.mainboard_id.clone(), Arc::clone(&shared));
        thread::Builder::new()
            .name(format!("sdcp-{}", found.mainboard_id))
            .spawn(move || listen(&url, &mainboard, &queue, &background))
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .into();
        Ok(Self {
            host: format!("{}:{port}", found.host),
            mainboard_id: found.mainboard_id.clone(),
            outgoing,
            shared,
            agent,
            sequence: 0,
        })
    }

    fn connected(&self) -> Result<(), String> {
        let state = lock(&self.shared);
        if state.connected {
            Ok(())
        } else {
            Err(state
                .problem
                .clone()
                .unwrap_or_else(|| "not connected yet".into()))
        }
    }
}

impl Link for SdcpLink {
    fn status(&mut self) -> Result<Value, LinkError> {
        self.connected().map_err(LinkError::Unreachable)?;
        lock(&self.shared)
            .status
            .clone()
            .ok_or_else(|| LinkError::Unreachable("no status yet".into()))
    }

    fn command(&mut self, cmd: u32, data: Value) -> Result<Value, LinkError> {
        self.connected().map_err(LinkError::NotDelivered)?;
        self.sequence += 1;
        let id = format!("{:016x}", (now() << 16) ^ self.sequence);
        let message = request(&self.mainboard_id, cmd, data, &id, now());
        self.outgoing
            .send(message.to_string())
            .map_err(|e| LinkError::NotDelivered(e.to_string()))?;
        let asked = Instant::now();
        while asked.elapsed() < ANSWER_TIMEOUT {
            if let Some(answer) = lock(&self.shared).answers.remove(&id) {
                return Ok(answer);
            }
            thread::sleep(Duration::from_millis(50));
        }
        Err(LinkError::Lost("the printer did not answer".into()))
    }

    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError> {
        let failed = |e: String| LinkError::NotDelivered(e);
        let md5 = hex::encode(Md5::digest(bytes));
        let upload_id = format!("{:016x}", now() ^ (self.sequence << 20));
        let url = format!("http://{}/uploadFile/upload", self.host);
        let mut offset = 0;
        for part in bytes.chunks(PART_BYTES) {
            let (boundary, body) = upload_part(name, &md5, &upload_id, offset, bytes.len(), part);
            let mut response = self
                .agent
                .post(&url)
                .content_type(format!("multipart/form-data; boundary={boundary}"))
                .send(&body[..])
                .map_err(|e| failed(e.to_string()))?;
            let answer: Value = serde_json::from_str(
                &response
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| failed(e.to_string()))?,
            )
            .map_err(|e| failed(e.to_string()))?;
            if answer["success"] != json!(true) {
                return Err(failed(format!("the printer refused the file: {answer}")));
            }
            offset += part.len();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A printer that answers the refresh with a status, takes one command
    /// and one upload.
    fn printer() -> (Found, u16, thread::JoinHandle<Vec<u8>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let refresh: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(refresh["Data"]["Cmd"], 0);
            let status = json!({ "Topic": "sdcp/status/abc", "Status": { "CurrentStatus": [0] } });
            socket.send(Message::text(status.to_string())).unwrap();
            let start = loop {
                let message = socket.read().unwrap();
                if message.to_text().unwrap() != "ping" {
                    break serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap();
                }
            };
            let answer = json!({ "Topic": "sdcp/response/abc", "Data": {
                "Cmd": 128, "Data": { "Ack": 0 }, "RequestID": start["Data"]["RequestID"]
            }});
            socket.send(Message::text(answer.to_string())).unwrap();

            let (mut http, _) = listener.accept().unwrap();
            http.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut received = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(n) = http.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&chunk[..n]);
                if received.ends_with(b"--\r\n") {
                    break;
                }
            }
            let body = r#"{"code":"000000","messages":null,"data":{},"success":true}"#;
            write!(
                http,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            received
        });
        let found = Found {
            host: "127.0.0.1".into(),
            mainboard_id: "abc".into(),
            name: String::new(),
            model: String::new(),
        };
        (found, port, handle)
    }

    #[test]
    fn a_printer_is_heard_commanded_and_sent_a_file() {
        let (found, port, printer) = printer();
        let mut link = SdcpLink::connect_on(&found, port).unwrap();
        let waited = Instant::now();
        let status = loop {
            match link.status() {
                Ok(status) => break status,
                Err(_) if waited.elapsed() < Duration::from_secs(5) => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(e) => panic!("{e}"),
            }
        };
        assert_eq!(status["Status"]["CurrentStatus"], json!([0]));
        let answer = link
            .command(128, json!({ "Filename": "tm-a.goo" }))
            .unwrap();
        assert_eq!(answer["Ack"], 0);
        link.upload("tm-a.goo", b"layers").unwrap();
        let received = String::from_utf8_lossy(&printer.join().unwrap()).into_owned();
        assert!(
            received.starts_with("POST /uploadFile/upload"),
            "{received}"
        );
        assert!(received.contains("filename=\"tm-a.goo\""));
    }

    #[test]
    fn a_discovery_answer_names_the_mainboard() {
        let answer = json!({ "Id": "x", "Data": {
            "Name": "Saturn", "MachineName": "Saturn 4 Ultra", "BrandName": "ELEGOO",
            "MainboardIP": "192.168.0.50", "MainboardID": "000000000001d354",
            "ProtocolVersion": "V3.0.0", "FirmwareVersion": "V1.0.0"
        }});
        let found = found_from(&answer).unwrap();
        assert_eq!(found.host, "192.168.0.50");
        assert_eq!(found.mainboard_id, "000000000001d354");
        assert_eq!(found.model, "Saturn 4 Ultra");
        assert!(found_from(&json!({ "Data": {} })).is_none());
    }

    #[test]
    fn a_request_goes_to_the_mainboard_s_topic() {
        let message = request("abc", 128, json!({ "Filename": "a.goo" }), "r1", 7);
        assert_eq!(message["Topic"], "sdcp/request/abc");
        assert_eq!(message["Data"]["Cmd"], 128);
        assert_eq!(message["Data"]["MainboardID"], "abc");
        assert_eq!(message["Data"]["RequestID"], "r1");
        assert_eq!(message["Data"]["Data"]["Filename"], "a.goo");
    }

    #[test]
    fn an_upload_part_carries_every_field_the_printer_reads() {
        let (boundary, body) = upload_part("tm-a.goo", "ff", "u1", 0, 3, b"abc");
        let text = String::from_utf8(body).unwrap();
        for field in ["S-File-MD5", "Check", "Offset", "Uuid", "TotalSize"] {
            assert!(text.contains(&format!("name=\"{field}\"")), "{field}");
        }
        assert!(text.contains("filename=\"tm-a.goo\""));
        assert!(text.contains("\r\n\r\nabc\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }
}
