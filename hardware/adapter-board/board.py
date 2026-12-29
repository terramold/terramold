"""Schematic of the Terramold adapter board, as code.

Run `python board.py` to rebuild the netlist and the bill of materials and to
run the electrical rule check. The script exits with an error when the check
finds a problem, so CI keeps the schematic honest.

The board: an ESP32-S3 module that hosts the machine's USB serial port on
its native USB pins, a 3.3 V serial header for controller boards without
USB, a USB-C port that powers the board and programs it through a CH343G,
two status LEDs, a setup button and a microSD slot for larger inputs.
"""

import csv
import re
import sys
from pathlib import Path

import builtins

from skidl import ERC, POWER, SKIDL, Net, Part, Pin, generate_netlist, erc_logger

# SKiDL's no-connect net, which it puts in builtins.
NC = builtins.NC

HERE = Path(__file__).parent

# Pin functions, as SKiDL names them.
PWR_IN, PWR_OUT, IN, OUT, BIDIR, PASSIVE = (
    Pin.types.PWRIN, Pin.types.PWROUT, Pin.types.INPUT, Pin.types.OUTPUT,
    Pin.types.BIDIR, Pin.types.PASSIVE,
)

BOM = []
PARTS = {}


def part(ref, name, value, footprint, lcsc, pins, note=""):
    """A part defined here, with its pins as (number, name, function)."""
    p = Part(
        tool=SKIDL, name=name, ref_prefix=ref.rstrip("0123456789"), ref=ref, tag=ref,
        value=value, footprint=footprint,
        pins=[Pin(num=str(n), name=nm, func=f) for n, nm, f in pins],
    )
    BOM.append((ref, value, footprint, lcsc, note))
    PARTS[ref] = p
    return p


def resistor(ref, value, lcsc, note=""):
    return part(ref, "R", value, "Resistor_SMD:R_0402_1005Metric", lcsc,
                [(1, "1", PASSIVE), (2, "2", PASSIVE)], note)


def capacitor(ref, value, lcsc, size="0402", note=""):
    fp = {"0402": "Capacitor_SMD:C_0402_1005Metric", "0805": "Capacitor_SMD:C_0805_2012Metric"}[size]
    return part(ref, "C", value, fp, lcsc, [(1, "1", PASSIVE), (2, "2", PASSIVE)], note)


# Power rails.
vbus = Net("VBUS_C")      # from the USB-C port
v5 = Net("+5V")           # after the reverse-current diode
v3 = Net("+3V3")
gnd = Net("GND")
for n in (vbus, gnd):
    n.drive = POWER

# --- USB-C: power and programming -------------------------------------
j1 = part("J1", "USB_C_Receptacle_USB2.0_16P", "USB-C 16P", "Connector_USB:USB_C_Receptacle_HRO_TYPE-C-31-M-12",
          "C165948", [("A4", "VBUS", PASSIVE), ("A9", "VBUS", PASSIVE), ("B4", "VBUS", PASSIVE),
                      ("B9", "VBUS", PASSIVE), ("A6", "D+", BIDIR), ("B6", "D+", BIDIR),
                      ("A7", "D-", BIDIR), ("B7", "D-", BIDIR), ("A5", "CC1", PASSIVE),
                      ("B5", "CC2", PASSIVE), ("A8", "SBU1", PASSIVE), ("B8", "SBU2", PASSIVE),
                      ("A1", "GND", PASSIVE), ("A12", "GND", PASSIVE), ("B1", "GND", PASSIVE),
                      ("B12", "GND", PASSIVE), ("S1", "SHIELD", PASSIVE)])
r1 = resistor("R1", "5.1k", "C25905", "CC1 pull-down: asks the charger for 5 V")
r2 = resistor("R2", "5.1k", "C25905", "CC2 pull-down")
j1["VBUS"] += vbus
j1["GND", "SHIELD"] += gnd
j1["CC1"] & r1 & gnd
j1["CC2"] & r2 & gnd
usbc_dp, usbc_dm = Net("USBC_D+"), Net("USBC_D-")
j1["D+"] += usbc_dp
j1["D-"] += usbc_dm
j1["SBU1", "SBU2"] += NC

