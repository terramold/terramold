//! Attempt and staged file names.

use terramold_driver_http::{attempt_file, attempt_from_file, split_path, staged_file};
use terramold_model::AttemptId;

#[test]
fn attempt_ids_survive_the_trip_through_a_file_name() {
    for id in ["bracket-1", "a/b c?-2", "ünïcode-3", "~tilde-4"] {
        let id = AttemptId::from(id);
        let file = attempt_file(&id);
        assert!(file.starts_with("terramold/attempts/"), "{file}");
        assert!(file.ends_with(".gcode"));
        let name = file.trim_start_matches("terramold/attempts/");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-~".contains(c)),
            "{file}"
        );
        assert_eq!(attempt_from_file(&file), Some(id));
    }
    assert_eq!(attempt_from_file("benchy.gcode"), None);
    assert_eq!(attempt_from_file("terramold/attempts/bad~zz.gcode"), None);
}

#[test]
fn a_staged_file_is_named_after_its_digest() {
    assert_eq!(staged_file("sha256:abc"), "terramold/staged/abc.gcode");
}

#[test]
fn splits_a_path_into_folder_and_file() {
    assert_eq!(
        split_path("terramold/staged/abc.gcode"),
        ("terramold/staged", "abc.gcode")
    );
    assert_eq!(split_path("abc.gcode"), ("", "abc.gcode"));
}
