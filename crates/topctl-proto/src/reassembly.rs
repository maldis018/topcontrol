//! Collects multi-frame messages (0x710C settings, 0x7132 serial, 0x1106
//! PEQ presets, 0x7133 preview state) into one [`Message`].
//!
//! Frame numbering follows the web app: multi-frame messages normally count
//! `cur` from 0, but a sequence starting at 1 is accepted too. A frame with
//! `cur` equal to the base starts a new message; a change of `total` also
//! restarts collection.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::frame::{Frame, FrameKind};

/// A complete message: one data word per frame, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    pub cmd: u16,
    pub kind: FrameKind,
    pub words: Vec<u32>,
}

impl Message {
    pub fn single(&self) -> Option<u32> {
        (self.words.len() == 1).then(|| self.words[0])
    }
}

#[derive(Debug)]
struct Partial {
    total: u8,
    base: u8,
    words: BTreeMap<u8, u32>,
}

#[derive(Debug, Default)]
pub struct Reassembler {
    partial: HashMap<u16, Partial>,
}

impl Reassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one frame; returns a message when one completes.
    pub fn push(&mut self, f: &Frame) -> Option<Message> {
        if f.total <= 1 {
            self.partial.remove(&f.cmd);
            return Some(Message {
                cmd: f.cmd,
                kind: f.kind,
                words: vec![f.data],
            });
        }
        let restart = match self.partial.get(&f.cmd) {
            None => f.cur <= 1,
            Some(p) => p.total != f.total || f.cur == p.base || f.cur < p.base,
        };
        if restart {
            if f.cur > 1 {
                // Mid-message frame with no start seen: drop it.
                self.partial.remove(&f.cmd);
                return None;
            }
            self.partial.insert(
                f.cmd,
                Partial {
                    total: f.total,
                    base: f.cur,
                    words: BTreeMap::new(),
                },
            );
        }
        let p = self.partial.get_mut(&f.cmd)?;
        let idx = f.cur - p.base;
        if idx >= p.total {
            return None;
        }
        p.words.insert(idx, f.data);
        if p.words.len() == usize::from(p.total) {
            let p = self.partial.remove(&f.cmd)?;
            return Some(Message {
                cmd: f.cmd,
                kind: f.kind,
                words: p.words.into_values().collect(),
            });
        }
        None
    }

    /// Drop any half-collected message for `cmd` (e.g. before a new read).
    pub fn reset(&mut self, cmd: u16) {
        self.partial.remove(&cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(cmd: u16, total: u8, cur: u8, data: u32) -> Frame {
        Frame {
            kind: FrameKind::WriteNack,
            total,
            cur,
            cmd,
            data,
        }
    }

    #[test]
    fn single_frames_pass_through() {
        let mut r = Reassembler::new();
        let m = r.push(&f(0x7102, 1, 1, 6)).unwrap();
        assert_eq!(m.single(), Some(6));
    }

    #[test]
    fn zero_based_out_of_order_and_duplicates() {
        let mut r = Reassembler::new();
        assert!(r.push(&f(0x7132, 3, 0, 10)).is_none());
        assert!(r.push(&f(0x7132, 3, 2, 12)).is_none());
        assert!(r.push(&f(0x7132, 3, 2, 12)).is_none());
        let m = r.push(&f(0x7132, 3, 1, 11)).unwrap();
        assert_eq!(m.words, vec![10, 11, 12]);
    }

    #[test]
    fn one_based() {
        let mut r = Reassembler::new();
        assert!(r.push(&f(0x710c, 2, 1, 1)).is_none());
        assert_eq!(r.push(&f(0x710c, 2, 2, 2)).unwrap().words, vec![1, 2]);
    }

    #[test]
    fn restart_on_new_start_and_total_change() {
        let mut r = Reassembler::new();
        assert!(r.push(&f(0x1106, 3, 0, 1)).is_none());
        assert!(r.push(&f(0x1106, 3, 1, 2)).is_none());
        // New message starts before the old one finished.
        assert!(r.push(&f(0x1106, 3, 0, 7)).is_none());
        assert!(r.push(&f(0x1106, 3, 1, 8)).is_none());
        assert_eq!(r.push(&f(0x1106, 3, 2, 9)).unwrap().words, vec![7, 8, 9]);
        // Total changes mid-way.
        assert!(r.push(&f(0x1106, 3, 0, 1)).is_none());
        assert!(r.push(&f(0x1106, 2, 0, 5)).is_none());
        assert_eq!(r.push(&f(0x1106, 2, 1, 6)).unwrap().words, vec![5, 6]);
    }

    #[test]
    fn orphan_mid_frames_dropped() {
        let mut r = Reassembler::new();
        assert!(r.push(&f(0x7132, 3, 2, 1)).is_none());
        assert!(r.push(&f(0x7132, 3, 9, 1)).is_none());
    }

    #[test]
    fn interleaved_commands() {
        let mut r = Reassembler::new();
        assert!(r.push(&f(0x710c, 2, 0, 1)).is_none());
        assert!(r.push(&f(0x7132, 2, 0, 3)).is_none());
        assert!(r.push(&f(0x7136, 1, 1, 1)).is_some());
        assert_eq!(r.push(&f(0x710c, 2, 1, 2)).unwrap().words, vec![1, 2]);
        assert_eq!(r.push(&f(0x7132, 2, 1, 4)).unwrap().words, vec![3, 4]);
    }
}
