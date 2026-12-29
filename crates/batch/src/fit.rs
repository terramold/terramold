//! Whether a recipe's intent can hold on a machine.

use serde_json::{Map, Value};

/// The thinnest FDM layer, as a fraction of the nozzle diameter.
const MIN_LAYER_FRACTION: f64 = 0.25;
/// The thickest FDM layer, as a fraction of the nozzle diameter.
const MAX_LAYER_FRACTION: f64 = 0.8;

/// Checks the author's `intent` against a machine's own `settings`, and
/// says why it cannot hold.
///
/// Today it checks the FDM layer height against the nozzle diameter: a layer
/// between a quarter and four fifths of the nozzle is printable.
pub fn check_intent(
    intent: &Map<String, Value>,
    settings: &Map<String, Value>,
) -> Result<(), String> {
    let layer = intent.get("layerHeight").and_then(Value::as_f64);
    let nozzle = settings.get("nozzleDiameter").and_then(Value::as_f64);
    if let (Some(layer), Some(nozzle)) = (layer, nozzle) {
        let (min, max) = (nozzle * MIN_LAYER_FRACTION, nozzle * MAX_LAYER_FRACTION);
        if nozzle > 0.0 && !(min..=max).contains(&layer) {
            return Err(format!(
                "cannot keep layerHeight {layer} mm with a {nozzle} mm nozzle (from {min:.2} to {max:.2} mm)"
            ));
        }
    }
    Ok(())
}
