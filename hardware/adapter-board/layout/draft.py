"""Builds an autorouted DRAFT layout of the adapter board. NOT FOR ORDERING.

It places every part of board.py on a two-layer 80 x 50 mm board, routes it
with Freerouting and leaves the result for a person to finish in KiCad's PCB
editor. Placement is a fixed table: it keeps the module's
antenna over the top edge and the connectors on the board edges, and
nothing else. See REVIEW.md for what a person has to do before anyone
orders this board.

Usage, with KiCad 7's Python (pcbnew) and Java:

    python3 draft.py place    # writes adapter-board.kicad_pcb, unrouted
    python3 draft.py dsn      # writes adapter-board.dsn for Freerouting
    python3 draft.py ses      # imports adapter-board.ses, adds ground planes
    python3 draft.py check    # design rule check: fails on any error
"""

import os
import re
import sys
from pathlib import Path

import pcbnew

HERE = Path(__file__).parent
sys.path.insert(0, str(HERE.parent))
import board  # noqa: E402  (the schematic as code)

FOOTPRINTS = os.environ.get("KICAD_FOOTPRINT_DIR", "/usr/share/kicad/footprints")
PCB = HERE / "adapter-board.kicad_pcb"
WIDTH, HEIGHT = 80.0, 50.0

# Where each part goes: centre (mm from the top-left corner) and rotation
# (degrees). Groups: power and the USB-C bridge on the left, the module at
# the top with its antenna over the top edge, the machine port on the right,
# the microSD at the bottom edge, buttons and LEDs at the bottom right.
PLACES = {
    # module: antenna 6 mm beyond the top edge, nothing under it
    "U1": (40.0, 7.0, 0),
    # USB-C, power and programming, left edge
    "J1": (4.0, 30.0, 270), "R1": (11.0, 25.0, 90), "R2": (11.0, 35.0, 90),
    "D1": (14.0, 40.0, 0), "U3": (7.0, 46.0, 0), "C1": (17.0, 46.0, 90), "C2": (21.0, 46.0, 90),
    "U2": (19.0, 30.0, 0), "C6": (14.0, 30.0, 90), "Q1": (26.0, 22.0, 0),
    "R3": (26.0, 26.0, 0), "C5": (26.0, 28.0, 0), "R4": (26.0, 30.0, 0),
    "C3": (24.0, 37.0, 90), "C4": (27.0, 37.0, 90),
    # machine port, right edge
    "J2": (71.0, 30.0, 90), "U5": (62.0, 33.0, 90), "U4": (62.0, 41.0, 0),
    "R5": (58.0, 44.0, 0), "R6": (58.0, 46.0, 0), "C7": (67.0, 45.5, 0),
    "J3": (74.0, 10.0, 270), "R7": (66.0, 8.0, 0), "R8": (66.0, 12.0, 0),
    # microSD, bottom edge
    "J4": (42.0, 36.2, 0), "R11": (27.0, 41.0, 90), "R12": (28.5, 41.0, 90),
    "R13": (30.0, 41.0, 90), "R14": (27.0, 45.0, 90), "R15": (28.5, 45.0, 90),
    "C8": (30.5, 45.0, 90),
    # buttons and LEDs, bottom right
    "SW1": (54.0, 24.0, 0), "SW2": (63.0, 24.0, 0),
    "D2": (52.0, 30.0, 0), "R9": (52.0, 32.0, 0), "D3": (52.0, 35.0, 0), "R10": (52.0, 37.0, 0),
}


def mm(value):
    return pcbnew.FromMM(value)


def load(name):
    library, footprint = name.split(":")
    return pcbnew.FootprintLoad(os.path.join(FOOTPRINTS, f"{library}.pretty"), footprint)


