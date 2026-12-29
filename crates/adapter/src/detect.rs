//! Recognises the firmware on the other end of the machine port from what
//! it says after a reset or a version query.

/// The firmware families the adapter drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// GRBL, grblHAL and FluidNC: CNC machines and lasers.
    Grbl,
    /// Marlin and other RepRap firmwares that answer `M115`.
    Marlin,
}

/// What the firmware told about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firmware {
    /// Its family.
    pub family: Family,
    /// Its name and version as it gave them, such as `Grbl 1.1h`.
    pub name: String,
}

/// The query to send after the port opens: a few newlines wake GRBL, which
/// greets on reset, and `M115` asks a RepRap firmware for its name.
pub const PROBE: &[u8] = b"\r\n\r\nM115\n";

/// Reads one line the firmware sent, or `None` when it tells nothing.
pub fn recognise(line: &str) -> Option<Firmware> {
    let line = line.trim();
    if let Some(rest) = line
        .strip_prefix("Grbl ")
        .or_else(|| line.strip_prefix("GrblHAL "))
    {
        let version = rest.split_whitespace().next().unwrap_or_default();
        let base = if line.starts_with("GrblHAL") {
            "GrblHAL"
        } else {
            "Grbl"
        };
        return Some(Firmware {
            family: Family::Grbl,
            name: format!("{base} {version}"),
        });
    }
    if line.contains("FluidNC") {
        return Some(Firmware {
            family: Family::Grbl,
            name: "FluidNC".into(),
        });
    }
    let name = line.split("FIRMWARE_NAME:").nth(1)?;
    let name = name
        .split(" SOURCE_CODE_URL:")
        .next()
        .and_then(|n| n.split(" PROTOCOL_VERSION:").next())
        .unwrap_or(name)
        .trim();
    Some(Firmware {
        family: Family::Marlin,
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_grbl_banners() {
        let f = recognise("Grbl 1.1h ['$' for help]").unwrap();
        assert_eq!(f.family, Family::Grbl);
        assert_eq!(f.name, "Grbl 1.1h");
        assert_eq!(
            recognise("GrblHAL 1.1f ['$' or '$HELP' for help]")
                .unwrap()
                .name,
            "GrblHAL 1.1f"
        );
        assert_eq!(
            recognise("[MSG:INFO: FluidNC v3.9.1]").unwrap().family,
            Family::Grbl
        );
    }

    #[test]
    fn recognises_reprap_firmwares() {
        let f = recognise(
            "FIRMWARE_NAME:Marlin 2.1.2.4 (Jul 1 2024) SOURCE_CODE_URL:github.com/MarlinFirmware/Marlin PROTOCOL_VERSION:1.0 MACHINE_TYPE:Ender-3",
        )
        .unwrap();
        assert_eq!(f.family, Family::Marlin);
        assert_eq!(f.name, "Marlin 2.1.2.4 (Jul 1 2024)");
        let p = recognise("FIRMWARE_NAME:Prusa-Firmware 3.14.1 based on Marlin FIRMWARE_URL:x")
            .unwrap();
        assert_eq!(p.family, Family::Marlin);
    }

    #[test]
    fn ignores_other_lines() {
        assert_eq!(recognise("ok"), None);
        assert_eq!(recognise("echo:busy: processing"), None);
        assert_eq!(recognise(""), None);
    }
}
