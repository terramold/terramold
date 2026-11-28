# ADR 0007: Streaming to Marlin and GRBL over a serial line

- **Status:** Proposed
- **Date:** 2026-11-28

## Context

Many printers run Marlin or another RepRap firmware, and many CNC machines
and lasers run GRBL. Neither keeps files or a print history that a host can
query: the host sends G-code one line at a time over a serial line, and the
machine stops when the host stops sending. A driver for them cannot name a
file after the attempt, as ADRs 0003, 0005 and 0006 do, so the at-most-once
guarantee has to come from the sender itself.

## Decision

1. One crate, `terramold-driver-serial`, holds both drivers. They share the
   sender and differ in a dialect: `marlin` and `grbl` driver types.
2. A sender thread owns the serial line. It writes one line and waits for
   its answer before it writes the next, so nothing is buffered on the
   machine when an attempt is paused or stopped. Marlin lines carry a line
   number and an XOR checksum, after `M110 N0` resets the numbering; a line
   the firmware asks for again is sent again, up to five times.
3. Every attempt ends with a line that is answered only once every move has
   finished: `M400` on Marlin and `G4 P0.01` on GRBL. Its answer marks the
   attempt as succeeded.
4. Staging checks the digest and the safety limits and keeps the cleaned
   lines in memory. Marlin needs temperature limits; GRBL needs a maximum
   spindle speed (`S` word). Inputs that change settings or turn safety
   checks off are refused: `M211`, `M302`, `M500`, `M502` and `M997` on
   Marlin, and any `$` command except homing and jogging on GRBL.
5. The start is accepted once the first line is answered. A refused first
   line is `Rejected` with `MachineRefused`. A failure before the first line
   is written is `Rejected`. No answer to the first line is `Indeterminate`,
   because the line may have run.
6. While nothing runs, the sender asks the firmware for its state (`M105`
   or `?`). A machine that stays silent past the reply timeout, or a line
   that fails, counts as unreachable. Marlin's `busy` reports during long
   moves keep the link alive.
7. When the line is lost during an attempt, sending stops for good: the
   attempt has failed with `ConnectionLost`, and the machine is stopped as
   soon as it answers again. A firmware fault fails the attempt with
   `MachineError`; a firmware restart fails it with `MachineReset`.
8. Pausing stops sending. GRBL also gets a feed hold (`!`) and resumes with
   `~`. Cancelling GRBL sends a soft reset (`0x18`). Cancelling Marlin sends
   a quick stop (`M410`), turns the heaters and the fan off and releases the
   motors.
9. The driver describes itself as `streamed`, with confirmed starts and
   without an idempotent start: an agent that restarts cannot recognise an
   earlier attempt on a serial line.

## Consequences

- An agent restart during an attempt ends it, because sending stops. The
  agent's own record of the attempt decides what happens next, and an
  operator resolves it.
- One line in flight is slower than filling the firmware's buffer, and can
  leave pauses on very short moves. A character-counting sender for GRBL can
  come later behind the same interface.
- A first line that takes long, such as homing, holds the start until it is
  answered.
- `M410` stops at once only on Marlin builds with the emergency parser;
  otherwise it waits for the current move. GRBL usually needs unlocking or
  homing after a reset during motion, which is reported in the `Error`
  phase until someone sees to it.
- The drivers are written from the firmwares' documentation and tested
  against simulated firmwares; they have not been tested on a real machine
  yet.