d1 = part("D1", "D_Schottky", "SS34", "Diode_SMD:D_SMA", "C8678",
          [(1, "K", PASSIVE), (2, "A", PASSIVE)], "Keeps the board from feeding the USB-C host")
d1["A"] += vbus
d1["K"] += v5
v5.drive = POWER

# --- 3.3 V regulator ----------------------------------------------------
u3 = part("U3", "AMS1117-3.3", "AMS1117-3.3", "Package_TO_SOT_SMD:SOT-223-3_TabPin2", "C6186",
          [(1, "GND", PWR_IN), (2, "VOUT", PWR_OUT), (3, "VIN", PWR_IN)], "1 A LDO; ESP32-S3 peaks near 500 mA")
u3["VIN"] += v5
u3["VOUT"] += v3
u3["GND"] += gnd
for ref, value, lcsc, net in (("C1", "22uF", "C45783", v5), ("C2", "22uF", "C45783", v3)):
    c = capacitor(ref, value, lcsc, "0805")
    c[1] += net
    c[2] += gnd

# --- ESP32-S3 module ------------------------------------------------------
u1 = part("U1", "ESP32-S3-WROOM-1-N16R8", "ESP32-S3-WROOM-1-N16R8", "RF_Module:ESP32-S3-WROOM-1",
          "C2913202", [
              (1, "GND", PWR_IN), (40, "GND", PWR_IN), (41, "GND", PWR_IN),
              (2, "3V3", PWR_IN), (3, "EN", IN),
              (27, "IO0", BIDIR), (13, "IO19_USB_D-", BIDIR), (14, "IO20_USB_D+", BIDIR),
              (37, "TXD0", OUT), (36, "RXD0", IN),
              (10, "IO17_U1TXD", OUT), (11, "IO18_U1RXD", IN),
              (18, "IO10_SD_CS", OUT), (19, "IO11_SD_MOSI", OUT), (20, "IO12_SD_CLK", OUT),
              (21, "IO13_SD_MISO", IN),
              (25, "IO48_LED_GREEN", OUT), (24, "IO47_LED_ORANGE", OUT),
          ], "16 MB flash, 8 MB PSRAM; PCB antenna must overhang the board edge")
u1["3V3"] += v3
u1["GND"] += gnd
for ref in ("C3", "C4"):
    c = capacitor(ref, "100nF" if ref == "C4" else "10uF", "C1525" if ref == "C4" else "C15525")
    c[1] += v3
    c[2] += gnd

en, io0 = Net("EN"), Net("IO0")
u1["EN"] += en
u1["IO0"] += io0
r3 = resistor("R3", "10k", "C25744", "EN pull-up")
c5 = capacitor("C5", "1uF", "C52923", note="EN delay so the module starts after 3.3 V settles")
r3[1] += v3
r3[2] += en
c5[1] += en
c5[2] += gnd
r4 = resistor("R4", "10k", "C25744", "IO0 pull-up: boots the firmware, not the loader")
r4[1] += v3
r4[2] += io0

sw1 = part("SW1", "SW_Push", "Setup button", "Button_Switch_SMD:SW_SPST_TL3342", "C2918453",
           [(1, "1", PASSIVE), (2, "2", PASSIVE)], "Press: allow a claim for a minute. Hold at power-up: reset")
sw1[1] += io0
sw1[2] += gnd
sw2 = part("SW2", "SW_Push", "Reset button", "Button_Switch_SMD:SW_SPST_TL3342", "C2918453",
           [(1, "1", PASSIVE), (2, "2", PASSIVE)])
sw2[1] += en
sw2[2] += gnd

