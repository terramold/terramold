//! Jobs change phase only through legal transitions and track attempts.

use terramold_model::lifecycle::Actor;
use terramold_model::{Input, Job, JobPhase, RetryPolicy};

fn job() -> Job {
    Job::new(
        "bracket",
        "fdm",
        Input::new(
            "toolpath",
            "mem://bracket.gcode",
            "sha256:00",
            "text/x-gcode",
        ),
    )
}

#[test]
fn a_new_job_is_pending_with_no_attempts() {
    let job = job();
    assert_eq!(job.status.phase, JobPhase::Pending);
    assert!(job.status.attempts.is_empty());
    assert_eq!(job.retry_policy, RetryPolicy::default());
    assert_eq!(job.retry_policy.max_attempts, 1);
}

#[test]
fn transition_applies_legal_changes() {
    let mut job = job();
    job.transition(JobPhase::Scheduled, Actor::Agent).unwrap();
    assert_eq!(job.status.phase, JobPhase::Scheduled);
}

#[test]
fn transition_refuses_illegal_changes_and_keeps_the_phase() {
    let mut job = job();
    let err = job.transition(JobPhase::Running, Actor::Agent).unwrap_err();
    assert_eq!(err.from, JobPhase::Pending);
    assert_eq!(err.to, JobPhase::Running);
    assert_eq!(job.status.phase, JobPhase::Pending);
}

#[test]
fn retry_is_allowed_only_for_listed_reasons_and_remaining_attempts() {
    let mut job = job();
    job.retry_policy = RetryPolicy {
        max_attempts: 2,
        retry_on: vec!["AdhesionFailure".into()],
    };
    job.status
        .attempts
        .push(terramold_model::Attempt::new("a-1".into(), "m"));
    assert!(job.may_retry("AdhesionFailure"));
    assert!(!job.may_retry("NozzleClog"));
    job.status
        .attempts
        .push(terramold_model::Attempt::new("a-2".into(), "m"));
    assert!(!job.may_retry("AdhesionFailure"));
}

#[test]
fn serializes_field_names_in_camel_case_like_the_spec() {
    let mut j = job();
    j.retry_policy = RetryPolicy {
        max_attempts: 2,
        retry_on: vec!["AdhesionFailure".into()],
    };
    let value = serde_json::to_value(&j).unwrap();
    assert_eq!(value["input"]["mediaType"], "text/x-gcode");
    assert_eq!(value["retryPolicy"]["maxAttempts"], 2);
    assert_eq!(value["retryPolicy"]["retryOn"][0], "AdhesionFailure");
    assert_eq!(value["status"]["phase"], "Pending");
    assert!(value["status"].get("completionTime").is_some());

    let back: Job = serde_json::from_value(value).unwrap();
    assert_eq!(back, j);
}
