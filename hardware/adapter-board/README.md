# Terramold adapter board

A small board that plugs into a machine's USB port, joins the workshop's
Wi-Fi and lets the Terramold agent on any computer in that network drive the
machine. It keeps the whole input of an attempt and feeds the machine itself,
so a Wi-Fi drop never stops a machine halfway. The firmware is in
[`firmware/adapter-esp32s3`](../../firmware/adapter-esp32s3), and why the
board works this way is in [ADR 0010](../../docs/adr/0010-an-adapter-board-serves-one-machine.md).

> **Status: designed, never built.** The schematic passes its electrical
> rule check and its pins match KiCad's reviewed symbols and footprints.
> The [layout](layout/) is an autorouted draft, **not for ordering**: it
> needs an engineer first (see [layout/REVIEW.md](layout/REVIEW.md)). No
> board has been made or powered.

## What is on it

```text
 USB-C (power, flashing) ──► CH343G ──► UART0 ┐
        │                                      │
        └► SS34 ──► +5V ──► AMS1117 ──► +3V3 ──┤
                     │                         │
                     └► TPS2051C ──► USB-A ◄──►│ ESP32-S3-WROOM-1-N16R8
                         (500 mA)   (machine)  │  (Wi-Fi, USB host,
                                               │   16 MB flash, 8 MB PSRAM)
              3-pin 3.3 V serial header ◄─────►│ UART1
              microSD slot (later)      ◄─────►│ SPI
              Setup button, reset button ─────►│
              Green and orange LEDs     ◄──────┘
```

| Interface        | ESP32-S3 pins             | Use                                                        |
| ---------------- | ------------------------- | ---------------------------------------------------------- |
| USB-A (host)     | IO19 (D-), IO20 (D+)      | The machine's USB serial chip: CH34x, CP210x, FTDI, CDC    |
| Serial header J3 | IO17 (TX), IO18 (RX)      | Controller boards with a 3.3 V UART and no USB             |
| USB-C            | TXD0, RXD0 through CH343G | Power, flashing and logs                                   |
| Setup button     | IO0                       | Press: allow a claim for a minute. Hold at power-up: reset |
| LEDs             | IO48 green, IO47 orange   | Status                                                     |
| microSD          | IO10 to IO13 (SPI)        | Inputs larger than 4 MiB; not used by firmware 0.1         |

## Files

- [`board.py`](board.py): the schematic as code, with
  [SKiDL](https://github.com/devbisme/skidl).
- [`adapter-board.net`](adapter-board.net): the netlist it generates, for
  KiCad's PCB editor.
- [`bom.csv`](bom.csv): the bill of materials with LCSC part numbers.
- [`check_pins.py`](check_pins.py): compares every pin number and name of
  the active parts and connectors with KiCad's symbol, and every pin with a
  pad of the footprint.
- [`layout/`](layout/): the autorouted draft layout and what a person must
  review in it.

Rebuild and check them with Python 3.11 or later:

```sh
python -m pip install skidl==3.1.0
python board.py
python check_pins.py   # needs KiCad's symbol and footprint libraries
```

The script fails when the electrical rule check reports any error or
warning, and CI runs it on every change.

## What was checked here

- Electrical rule check: every pin has a function, no output drives
  another, every power input has a source, and no net floats.
- Power budget: the ESP32-S3 with Wi-Fi peaks near 500 mA at 3.3 V; the
  AMS1117 gives 1 A. The machine's USB port is limited to 500 mA by the
  TPS2051C. A 5 V, 2 A USB-C supply covers both with margin.
- The ESP32-S3 boots the firmware: IO0 is pulled up, EN has a 10 kΩ / 1 µF
  delay, and the CH343G's DTR and RTS drive EN and IO0 through the usual
  dual-transistor circuit, so flashing needs no button.
- Pins against the parts: `check_pins.py` compares the ESP32-S3 module,
  CH343G, AMS1117, TPS2051C, USBLC6, UMH3N, USB-C, USB-A and microSD pins
  with KiCad's reviewed symbols and footprints (0 problems; it found 27 in
  the first version, now fixed). The TPS2051C enable is active high, so R5
  keeps the machine port powered.
- LCSC numbers: each one in `bom.csv` was opened on lcsc.com on 2026-12-29
  and matches its part and footprint.
- The board cannot feed power back into the computer on its USB-C port
  (Schottky diode on VBUS).

## What still needs a person

1. **Layout.** The draft in [`layout/`](layout/) is routed and passes the
   design rule check, but no person has reviewed it. Work through
   [layout/REVIEW.md](layout/REVIEW.md) before ordering.
2. **Stock.** Every LCSC number in `bom.csv` was looked up on 2026-12-29
   and names the part it should. Stock changes; check it again before
   ordering.
3. **Back-powering the machine.** The machine port gives 5 V like a
   computer does. Some controller boards then run their logic from USB
   power. That is normal with a computer, but must be checked on each
   machine family before it is called supported.
4. **Bring-up.** Nothing here has been powered. The first boards must be
   tested for the 3.3 V rail, flashing over USB-C, Wi-Fi range with the
   chosen enclosure, and each USB serial chip family with a real machine.
5. **Certification.** The ESP32-S3-WROOM-1 module carries its own radio
   certifications (FCC, CE, Anatel), but a product sold with it still needs
   its own conformity assessment in each market.

## Licence

The design is part of the Terramold reference implementation and is under
the Apache License 2.0, like the rest of this repository.