# --- Programming bridge: CH343G with auto reset ------------------------------
u2 = part("U2", "CH343G", "CH343G", "Package_SO:SOIC-16_3.9x9.9mm_P1.27mm", "C2844153",
          [(1, "GND", PWR_IN), (2, "TXD", OUT), (3, "RXD", IN), (4, "V3", PASSIVE), (5, "UD+", BIDIR),
           (6, "UD-", BIDIR), (7, "VBUS", IN), (8, "ACT", OUT), (9, "DCD", IN), (10, "DTR", OUT),
           (11, "RTS", OUT), (12, "DSR", IN), (13, "CTS", IN), (14, "RI", IN), (15, "VIO", PWR_IN),
           (16, "VDD5", PWR_IN)],
          "USB-C serial for flashing and logs. Pinout from KiCad's CH343G symbol and LCSC C2844153")
u2["UD+"] += usbc_dp
u2["UD-"] += usbc_dm
u2["VDD5"] += v5
u2["VIO"] += v3
u2["GND"] += gnd
u2["VBUS"] += v5  # tells the CH343G the USB-C host is there
u2["ACT", "DCD", "DSR", "CTS", "RI"] += NC
c6 = capacitor("C6", "100nF", "C1525", note="CH343G V3 decoupling")
c6[1] += u2["V3"]
c6[2] += gnd
u2["TXD"] += u1["RXD0"]
u2["RXD"] += u1["TXD0"]

q1 = part("Q1", "UMH3N", "UMH3N", "Package_TO_SOT_SMD:SOT-363_SC-70-6", "C62892",
          [(1, "E1", PASSIVE), (2, "B1", PASSIVE), (3, "C2", PASSIVE), (4, "E2", PASSIVE),
           (5, "B2", PASSIVE), (6, "C1", PASSIVE)], "Dual NPN with base resistors: DTR/RTS auto reset")
dtr, rts = Net("DTR"), Net("RTS")
u2["DTR"] += dtr
u2["RTS"] += rts
q1["B1"] += dtr
q1["E1"] += rts
q1["C1"] += en
q1["B2"] += rts
q1["E2"] += dtr
q1["C2"] += io0

# --- Machine port: USB host ---------------------------------------------------
u4 = part("U4", "TPS2051C", "TPS2051CDBVR", "Package_TO_SOT_SMD:SOT-23-5", "C129581",
          [(1, "OUT", PWR_OUT), (2, "GND", PWR_IN), (3, "FLT", OUT), (4, "EN", IN), (5, "IN", PWR_IN)],
          "500 mA current-limited switch for the machine's USB power")
host_vbus = Net("HOST_VBUS")
u4["IN"] += v5
u4["GND"] += gnd
u4["OUT"] += host_vbus
r5 = resistor("R5", "10k", "C25744", "Keeps the machine port powered")
r5[1] += v5
r5[2] += u4["EN"]
r6 = resistor("R6", "10k", "C25744", "Fault pull-up (not read by firmware 0.1)")
r6[1] += v3
r6[2] += u4["FLT"]
c7 = capacitor("C7", "47uF", "C16780", "0805", "Bulk capacitance on the machine's USB power")
c7[1] += host_vbus
c7[2] += gnd

j2 = part("J2", "USB_A", "USB-A receptacle", "Connector_USB:USB_A_CONNFLY_DS1095-WNR0",
          "C19944603", [(1, "VBUS", PASSIVE), (2, "D-", BIDIR), (3, "D+", BIDIR), (4, "GND", PASSIVE),
                    (5, "Shield", PASSIVE)],
          "Plug the machine's USB cable here")
j2["VBUS"] += host_vbus
j2["GND", "Shield"] += gnd
j2["D+"] += u1["IO20_USB_D+"]
j2["D-"] += u1["IO19_USB_D-"]

u5 = part("U5", "USBLC6-2SC6", "USBLC6-2SC6", "Package_TO_SOT_SMD:SOT-23-6", "C7519",
          [(1, "IO1", PASSIVE), (2, "GND", PWR_IN), (3, "IO2", PASSIVE), (4, "IO2b", PASSIVE),
           (5, "VBUS", PWR_IN), (6, "IO1b", PASSIVE)], "ESD protection of the machine's USB lines")
