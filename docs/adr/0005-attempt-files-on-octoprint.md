# ADR 0005: Attempt files on OctoPrint hosts

- **Status:** Proposed
- **Date:** 2026-11-28

## Context

[ADR 0003](0003-one-file-per-attempt-on-moonraker.md) gives every attempt
its own file, named after the attempt, so that a driver recognises an attempt
after a restart and never starts it twice. Moonraker can copy a staged file
under a new name. OctoPrint cannot: its `copy` and `move` commands take only
the parent folder of the destination and keep the file name. OctoPrint also
streams the file to the printer over a serial line, and reports how each
file's last print ended in the file's print history.

## Decision

1. Staging checks the input's digest and the printer's safety limits, checks
   that the host answers, and keeps the input in memory. It uploads nothing.
2. Starting uploads the input to `terramold/attempts/<attempt id>.gcode`
   with `select` and `print` off, reads it back from
   `/downloads/files/local/`, and checks its digest. Only then does it send
   the file's `select` command with `print` set to `true`. That command is
   the only request that makes the printer move.
3. Before uploading, the driver reads the printer state, the current job and
   the attempt file's print history. If the attempt's file is printing, or
   has ever been printed, the start is treated as accepted and not sent
   again. OctoPrint 1.x calls the history `prints`, and 2.0 calls it `print`.
   The driver reads both.
4. Failures before the `select` command are `Rejected`, because nothing
   physical happened. A `select` that was not delivered, or that got a 4xx
   status, is `Rejected`. One without an answer, or with a 5xx status, is
   `Indeterminate`.
5. When the attempt's file is no longer printing, its last print history
   decides the outcome. A success is `Succeeded`. A failure is `Cancelled`
   when this driver sent the cancel, and `Failed` with `PrintFailed`
   otherwise. A printer error during the attempt is `Failed` with
   `MachineError`.
6. OctoPrint answers `409` while it is not connected to the printer. The
   driver reports that as unreachable, so a running Job becomes `Unknown`.

## Consequences

- The input crosses the network at the start instead of at staging, so a
  start of a large file takes longer. A transfer failure is still a clean
  rejection.
- Attempt ids built from specification names, which are lowercase DNS
  labels, need no escaping and survive OctoPrint's file name sanitising.
- A cancel made outside Terramold, or one sent before an agent restart, is
  reported as `Failed` with `PrintFailed`, because OctoPrint records it as
  a failed print.
