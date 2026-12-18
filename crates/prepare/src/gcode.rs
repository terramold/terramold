//! Reading G-code to find what it commands.
//!
//! The analysis follows the modal state of the program (units, absolute or
//! relative distances, motion mode, feed and spindle) to compute the box the
//! motion stays in, the highest feed and spindle values, the tools it uses
//! and an estimate of its duration. It understands the subset of G-code that
//! slicers and CAM programs emit for Marlin, Klipper, GRBL and LinuxCNC.

use terramold_model::fdm::{TemperaturePeaks, scan_gcode};

/// The feed rate assumed for rapid moves, in millimetres per minute, when
/// estimating duration.
pub const DEFAULT_RAPID_RATE: f64 = 1000.0;

/// A point in machine coordinates, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Point {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
}

/// The box that commanded motion stays in.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bounds {
    /// Lowest coordinate on each axis.
    pub min: Point,
    /// Highest coordinate on each axis.
    pub max: Point,
}

impl Bounds {
    fn at(p: Point) -> Self {
        Bounds { min: p, max: p }
    }

    fn include(&mut self, p: Point) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.min.z = self.min.z.min(p.z);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
        self.max.z = self.max.z.max(p.z);
    }
}

/// The highest value of a parameter and the line that first commands it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    /// The value.
    pub value: f64,
    /// The 1-based line number.
    pub line: usize,
}

/// What a G-code program commands.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Analysis {
    /// Number of lines.
    pub lines: usize,
    /// The box the motion stays in, or `None` when nothing moves.
    pub bounds: Option<Bounds>,
    /// Highest feed rate, in millimetres per minute.
    pub max_feed_rate: Option<f64>,
    /// Highest `S` value: spindle speed on a CNC, power on a laser.
    pub max_spindle: Option<Peak>,
    /// Tools selected with `T`, in the order they first appear.
    pub tools: Vec<u32>,
    /// Estimated duration in seconds, from distances and feed rates only.
    pub duration_seconds: f64,
    /// Distance moved while a laser or spindle is on with a positive `S`.
    pub laser_on_distance: f64,
    /// Highest heater targets, for FDM programs.
    pub temperatures: TemperaturePeaks,
}

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Rapid,
    Linear,
    ArcClockwise,
    ArcCounterClockwise,
}

struct State {
    position: Point,
    scale: f64,
    relative: bool,
    motion: Motion,
    feed: f64,
    spindle_on: bool,
    s: f64,
}

/// Analyzes a G-code program.
pub fn analyze(gcode: &str) -> Analysis {
    let mut a = Analysis {
        temperatures: scan_gcode(gcode),
        ..Analysis::default()
    };
    let mut st = State {
        position: Point::default(),
        scale: 1.0,
        relative: false,
        motion: Motion::Rapid,
        feed: 0.0,
        spindle_on: false,
        s: 0.0,
    };
    for (index, raw) in gcode.lines().enumerate() {
        a.lines += 1;
        let words = words(&strip_comments(raw));
        if words.is_empty() {
            continue;
        }
        apply_line(&mut a, &mut st, &words, index + 1);
    }
    a
}

fn apply_line(a: &mut Analysis, st: &mut State, words: &[(char, f64)], line: usize) {
    let get = |letter: char| words.iter().find(|(l, _)| *l == letter).map(|(_, v)| *v);
    for &(letter, value) in words {
        // Codes are compared in tenths, so that G91.1 is not taken for G91.
        let code = (value * 10.0).round() as i64;
        match (letter, code) {
            ('G', 0) => st.motion = Motion::Rapid,
            ('G', 10) => st.motion = Motion::Linear,
            ('G', 20) => st.motion = Motion::ArcClockwise,
            ('G', 30) => st.motion = Motion::ArcCounterClockwise,
            ('G', 200) => st.scale = 25.4,
            ('G', 210) => st.scale = 1.0,
            ('G', 900) => st.relative = false,
            ('G', 910) => st.relative = true,
            ('M', 30 | 40) => st.spindle_on = true,
            ('M', 50) => st.spindle_on = false,
            ('T', _) if value >= 0.0 && value.fract() == 0.0 => {
                let tool = value as u32;
                if !a.tools.contains(&tool) {
                    a.tools.push(tool);
                }
            }
            _ => {}
        }
    }
    if let Some(f) = get('F') {
        st.feed = f * st.scale;
        a.max_feed_rate = Some(a.max_feed_rate.map_or(st.feed, |m: f64| m.max(st.feed)));
    }
    if let Some(s) = get('S') {
        st.s = s;
        if a.max_spindle.is_none_or(|p| s > p.value) {
            a.max_spindle = Some(Peak { value: s, line });
        }
    }
    let has_axis = ['X', 'Y', 'Z'].iter().any(|l| get(*l).is_some());
    if !has_axis {
        return;
    }
    // A line with axis words but no motion word uses the modal motion.
    let start = st.position;
    let axis = |letter: char, current: f64| match get(letter) {
        Some(v) if st.relative => current + v * st.scale,
        Some(v) => v * st.scale,
        None => current,
    };
    let end = Point {
        x: axis('X', start.x),
        y: axis('Y', start.y),
        z: axis('Z', start.z),
    };
    let bounds = a.bounds.get_or_insert(Bounds::at(start));
    bounds.include(start);
    bounds.include(end);
    let length = match st.motion {
        Motion::ArcClockwise | Motion::ArcCounterClockwise => {
            let clockwise = st.motion == Motion::ArcClockwise;
            arc(
                bounds,
                start,
                end,
                get('I'),
                get('J'),
                get('R'),
                st.scale,
                clockwise,
            )
        }
        _ => distance(start, end),
    };
    let rate = match st.motion {
        Motion::Rapid => DEFAULT_RAPID_RATE,
        _ => st.feed,
    };
    if rate > 0.0 {
        a.duration_seconds += length / rate * 60.0;
    }
    if st.motion != Motion::Rapid && st.spindle_on && st.s > 0.0 {
        a.laser_on_distance += length;
    }
    st.position = end;
}

