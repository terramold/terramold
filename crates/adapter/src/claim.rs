//! How one agent claims an adapter.
//!
//! An adapter answers only the agent that claimed it. To claim it, a person
//! presses the button on the adapter and the agent asks for a key within
//! [`CLAIM_WINDOW`] seconds. Nobody types anything, and a device on the
//! same network cannot take the adapter without someone at the machine.

use sha2::{Digest, Sha256};

/// How long, in seconds, a press of the button allows a claim.
pub const CLAIM_WINDOW: f64 = 60.0;

/// Who may use the adapter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Claim {
    /// The SHA-256 of the key, as hexadecimal; `None` while unclaimed.
    key_hash: Option<String>,
    /// When the button was last pressed, on the adapter's clock.
    pressed_at: Option<f64>,
}

/// Why a claim was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimError {
    /// Nobody pressed the button in the last minute.
    PressTheButton,
}

fn hash(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

impl Claim {
    /// A claim restored from the hash the adapter stored.
    pub fn restore(key_hash: Option<String>) -> Self {
        Self {
            key_hash,
            pressed_at: None,
        }
    }

    /// The hash to store, so that the claim survives a restart.
    pub fn key_hash(&self) -> Option<&str> {
        self.key_hash.as_deref()
    }

    /// Whether an agent claimed the adapter.
    pub fn is_claimed(&self) -> bool {
        self.key_hash.is_some()
    }

    /// Records a press of the button.
    pub fn press(&mut self, now: f64) {
        self.pressed_at = Some(now);
    }

    /// Gives `key`, made from fresh random bytes by the caller, to the
    /// agent that asks while the button counts. A new claim replaces the
    /// old one, so a person can move an adapter to another computer.
    pub fn claim(&mut self, key: &str, now: f64) -> Result<(), ClaimError> {
        match self.pressed_at {
            Some(at) if now >= at && now - at <= CLAIM_WINDOW => {
                self.key_hash = Some(hash(key));
                self.pressed_at = None;
                Ok(())
            }
            _ => Err(ClaimError::PressTheButton),
        }
    }

    /// Whether `key` is the claimed key.
    pub fn allows(&self, key: &str) -> bool {
        self.key_hash.as_deref().is_some_and(|h| {
            let given = hash(key);
            // Same length always; compare every byte so timing tells nothing.
            h.bytes()
                .zip(given.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
        })
    }

    /// Forgets the claim, as after a long press at power-up.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_needs_a_recent_press() {
        let mut c = Claim::default();
        assert_eq!(c.claim("k", 0.0), Err(ClaimError::PressTheButton));
        c.press(10.0);
        assert_eq!(c.claim("k", 71.0), Err(ClaimError::PressTheButton));
        c.press(100.0);
        assert_eq!(c.claim("k", 130.0), Ok(()));
        assert!(c.allows("k"));
        assert!(!c.allows("other"));
    }

    #[test]
    fn a_press_allows_one_claim() {
        let mut c = Claim::default();
        c.press(0.0);
        c.claim("first", 1.0).unwrap();
        assert_eq!(c.claim("second", 2.0), Err(ClaimError::PressTheButton));
        assert!(c.allows("first"));
    }

    #[test]
    fn keeps_only_the_hash_and_restores_it() {
        let mut c = Claim::default();
        c.press(0.0);
        c.claim("secret", 0.0).unwrap();
        let stored = c.key_hash().unwrap().to_owned();
        assert!(!stored.contains("secret"));
        let restored = Claim::restore(Some(stored));
        assert!(restored.allows("secret"));
        assert!(!Claim::default().allows(""));
    }
}
