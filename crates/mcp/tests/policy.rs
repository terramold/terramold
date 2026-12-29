//! The owner's autonomy policy decides what each principal may do.

use terramold_agent::Resolution;
use terramold_mcp::policy::{Action, Decision, Policy, Principal, Role};
use terramold_model::TaskKind;

fn ai() -> Principal {
    Principal::automated("assistant", &[Role::Observer, Role::Requester])
}

#[test]
fn an_ai_may_observe_and_must_have_requests_confirmed_by_default() {
    let policy = Policy::default();
    assert_eq!(policy.decide(&ai(), &Action::Observe), Decision::Allow);
    assert_eq!(policy.decide(&ai(), &Action::SubmitJob), Decision::Confirm);
}

#[test]
fn an_ai_may_cancel_a_job_without_confirmation_by_default() {
    assert_eq!(
        Policy::default().decide(&ai(), &Action::CancelJob),
        Decision::Allow
    );
}

#[test]
fn a_principal_without_the_role_is_forbidden() {
    let observer = Principal::automated("watcher", &[Role::Observer]);
    let policy = Policy::allow_all();
    assert_eq!(
        policy.decide(&observer, &Action::SubmitJob),
        Decision::Forbid
    );
    assert_eq!(
        policy.decide(&ai(), &Action::CompleteTask(TaskKind::ConfirmOutcome)),
        Decision::Forbid,
        "completing tasks needs the operator role"
    );
}

#[test]
fn an_ai_never_completes_a_task_that_asserts_a_physical_fact() {
    let operator_ai = Principal::automated("assistant", &[Role::Observer, Role::Operator]);
    let policy = Policy::allow_all();
    for kind in [
        TaskKind::RemovePart,
        TaskKind::LoadMaterial,
        TaskKind::ConfirmPresence,
        TaskKind::StartWork,
        TaskKind::Custom,
    ] {
        assert_eq!(
            policy.decide(&operator_ai, &Action::CompleteTask(kind)),
            Decision::Forbid,
            "{kind:?}"
        );
    }
    assert_eq!(
        policy.decide(
            &operator_ai,
            &Action::CompleteTask(TaskKind::ConfirmOutcome)
        ),
        Decision::Allow
    );
}

#[test]
fn an_ai_never_declares_that_an_unknown_attempt_had_no_physical_effect() {
    let operator_ai = Principal::automated("assistant", &[Role::Operator]);
    let policy = Policy::allow_all();
    assert_eq!(
        policy.decide(
            &operator_ai,
            &Action::ResolveUnknown(Resolution::NoPhysicalEffect)
        ),
        Decision::Forbid
    );
    assert_eq!(
        policy.decide(&operator_ai, &Action::ResolveUnknown(Resolution::Failed)),
        Decision::Allow
    );
}

#[test]
fn a_person_with_the_operator_role_may_confirm_physical_facts() {
    let person = Principal::person("grace", &[Role::Operator]);
    let policy = Policy::default();
    assert_eq!(
        policy.decide(&person, &Action::CompleteTask(TaskKind::RemovePart)),
        Decision::Allow
    );
    assert_eq!(
        policy.decide(
            &person,
            &Action::ResolveUnknown(Resolution::NoPhysicalEffect)
        ),
        Decision::Allow
    );
}

#[test]
fn the_owner_can_forbid_an_action_entirely() {
    let policy = Policy {
        cancel_job: Decision::Forbid,
        ..Policy::default()
    };
    assert_eq!(policy.decide(&ai(), &Action::CancelJob), Decision::Forbid);
}
