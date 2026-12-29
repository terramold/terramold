"""Checks the board's pin numbers against KiCad's symbol library.

KiCad's official symbols are drawn from each part's datasheet and reviewed
by its librarians, so they are a second, independent source for the pin
numbers in board.py. For every part that has a KiCad symbol, every pin of
the part here must exist in the symbol under the same number and an
equivalent name, and must use the footprint the symbol names, if any.

Run with the KiCad symbol library installed (`apt install kicad-symbols`)
and footprints (`kicad-footprints`), or with KICAD_SYMBOL_DIR and
KICAD_FOOTPRINT_DIR pointing at them. Exits with an error on any
mismatch.
"""

import glob
import os
import re
import sys

import board

SYMBOL_DIR = os.environ.get("KICAD_SYMBOL_DIR", "/usr/share/kicad/symbols")
FOOTPRINT_DIR = os.environ.get("KICAD_FOOTPRINT_DIR", "/usr/share/kicad/footprints")

# Reference -> KiCad symbol. Parts without one (passives, the JST header)
# are checked by their footprints' two pads only.
SYMBOLS = {
    "U1": "ESP32-S3-WROOM-1",
    "U2": "CH343G",
    "U3": "AMS1117-3.3",
    "U4": "TPS2051CDBV",
    "U5": "USBLC6-2SC6",
    "Q1": "UMH3N",
    "J1": "USB_C_Receptacle_USB2.0_16P",
    "J2": "USB_A",
    "J4": "Micro_SD_Card_Det_Hirose_DM3AT",
}

# Names used here that differ from KiCad's only in spelling.
# Pins that must always be wired, even where a part has several.
GROUNDS = {"GND", "VSS", "SHIELD"}

ALIASES = {"VOUT": "VO", "VIN": "VI", "CD_DAT3": "DAT3/CD"}


def block(text, start):
    depth = 0
    for i in range(start, len(text)):
        if text[i] == "(":
            depth += 1
        elif text[i] == ")":
            depth -= 1
            if depth == 0:
                return text[start : i + 1]
    raise ValueError("unbalanced symbol file")


def symbol(name):
    """Pins of a KiCad symbol as {number: name}, and its footprint."""
    for path in glob.glob(os.path.join(SYMBOL_DIR, "*.kicad_sym")):
        text = open(path, encoding="utf-8").read()
        found = re.search(r'\(symbol "%s"' % re.escape(name), text)
        if not found:
            continue
        body = block(text, found.start())
        parent = re.search(r'\(extends "([^"]+)"\)', body)
        if parent:
            pins, footprint = symbol(parent.group(1))
        else:
            pins = {
                num: nm
                for nm, num in re.findall(
                    r'\(pin \w+ \w+.*?\(name "([^"]*)".*?\(number "([^"]*)"', body, re.S
                )
            }
            footprint = ""
        own = re.search(r'\(property "Footprint" "([^"]*)"', body)
        return pins, (own.group(1) if own and own.group(1) else footprint)
    raise LookupError(f"no KiCad symbol named {name} in {SYMBOL_DIR}")


def normal(name):
    """A pin name with KiCad's overbar and our suffixes taken off."""
    name = ALIASES.get(name, name)
    name = re.sub(r"~\{([^}]*)\}", r"\1", name)
    name = name.replace("I/O", "IO").upper()
    return name


def same(ours, theirs):
    a, b = normal(ours), normal(theirs)
    # "IO20_USB_D+" is IO20; "IO1b" is the second IO1 pad.
    return a == b or a.split("_")[0] == b or a.rstrip("B") == b


def main():
    problems = []
    parts = board.PARTS
    for ref, name in SYMBOLS.items():
        pins, footprint = symbol(name)
        part = parts[ref]
        for pin in part.pins:
            theirs = pins.get(str(pin.num))
            if theirs is None:
                problems.append(f"{ref} pin {pin.num} ({pin.name}): {name} has no such pin")
            elif not same(pin.name, theirs):
                problems.append(f"{ref} pin {pin.num}: {pin.name} here, {theirs} in {name}")
        have = {str(pin.num) for pin in part.pins}
        for num, theirs in pins.items():
            if normal(theirs) in GROUNDS and num not in have:
                problems.append(f"{ref} pin {num} ({theirs}) of {name} is missing here")
        if footprint and footprint != part.footprint:
            problems.append(f"{ref}: footprint {part.footprint} here, {footprint} in {name}")
    # Every pin must land on a pad of the footprint KiCad has for it.
    for ref, part in parts.items():
        library, name = part.footprint.split(":")
        path = os.path.join(FOOTPRINT_DIR, f"{library}.pretty", f"{name}.kicad_mod")
        if not os.path.exists(path):
            problems.append(f"{ref}: no KiCad footprint {part.footprint}")
            continue
        pads = set(re.findall(r'\(pad "?([^" ]*)"?', open(path, encoding="utf-8").read()))
        for pin in part.pins:
            if str(pin.num) not in pads:
                problems.append(f"{ref} pin {pin.num} ({pin.name}): no such pad on {name}")
    for problem in problems:
        print(problem)
    print(f"{len(SYMBOLS)} parts checked against KiCad symbols, {len(parts)} against footprints, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
