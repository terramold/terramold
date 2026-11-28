//! HTTP digest access authentication (RFC 7616) with MD5, as PrusaLink uses.

use std::time::{SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};

/// A digest challenge from a `WWW-Authenticate` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Challenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    qop_auth: bool,
}

impl Challenge {
    /// Parses a `Digest` challenge that uses MD5. Other schemes and
    /// algorithms are not supported.
    pub(crate) fn parse(header: &str) -> Option<Self> {
        let params = header.trim().strip_prefix("Digest")?;
        let mut realm = None;
        let mut nonce = None;
        let mut opaque = None;
        let mut qop_auth = false;
        for (key, value) in parameters(params) {
            match key.to_ascii_lowercase().as_str() {
                "realm" => realm = Some(value),
                "nonce" => nonce = Some(value),
                "opaque" => opaque = Some(value),
                "qop" => qop_auth = value.split(',').any(|q| q.trim() == "auth"),
                "algorithm" if !value.eq_ignore_ascii_case("MD5") => return None,
                _ => {}
            }
        }
        Some(Self {
            realm: realm?,
            nonce: nonce?,
            opaque,
            qop_auth,
        })
    }
}

/// Splits `key=value, key="quoted, value"` pairs.
fn parameters(input: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut rest = input.trim();
    while !rest.is_empty() {
        let Some((key, after)) = rest.split_once('=') else {
            break;
        };
        let key = key.trim().trim_start_matches(',').trim().to_owned();
        let after = after.trim_start();
        let (value, remainder) = if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            (&quoted[..end], quoted.get(end + 1..).unwrap_or(""))
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (after[..end].trim(), &after[end..])
        };
        pairs.push((key, value.to_owned()));
        rest = remainder.trim_start().trim_start_matches(',').trim_start();
    }
    pairs
}

/// A user name and password, and the last challenge they answer.
#[derive(Clone)]
pub(crate) struct Credentials {
    user: String,
    password: String,
    challenge: Option<Challenge>,
    count: u32,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl Credentials {
    pub(crate) fn new(user: &str, password: &str) -> Self {
        Self {
            user: user.to_owned(),
            password: password.to_owned(),
            challenge: None,
            count: 0,
        }
    }

    /// Answers this challenge from now on.
    pub(crate) fn accept(&mut self, challenge: Challenge) {
        self.challenge = Some(challenge);
        self.count = 0;
    }

    /// The `Authorization` header for a request, once a challenge is known.
    pub(crate) fn authorization(&mut self, method: &str, uri: &str) -> Option<String> {
        let challenge = self.challenge.as_ref()?;
        self.count += 1;
        let nc = format!("{:08x}", self.count);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let cnonce = md5_hex(&format!("{nanos}:{nc}:{}", challenge.nonce))[..16].to_owned();
        let response = response(
            &self.user,
            &self.password,
            challenge,
            method,
            uri,
            &nc,
            &cnonce,
        );
        let mut header = format!(
            "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{uri}\", algorithm=MD5, response=\"{response}\"",
            self.user, challenge.realm, challenge.nonce
        );
        if challenge.qop_auth {
            header.push_str(&format!(", qop=auth, nc={nc}, cnonce=\"{cnonce}\""));
        }
        if let Some(opaque) = &challenge.opaque {
            header.push_str(&format!(", opaque=\"{opaque}\""));
        }
        Some(header)
    }
}

fn response(
    user: &str,
    password: &str,
    challenge: &Challenge,
    method: &str,
    uri: &str,
    nc: &str,
    cnonce: &str,
) -> String {
    let ha1 = md5_hex(&format!("{user}:{}:{password}", challenge.realm));
    let ha2 = md5_hex(&format!("{method}:{uri}"));
    if challenge.qop_auth {
        md5_hex(&format!(
            "{ha1}:{}:{nc}:{cnonce}:auth:{ha2}",
            challenge.nonce
        ))
    } else {
        md5_hex(&format!("{ha1}:{}:{ha2}", challenge.nonce))
    }
}

fn md5_hex(input: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(input.as_bytes());
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of RFC 2617, section 3.5.
    #[test]
    fn computes_the_rfc_2617_example() {
        let challenge = Challenge::parse(
            "Digest realm=\"testrealm@host.com\", qop=\"auth,auth-int\", \
             nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", \
             opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"",
        )
        .unwrap();
        assert_eq!(challenge.realm, "testrealm@host.com");
        assert!(challenge.qop_auth);
        assert_eq!(
            challenge.opaque.as_deref(),
            Some("5ccc069c403ebaf9f0171e9517f40e41")
        );
        let response = response(
            "Mufasa",
            "Circle Of Life",
            &challenge,
            "GET",
            "/dir/index.html",
            "00000001",
            "0a4f113b",
        );
        assert_eq!(response, "6629fae49393a05397450978507c4ef1");
    }

    #[test]
    fn refuses_other_schemes_and_algorithms() {
        assert!(Challenge::parse("Basic realm=\"x\"").is_none());
        assert!(Challenge::parse("Digest realm=\"x\", nonce=\"n\", algorithm=SHA-256").is_none());
        assert!(
            Challenge::parse("Digest realm=\"x\"").is_none(),
            "nonce is required"
        );
    }

    #[test]
    fn counts_requests_under_one_challenge() {
        let mut credentials = Credentials::new("maker", "secret");
        assert!(credentials.authorization("GET", "/").is_none());
        credentials
            .accept(Challenge::parse("Digest realm=\"r\", nonce=\"n\", qop=\"auth\"").unwrap());
        assert!(
            credentials
                .authorization("GET", "/")
                .unwrap()
                .contains("nc=00000001")
        );
        assert!(
            credentials
                .authorization("GET", "/")
                .unwrap()
                .contains("nc=00000002")
        );
        assert!(!format!("{credentials:?}").contains("secret"));
    }
}
