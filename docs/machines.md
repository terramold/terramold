# Machines

The Oficina reaches each machine through a driver. This page lists every
driver, what it can do with the machine, and how `site.json` names it. The
console's discovery fills most of this in by itself; the examples are for
people who write `site.json` by hand.

## How far each driver goes

A driver works at one of three levels:

- **Controlled:** the agent sends the file, starts it, and can pause, resume
  and cancel it.
- **Observed:** the agent sees the machine's state and progress, and a person
  starts the work at the machine.
- **Handed off:** the agent passes the file to the maker's own app, a person
  confirms it there, and the agent then follows the machine if it can see it.

Every driver below has been tested only against simulators and recorded
protocol exchanges, not against real machines. The protocol notes in each
crate say which details come from the maker's documentation and which from
open-source clients.

| Machines                                   | `dialect`       | Level      | Crate                         |
| ------------------------------------------ | --------------- | ---------- | ----------------------------- |
| Klipper printers, such as Voron and RatRig | `moonraker`     | Controlled | `terramold-driver-moonraker`  |
| Printers behind OctoPrint                  | `octoprint`     | Controlled | `terramold-driver-octoprint`  |
| Prusa MK4, MK3.9, XL, MINI, Core One, SL1S | `prusalink`     | Controlled | `terramold-driver-prusalink`  |
| Duet boards and RepRapFirmware machines    | `duet`          | Controlled | `terramold-driver-duet`       |
| Marlin printers on USB or TCP              | `marlin`        | Controlled | `terramold-driver-serial`     |
| GRBL, grblHAL and FluidNC CNC and lasers   | `grbl`          | Controlled | `terramold-driver-serial`     |
| Bambu Lab printers with Developer Mode     | `bambu`         | Controlled | `terramold-driver-bambu`      |
| Bambu Lab printers without Developer Mode  | `bambu-connect` | Handed off | `terramold-driver-bambu`      |
| Elegoo and other SDCP resin printers       | `sdcp`          | Controlled | `terramold-driver-sdcp`       |
| Creality HALOT resin printers              | `halot`         | Controlled | `terramold-driver-halot`      |
| Resin printers with a ChiTu Wi-Fi board    | `chitu`         | Controlled | `terramold-driver-chitu`      |
| FlashForge Adventurer 5M, 5M Pro and AD5X  | `flashforge`    | Controlled | `terramold-driver-flashforge` |
| Older FlashForge printers                  | `flashforge`    | Observed   | `terramold-driver-flashforge` |
| Anycubic Photon Mono X and Mono SE         | `anycubic`      | Observed   | `terramold-driver-anycubic`   |
| Formlabs Form 3, Form 3+ and Form 4        | `formlabs`      | Handed off | `terramold-driver-formlabs`   |
| Simulated machines                         | `simulated`     | Controlled | `terramold-driver-sim`        |

Machines with no network and no USB link have no driver yet. The Job flow
already has operator tasks; a manual machine, for which the Oficina hands the
file to a person to copy to a USB stick, is the next step.

## `site.json` examples

Each machine has a `name`, a `dialect` and a `connection`:

```json
{
  "machines": [
    { "name": "voron", "dialect": "moonraker",
      "connection": { "http": { "url": "http://voron.local:7125" } } },
    { "name": "mk4", "dialect": "prusalink",
      "connection": { "http": { "url": "http://192.168.1.40", "user": "maker", "password": "from-the-printer" } } },
    { "name": "railcore", "dialect": "duet",
      "connection": { "http": { "url": "http://duet.local", "password": "reprap" } } },
    { "name": "cnc", "dialect": "grbl",
      "connection": { "serial": { "path": "/dev/ttyUSB0", "baudRate": 115200 } } },
    { "name": "ad5m", "dialect": "flashforge",
      "connection": { "flashforge": { "host": "192.168.1.50", "serial": "SNMOMC9900001", "checkCode": "from-the-screen" } } },
    { "name": "mars", "dialect": "chitu",
      "connection": { "chitu": { "host": "192.168.1.60", "extension": "ctb" } } },
    { "name": "photon", "dialect": "anycubic",
      "connection": { "anycubic": { "host": "192.168.1.61" } } },
    { "name": "form4", "dialect": "formlabs",
      "connection": { "preform": { "printer": "Form4-CalmBear" } } },
    { "name": "p1s", "dialect": "bambu-connect",
      "connection": { "bambuConnect": { "host": "192.168.1.70", "serial": "01P00A000000000", "accessCode": "from-the-screen" } } }
  ]
}
```

Secrets such as passwords and access codes stay in `site.json` on the
computer that runs the Oficina; they are never sent to terramold.com.

### Bambu Lab printers

`bambu-connect` is the default for Bambu Lab printers. It hands each file to
Bambu Connect, Bambu Lab's own app for third-party software, so the printer
keeps its cloud features and needs no Developer Mode. A person confirms the
print in Bambu Connect. With the printer's address, serial number and access
code, the agent also follows the print on the local network.

`bambu` drives the printer directly over MQTT and FTPS. It needs LAN-only
mode with Developer Mode on, which turns off Bambu Handy and the cloud.

### Formlabs printers

The agent saves a `.form` scene, loads it into PreFormServer, Formlabs'
headless PreForm, and queues it on the printer. Formlabs printers start a
queued print only after a person confirms it on the printer.

### A simulated farm

[`examples/simulated-farm.json`](../examples/simulated-farm.json) declares six
simulated machines whose clock runs 60 times faster than real time, some with
random faults, to try the Oficina and its scheduling without any machine:

```sh
terramold serve --config examples/simulated-farm.json
```

## Preparers

Preparers turn a design into a file the machine runs, by calling an existing
open tool as a separate process
([ADR 0008](adr/0008-preparers-as-command-line-tools.md)). Each tool runs in
an empty work directory, with a cleared environment and a time limit, and
without network access: in its own network namespace on Linux and under a
sandbox profile on macOS. A tool that needs the network says so with
`"network": true` in its tool file. On Windows the network cannot be taken
away yet.

A tool that is not installed can be downloaded from its official release when
the site allows it, as a single program or as a `zip` or `tar.gz` archive,
and is checked against a digest the site trusts.

Tested with the real tool: svg2gcode and PrusaSlicer. The other catalog
entries (OrcaSlicer, SuperSlicer, CuraEngine, Kiri:Moto, UVtools, OpenResin)
follow each tool's documented command line and have been tested only with
stand-in programs.
