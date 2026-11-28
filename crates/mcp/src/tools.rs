//! The tools the server offers and their input schemas.
//!
//! No tool starts work. The agent starts a Job only through a start permit,
//! when it holds the machine's lease and every precondition is met.

use serde_json::{Value, json};

const READ_ONLY: [&str; 6] = [
    "list_machines",
    "get_machine",
    "list_jobs",
    "get_job",
    "list_operator_tasks",
    "list_approvals",
];

const CHANGES: [&str; 4] = [
    "submit_job",
    "cancel_job",
    "complete_operator_task",
    "resolve_unknown_job",
];

/// Whether a tool exists.
pub(crate) fn exists(name: &str) -> bool {
    is_read_only(name) || CHANGES.contains(&name)
}

/// Whether a tool only reads state.
pub(crate) fn is_read_only(name: &str) -> bool {
    READ_ONLY.contains(&name)
}

fn name_only(description: &str) -> Value {
    json!({
        "type": "object",
        "properties": { "name": { "type": "string", "description": description } },
        "required": ["name"],
        "additionalProperties": false
    })
}

fn no_arguments() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn tool(name: &str, title: &str, description: &str, schema: Value, hints: Value) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": schema,
        "annotations": hints
    })
}

/// The definitions returned by `tools/list`.
pub(crate) fn definitions() -> Vec<Value> {
    let read = json!({ "readOnlyHint": true, "openWorldHint": false });
    vec![
        tool(
            "list_machines",
            "List machines",
            "Lists every machine of the site with its phase, conditions and lease.",
            no_arguments(),
            read.clone(),
        ),
        tool(
            "get_machine",
            "Get a machine",
            "Returns one machine with its phase, conditions, lease and safety limits.",
            name_only("Name of the machine."),
            read.clone(),
        ),
        tool(
            "list_jobs",
            "List jobs",
            "Lists Jobs with their phase, progress and attempts, optionally for one machine.",
            json!({
                "type": "object",
                "properties": {
                    "machine": { "type": "string", "description": "Only Jobs for this machine." }
                },
                "additionalProperties": false
            }),
            read.clone(),
        ),
        tool(
            "get_job",
            "Get a job",
            "Returns one Job with its phase, progress and every attempt.",
            name_only("Name of the Job."),
            read.clone(),
        ),
        tool(
            "list_operator_tasks",
            "List operator tasks",
            "Lists open operator tasks. Tasks marked requiresPerson can only be done by a \
             person at the machine.",
            no_arguments(),
            read.clone(),
        ),
        tool(
            "list_approvals",
            "List approvals",
            "Lists requests that wait, or waited, for a person to confirm them.",
            no_arguments(),
            read,
        ),
        tool(
            "submit_job",
            "Submit a job",
            "Queues a Job on a machine. The input is checked against its digest and the \
             machine's safety limits. The Job starts only when the agent holds the lease and \
             every precondition is met. The site's policy may require a person to confirm it.",
            json!({
                "type": "object",
                "properties": {
                    "machine": { "type": "string", "description": "Machine that runs the Job." },
                    "name": { "type": "string", "description": "Unique name of the Job." },
                    "process": { "type": "string", "description": "Process profile, such as fdm." },
                    "input": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "uri": { "type": "string" },
                            "digest": { "type": "string", "pattern": "^sha256:[0-9a-f]{64}$" },
                            "mediaType": { "type": "string" }
                        },
                        "required": ["name", "uri", "digest", "mediaType"],
                        "additionalProperties": false
                    },
                    "preconditions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Extra conditions that must be true before the start."
                    },
                    "retryPolicy": {
                        "type": "object",
                        "properties": {
                            "maxAttempts": { "type": "integer", "minimum": 1 },
                            "retryOn": { "type": "array", "items": { "type": "string" } }
                        },
                        "required": ["maxAttempts", "retryOn"],
                        "additionalProperties": false
                    }
                },
                "required": ["machine", "name", "process", "input"],
                "additionalProperties": false
            }),
            json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false }),
        ),
        tool(
            "cancel_job",
            "Cancel a job",
            "Cancels a Job. A running attempt is stopped by the machine's driver.",
            name_only("Name of the Job."),
            json!({ "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false }),
        ),
        tool(
            "complete_operator_task",
            "Complete an operator task",
            "Marks an operator task done and sets the conditions it satisfies. Tasks that \
             assert a physical fact are refused: a person must do them.",
            name_only("Name of the task."),
            json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }),
        ),
        tool(
            "resolve_unknown_job",
            "Resolve an unknown job",
            "Resolves a Job whose outcome is unknown after someone checked the machine. \
             Only a person may declare that an attempt had no physical effect.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Name of the Job." },
                    "resolution": {
                        "type": "string",
                        "enum": ["NoPhysicalEffect", "Succeeded", "Failed", "Cancelled"]
                    }
                },
                "required": ["name", "resolution"],
                "additionalProperties": false
            }),
            json!({ "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }),
        ),
    ]
}
