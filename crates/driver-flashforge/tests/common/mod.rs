//! An in-memory FlashForge printer that answers its LAN-mode HTTP API
//! (port 8898) like the Adventurer 5M firmware.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use terramold_driver_flashforge::{Transport, TransportError};

pub const SERIAL: &str = "SNMOMC9900001";
pub const CHECK_CODE: &str = "a1b2c3d4";

#[derive(Debug, Default)]
pub struct FakeFlashForge {
    pub files: BTreeMap<String, Vec<u8>>,
    pub status: String,
    pub file: String,
    pub progress: f64,
    pub requests: Vec<String>,
    pub prints: Vec<String>,
    pub controls: Vec<String>,
    pub reachable: bool,
    pub upload_headers: Vec<(String, String)>,
}

impl FakeFlashForge {
    pub fn new() -> Self {
        Self {
            status: "ready".into(),
            reachable: true,
            ..Self::default()
        }
    }

    fn reply(code: i64, extra: Value) -> Result<Vec<u8>, TransportError> {
        let mut body =
            json!({ "code": code, "message": if code == 0 { "Success" } else { "Error" } });
        if let (Some(map), Value::Object(extra)) = (body.as_object_mut(), extra) {
            map.extend(extra);
        }
        Ok(body.to_string().into_bytes())
    }
}

impl Transport for FakeFlashForge {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        self.requests.push(path.to_owned());
        Err(TransportError::Status {
            code: 404,
            message: String::new(),
        })
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        self.requests.push(path.to_owned());
        if !self.reachable {
            return Err(TransportError::NotDelivered("connection refused".into()));
        }
        if body["serialNumber"] != SERIAL || body["checkCode"] != CHECK_CODE {
            return Self::reply(1, json!({}));
        }
        match path {
            "/detail" => Self::reply(
                0,
                json!({ "detail": {
                    "status": self.status,
                    "printFileName": self.file,
                    "printProgress": self.progress,
                }}),
            ),
            "/gcodeList" => Self::reply(
                0,
                json!({ "gcodeList": self.files.keys().collect::<Vec<_>>() }),
            ),
            "/printGcode" => {
                let name = body["fileName"].as_str().unwrap_or_default().to_owned();
                if self.status != "ready" && self.status != "completed" && self.status != "cancel" {
                    return Self::reply(2, json!({}));
                }
                if !self.files.contains_key(&name) {
                    return Self::reply(3, json!({}));
                }
                self.prints.push(name.clone());
                self.file = name;
                self.status = "printing".into();
                self.progress = 0.0;
                Self::reply(0, json!({}))
            }
            "/control" => {
                let action = body["payload"]["args"]["action"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                assert_eq!(body["payload"]["cmd"], "jobCtl_cmd");
                self.status = match action.as_str() {
                    "pause" => "pause".into(),
                    "continue" => "printing".into(),
                    "cancel" => "cancel".into(),
                    _ => self.status.clone(),
                };
                self.controls.push(action);
                Self::reply(0, json!({}))
            }
            _ => Err(TransportError::Status {
                code: 404,
                message: String::new(),
            }),
        }
    }

    fn upload(
        &mut self,
        path: &str,
        _: &[(&str, &str)],
        _: &str,
        _: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.requests.push(path.to_owned());
        Err(TransportError::Status {
            code: 404,
            message: String::new(),
        })
    }

    fn post_bytes(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.requests.push(path.to_owned());
        if !self.reachable {
            return Err(TransportError::NotDelivered("connection refused".into()));
        }
        assert_eq!(path, "/uploadGcode");
        self.upload_headers = headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let header = |name: &str| headers.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
        if header("serialNumber") != Some(SERIAL) || header("checkCode") != Some(CHECK_CODE) {
            return Self::reply(1, json!({}));
        }
        // Take the file out of the multipart body.
        let content_type = header("Content-Type").unwrap();
        let boundary = content_type.split("boundary=").nth(1).unwrap();
        let text = body;
        let start = find(text, b"\r\n\r\n").unwrap() + 4;
        let end = find(text, format!("\r\n--{boundary}--").as_bytes()).unwrap();
        let head = String::from_utf8_lossy(&text[..start]).into_owned();
        assert!(head.contains("name=\"gcodeFile\""), "{head}");
        let name = head
            .split("filename=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_owned();
        assert_eq!(header("fileSize"), Some((end - start).to_string().as_str()));
        self.files.insert(name, text[start..end].to_vec());
        Self::reply(0, json!({}))
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
