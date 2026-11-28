# ADR 0003: One file per attempt on Moonraker printers

- **Status:** Proposed
- **Date:** 2026-11-28

## Context

Moonraker identifies a print only by the file it prints. It has no notion of
a Terramold attempt. To keep attempts at most once, the Moonraker driver must
tell which attempt a printer is running, including after the agent restarts
or after a start whose answer was lost, and must never send a second start
for an attempt that may already have begun.

## Decision

1. Staging uploads the input to `terramold/staged/<sha256>.gcode`, reads it
   back and checks its digest. It also checks the input against the
   printer's safety limits again, and refuses inputs when no limits are
   configured.
2. Starting copies the staged file to
   `terramold/attempts/<attempt id>.gcode` and prints that copy. Characters
   other than ASCII letters, digits, `.`, `_` and `-` in the attempt id are
   written as `~XX` per byte, so the id can be read back from the name.
3. Before sending a start, the driver queries the printer. If it already
   reports the attempt's file, the start is treated as accepted and not sent
   again. If the printer is busy with any other file, the start is rejected
   with `MachineBusy`.
4. A start that never reached Moonraker, or that Moonraker refused with a
   4xx status, is `Rejected`. A start without an answer, or with a 5xx
   status, is `Indeterminate`, and the next observation of the attempt's
   file settles it.
5. Prints of files outside `terramold/attempts/` belong to someone else. The
   machine is reported `Busy` with no attempt, so the agent schedules
   nothing until the printer is idle again.
6. Observation polls `/printer/objects/query` for `webhooks`, `print_stats`
   and `virtual_sdcard`. A WebSocket subscription can replace polling later
   without changing this decision.

## Consequences

- Attempt identity survives agent restarts with no local database.
- Each attempt leaves a copy of its input on the printer. Cleaning up old
  attempt files is left to a later change.
- Reading every input back doubles the transfer of large files on staging.
  This is accepted because what the printer runs must match the digest.
