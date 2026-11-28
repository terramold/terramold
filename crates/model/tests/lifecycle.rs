//! The Job lifecycle must match the normative state machine published by
//! the specification and encode the guarantees of ADR 0001.

use std::collections::BTreeSet;

use serde_json::Value;
use terramold_model::JobPhase;
use terramold_model::lifecycle::{self, Actor, Requirement, TRANSITIONS};

const SPEC: &str = include_str!("../spec/job-lifecycle.json");

fn spec() -> Value {
    serde_json::from_str(SPEC).expect("spec lifecycle is valid JSON")
}

fn phase(name: &str) -> JobPhase {
    serde_json::from_value(Value::String(name.to_owned())).expect("known phase")
}

#[test]
fn phases_match_the_specification() {
    let spec = spec();
    let expected: BTreeSet<String> = spec["phases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().to_owned())
        .collect();
    let actual: BTreeSet<String> = JobPhase::ALL
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    assert_eq!(actual, expected);

    let terminal: BTreeSet<JobPhase> = spec["terminal"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| phase(p.as_str().unwrap()))
        .collect();
    for p in JobPhase::ALL {
        assert_eq!(p.is_terminal(), terminal.contains(&p), "{p:?}");
    }
}

#[test]
fn transitions_match_the_specification() {
    let expected: BTreeSet<(String, String, Vec<String>, Vec<String>)> = spec()["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let list = |key: &str| {
                let mut v: Vec<String> = t[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_owned())
                    .collect();
                v.sort();
                v
            };
            (
                t["from"].as_str().unwrap().to_owned(),
                t["to"].as_str().unwrap().to_owned(),
                list("by"),
                list("requires"),
            )
        })
        .collect();
    let actual: BTreeSet<(String, String, Vec<String>, Vec<String>)> = TRANSITIONS
        .iter()
        .map(|t| {
            let mut by: Vec<String> = t.by.iter().map(|a| a.as_str().to_owned()).collect();
            by.sort();
            let mut requires: Vec<String> =
                t.requires.iter().map(|r| r.as_str().to_owned()).collect();
            requires.sort();
            (
                t.from.as_str().to_owned(),
                t.to.as_str().to_owned(),
                by,
                requires,
            )
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn work_starts_only_from_scheduled_with_lease_and_preconditions() {
    let into_starting: Vec<_> = TRANSITIONS
        .iter()
        .filter(|t| t.to == JobPhase::Starting)
        .collect();
    assert_eq!(into_starting.len(), 1);
    assert_eq!(into_starting[0].from, JobPhase::Scheduled);
    assert!(into_starting[0].requires.contains(&Requirement::Lease));
    assert!(
        into_starting[0]
            .requires
            .contains(&Requirement::Preconditions)
    );
}

#[test]
fn unknown_never_returns_to_starting() {
    assert!(lifecycle::check(JobPhase::Unknown, JobPhase::Starting, Actor::Agent).is_err());
    assert!(lifecycle::check(JobPhase::Unknown, JobPhase::Starting, Actor::Operator).is_err());
}

#[test]
fn only_an_operator_returns_an_unknown_job_to_pending() {
    assert!(lifecycle::check(JobPhase::Unknown, JobPhase::Pending, Actor::Operator).is_ok());
    assert!(lifecycle::check(JobPhase::Unknown, JobPhase::Pending, Actor::Agent).is_err());
    assert!(lifecycle::check(JobPhase::Unknown, JobPhase::Pending, Actor::Driver).is_err());
}

#[test]
fn terminal_phases_are_final() {
    for from in JobPhase::ALL.into_iter().filter(|p| p.is_terminal()) {
        for to in JobPhase::ALL {
            for actor in Actor::ALL {
                assert!(
                    lifecycle::check(from, to, actor).is_err(),
                    "{from:?} -> {to:?}"
                );
            }
        }
    }
}

#[test]
fn check_rejects_the_wrong_actor() {
    assert!(lifecycle::check(JobPhase::Starting, JobPhase::Running, Actor::Driver).is_ok());
    assert!(lifecycle::check(JobPhase::Starting, JobPhase::Running, Actor::Requester).is_err());
}
