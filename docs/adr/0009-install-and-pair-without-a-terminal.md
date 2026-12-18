# ADR 0009: Install and pair the agent without a terminal

- **Status:** Accepted
- **Date:** 2026-12-18

## Context

The people who own the machines Terramold serves are makers, schools and
small workshops. Most of them never open a terminal. Today the agent is a
Rust program started from a command line, and linking it to a Terramold
account would mean copying a token by hand. That stops most people before
their first job.

Products that put a background program on a home computer solve this the
same way: an ordinary installer, a short code shown by the program and
typed on a website, and a service that starts with the computer.

## Decision

1. **The agent ships as an ordinary installer** for macOS, Windows and Linux,
   offered by a download button that detects the system. It installs a small
   app in the menu bar or system tray and registers the agent as a service
   that starts with the computer: a launch agent on macOS, a Windows
   service, a systemd user unit on Linux. Nothing asks for a terminal.
2. **A ready image for single-board computers**, such as a Raspberry Pi, is
   offered for people who want an always-on box next to their machines. The
   official Terramold adapter hardware comes later and pairs the same way.
3. **Pairing uses the OAuth 2.0 Device Authorization Grant (RFC 8628).**
   The app shows a short code and a QR code. The person opens
   terramold.com/ligar, or scans the QR code with a phone that is already
   signed in, and confirms the code. The agent receives its own credential,
   limited to the Site it serves, and no password is ever typed into it.
   Unpairing on the website revokes that credential.
4. **The agent works without an account.** A Site that is never paired keeps
   its local console and runs its machines; an account is only needed to
   receive orders from the network or to see the Site from elsewhere.
5. **Machines are found, not typed.** The agent lists serial devices that
   answer like a known firmware and services announced on the local network,
   such as Moonraker, OctoPrint and PrusaLink over mDNS, Elegoo printers
   over SDCP discovery and Bambu printers over SSDP. The person only
   confirms which machines to use and, where a printer asks for one, types
   the access code shown on its screen.
6. **Updates are signed.** The app updates itself only from signed releases
   and never stops a running Attempt to do so.

## Consequences

- The reference implementation gains a long-running service, a tray app and
  installers for three systems, which need code signing for macOS and
  Windows.
- Plenigon ID, which issues Terramold sign-in, must offer the device
  authorization endpoint, or terramold.com must offer it on its behalf.
- The command line stays, for developers and for servers, under "other ways
  to install".
- The screens that link a Site (terramold.com/ligar and the app's pairing
  window) replace any screen that tells people to run a command.
