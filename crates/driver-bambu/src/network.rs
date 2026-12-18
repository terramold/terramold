//! The link to a real printer: MQTT over TLS on port 8883 for reports and
//! commands, implicit FTPS on port 990 for files.
//!
//! The printer presents a certificate of its own, not one a public
//! authority signed. The link pins it: the first connection records its
//! SHA-256 fingerprint (see [`LanLink::fingerprint`]) and the site keeps it;
//! later connections refuse any other certificate.

use std::io::Cursor;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use rumqttc::{Client, Event, MqttOptions, Packet, QoS, TlsConfiguration, Transport};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use suppaftp::types::FileType;
use suppaftp::{RustlsConnector, RustlsFtpStream};

use crate::{Link, LinkError};

/// How long to wait for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How to reach one printer.
#[derive(Clone, PartialEq, Eq)]
pub struct LanSettings {
    /// The printer's address on the local network.
    pub host: String,
    /// Its serial number, shown in its settings.
    pub serial: String,
    /// The LAN access code shown on its screen.
    pub access_code: String,
    /// The fingerprint of its certificate, once known.
    pub certificate_sha256: Option<String>,
}

impl std::fmt::Debug for LanSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanSettings")
            .field("host", &self.host)
            .field("serial", &self.serial)
            .field("certificate_sha256", &self.certificate_sha256)
            .finish_non_exhaustive()
    }
}

/// The SHA-256 fingerprint of a DER certificate, as lowercase hex.
pub fn fingerprint(der: &[u8]) -> String {
    hex::encode(Sha256::digest(der))
}

/// Adds the fields of `update` to `into`, object by object. Some printers
/// send only what changed since their last report.
pub fn merge(into: &mut Value, update: Value) {
    match (into, update) {
        (Value::Object(target), Value::Object(fields)) => {
            for (key, value) in fields {
                merge(target.entry(key).or_insert(Value::Null), value);
            }
        }
        (slot, value) => *slot = value,
    }
}

