# ADR 0001: Rust for the reference implementation

- **Status:** Accepted
- **Date:** 2026-11-28

## Context

The agent runs in the machine owner's workshop, often on a single-board
computer, and controls machines that heat, cut and move. Drivers for
machines without a network interface run on retrofit adapters built around
microcontrollers such as the ESP32. Go and Rust were the main candidates.
Go is quicker to write and is used by Terraform and Kubernetes.

## Decision

The agent, the drivers and the simulator are written in Rust.

## Consequences

- The same crates, such as the resource model and the safety checks, can be
  shared with adapter firmware on microcontrollers.
- There is no garbage collector, so drivers that stream commands to a
  machine do not pause unpredictably.
- The type system enforces protocol rules at compile time. For example, a
  start operation needs a `StartPermit`, which can only be obtained with the
  machine's lease and every precondition.
- Development is slower at first, and fewer contributors know the language.
