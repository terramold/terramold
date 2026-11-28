//! A start permit exists only for the Job holding the lease, with every
//! precondition confirmed.

use terramold_model::permit::{Blocked, StartPermit};
use terramold_model::{AttemptId, ConditionStatus, Conditions, Lease};

fn lease(job: &str) -> Lease {
    Lease {
        holder: "agent/test".into(),
        job: job.into(),
    }
}

fn conditions(pairs: &[(&str, ConditionStatus)]) -> Conditions {
    let mut c = Conditions::default();
    for (name, status) in pairs {
        c.set(name, *status);
    }
    c
}

#[test]
fn authorizes_when_lease_and_preconditions_hold() {
    let c = conditions(&[("BuildPlateClear", ConditionStatus::True)]);
    let permit = StartPermit::authorize(
        Some(&lease("bracket")),
        "bracket",
        "printer-1",
        &["BuildPlateClear"],
        &c,
        AttemptId::from("a-1"),
    )
    .unwrap();
    assert_eq!(permit.attempt().as_str(), "a-1");
    assert_eq!(permit.job(), "bracket");
    assert_eq!(permit.machine(), "printer-1");
}

#[test]
fn refuses_without_a_lease() {
    let c = Conditions::default();
    let err = StartPermit::authorize(None, "bracket", "printer-1", &[], &c, "a-1".into());
    assert_eq!(err.unwrap_err(), Blocked::NoLease);
}

#[test]
fn refuses_when_another_job_holds_the_lease() {
    let c = Conditions::default();
    let err = StartPermit::authorize(
        Some(&lease("other")),
        "bracket",
        "printer-1",
        &[],
        &c,
        "a-1".into(),
    );
    assert_eq!(err.unwrap_err(), Blocked::LeaseHeldByOther("other".into()));
}

#[test]
fn lists_every_unmet_precondition_including_unknown_ones() {
    let c = conditions(&[
        ("BuildPlateClear", ConditionStatus::False),
        ("OperatorPresent", ConditionStatus::Unknown),
        ("MaterialLoaded", ConditionStatus::True),
    ]);
    let err = StartPermit::authorize(
        Some(&lease("bracket")),
        "bracket",
        "printer-1",
        &[
            "BuildPlateClear",
            "OperatorPresent",
            "MaterialLoaded",
            "ExhaustOn",
        ],
        &c,
        "a-1".into(),
    )
    .unwrap_err();
    assert_eq!(
        err,
        Blocked::Unmet(vec![
            "BuildPlateClear".into(),
            "OperatorPresent".into(),
            "ExhaustOn".into()
        ])
    );
}
