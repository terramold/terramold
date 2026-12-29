# Adapter board layout: review before ordering

> **DRAFT. NOT FOR ORDERING.** This layout was placed from a fixed table and
> routed by [Freerouting](https://github.com/freerouting/freerouting) with no
> person looking at a single track. It passes KiCad's design rule check
> with 0 errors, and that is all it proves. An engineer has to work through
> every item below in KiCad's PCB editor before a fab gets these files.

![Draft layout, both copper layers](draft.png)

## What the draft already is

- Two layers, 80 x 50 mm, every part of [`board.py`](../board.py) placed
  with the footprint its LCSC part needs.
- Every net routed: 0.2 mm signal tracks, 0.5 mm tracks for `VBUS_C`,
  `+5V`, `+3V3`, `HOST_VBUS` and `GND`, 0.6 / 0.3 mm vias.
- Ground planes on both layers, filled.
- `python3 draft.py check` runs the design rule check and fails on any
  error or unrouted net. CI runs it on every change.

## What a person has to do

### Radio

1. **Antenna keep-out.** The ESP32-S3-WROOM-1 antenna overhangs the top
   edge by 6 mm. Check against Espressif's
   [hardware design guidelines](https://docs.espressif.com/projects/esp-hardware-design-guidelines/en/latest/esp32s3/pcb-layout-design.html)
   that there is no copper, on either layer, under or within 15 mm beside
   the antenna, and that the enclosure keeps metal away from it.
2. **Module ground.** Stitch the module's exposed pad to the bottom plane
   with the via grid Espressif shows, and add stitching vias around the
   board edge and along the ground planes.

### USB

3. **Differential pairs.** `USBC_D+/-` (USB-C to the CH343G) and the
   ESP32-S3's IO19/IO20 to the machine's USB-A port were routed as single
   tracks. Re-route both as 90 Ω differential pairs over unbroken ground,
   length-matched. The USBLC6 (U5) protects only the machine port; keep it
   right at J2, and decide whether the USB-C port needs one too.
4. **Connector positions.** The USB-A receptacle (J2) sticks out past the
   right edge on purpose, so a cable reaches it through the enclosure. Check
   the overhang against the enclosure and the connector's drawing. The
   USB-C receptacle (J1) sits on the left edge; check the same.
5. **CH343G power pins.** VBUS (pin 7) is tied to `+5V`, VIO (pin 15) to
   `+3V3`, VDD5 (pin 16) to `+5V` and V3 (pin 4) is decoupled with 100 nF.
   Check these against the WCH CH343 datasheet for the 3.3 V I/O mode.

### Power

6. **Track widths.** 0.5 mm carries the 500 mA machine port and the 3.3 V
   rail with margin on 1 oz copper; check the USB-C input for the current
   of the supply you choose, and widen where the board has room.
7. **Regulator.** Put the 22 µF and 47 µF capacitors of the AMS1117 (U3)
   right at its pins, and give its tab a copper area for heat.
8. **Machine port switch.** Keep the TPS2051C (U4) and its capacitor (C7)
   close to the USB-A receptacle.

### Mechanical and assembly

9. **microSD slot.** J4 sits inside the board. Move it so the card goes in
   from an edge the enclosure leaves open, or decide the card stays inside.
10. **Silkscreen.** The check reports 22 silkscreen warnings (overlapping
    reference designators, text over pads, text near the edge). Clean them
    up; they do not change the copper.
11. **Fab rules.** The draft uses 0.15 mm clearance and a 0.2 mm minimum
    drill, which most fabs accept. Load the chosen fab's rules (for example
    JLCPCB's) and run the check again.
12. **Stock.** The Hirose DM3AT microSD socket (C49260564) and the TL3342
    buttons (C2918453) had low stock at JLCPCB on 2026-12-29. Check stock,
    or pick another part with the same footprint, before ordering.
13. **LED colour.** D3 is C72038, a yellow Everlight LED; the firmware
    calls it orange. Either is fine, but keep the two in step.

### After the first boards

14. **Bring-up.** Nothing here has been made or powered. The first boards
    need the checks in [the board's README](../README.md#what-still-needs-a-person):
    the 3.3 V rail, flashing over USB-C, Wi-Fi range in the enclosure, and
    each USB serial chip family with a real machine.

## Rebuilding the draft

With KiCad 7 (its Python module `pcbnew`), the KiCad footprint library,
Java 17 and Freerouting 1.9:

```sh
python3 draft.py place
python3 draft.py dsn
xvfb-run -a java -jar freerouting-1.9.0.jar \
  -de adapter-board.dsn -do adapter-board.ses -mp 100
python3 draft.py ses
python3 draft.py check
```

Freerouting does not give the same tracks twice, so rebuilding changes the
layout. Once a person starts editing `adapter-board.kicad_pcb` by hand, stop
using `draft.py place` and `ses`: they would throw that work away.
