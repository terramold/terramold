//! Parts and Batches as specification documents (`terramold.com/v1alpha1`),
//! read into this crate's types and written back.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use terramold_model::{Control, Input};

use crate::{
    Batch, BatchItem, BatchPhase, BatchStatus, JobState, OnFailure, Part, Prepared, Recipe,
};

const API_VERSION: &str = "terramold.com/v1alpha1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    api_version: String,
    kind: String,
    metadata: Metadata,
    spec: Value,
}

#[derive(Deserialize)]
struct Metadata {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    uri: String,
    digest: String,
    media_type: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObjectRef {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct LabelSelector {
    #[serde(default)]
    match_labels: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompatibleWith {
    machine_ref: Option<ObjectRef>,
    machine_selector: Option<LabelSelector>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreparedDoc {
    compatible_with: CompatibleWith,
    uri: String,
    digest: String,
    media_type: String,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecipeDoc {
    name: String,
    process: String,
    file: File,
    preparer: String,
    version: Option<String>,
    material_preset: Option<String>,
    #[serde(default = "one")]
    copies_per_run: u32,
    run_seconds: Option<f64>,
    #[serde(default)]
    intent: Map<String, Value>,
    #[serde(default)]
    machine_bound: Vec<String>,
    #[serde(default)]
    prepared: Vec<PreparedDoc>,
}

#[derive(Deserialize)]
struct PartSpec {
    recipes: Vec<RecipeDoc>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemDoc {
    part_ref: ObjectRef,
    quantity: u32,
    #[serde(default)]
    recipes: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchSpec {
    items: Vec<ItemDoc>,
    #[serde(default)]
    machine_selector: LabelSelector,
    #[serde(default)]
    on_failure: OnFailure,
    #[serde(default)]
    control: Control,
}

fn envelope(doc: &Value, kind: &str) -> Result<Envelope, String> {
    let env: Envelope =
        serde_json::from_value(doc.clone()).map_err(|e| format!("not a document: {e}"))?;
    if env.api_version != API_VERSION {
        return Err(format!(
            "apiVersion {} is not {API_VERSION}",
            env.api_version
        ));
    }
    if env.kind != kind {
        return Err(format!("kind {} is not {kind}", env.kind));
    }
    Ok(env)
}

fn checked_digest(digest: &str) -> Result<String, String> {
    let hex = digest
        .strip_prefix("sha256:")
        .ok_or_else(|| format!("digest {digest} is not sha256"))?;
    if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("digest {digest} is not sha256"));
    }
    Ok(digest.to_owned())
}

/// Reads a Part document.
pub fn part_from_document(doc: &Value) -> Result<Part, String> {
    let env = envelope(doc, "Part")?;
    let spec: PartSpec =
        serde_json::from_value(env.spec).map_err(|e| format!("Part {}: {e}", env.metadata.name))?;
    let mut recipes = Vec::with_capacity(spec.recipes.len());
    for r in spec.recipes {
        let mut prepared = Vec::with_capacity(r.prepared.len());
        for p in r.prepared {
            prepared.push(Prepared {
                machine: p.compatible_with.machine_ref.map(|m| m.name),
                labels: p
                    .compatible_with
                    .machine_selector
                    .map(|s| s.match_labels)
                    .unwrap_or_default(),
                input: Input::new(&r.name, &p.uri, &checked_digest(&p.digest)?, &p.media_type),
            });
        }
        recipes.push(Recipe {
            file: Input::new(
                &r.name,
                &r.file.uri,
                &checked_digest(&r.file.digest)?,
                &r.file.media_type,
            ),
            name: r.name,
            process: r.process,
            preparer: r.preparer,
            version: r.version,
            material_preset: r.material_preset,
            copies_per_run: r.copies_per_run.max(1),
            run_seconds: r.run_seconds,
            intent: r.intent,
            machine_bound: r.machine_bound,
            prepared,
        });
    }
    Ok(Part {
        name: env.metadata.name,
        recipes,
    })
}

/// Reads a Batch document. Its status starts fresh: the agent keeps its own.
pub fn batch_from_document(doc: &Value) -> Result<Batch, String> {
    let env = envelope(doc, "Batch")?;
    let spec: BatchSpec = serde_json::from_value(env.spec)
        .map_err(|e| format!("Batch {}: {e}", env.metadata.name))?;
    let items = spec
        .items
        .into_iter()
        .map(|i| BatchItem {
            part: i.part_ref.name,
            quantity: i.quantity,
            recipes: i.recipes,
        })
        .collect();
    let mut batch = Batch::new(&env.metadata.name, items);
    batch.machine_selector = spec.machine_selector.match_labels;
    batch.on_failure = spec.on_failure;
    batch.control = spec.control;
    Ok(batch)
}

/// Writes a Batch status in the specification's shape. A finished Batch
/// needs `completion_time`, in seconds since the Unix epoch.
pub fn status_document(status: &BatchStatus, completion_time: Option<u64>) -> Value {
    let items: Vec<Value> = status
        .items
        .iter()
        .map(|i| {
            json!({
                "partRef": { "name": i.part },
                "requested": i.requested,
                "running": i.running,
                "made": i.made,
                "failed": i.failed,
            })
        })
        .collect();
    let jobs: Vec<Value> = status
        .jobs
        .iter()
        .filter(|j| j.state != JobState::Withdrawn)
        .map(|j| json!({ "name": j.name }))
        .collect();
    let mut doc = json!({
        "phase": status.phase,
        "items": items,
        "jobs": jobs,
    });
    if let Some(message) = &status.message {
        doc["message"] = json!(message);
    }
    let terminal = matches!(
        status.phase,
        BatchPhase::Succeeded | BatchPhase::Failed | BatchPhase::Cancelled
    );
    if let (true, Some(seconds)) = (terminal, completion_time) {
        doc["completionTime"] = json!(rfc3339(seconds));
    }
    doc
}

/// Seconds since the Unix epoch as an RFC 3339 UTC time.
pub fn rfc3339(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}