/// Adds the extremes of an arc in the XY plane to `bounds` and returns its length.
#[allow(clippy::too_many_arguments)]
fn arc(
    bounds: &mut Bounds,
    start: Point,
    end: Point,
    i: Option<f64>,
    j: Option<f64>,
    r: Option<f64>,
    scale: f64,
    clockwise: bool,
) -> f64 {
    let center = match (i, j, r) {
        (i, j, _) if i.is_some() || j.is_some() => (
            start.x + i.unwrap_or(0.0) * scale,
            start.y + j.unwrap_or(0.0) * scale,
        ),
        (_, _, Some(r)) => match center_from_radius(start, end, r * scale, clockwise) {
            Some(c) => c,
            None => return distance(start, end),
        },
        _ => return distance(start, end),
    };
    let radius = (start.x - center.0).hypot(start.y - center.1);
    let a0 = (start.y - center.1).atan2(start.x - center.0);
    let a1 = (end.y - center.1).atan2(end.x - center.0);
    let tau = std::f64::consts::TAU;
    let mut sweep = if clockwise { a0 - a1 } else { a1 - a0 };
    sweep = sweep.rem_euclid(tau);
    if sweep < 1e-9 {
        sweep = tau;
    }
    for k in 0..4 {
        let angle = f64::from(k) * std::f64::consts::FRAC_PI_2;
        let offset = if clockwise { a0 - angle } else { angle - a0 }.rem_euclid(tau);
        if offset <= sweep + 1e-9 {
            bounds.include(Point {
                x: center.0 + radius * angle.cos(),
                y: center.1 + radius * angle.sin(),
                z: start.z,
            });
        }
    }
    let planar = radius * sweep;
    planar.hypot(end.z - start.z)
}

fn center_from_radius(start: Point, end: Point, r: f64, clockwise: bool) -> Option<(f64, f64)> {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let chord = dx.hypot(dy);
    if chord == 0.0 || chord > 2.0 * r.abs() + 1e-9 {
        return None;
    }
    let h = (r * r - chord * chord / 4.0).max(0.0).sqrt();
    let (mx, my) = (start.x + dx / 2.0, start.y + dy / 2.0);
    // A positive R takes the short arc; the sign of the offset depends on the direction.
    let side = if clockwise == (r > 0.0) { -1.0 } else { 1.0 };
    Some((mx - side * h * dy / chord, my + side * h * dx / chord))
}

fn distance(a: Point, b: Point) -> f64 {
    ((b.x - a.x).powi(2) + (b.y - a.y).powi(2) + (b.z - a.z).powi(2)).sqrt()
}

fn strip_comments(line: &str) -> String {
    let code = line.split(';').next().unwrap_or("");
    let mut out = String::with_capacity(code.len());
    let mut depth = 0u32;
    for c in code.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Splits a line into address words such as `('G', 1.0)`, with or without spaces.
fn words(code: &str) -> Vec<(char, f64)> {
    let mut out = Vec::new();
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].to_ascii_uppercase();
        i += 1;
        if !c.is_ascii_alphabetic() {
            continue;
        }
        let begin = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | '-' | '+'))
        {
            i += 1;
        }
        let number: String = chars[begin..i].iter().collect();
        if let Ok(value) = number.parse::<f64>() {
            out.push((c, value));
        } else if number.is_empty() && c.is_ascii_alphabetic() {
            // A bare letter, such as a Klipper macro name, is not an address word.
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
        }
    }
    out
}