def place():
    pcb = pcbnew.BOARD()
    settings = pcb.GetDesignSettings()
    settings.SetCopperLayerCount(2)
    settings.m_TrackMinWidth = mm(0.15)
    settings.m_MinClearance = mm(0.15)
    settings.m_ViasMinSize = mm(0.6)
    settings.m_MinThroughDrill = mm(0.2)  # the module's thermal vias

    nets = {}

    def net(name):
        if name not in nets:
            item = pcbnew.NETINFO_ITEM(pcb, name)
            pcb.Add(item)
            nets[name] = item
        return nets[name]

    for ref, part in board.PARTS.items():
        fp = load(part.footprint)
        fp.SetReference(ref)
        fp.SetFPID(pcbnew.LIB_ID(*part.footprint.split(":")))
        fp.SetValue(str(part.value))
        pcb.Add(fp)
        for pin in part.pins:
            if pin.net is None or pin.net.name.startswith("__NOCONNECT"):
                continue
            for pad in fp.Pads():
                if pad.GetNumber() == str(pin.num):
                    pad.SetNet(net(pin.net.name))
        x, y, angle = PLACES[ref]
        fp.SetPosition(pcbnew.VECTOR2I(mm(x), mm(y)))
        fp.SetOrientationDegrees(angle)

    outline = [(0, 0), (WIDTH, 0), (WIDTH, HEIGHT), (0, HEIGHT)]
    for (x1, y1), (x2, y2) in zip(outline, outline[1:] + outline[:1]):
        seg = pcbnew.PCB_SHAPE(pcb)
        seg.SetShape(pcbnew.SHAPE_T_SEGMENT)
        seg.SetStart(pcbnew.VECTOR2I(mm(x1), mm(y1)))
        seg.SetEnd(pcbnew.VECTOR2I(mm(x2), mm(y2)))
        seg.SetLayer(pcbnew.Edge_Cuts)
        seg.SetWidth(mm(0.1))
        pcb.Add(seg)

    note = pcbnew.PCB_TEXT(pcb)
    note.SetText("DRAFT - NOT FOR ORDERING - see REVIEW.md")
    note.SetPosition(pcbnew.VECTOR2I(mm(62), mm(48)))
    note.SetLayer(pcbnew.F_SilkS)
    pcb.Add(note)
    pcb.Save(str(PCB))


# Nets that carry current get wider tracks (um): the USB-C input, the 5 V
# and 3.3 V rails and the machine's USB power.
POWER = ("VBUS_C", "+5V", "+3V3", "HOST_VBUS", "GND")
POWER_WIDTH = 500


def dsn():
    pcb = pcbnew.LoadBoard(str(PCB))
    path = HERE / "adapter-board.dsn"
    if not pcbnew.ExportSpecctraDSN(pcb, str(path)):
        sys.exit("could not export the Specctra file")
    # KiCad 7's Python cannot assign net classes, so give Freerouting a
    # power class in the Specctra file itself.
    text = path.read_text()
    for net in POWER:
        text = re.sub(r'(\(class kicad_default[^()]*?)\s"?%s"?(?=[\s)])' % re.escape(net), r"\1", text)
    power = " ".join(POWER)
    rule = f"""    (class power {power}
      (circuit
        (use_via Via[0-1]_600:300_um)
      )
      (rule
        (width {POWER_WIDTH})
        (clearance 200.1)
      )
    )
"""
    text = text.replace("    (class kicad_default", rule + "    (class kicad_default", 1)
    path.write_text(text)


def tokens(text):
    return re.findall(r'\(|\)|"[^"]*"|[^\s()]+', text)


def tree(items):
    """Turns s-expression tokens into nested lists."""
    stack = [[]]
    for item in items:
        if item == "(":
            stack.append([])
        elif item == ")":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(item.strip('"'))
    return stack[0][0]


