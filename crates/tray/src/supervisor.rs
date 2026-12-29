//! Keeping the agent running where no service manager does it.
//!
//! On Windows the app itself keeps the agent running: it starts the agent
//! when the agent's console stops answering, and waits longer after each
//! start that did not bring it back.

/// Misses in a row before the first start.
const FIRST: u32 = 2;

/// The most misses waited for between starts.
const MOST: u32 = 64;

/// Decides when to start the agent, from what each status poll saw.
#[derive(Debug)]
pub struct Supervisor {
    misses: u32,
    wait: u32,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self {
            misses: 0,
            wait: FIRST,
        }
    }
}

impl Supervisor {
    /// Records one poll: whether the console `answered`, and whether the
    /// agent this app started is still `running`. Returns whether to start
    /// the agent now.
    pub fn observe(&mut self, answered: bool, running: bool) -> bool {
        if answered {
            self.misses = 0;
            self.wait = FIRST;
            return false;
        }
        if running {
            return false;
        }
        self.misses += 1;
        if self.misses < self.wait {
            return false;
        }
        self.misses = 0;
        self.wait = (self.wait * 2).min(MOST);
        true
    }
}
