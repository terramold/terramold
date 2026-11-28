//! How lines are cleaned, framed and answered on each firmware.

/// What a line from the firmware means to the sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// The last line was accepted.
    Ok,
    /// The firmware asks for this line number again.
    Resend(u64),
    /// The firmware is working on a long command and is still alive.
    Busy,
    /// A report, an echo or an error that a resend request follows.
    Info,
    /// The firmware refused a line or stopped, for this reason.
    Fault(String),
}

/// Marlin and other RepRap firmwares: numbered lines with an XOR checksum,
/// answered with `ok`.
pub mod marlin {
    use super::Reply;

    /// Errors that the firmware follows with a resend request.
    const RECOVERABLE: [&str; 4] = [
        "checksum mismatch",
        "line number is not last line number",
        "no checksum",
        "no line number",
    ];

    /// The command in a line, without its comment, or `None` when nothing
    /// is left to send.
    pub fn clean(line: &str) -> Option<String> {
        let code = line.split(';').next().unwrap_or_default().trim();
        (!code.is_empty()).then(|| code.to_owned())
    }

    /// The XOR of every byte.
    pub fn checksum(text: &str) -> u8 {
        text.bytes().fold(0, |c, b| c ^ b)
    }

    /// A command as line `number`, with its checksum and a newline.
    pub fn frame(number: u64, command: &str) -> String {
        let body = format!("N{number} {command}");
        let checksum = checksum(&body);
        format!("{body}*{checksum}\n")
    }

    /// Reads a line from the firmware.
    pub fn parse(line: &str) -> Reply {
        let line = line.trim();
        if line.starts_with("ok") {
            return Reply::Ok;
        }
        if let Some(rest) = line
            .strip_prefix("Resend:")
            .or_else(|| line.strip_prefix("rs "))
        {
            let digits = rest.trim().trim_start_matches('N');
            return digits.parse().map_or(Reply::Info, Reply::Resend);
        }
        if line.starts_with("busy:") || line.starts_with("echo:busy:") {
            return Reply::Busy;
        }
        if let Some(error) = line.strip_prefix("Error:") {
            let lower = error.to_ascii_lowercase();
            if RECOVERABLE.iter().any(|e| lower.contains(e)) {
                return Reply::Info;
            }
            return Reply::Fault(error.trim().to_owned());
        }
        Reply::Info
    }
}

/// GRBL: plain lines answered with `ok`, `error:N` or `ALARM:N`.
pub mod grbl {
    use super::Reply;

    /// The command in a line, without comments and in upper case, or `None`
    /// when nothing is left to send.
    pub fn clean(line: &str) -> Option<String> {
        let code = line.split(';').next().unwrap_or_default();
        let mut text = String::with_capacity(code.len());
        let mut depth = 0usize;
        for c in code.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ if depth == 0 => text.push(c.to_ascii_uppercase()),
                _ => {}
            }
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        (!words.is_empty()).then(|| words.join(" "))
    }

    /// Reads a line from the controller.
    pub fn parse(line: &str) -> Reply {
        let line = line.trim();
        if line == "ok" {
            Reply::Ok
        } else if line.starts_with("error:") || line.starts_with("ALARM:") {
            Reply::Fault(line.to_owned())
        } else {
            Reply::Info
        }
    }
}
