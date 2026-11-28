//! Digests use the format required by the specification.

use terramold_model::digest;

#[test]
fn sha256_uses_the_specification_format() {
    assert_eq!(
        digest::sha256(b"abc"),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(digest::matches(b"abc", &digest::sha256(b"abc")));
    assert!(!digest::matches(b"abd", &digest::sha256(b"abc")));
}
