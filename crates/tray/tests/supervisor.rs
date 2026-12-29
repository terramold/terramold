//! Keeping the agent running where no service manager does it.

use terramold_tray::supervisor::Supervisor;

#[test]
fn starts_the_agent_once_the_console_stays_unreachable() {
    let mut s = Supervisor::default();
    assert!(!s.observe(false, false), "one miss may be a slow answer");
    assert!(s.observe(false, false), "two misses in a row: start it");
}

#[test]
fn leaves_a_running_agent_alone() {
    let mut s = Supervisor::default();
    assert!(!s.observe(false, true));
    assert!(
        !s.observe(false, true),
        "the started agent is still coming up"
    );
    assert!(
        !s.observe(true, false),
        "another agent answers: do not start a second"
    );
}

#[test]
fn an_answer_resets_the_count() {
    let mut s = Supervisor::default();
    assert!(!s.observe(false, false));
    assert!(!s.observe(true, false));
    assert!(!s.observe(false, false));
    assert!(s.observe(false, false));
}

#[test]
fn waits_longer_after_each_failed_start() {
    let mut s = Supervisor::default();
    s.observe(false, false);
    assert!(s.observe(false, false));
    // The agent died at once; the next start waits for more misses.
    let mut misses = 0;
    while !s.observe(false, false) {
        misses += 1;
        assert!(misses < 100);
    }
    assert!(misses >= 2, "backs off after a start that did not help");
}