u5["GND"] += gnd
u5["VBUS"] += host_vbus
u5["IO1", "IO1b"] += u1["IO20_USB_D+"]
u5["IO2", "IO2b"] += u1["IO19_USB_D-"]

# --- Machine port: 3.3 V serial header ------------------------------------------
j3 = part("J3", "Conn_01x03", "Serial header", "Connector_JST:JST_PH_B3B-PH-K_1x03_P2.00mm_Vertical",
          "C131339", [(1, "GND", PASSIVE), (2, "TX", PASSIVE), (3, "RX", PASSIVE)],
          "3.3 V only: TX of the adapter to RX of the controller")
r7 = resistor("R7", "100", "C25076", "Series resistor on TX")
r8 = resistor("R8", "100", "C25076", "Series resistor on RX")
j3["GND"] += gnd
u1["IO17_U1TXD"] & r7 & j3["TX"]
u1["IO18_U1RXD"] & r8 & j3["RX"]

# --- Status LEDs ------------------------------------------------------------------
for led_ref, r_ref, pin, colour, lcsc in (("D2", "R9", "IO48_LED_GREEN", "green", "C72043"),
                                           ("D3", "R10", "IO47_LED_ORANGE", "amber", "C72038")):
    led = part(led_ref, "LED", f"LED {colour}", "LED_SMD:LED_0603_1608Metric", lcsc,
               [(1, "K", PASSIVE), (2, "A", PASSIVE)])
    r = resistor(r_ref, "1k", "C11702")
    u1[pin] & r & led["A"]
    led["K"] += gnd

# --- microSD (for inputs larger than the PSRAM; not used by firmware 0.1) --------
j4 = part("J4", "Micro_SD_Card_Det_Hirose_DM3AT", "microSD push-push", "Connector_Card:microSD_HC_Hirose_DM3AT-SF-PEJM5",
          "C49260564", [(1, "DAT2", PASSIVE), (2, "CD_DAT3", PASSIVE), (3, "CMD", PASSIVE), (4, "VDD", PWR_IN),
                      (5, "CLK", PASSIVE), (6, "VSS", PWR_IN), (7, "DAT0", PASSIVE), (8, "DAT1", PASSIVE),
                      (9, "DET_B", PASSIVE), (10, "DET_A", PASSIVE), (11, "SHIELD", PASSIVE)])
j4["VDD"] += v3
j4["VSS", "SHIELD"] += gnd
j4["DET_A", "DET_B"] += NC  # card detect: not read by firmware 0.1
j4["CD_DAT3"] += u1["IO10_SD_CS"]
j4["CMD"] += u1["IO11_SD_MOSI"]
j4["CLK"] += u1["IO12_SD_CLK"]
j4["DAT0"] += u1["IO13_SD_MISO"]
for ref, pin in (("R11", "CMD"), ("R12", "DAT0"), ("R13", "CD_DAT3"), ("R14", "DAT1"), ("R15", "DAT2")):
    r = resistor(ref, "10k", "C25744", f"SD {pin} pull-up")
    r[1] += v3
    r[2] += j4[pin]
c8 = capacitor("C8", "10uF", "C15525", note="microSD supply")
c8[1] += v3
c8[2] += gnd

if __name__ == "__main__":
    ERC()
    netlist = HERE / "adapter-board.net"
    generate_netlist(file_=str(netlist))
    # SKiDL stamps the time it ran; drop it so the checked-in netlist only
    # changes when the circuit does.
    text = re.sub(r'\(date "[^"]*"\)', '(date "")', netlist.read_text())
    netlist.write_text(text)
    with open(HERE / "bom.csv", "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Reference", "Value", "Footprint", "LCSC", "Note"])
        for row in sorted(BOM, key=lambda r: (r[0].rstrip("0123456789"), int("".join(c for c in r[0] if c.isdigit())))):
            w.writerow(row)
    errors, warnings = erc_logger.error.count, erc_logger.warning.count
    print(f"ERC: {errors} errors, {warnings} warnings; {len(BOM)} parts")
    sys.exit(1 if errors or warnings else 0)
