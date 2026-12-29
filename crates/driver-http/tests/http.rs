//! The HTTP transport against a minimal local HTTP server.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::json;
use terramold_driver_http::{HttpTransport, Transport, TransportError};

/// A request as the server received it.
struct Received {
    head: String,
    body: Vec<u8>,
}

/// Serves one connection: reads one request and answers with `response`,
/// or closes without answering when it is `None`.
fn serve_once(response: Option<&'static str>) -> (String, mpsc::Receiver<Received>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            head.push_str(&line);
        }
        let length = head
            .lines()
            .find_map(|l| {
                let (name, value) = l.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        tx.send(Received { head, body }).unwrap();
        if let Some(response) = response {
            let mut stream = stream;
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    (address, rx)
}

fn ok(body: &'static str) -> Option<&'static str> {
    Some(Box::leak(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_boxed_str(),
    ))
}

/// Serves `responses.len()` connections in turn, one request each.
fn serve(responses: Vec<&'static str>) -> (String, mpsc::Receiver<Received>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for response in responses {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let length = head
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            tx.send(Received { head, body }).unwrap();
            let mut stream = stream;
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    (address, rx)
}

fn header<'a>(request: &'a Received, name: &str) -> Option<&'a str> {
    request.head.lines().find_map(|l| {
        let (n, v) = l.split_once(':')?;
        n.eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

fn transport(address: &str) -> HttpTransport {
    HttpTransport::new(address, Some("secret".into()), Duration::from_secs(2))
}

#[test]
fn get_sends_the_path_and_the_api_key() {
    let (address, rx) = serve_once(ok(r#"{"result":{}}"#));
    let body = transport(&address)
        .get("/printer/objects/query?webhooks")
        .unwrap();
    assert_eq!(body, br#"{"result":{}}"#);
    let request = rx.recv().unwrap();
    assert!(
        request
            .head
            .starts_with("GET /printer/objects/query?webhooks HTTP/1.1\r\n"),
        "{}",
        request.head
    );
    assert!(
        request
            .head
            .to_ascii_lowercase()
            .contains("x-api-key: secret")
    );
}

#[test]
fn post_sends_a_json_body() {
    let (address, rx) = serve_once(ok(r#"{"result":"ok"}"#));
    transport(&address)
        .post("/printer/print/start", &json!({"filename": "a.gcode"}))
        .unwrap();
    let request = rx.recv().unwrap();
    assert!(
        request
            .head
            .starts_with("POST /printer/print/start HTTP/1.1\r\n")
    );
    assert!(
        request
            .head
            .to_ascii_lowercase()
            .contains("content-type: application/json")
    );
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["filename"], "a.gcode");
}

#[test]
fn upload_sends_a_multipart_form_with_fields_and_a_file() {
    let (address, rx) = serve_once(ok(r#"{"result":{}}"#));
    transport(&address)
        .upload(
            "/server/files/upload",
            &[("root", "gcodes"), ("path", "terramold/staged")],
            "abc.gcode",
            b"G28\n",
        )
        .unwrap();
    let request = rx.recv().unwrap();
    assert!(
        request
            .head
            .starts_with("POST /server/files/upload HTTP/1.1\r\n")
    );
    assert!(request.head.contains("multipart/form-data; boundary="));
    let body = String::from_utf8(request.body).unwrap();
    assert!(body.contains("name=\"root\"\r\n\r\ngcodes\r\n"), "{body}");
    assert!(
        body.contains("name=\"path\"\r\n\r\nterramold/staged\r\n"),
        "{body}"
    );
    assert!(
        body.contains("name=\"file\"; filename=\"abc.gcode\""),
        "{body}"
    );
    assert!(body.contains("\r\n\r\nG28\n\r\n"), "{body}");
}

#[test]
fn an_error_status_is_reported_with_its_code() {
    let (address, _rx) = serve_once(Some(
        "HTTP/1.1 400 Bad Request\r\nContent-Length: 25\r\nConnection: close\r\n\r\nPrint already in progress",
    ));
    let err = transport(&address)
        .post("/printer/print/start", &json!({}))
        .unwrap_err();
    assert_eq!(
        err,
        TransportError::Status {
            code: 400,
            message: "Print already in progress".into()
        }
    );
}

#[test]
fn a_refused_connection_was_not_delivered() {
    let address = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let err = transport(&address)
        .post("/printer/print/start", &json!({}))
        .unwrap_err();
    assert!(matches!(err, TransportError::NotDelivered(_)), "{err:?}");
}

#[test]
fn a_request_without_an_answer_may_have_been_delivered() {
    let (address, rx) = serve_once(None);
    let err = transport(&address)
        .post("/printer/print/start", &json!({}))
        .unwrap_err();
    assert!(rx.recv().is_ok(), "the server received the request");
    assert!(matches!(err, TransportError::NoAnswer(_)), "{err:?}");
}

#[test]
fn put_sends_the_raw_body_with_headers() {
    let (address, rx) = serve_once(Some(
        "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ));
    transport(&address)
        .put(
            "/api/v1/files/usb/a.gcode",
            &[("Overwrite", "?0"), ("Print-After-Upload", "?0")],
            b"G28\n",
        )
        .unwrap();
    let request = rx.recv().unwrap();
    assert!(
        request
            .head
            .starts_with("PUT /api/v1/files/usb/a.gcode HTTP/1.1\r\n")
    );
    assert_eq!(header(&request, "overwrite"), Some("?0"));
    assert_eq!(header(&request, "print-after-upload"), Some("?0"));
    assert_eq!(
        header(&request, "content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(request.body, b"G28\n");
}

#[test]
fn delete_sends_a_delete_request() {
    let (address, rx) = serve_once(Some(
        "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ));
    transport(&address).delete("/api/v1/job/42").unwrap();
    assert!(
        rx.recv()
            .unwrap()
            .head
            .starts_with("DELETE /api/v1/job/42 HTTP/1.1\r\n")
    );
}

#[test]
fn answers_a_digest_challenge_and_retries_once() {
    let (address, rx) = serve(vec![
        "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"Printer API\", nonce=\"abc123\", qop=\"auth\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    ]);
    let mut t = HttpTransport::with_digest(&address, "maker", "secret", Duration::from_secs(2));
    assert_eq!(t.get("/api/v1/status").unwrap(), b"{}");

    let first = rx.recv().unwrap();
    assert!(header(&first, "authorization").is_none());
    let second = rx.recv().unwrap();
    let auth = header(&second, "authorization").expect("the retry is authorised");
    assert!(auth.starts_with("Digest "), "{auth}");
    for part in [
        "username=\"maker\"",
        "realm=\"Printer API\"",
        "nonce=\"abc123\"",
        "uri=\"/api/v1/status\"",
        "qop=auth",
        "nc=00000001",
    ] {
        assert!(auth.contains(part), "{part} missing in {auth}");
    }
    assert!(auth.contains("response=\""), "{auth}");
}

#[test]
fn a_rejected_digest_is_reported_as_an_error_status() {
    let challenge = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"r\", nonce=\"n\", qop=\"auth\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (address, _rx) = serve(vec![challenge, challenge]);
    let mut t = HttpTransport::with_digest(&address, "maker", "wrong", Duration::from_secs(2));
    assert!(matches!(
        t.post("/api/v1/files/usb/a.gcode", &json!(null)),
        Err(TransportError::Status { code: 401, .. })
    ));
}

#[test]
fn a_raw_post_sends_the_bytes_as_they_are() {
    let (address, rx) = serve_once(ok(r#"{"err":0}"#));
    let answer = transport(&address)
        .post_bytes(
            "/rr_upload?name=0%3A%2Fgcodes%2Fa.gcode",
            &[("X-Session-Key", "7")],
            b"G28\n",
        )
        .unwrap();
    assert_eq!(answer, br#"{"err":0}"#);
    let request = rx.recv().unwrap();
    assert!(
        request
            .head
            .starts_with("POST /rr_upload?name=0%3A%2Fgcodes%2Fa.gcode HTTP/1.1\r\n")
    );
    assert_eq!(header(&request, "x-session-key"), Some("7"));
    assert_eq!(request.body, b"G28\n");
}

#[test]
fn a_content_type_among_the_headers_wins() {
    let (address, rx) = serve_once(ok(r#"{"code":0}"#));
    transport(&address)
        .post_bytes(
            "/uploadGcode",
            &[("Content-Type", "multipart/form-data; boundary=b")],
            b"--b--\r\n",
        )
        .unwrap();
    let request = rx.recv().unwrap();
    assert_eq!(
        header(&request, "content-type"),
        Some("multipart/form-data; boundary=b")
    );
    assert_eq!(
        request.head.matches("ontent-").count(),
        2,
        "one type, one length"
    );
}
