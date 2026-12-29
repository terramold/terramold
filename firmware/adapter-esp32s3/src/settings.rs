//! What the adapter keeps across restarts, in its NVS partition: the Wi-Fi
//! network and the hash of the key it was claimed with. Nothing else.

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use esp_idf_svc::sys::EspError;

const NAMESPACE: &str = "terramold";

/// The adapter's stored settings.
pub struct Settings {
    nvs: EspNvs<NvsDefault>,
}

impl Settings {
    /// Opens the settings.
    pub fn open(partition: EspDefaultNvsPartition) -> Result<Self, EspError> {
        Ok(Self {
            nvs: EspNvs::new(partition, NAMESPACE, true)?,
        })
    }

    fn get(&self, key: &str) -> Option<String> {
        let mut buf = [0u8; 128];
        self.nvs
            .get_str(key, &mut buf)
            .ok()
            .flatten()
            .map(str::to_owned)
    }

    /// The Wi-Fi network and password, once set up.
    pub fn wifi(&self) -> Option<(String, String)> {
        Some((self.get("ssid")?, self.get("password").unwrap_or_default()))
    }

    /// Stores the Wi-Fi network.
    pub fn set_wifi(&mut self, ssid: &str, password: &str) -> Result<(), EspError> {
        self.nvs.set_str("ssid", ssid)?;
        self.nvs.set_str("password", password)
    }

    /// The hash of the claimed key.
    pub fn key_hash(&self) -> Option<String> {
        self.get("key_hash")
    }

    /// Stores the hash of the claimed key.
    pub fn set_key_hash(&mut self, hash: Option<&str>) -> Result<(), EspError> {
        match hash {
            Some(h) => self.nvs.set_str("key_hash", h),
            None => self.nvs.remove("key_hash").map(drop),
        }
    }

    /// Forgets everything, as after holding the button at power-up.
    pub fn reset(&mut self) -> Result<(), EspError> {
        for key in ["ssid", "password", "key_hash"] {
            self.nvs.remove(key)?;
        }
        Ok(())
    }
}
