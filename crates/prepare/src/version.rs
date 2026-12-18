//! Tool versions and the version requirements a Job may set.

use std::cmp::Ordering;
use std::fmt;

/// A dotted numeric version such as `2.3.1`. Missing parts count as zero.
#[derive(Debug, Clone, Eq)]
pub struct Version(Vec<u64>);

impl Version {
    /// Parses a version made of one to four numbers separated by dots.
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Option<Vec<u64>> = text.trim().split('.').map(|p| p.parse().ok()).collect();
        let parts = parts?;
        (1..=4).contains(&parts.len()).then_some(Version(parts))
    }

    /// Finds the first dotted version in a tool's output, such as
    /// `OrcaSlicer-2.3.1-beta`.
    pub fn find_in(text: &str) -> Option<Self> {
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i].is_ascii_digit() && (i == 0 || !chars[i - 1].is_ascii_alphanumeric()) {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                let candidate: String = chars[start..i].iter().collect();
                let candidate = candidate.trim_end_matches('.');
                if candidate.contains('.')
                    && let Some(v) = Version::parse(candidate)
                {
                    return Some(v);
                }
            }
            i += 1;
        }
        None
    }

    fn part(&self, i: usize) -> u64 {
        self.0.get(i).copied().unwrap_or(0)
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.0.len().max(other.0.len());
        (0..n)
            .map(|i| self.part(i).cmp(&other.part(i)))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.0.iter().map(u64::to_string).collect();
        f.write_str(&parts.join("."))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

/// A requirement such as `2.3.1`, `>=2.3.0` or `>=2.0, <3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionReq(Vec<(Op, Version)>);

/// A requirement that could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid version requirement {0:?}")]
pub struct InvalidVersionReq(pub String);

impl VersionReq {
    /// Parses comma-separated comparisons; a bare version means equal.
    pub fn parse(text: &str) -> Result<Self, InvalidVersionReq> {
        let invalid = || InvalidVersionReq(text.to_string());
        let mut out = Vec::new();
        for part in text.split(',') {
            let part = part.trim();
            let (op, rest) = [
                (">=", Op::Ge),
                ("<=", Op::Le),
                (">", Op::Gt),
                ("<", Op::Lt),
                ("=", Op::Eq),
            ]
            .iter()
            .find_map(|(prefix, op)| part.strip_prefix(prefix).map(|r| (*op, r)))
            .unwrap_or((Op::Eq, part));
            out.push((op, Version::parse(rest).ok_or_else(invalid)?));
        }
        Ok(VersionReq(out))
    }

    /// Whether `v` satisfies every comparison.
    pub fn matches(&self, v: &Version) -> bool {
        self.0.iter().all(|(op, bound)| match op {
            Op::Eq => v == bound,
            Op::Gt => v > bound,
            Op::Ge => v >= bound,
            Op::Lt => v < bound,
            Op::Le => v <= bound,
        })
    }
}