#[derive(Debug)]
struct Pinned {
    pin: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let seen = fingerprint(end_entity.as_ref());
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(seen.clone());
        match &self.pin {
            Some(pin) if !pin.eq_ignore_ascii_case(&seen) => Err(rustls::Error::General(format!(
                "the printer presented another certificate ({seen})"
            ))),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The *ring* provider. Printers offer no post-quantum key exchange, which
/// is why rustls now prefers another provider, and *ring* needs no C
/// toolchain to build on the computers the agent runs on.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn tls(pin: Option<String>, seen: Arc<Mutex<Option<String>>>) -> Result<Arc<ClientConfig>, String> {
    let provider = provider();
    let verifier = Pinned {
        pin,
        seen,
        provider: Arc::clone(&provider),
    };
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

#[derive(Debug, Default)]
struct Shared {
    report: Value,
    connected: bool,
    problem: Option<String>,
}

/// A printer on the local network.
pub struct LanLink {
    settings: LanSettings,
    client: Client,
    tls: Arc<ClientConfig>,
    shared: Arc<Mutex<Shared>>,
    seen: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for LanLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanLink")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LanLink {
    /// Connects to the printer and keeps listening to its reports in the
    /// background, reconnecting when the connection drops.
    pub fn connect(settings: LanSettings) -> Result<Self, LinkError> {
        let seen = Arc::new(Mutex::new(None));
        let tls = tls(settings.certificate_sha256.clone(), Arc::clone(&seen))
            .map_err(LinkError::Unreachable)?;

        let mut options = MqttOptions::new("terramold-agent", settings.host.clone(), 8883);
        options
            .set_credentials("bblp", settings.access_code.clone())
            .set_keep_alive(Duration::from_secs(30))
            .set_transport(Transport::Tls(TlsConfiguration::Rustls(Arc::clone(&tls))));
        let (client, mut connection) = Client::new(options, 16);

        let shared = Arc::new(Mutex::new(Shared::default()));
        let report_topic = format!("device/{}/report", settings.serial);
        let request_topic = format!("device/{}/request", settings.serial);
        let (listener, background) = (client.clone(), Arc::clone(&shared));
        thread::Builder::new()
            .name(format!("bambu-{}", settings.serial))
            .spawn(move || {
                for event in connection.iter() {
                    match event {
                        Ok(Event::Incoming(Packet::ConnAck(_))) => {
                            lock(&background).connected = true;
                            let _ = listener.try_subscribe(report_topic.clone(), QoS::AtMostOnce);
                            let pushall = json!({ "pushing": {
                                "sequence_id": "0", "command": "pushall",
                                "version": 1, "push_target": 1
                            }});
                            let _ = listener.try_publish(
                                request_topic.clone(),
                                QoS::AtMostOnce,
                                false,
                                pushall.to_string(),
                            );
                        }
                        Ok(Event::Incoming(Packet::Publish(message)))
                            if message.topic == report_topic =>
                        {
                            if let Ok(update) = serde_json::from_slice::<Value>(&message.payload) {
                                merge(&mut lock(&background).report, update);
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            {
                                let mut state = lock(&background);
                                state.connected = false;
                                state.problem = Some(e.to_string());
                            }
                            thread::sleep(Duration::from_secs(5));
                        }
                    }
                }
            })
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;

        Ok(Self {
            settings,
            client,
            tls,
            shared,
            seen,
        })
    }

    /// The fingerprint of the certificate the printer presented, to keep
    /// and pin from then on.
    pub fn fingerprint(&self) -> Option<String> {
        lock(&self.seen).clone()
    }

    fn connected(&self) -> Result<(), LinkError> {
        let state = lock(&self.shared);
        if state.connected {
            Ok(())
        } else {
            Err(LinkError::Unreachable(
                state
                    .problem
                    .clone()
                    .unwrap_or_else(|| "not connected yet".into()),
            ))
        }
    }
}

impl Link for LanLink {
    fn report(&mut self) -> Result<Value, LinkError> {
        self.connected()?;
        let report = lock(&self.shared).report.clone();
        if report.get("print").is_none() {
            return Err(LinkError::Unreachable("no report yet".into()));
        }
        Ok(report)
    }

    fn request(&mut self, payload: &Value) -> Result<(), LinkError> {
        self.connected()
            .map_err(|e| LinkError::NotDelivered(e.to_string()))?;
        let topic = format!("device/{}/request", self.settings.serial);
        self.client
            .try_publish(topic, QoS::AtLeastOnce, false, payload.to_string())
            .map_err(|e| LinkError::Lost(e.to_string()))
    }

    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError> {
        let failed = |e: String| LinkError::NotDelivered(e);
        let address = (self.settings.host.as_str(), 990)
            .to_socket_addrs()
            .map_err(|e| failed(e.to_string()))?
            .next()
            .ok_or_else(|| failed("no address".into()))?;
        let stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
            .map_err(|e| failed(e.to_string()))?;
        let connector = RustlsConnector::from(Arc::clone(&self.tls));
        let mut ftp = RustlsFtpStream::connect_secure_implicit_with_stream(
            stream,
            connector,
            &self.settings.serial,
        )
        .map_err(|e| failed(e.to_string()))?;
        ftp.login("bblp", self.settings.access_code.as_str())
            .map_err(|e| failed(e.to_string()))?;
        ftp.transfer_type(FileType::Binary)
            .map_err(|e| failed(e.to_string()))?;
        ftp.put_file(name, &mut Cursor::new(bytes))
            .map_err(|e| failed(e.to_string()))?;
        let _ = ftp.quit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_report_updates_only_what_changed() {
        let mut report = json!({ "print": { "gcode_state": "RUNNING", "mc_percent": 10, "ams": { "tray_now": "1" } } });
        merge(&mut report, json!({ "print": { "mc_percent": 11 } }));
        assert_eq!(
            report,
            json!({ "print": { "gcode_state": "RUNNING", "mc_percent": 11, "ams": { "tray_now": "1" } } })
        );
    }

    #[test]
    fn a_fingerprint_is_the_sha256_of_the_certificate() {
        assert_eq!(
            fingerprint(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_pinned_printer_refuses_another_certificate() {
        let seen = Arc::new(Mutex::new(None));
        let verifier = Pinned {
            pin: Some(fingerprint(b"expected")),
            seen: Arc::clone(&seen),
            provider: provider(),
        };
        let name = ServerName::try_from("01S00A000000000").unwrap();
        let other = CertificateDer::from(b"other".to_vec());
        assert!(
            verifier
                .verify_server_cert(&other, &[], &name, &[], UnixTime::now())
                .is_err()
        );
        assert_eq!(lock(&seen).clone(), Some(fingerprint(b"other")));

        let expected = CertificateDer::from(b"expected".to_vec());
        assert!(
            verifier
                .verify_server_cert(&expected, &[], &name, &[], UnixTime::now())
                .is_ok()
        );
    }
}