def ses():
    """Adds Freerouting's wires and vias to the board, then ground planes.

    KiCad 7 can import a Specctra session only from its PCB editor, so the
    session is read here: coordinates are tenths of a micrometre, with y up.
    """
    pcb = pcbnew.LoadBoard(str(PCB))
    session = tree(tokens((HERE / "adapter-board.ses").read_text()))
    network = next(n for n in session if isinstance(n, list) and n[0] == "routes")
    network = next(n for n in network if isinstance(n, list) and n[0] == "network_out")
    layers = {"F.Cu": pcbnew.F_Cu, "B.Cu": pcbnew.B_Cu}

    def point(x, y):
        return pcbnew.VECTOR2I(int(x) * 100, -int(y) * 100)

    for net in network[1:]:
        info = pcb.FindNet(net[1])
        for item in net[2:]:
            if item[0] == "wire":
                path = item[1]
                layer, width, coords = path[1], int(path[2]) * 100, path[3:]
                points = [point(coords[i], coords[i + 1]) for i in range(0, len(coords), 2)]
                for start, end in zip(points, points[1:]):
                    track = pcbnew.PCB_TRACK(pcb)
                    track.SetStart(start)
                    track.SetEnd(end)
                    track.SetWidth(width)
                    track.SetLayer(layers[layer])
                    track.SetNet(info)
                    pcb.Add(track)
            elif item[0] == "via":
                via = pcbnew.PCB_VIA(pcb)
                via.SetPosition(point(item[2], item[3]))
                via.SetWidth(mm(0.6))
                via.SetDrill(mm(0.3))
                via.SetNet(info)
                pcb.Add(via)

    gnd = pcb.FindNet("GND")
    for layer in (pcbnew.F_Cu, pcbnew.B_Cu):
        zone = pcbnew.ZONE(pcb)
        zone.SetLayer(layer)
        zone.SetNet(gnd)
        zone.SetLocalClearance(mm(0.3))
        zone.SetPadConnection(pcbnew.ZONE_CONNECTION_FULL)
        poly = zone.Outline()
        poly.NewOutline()
        for x, y in ((0.5, 0.5), (WIDTH - 0.5, 0.5), (WIDTH - 0.5, HEIGHT - 0.5), (0.5, HEIGHT - 0.5)):
            poly.Append(mm(x), mm(y))
        pcb.Add(zone)
    pcbnew.ZONE_FILLER(pcb).Fill(pcb.Zones())
    pcb.Save(str(PCB))


def check():
    """Fails when the design rule check finds an error or a net is unrouted.

    Warnings (silkscreen overlaps, footprints that differ from the library)
    are printed but allowed: REVIEW.md lists them for the person who
    finishes the layout.
    """
    import collections
    import tempfile

    # fp-lib-table names the libraries through this variable.
    os.environ.setdefault("KICAD7_FOOTPRINT_DIR", FOOTPRINTS)
    pcb = pcbnew.LoadBoard(str(PCB))
    with tempfile.TemporaryDirectory() as tmp:
        report = Path(tmp) / "drc.rpt"
        pcbnew.WriteDRCReport(pcb, str(report), pcbnew.EDA_UNITS_MILLIMETRES, True)
        text = report.read_text()
    items = re.findall(r"^\[([a-z_]+)\]:.*\n(?:.*\n)*?\s+.*Severity: (\w+)", text, re.M)
    counts = collections.Counter(f"{severity} {kind}" for kind, severity in items)
    for name, count in sorted(counts.items()):
        print(f"{count:4} {name}")
    wanted = {pin.net.name for part in board.PARTS.values() for pin in part.pins
              if pin.net is not None and not pin.net.name.startswith("__NOCONNECT")}
    missing = sorted(wanted - {str(name) for name in pcb.GetNetsByName().keys()})
    errors = sum(count for name, count in counts.items() if name.startswith("error"))
    if missing:
        print("nets missing from the board:", ", ".join(missing))
    if errors or missing:
        sys.exit(f"design rule check failed: {errors} errors")
    print("design rule check: 0 errors")


if __name__ == "__main__":
    {"place": place, "dsn": dsn, "ses": ses, "check": check}[sys.argv[1]]()
