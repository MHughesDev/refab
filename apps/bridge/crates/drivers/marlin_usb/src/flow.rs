//! Line numbering and the resend window (architecture part `marlin-flow`).
//!
//! The driver sends one numbered line at a time and the next only after the
//! printer's `ok` (the connection task holds that rule). [`Flow`] numbers the
//! lines and keeps the last few framed lines, so a `Resend: <n>` from the
//! printer rewinds to line `n` and sends from there again. A resend request
//! for a line the window no longer holds (or one never sent) cannot be
//! honoured: the stream is out of step with the printer and the job stops.

use std::collections::VecDeque;
use std::fmt;

use crate::framing::frame;

/// The G-code that resets the printer's line number (`N0 M110 N0`).
pub const LINE_RESET: &str = "M110 N0";

/// Why a resend request cannot be honoured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlowError {
    /// The printer asked for a line outside `oldest..=next`.
    ResendOutsideWindow {
        requested: u32,
        /// Oldest line still held; `None` before anything was sent.
        oldest: Option<u32>,
        /// The number the next new line gets.
        next: u32,
    },
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowError::ResendOutsideWindow {
                requested,
                oldest,
                next,
            } => match oldest {
                Some(o) => write!(
                    f,
                    "the printer asked to resend line {requested}, but only lines {o} to {} can be resent",
                    next.saturating_sub(1)
                ),
                None => write!(
                    f,
                    "the printer asked to resend line {requested} before any line was sent"
                ),
            },
        }
    }
}

impl std::error::Error for FlowError {}

/// A framed line and its number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Framed {
    pub number: u32,
    pub text: String,
}

/// Numbers outgoing lines and holds the resend window.
#[derive(Clone, Debug)]
pub struct Flow {
    next: u32,
    window: VecDeque<Framed>,
    capacity: usize,
}

impl Flow {
    /// A flow that keeps the last `capacity` lines (at least 1) for resends.
    pub fn new(capacity: usize) -> Self {
        Flow {
            next: 0,
            window: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// The number the next line gets.
    pub fn next_number(&self) -> u32 {
        self.next
    }

    /// Starts numbering again: returns `N0 M110 N0*125`, after which the
    /// next line is number 1. The window is emptied except for that line.
    pub fn reset(&mut self) -> Framed {
        self.window.clear();
        self.next = 0;
        self.frame(LINE_RESET)
    }

    /// Frames `gcode` as the next line and keeps it in the window.
    pub fn frame(&mut self, gcode: &str) -> Framed {
        let framed = Framed {
            number: self.next,
            text: frame(self.next, gcode),
        };
        self.next = self.next.wrapping_add(1);
        self.window.push_back(framed.clone());
        while self.window.len() > self.capacity {
            self.window.pop_front();
        }
        framed
    }

    /// The lines to send again after `Resend: <requested>`: from `requested`
    /// up to the last line sent. Asking for the next, not yet sent, line is
    /// valid and needs nothing resent.
    pub fn rewind(&self, requested: u32) -> Result<Vec<Framed>, FlowError> {
        let out_of_window = || FlowError::ResendOutsideWindow {
            requested,
            oldest: self.window.front().map(|f| f.number),
            next: self.next,
        };
        if requested == self.next {
            return Ok(Vec::new());
        }
        let Some(start) = self.window.iter().position(|f| f.number == requested) else {
            return Err(out_of_window());
        };
        Ok(self.window.iter().skip(start).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::checksum;

    fn number_of(line: &str) -> u32 {
        line[1..line.find(' ').unwrap()].parse().unwrap()
    }

    #[test]
    fn line_numbers_sequential_and_m110_reset() {
        let mut flow = Flow::new(8);
        let reset = flow.reset();
        assert_eq!(reset.text, "N0 M110 N0*125");
        assert_eq!(flow.next_number(), 1);
        let lines: Vec<Framed> = (0..20).map(|i| flow.frame(&format!("G1 X{i}"))).collect();
        for (i, f) in lines.iter().enumerate() {
            assert_eq!(f.number, i as u32 + 1);
            assert_eq!(number_of(&f.text), f.number);
            let (body, cs) = f.text.split_once('*').unwrap();
            assert_eq!(checksum(body).to_string(), cs);
        }
        // M110 starts again at 1, whatever came before.
        assert_eq!(flow.reset().number, 0);
        assert_eq!(flow.frame("M105").number, 1);
        assert_eq!(flow.next_number(), 2);
    }

    #[test]
    fn resend_rewinds_to_line() {
        let mut flow = Flow::new(8);
        flow.reset();
        for i in 1..=5 {
            flow.frame(&format!("G1 X{i}"));
        }
        let again = flow.rewind(3).unwrap();
        let numbers: Vec<u32> = again.iter().map(|f| f.number).collect();
        assert_eq!(numbers, vec![3, 4, 5]);
        assert_eq!(again[0].text, frame(3, "G1 X3"));
        // Rewinding does not change numbering: the next new line is 6.
        assert_eq!(flow.next_number(), 6);
        // The last line alone (the usual case with one line in flight).
        assert_eq!(flow.rewind(5).unwrap().len(), 1);
        // The line not sent yet: nothing to resend.
        assert!(flow.rewind(6).unwrap().is_empty());
    }

    #[test]
    fn resend_outside_window_is_error() {
        let mut flow = Flow::new(4);
        flow.reset();
        for i in 1..=10 {
            flow.frame(&format!("G1 X{i}"));
        }
        // The window holds lines 7..=10.
        assert!(flow.rewind(7).is_ok());
        assert_eq!(
            flow.rewind(6),
            Err(FlowError::ResendOutsideWindow {
                requested: 6,
                oldest: Some(7),
                next: 11
            })
        );
        // A line never sent.
        assert!(flow.rewind(12).is_err());
        let msg = flow.rewind(2).unwrap_err().to_string();
        assert!(msg.contains("only lines 7 to 10"), "{msg}");
        // Before anything was sent only line 0 is acceptable.
        let fresh = Flow::new(4);
        assert!(fresh.rewind(0).unwrap().is_empty());
        assert!(fresh.rewind(1).is_err());
    }
}
