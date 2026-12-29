# Conformance scenarios

A copy of the Agent part of the Terramold conformance suite, from
`conformance/` in [terramold/spec](https://github.com/terramold/spec).
`tests/conformance.rs` runs every scenario against this Agent and the
simulated machine.

Update the copy by replacing `agent/` and `scenario.schema.json` with the
files of the specification version this Agent claims. Never edit a scenario
here to make it pass: a scenario that is wrong is fixed in the
specification first.
