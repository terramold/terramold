//! The Wi-Fi setup page. A new adapter opens its own network,
//! `Terramold-XXXX`; a phone that joins it gets this one form, and the
//! adapter then joins the person's network. Nothing else is asked.

/// The Wi-Fi network the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiSettings {
    /// The network name, 1 to 32 bytes.
    pub ssid: String,
    /// The passphrase: empty for an open network, else 8 to 63 characters.
    pub password: String,
}

/// Why the form was not accepted, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupError(pub &'static str);

/// The name of the adapter's own network, from its serial number.
pub fn setup_network(serial: &str) -> String {
    let tail: String = serial
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("Terramold-{}", tail.to_uppercase())
}

fn decode(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut it = value.bytes();
    while let Some(b) = it.next() {
        match b {
            b'+' => bytes.push(b' '),
            b'%' => {
                let hex = [it.next()?, it.next()?];
                bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
            }
            other => bytes.push(other),
        }
    }
    String::from_utf8(bytes).ok()
}

/// Reads the posted form (`application/x-www-form-urlencoded`).
pub fn parse_form(body: &[u8]) -> Result<WifiSettings, SetupError> {
    let body = std::str::from_utf8(body).map_err(|_| SetupError("The form could not be read."))?;
    let mut ssid = None;
    let mut password = String::new();
    for pair in body.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = decode(value).ok_or(SetupError("The form could not be read."))?;
        match key {
            "ssid" => ssid = Some(value),
            "password" => password = value,
            _ => {}
        }
    }
    let ssid = ssid.unwrap_or_default();
    if ssid.is_empty() || ssid.len() > 32 {
        return Err(SetupError("Choose a Wi-Fi network."));
    }
    if !password.is_empty() && !(8..=63).contains(&password.chars().count()) {
        return Err(SetupError("A Wi-Fi password has 8 to 63 characters."));
    }
    Ok(WifiSettings { ssid, password })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_form() {
        let s = parse_form(b"ssid=Oficina+do+Caio&password=p%40ss%20word").unwrap();
        assert_eq!(s.ssid, "Oficina do Caio");
        assert_eq!(s.password, "p@ss word");
        assert_eq!(parse_form(b"ssid=Open").unwrap().password, "");
    }

    #[test]
    fn refuses_what_wifi_cannot_take() {
        assert!(parse_form(b"password=12345678").is_err());
        assert!(parse_form(b"ssid=x&password=short").is_err());
        assert!(parse_form(format!("ssid={}", "a".repeat(33)).as_bytes()).is_err());
        assert!(parse_form(b"ssid=%zz").is_err());
    }

    #[test]
    fn names_its_own_network_after_its_serial() {
        assert_eq!(setup_network("tma-01-7f3c"), "Terramold-7F3C");
    }
}
