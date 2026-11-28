# Terramold

Terramold is an open protocol for orchestrating manufacturing across
heterogeneous machines. This repository holds its reference implementation:
the agent that runs at a site, next to the machines, and the drivers that
connect it to them.

The protocol itself is defined in
[terramold/spec](https://github.com/terramold/spec).

> **Status:** Pre-0.1. The agent runs against simulated machines only, and
> every interface may change.

## What works today

- The Job lifecycle of the specification, with at-most-once attempts, leases,
  preconditions and an explicit `Unknown` phase.
- Operator tasks for work only a person can do, such as clearing a build
  plate or being present at a supervised machine.
- Safety checks that reject G-code above a machine's temperature limits and
  inputs that do not match their digest.
- A deterministic simulated machine with scripted faults, used by the tests.

## Crates

| Crate                                       | Purpose                                              |
| ------------------------------------------- | ---------------------------------------------------- |
| [`terramold-model`](crates/model)           | Resource model, Job lifecycle, start permits, checks |
| [`terramold-driver`](crates/driver)         | The driver interface                                 |
| [`terramold-driver-sim`](crates/driver-sim) | A simulated machine for tests and experiments        |
| [`terramold-agent`](crates/agent)           | Scheduling and safe execution of Jobs on a machine   |

## Roadmap

1. Drivers for machines with open interfaces: Moonraker (Klipper),
   OctoPrint, PrusaLink, Marlin over serial and GRBL.
2. Several machines per site, queues and loading resources from the
   specification's JSON documents.
3. A long-running agent process with a local API.
4. Machines with closed interfaces, at the `observed` or `manual` level.

## Development

Install Rust 1.88 or later, then run:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

`crates/model/spec/job-lifecycle.json` is a copy of the lifecycle published
by the specification. Update it together with the specification, and the
lifecycle tests will show what the implementation must change.

Design decisions are recorded in [docs/adr](docs/adr/README.md).
Contribution guidelines, the code of conduct and the security policy are
shared across the organization in
[terramold/.github](https://github.com/terramold/.github). Commits follow
[Conventional Commits](https://www.conventionalcommits.org/) and must be
signed off under the [Developer Certificate of Origin](https://developercertificate.org/).

## License

Licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
