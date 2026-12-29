//! What a machine has loaded, such as the filament in each slot, and the
//! materials a Job needs (section 3.6 and profile P1.3 of the
//! specification).

use serde::{Deserialize, Serialize};

/// Who said what a slot holds. A person can be wrong in ways a sensor
/// reading cannot, so the source is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The driver read it from the machine, such as an AMS.
    #[default]
    Driver,
    /// An operator declared it.
    Operator,
}

/// One slot of a machine, such as a filament spool holder or a resin vat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    /// Its position, from 0.
    pub index: u32,
    /// The material type, such as `PLA`, `PETG` or `PA-CF`.
    pub material: String,
    /// Its colour, such as `#00AE42`, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Who said so.
    #[serde(default)]
    pub source: Source,
}

/// What a machine has loaded.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Loadout {
    /// Its slots.
    #[serde(default)]
    pub slots: Vec<Slot>,
}

/// A material a Job needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialNeed {
    /// The material type, such as `PLA`.
    pub material: String,
    /// The colour, when it matters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl Loadout {
    /// Whether every need is in a slot of its own.
    pub fn satisfies(&self, needs: &[MaterialNeed]) -> bool {
        let mut free: Vec<&Slot> = self.slots.iter().collect();
        needs.iter().all(|need| {
            let found = free.iter().position(|slot| fits(slot, need));
            found.map(|i| free.remove(i)).is_some()
        })
    }

    /// A loadout an operator declares by loading exactly `needs`.
    pub fn declared(needs: &[MaterialNeed]) -> Self {
        Self {
            slots: (0u32..)
                .zip(needs)
                .map(|(index, need)| Slot {
                    index,
                    material: need.material.clone(),
                    color: need.color.clone(),
                    source: Source::Operator,
                })
                .collect(),
        }
    }
}

fn fits(slot: &Slot, need: &MaterialNeed) -> bool {
    if !slot
        .material
        .trim()
        .eq_ignore_ascii_case(need.material.trim())
    {
        return false;
    }
    match (&need.color, &slot.color) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(wanted), Some(have)) => color(wanted) == color(have),
    }
}

/// A colour in one spelling: upper-case hexadecimal without `#`, short
/// forms such as `fff` widened; names are compared without case.
fn color(text: &str) -> String {
    let bare = text.trim().trim_start_matches('#').to_ascii_uppercase();
    let hex = bare.chars().all(|c| c.is_ascii_hexdigit());
    match bare.len() {
        3 if hex => bare.chars().flat_map(|c| [c, c]).collect(),
        8 if hex => bare[..6].to_owned(),
        _ => bare,
    }
}
