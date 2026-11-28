# ADR 0002: Start permits and a single start path

- **Status:** Proposed
- **Date:** 2026-11-28

## Context

The specification requires that an attempt start at most once, only with the
machine's lease and every precondition confirmed, and never again while its
outcome is unknown. Tests can show that the agent behaves this way, but they
cannot show that no code path calls a driver's start operation directly.

## Decision

- `Driver::start` takes a `StartPermit`. The only constructor,
  `StartPermit::authorize`, checks the lease and every precondition.
- The agent calls `Driver::start` in exactly one place, immediately after
  recording the attempt and moving the Job to `Starting`.
- Every Job phase change goes through `Job::transition`, which applies the
  lifecycle table that a test keeps identical to the specification.

## Consequences

- Skipping the checks does not compile, and a reviewer has one call site to
  audit.
- A driver that is not idempotent must still check that the machine is idle
  before starting, because a permit does not prevent a driver from being
  called twice by a buggy agent.
