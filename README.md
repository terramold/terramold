# Terramold

Terramold is an open protocol for orchestrating manufacturing across
heterogeneous machines. This repository holds its reference implementation:
the agent that runs at a site, next to the machines, and the drivers that
connect it to them.

The protocol itself is defined in
[terramold/spec](https://github.com/terramold/spec).

> **Status:** Pre-0.1. The agent has drivers for Klipper, OctoPrint,
> PrusaLink, RepRapFirmware, Marlin, GRBL, Bambu Lab, FlashForge, Elegoo
> SDCP, Creality HALOT, ChiTu, Anycubic and Formlabs machines, listed in
> [docs/machines.md](docs/machines.md), and runs a simulated farm. No driver
> has been tested on real hardware yet, and every interface may change.

## What works today

- The Job lifecycle of the specification, with at-most-once attempts, leases,
  preconditions and an explicit `Unknown` phase.
- Operator tasks for work only a person can do, such as clearing a build
  plate or being present at a supervised machine.
- Interruptions: a pause the machine makes, such as after a filament runout,
  records why and opens a task that only an operator can resolve by resuming,
  cancelling or failing the Job
  ([ADR 0007 of the specification](https://github.com/terramold/spec/blob/main/docs/adr/0007-interruptions-need-a-person.md)).
- Safety checks that reject G-code above a machine's temperature limits and
  inputs that do not match their digest.
- A deterministic simulated machine with scripted faults, used by the tests.
- A driver for Klipper printers through Moonraker, which prints one file per
  attempt so that it never starts the same attempt twice
  ([ADR 0003](docs/adr/0003-one-file-per-attempt-on-moonraker.md)).
- A driver for printers behind an OctoPrint host, with the same guarantee
  ([ADR 0005](docs/adr/0005-attempt-files-on-octoprint.md)).
- A driver for Prusa printers through PrusaLink, with digest authentication
  ([ADR 0006](docs/adr/0006-attempt-files-on-prusalink.md)).
- Drivers for Marlin printers and GRBL machines on a serial line, which send
  one line at a time and stop the machine when the line is lost
  ([ADR 0007](docs/adr/0007-streaming-to-serial-firmwares.md)).
- Preparers that turn designs into machine inputs with existing open tools
  instead of a slicer of our own: G-code you bring is analyzed and checked
  against the machine's limits, and any slicer or CAM tool with a command line
  can be added with a JSON file. The catalog covers svg2gcode, OrcaSlicer,
  PrusaSlicer, SuperSlicer, CuraEngine, Kiri:Moto, UVtools and OpenResin
  ([ADR 0008](docs/adr/0008-preparers-as-command-line-tools.md)).
- Batches that spread copies of Parts over a site's machines: each run of a
  recipe goes to the capable machine that is free soonest, the author's intent
  is kept and machine-bound settings, such as the nozzle, take the machine's
  own values. A tool that is not installed can be downloaded from its official
  release when the site allows it, and is checked against a trusted digest.
- Drivers for Duet and other RepRapFirmware boards, FlashForge printers in
  LAN mode, resin printers with ChiTu Wi-Fi boards, Anycubic Photon printers
  (observed), Formlabs printers through PreFormServer and Bambu Lab printers
  through Bambu Connect, which needs no Developer Mode.
- A simulated farm that runs on the wall clock, faster than real time, with
  seeded random faults, which `site.json` can declare like real machines.
- A check that a Job's materials are loaded before it starts, against the
  machine's loadout reported by its driver or declared by an operator.
- Preparer tools run without network access on Linux and macOS, and can be
  installed from `zip` and `tar.gz` releases.
- An MCP server that lets AI agents observe machines, submit and cancel
  Jobs and answer some operator tasks, within the owner's autonomy policy.

## Crates

| Crate                                                     | Purpose                                              |
| --------------------------------------------------------- | ---------------------------------------------------- |
| [`terramold-model`](crates/model)                         | Resource model, Job lifecycle, start permits, checks |
| [`terramold-driver`](crates/driver)                       | The driver interface                                 |
| [`terramold-driver-sim`](crates/driver-sim)               | A simulated machine for tests and experiments        |
| [`terramold-driver-http`](crates/driver-http)             | HTTP transport and attempt file names for drivers    |
| [`terramold-driver-moonraker`](crates/driver-moonraker)   | Klipper printers through the Moonraker API           |
| [`terramold-driver-octoprint`](crates/driver-octoprint)   | Printers behind an OctoPrint host                    |
| [`terramold-driver-prusalink`](crates/driver-prusalink)   | Prusa printers through PrusaLink                     |
| [`terramold-driver-serial`](crates/driver-serial)         | Marlin printers and GRBL machines on a serial line   |
| [`terramold-driver-duet`](crates/driver-duet)             | RepRapFirmware machines over HTTP                    |
| [`terramold-driver-flashforge`](crates/driver-flashforge) | FlashForge printers in LAN mode                      |
| [`terramold-driver-chitu`](crates/driver-chitu)           | Resin printers with a ChiTu Wi-Fi board              |
| [`terramold-driver-anycubic`](crates/driver-anycubic)     | Anycubic Photon Mono X and Mono SE, observed         |
| [`terramold-driver-formlabs`](crates/driver-formlabs)     | Formlabs printers through PreFormServer              |
| [`terramold-driver-bambu`](crates/driver-bambu)           | Bambu Lab printers: LAN mode and Bambu Connect       |
| [`terramold-driver-sdcp`](crates/driver-sdcp)             | Elegoo and other SDCP resin printers                 |
| [`terramold-driver-halot`](crates/driver-halot)           | Creality HALOT resin printers                        |
| [`terramold-prepare`](crates/prepare)                     | Preparers: G-code checks and slicer and CAM tools    |
| [`terramold-batch`](crates/batch)                         | Batches split into Jobs over a site's machines       |
| [`terramold-agent`](crates/agent)                         | Scheduling and safe execution of Jobs on a machine   |
| [`terramold-service`](crates/service)                     | The `terramold` command: service, console, discovery |
| [`terramold-mcp`](crates/mcp)                             | MCP server for AI agents, with the autonomy policy   |

## Using it from an AI agent

`terramold-mcp` is a Model Context Protocol server over standard input and
output. Until real drivers exist it serves one simulated FDM printer whose
clock runs ten times faster than the wall clock:

```sh
cargo run -p terramold-mcp -- --speed 10
```

To use it from an MCP client such as Claude Desktop or Claude Code, register
the built binary as a stdio server. The server's instructions name the demo
input that Jobs can use.

The AI client acts as an automated principal with the `observer` and
`requester` roles, as decided in
[ADR 0006 of the specification](https://github.com/terramold/spec/blob/main/docs/adr/0006-ai-agents-act-through-the-protocol.md):

- No tool starts work. A Job starts only when the agent holds the machine's
  lease and every precondition is met.
- Submitting a Job waits for a person to confirm it, unless the owner passes
  `--allow-requests`. This binary has no operator console yet, so confirmed
  requests are only reachable through the library's `Server::approve`.
- Cancelling a Job is allowed, because it moves the machine toward a safer
  state.
- Tasks that assert a physical fact, such as clearing the build plate, are
  never completed by an AI, and only a person may declare that an unknown
  attempt had no physical effect.

## Roadmap

1. Several machines per site, queues and loading resources from the
   specification's JSON documents.
2. A long-running agent process with a local API.
3. Testing every driver on real machines.
4. Machines with closed interfaces, at the `observed` or `manual` level.

## Install

People download the app from [terramold.com/download](https://terramold.com/download):
a disk image for macOS, an installer for Windows and a `.deb` package for
Linux. Each installs the Terramold app: a window where a person sees and
runs their machines, batches and tasks, a menu bar or tray icon, and the
agent, which the app keeps running. None of them needs a terminal; see
[`packaging/`](packaging/README.md) for how they are built and published.
A computer without a screen, such as a Raspberry Pi, takes the agent alone
from the Linux archive.

### Control from far away

Once a computer is paired, its owner can pause, resume or cancel the job a
machine runs from terramold.com or the phone app, from anywhere. The agent
keeps dialing out and holds a long poll open, so no port is opened at
home. It still decides: a pause the machine or the agent made needs someone
at the machine, and nothing sent from far away starts motion other than
resuming a pause someone asked for. To turn remote control off on one
computer, set `"remoteControl": false` in its `site.json`.

## Development

On Linux, the app needs the GTK, WebKitGTK, AppIndicator and xdo
development libraries (Debian and Ubuntu: `libgtk-3-dev
libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libxdo-dev`).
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
