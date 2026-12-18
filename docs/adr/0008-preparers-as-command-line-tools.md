# ADR 0008: Preparers as command-line tools described by data

- **Status:** Accepted
- **Date:** 2026-12-18

## Context

[ADR 0008 of the specification](https://github.com/terramold/spec/blob/main/docs/adr/0008-preparers-turn-designs-into-machine-inputs.md)
decides that Terramold does not slice or generate toolpaths itself, and that
Preparers run existing open tools as separate programs. There are many such
tools (slicers, CAM programs, converters for resin files, scripts a workshop
already uses), and new ones appear every year. Writing Rust code for each
one would leave most of them unsupported.

## Decision

1. A new crate, `terramold-prepare`, holds the Preparer interface, the G-code
   analysis, the checks against machine limits and two kinds of Preparer.
2. `GcodePreparer` is the built-in `gcode` type: it verifies the digest of
   G-code a person brings, analyzes it and checks it.
3. `CommandPreparer` runs any tool from a `ToolSpec`, a small JSON document
   that names the program, the media types it accepts and produces, and its
   arguments with placeholders for the input, the output, the settings and
   the request. Settings are passed in the tool's own format, so a slicer
   profile or a CAM settings file works as it is.
4. A catalog ships specs for svg2gcode, OrcaSlicer, PrusaSlicer, SuperSlicer,
   CuraEngine, Kiri:Moto and UVtools. A site adds a tool, or changes one,
   by dropping a JSON file in a directory; a site file replaces the built-in
   spec of the same type. Only tools found on the machine become Preparers.
5. Each run gets an emptied work directory, a cleared environment with only
   `PATH`, `HOME` and `TMPDIR`, its own process group, a time limit and an
   output size limit. Stopping a run kills the whole process group.
6. Every G-code output, from any Preparer, is analyzed and checked against
   the machine profile before it is returned. The analysis follows units,
   absolute and relative moves, arcs, feed, spindle or laser power, tools and
   heater targets.

## Consequences

- Supporting a new tool takes a JSON file and, at most, a wrapper script, not
  a release of the agent.
- The catalog's arguments follow each tool's documentation. Only svg2gcode
  0.0.17 has been run against a real binary so far, in an ignored test;
  the others need the same test once the tool is installed.
- The agent does not yet cut network access for a run, because doing it
  portably needs operating-system features this crate does not use yet
  (namespaces on Linux, sandbox profiles on macOS). Until then a site that
  prepares designs from strangers should run the agent in a container or a
  virtual machine without network access for tools.
- Bounds start at the origin, where the analysis assumes the machine begins.
  This is conservative: it can only make a program look larger.
- Wiring preparation into the Job flow of `terramold-agent` (prepare after a
  Machine is assigned, record `status.preparations`) is a separate change.
