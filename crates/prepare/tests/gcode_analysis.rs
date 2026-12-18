//! What the G-code analysis finds in a program.

use terramold_prepare::gcode::analyze;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn bounds_follow_absolute_moves_from_the_origin() {
    let a = analyze("G21 G90\nG0 X10 Y5\nG1 X40 Y20 Z-2 F600\nG0 Z5\n");
    let b = a.bounds.unwrap();
    assert_eq!((b.min.x, b.min.y, b.min.z), (0.0, 0.0, -2.0));
    assert_eq!((b.max.x, b.max.y, b.max.z), (40.0, 20.0, 5.0));
}

#[test]
fn relative_moves_and_inches_are_converted() {
    let a = analyze("G20\nG91\nG1 X1 F10\nG1 X1\n");
    let b = a.bounds.unwrap();
    assert!(close(b.max.x, 50.8));
    // 10 inch/min is 254 mm/min.
    assert!(close(a.max_feed_rate.unwrap(), 254.0));
}

#[test]
fn comments_and_line_numbers_are_ignored() {
    let a = analyze("N10 G1 X5 ; X99\n(G1 X88) G1 Y3 F100\n%\n");
    let b = a.bounds.unwrap();
    assert_eq!(b.max.x, 5.0);
    assert_eq!(b.max.y, 3.0);
}

#[test]
fn an_arc_extends_bounds_past_its_end_points() {
    // A clockwise half circle from (0,0) to (20,0) around (10,0) passes Y 10.
    let a = analyze("G90\nG1 X0 Y0 F100\nG2 X20 Y0 I10 J0\n");
    let b = a.bounds.unwrap();
    assert!(close(b.max.y, 10.0), "max y {}", b.max.y);
    assert!(close(b.max.x, 20.0));
}

#[test]
fn spindle_speed_and_its_line_are_recorded() {
    let a = analyze("M3 S8000\nG1 X1 F100\nM3 S12000\nM5\n");
    let s = a.max_spindle.unwrap();
    assert_eq!(s.value, 12000.0);
    assert_eq!(s.line, 3);
}

#[test]
fn duration_counts_feed_moves_and_rapids() {
    // 100 mm at 600 mm/min is 10 s; 100 mm rapid at the default 1000 mm/min is 6 s.
    let a = analyze("G90\nG1 X100 F600\nG0 X0\n");
    assert!(close(a.duration_seconds, 16.0), "{}", a.duration_seconds);
}

#[test]
fn laser_distance_counts_moves_with_the_beam_on() {
    let a = analyze("G90\nM4 S1000\nG1 X10 F600\nM5\nG1 X20\n");
    assert!(close(a.laser_on_distance, 10.0));
}

#[test]
fn tools_are_listed_once() {
    let a = analyze("T1 M6\nG1 X1 F1\nT2 M6\nT1 M6\n");
    assert_eq!(a.tools, vec![1, 2]);
}

#[test]
fn empty_input_has_no_bounds() {
    let a = analyze("; nothing\n");
    assert!(a.bounds.is_none());
    assert_eq!(a.lines, 1);
}
