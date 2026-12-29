# ADR 0010: An adapter board serves one machine's driver over the network

- **Status:** Accepted
- **Date:** 2026-12-29

## Context

Most hobby CNC routers, lasers and printers have only a USB serial port.
Today the agent must run on a computer cabled to each of them. A laptop that
sleeps, or a cable that is unplugged, stops the machine halfway: a serial
line keeps no record of what it ran (ADR 0007).

ADR 0001 promised official adapter hardware that shares code with the
agent. ADR 0009 says it pairs the same way as the agent, without a terminal.

Three shapes were possible:

1. A **serial-to-Wi-Fi bridge** that forwards bytes. Cheap, but the agent
   streams over Wi-Fi, so any drop stops the machine.
2. A **full agent on the board** that talks to terramold.com itself. It
   would duplicate scheduling, preparing and policy on a microcontroller
   with 8 MiB of memory.
3. A **remote driver**: the board runs the existing serial driver next to
   the machine and serves the driver interface (spec section 5) to an agent
   elsewhere on the network.

## Decision

1. **The board serves the driver interface, not the protocol.** It runs
   `terramold-driver-serial` unchanged and exposes Describe, Observe,
   Stage, Start, Pause, Resume and Cancel over a small HTTP API
   (`terramold-adapter`). The agent keeps leases, preconditions, limits and
   the Job lifecycle; `terramold-driver-adapter` is the agent's side.
2. **An attempt runs from the board.** The agent stages the whole input
   before it starts, and the board feeds the machine itself. To the agent
   the input runs onboard, so a lost network makes the attempt `Unknown`
   to the agent while the machine keeps working, and the agent finds the
   attempt again when the board answers.
3. **A start is sent to the machine at most once.** The board remembers
   every attempt it was asked to start and answers a repeated start with
   the first outcome, so an HTTP retry can never start a second run.
4. **A person at the machine claims the board.** The board answers only the
   agent that claimed it. A claim needs the board's button pressed within
   the last minute; the agent chooses a random key and the board keeps only
   its SHA-256. Holding the button at power-up forgets the claim and the
   Wi-Fi.
5. **The board joins Wi-Fi from a phone.** A new board opens the network
   `Terramold-XXXX` with one form for the workshop's Wi-Fi, then announces
   itself as `_terramold-adapter._tcp` over mDNS.
6. **The API carries no motion.** There is no jog, no homing and no raw
   G-code endpoint: only staged inputs that the agent checked against the
   machine's limits.
7. **The hardware is an ESP32-S3 module** with its native USB as host for
   the machine's USB serial chip, a 3.3 V serial header, and USB-C for power
   and flashing. Its design is code (`hardware/adapter-board`), checked by
   an electrical rule check in CI.

## Consequences

- One code path drives a machine on a computer's USB port and behind a
  board; only the transport differs.
- The firmware is a second Cargo project for the `xtensa-esp32s3-espidf`
  target, outside the workspace, built in CI with Espressif's toolchain.
  `terramold-driver-serial` gains a default `system-ports` feature that the
  firmware turns off.
- An input must fit in the board's PSRAM: firmware 0.1 refuses inputs over
  4 MiB. Streaming from the microSD slot is the next step.
- The board does not yet re-check the machine's limits itself, as section 6.6
  asks of drivers; the agent checks them before staging. Sending the limits
  to the board when it is claimed is the next step.
- Finding and claiming a board must appear in the app (local console and
  tray), so that nobody edits `site.json` by hand.
- Nothing about the board has been tested on real hardware.
