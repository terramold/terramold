//! Operator tasks and which of them a person must do.

use terramold_model::TaskKind;

#[test]
fn tasks_that_assert_a_physical_fact_require_a_person() {
    for kind in [
        TaskKind::RemovePart,
        TaskKind::LoadMaterial,
        TaskKind::ConfirmPresence,
        TaskKind::StartWork,
        TaskKind::Custom,
    ] {
        assert!(kind.requires_a_person(), "{kind:?}");
    }
}

#[test]
fn confirming_an_outcome_can_be_delegated() {
    assert!(!TaskKind::ConfirmOutcome.requires_a_person());
}
