# ADR 0006: Attempt files on PrusaLink printers

- **Status:** Proposed
- **Date:** 2026-11-28

## Context

PrusaLink is the local HTTP API of Prusa printers. Like OctoPrint
([ADR 0005](0005-attempt-files-on-octoprint.md)), it cannot copy a file
under a new name, so the attempt's file is uploaded at the start. Unlike
OctoPrint, it keeps no print history per file, requires HTTP digest
authentication, and some printers report the current file in short 8.3
names.

## Decision

1. Staging checks the digest and the safety limits, checks that the printer
   answers, and keeps the input in memory.
2. Starting uploads the input with `PUT` to
   `/api/v1/files/<storage>/terramold/attempts/<attempt id>.gcode`, with
   `Print-After-Upload: ?0` and `Overwrite: ?0`. The driver reads the file
   back through its `refs.download` link and checks the digest. Only then
   does it send the `POST` that starts the print, which is the only request
   that makes the printer move. The default storage is `usb`.
3. If the current job is the attempt's file, the start is treated as
   accepted and not sent again. If the attempt's file is already on the
   printer but is not the current job, an earlier start of this attempt may
   or may not have printed it. PrusaLink cannot tell, so the start is
   `Indeterminate` and an operator decides.
4. Start failures follow ADR 0005: everything before the start request is
   `Rejected`, a 4xx is `Rejected` with `MachineRefused`, and a missing
   answer or a 5xx is `Indeterminate`.
5. The current job's file is matched by its long name (`display_name`) in
   either `display_path` or `path`, so printers that report 8.3 paths are
   recognised.
6. Job states map to attempt states: `PRINTING` to running, `PAUSED` to
   paused, `FINISHED` to succeeded, `STOPPED` to cancelled and `ERROR` to
   failed with `MachineError`. A printer in `ATTENTION` needs a person and is
   reported in the `Error` phase.
7. The transport answers digest challenges (RFC 7616, MD5). A request
   refused with a challenge had no effect, so it is sent once more.

## Consequences

- An agent restart between the upload and the start leaves a Job `Unknown`
  instead of guessing.
- A stop made at the printer is reported as `Cancelled`.
- The mapping is written from PrusaLink's OpenAPI description and has not
  been tested on a real printer yet.
