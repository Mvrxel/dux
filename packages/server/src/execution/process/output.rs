//! Keeps the start and the end of command output within a fixed budget.
use std::collections::VecDeque;

/// Bytes this byte takes in the JSON result, so escapes cannot push a reply over its limit.
fn cost(byte: u8) -> usize {
    match byte {
        b'"' | b'\\' | b'\n' | b'\r' | b'\t' => 2,
        0..0x20 => 6,
        _ => 1,
    }
}

pub(super) struct Output {
    limit: usize,
    head: Vec<u8>,
    head_cost: usize,
    head_full: bool,
    tail: VecDeque<u8>,
    tail_cost: usize,
    omitted: usize,
}

impl Output {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            head: Vec::new(),
            head_cost: 0,
            head_full: false,
            tail: VecDeque::new(),
            tail_cost: 0,
            omitted: 0,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        let head_limit = self.limit / 4;
        for &byte in bytes {
            let cost = cost(byte);
            if !self.head_full && self.head_cost + cost <= head_limit {
                self.head.push(byte);
                self.head_cost += cost;
                continue;
            }
            self.head_full = true;
            self.tail.push_back(byte);
            self.tail_cost += cost;
            while self.tail_cost > self.limit - head_limit
                && let Some(dropped) = self.tail.pop_front()
            {
                self.tail_cost -= self::cost(dropped);
                self.omitted += 1;
            }
        }
    }

    pub fn truncated(&self) -> bool {
        self.omitted > 0
    }

    pub fn text(self) -> String {
        let mut bytes = self.head;
        if self.omitted > 0 {
            bytes.extend(format!("\n[… {} bytes omitted …]\n", self.omitted).bytes());
        }
        bytes.extend(self.tail);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_output_is_complete_and_long_output_keeps_both_ends() {
        let mut short = Output::new(40);
        short.push("zażółć gęślą\n".as_bytes());
        assert!(!short.truncated());
        assert_eq!(short.text(), "zażółć gęślą\n");

        let mut long = Output::new(40);
        for chunk in ["start", &"x".repeat(100_000), "end"] {
            long.push(chunk.as_bytes());
        }
        assert!(long.truncated());
        let text = long.text();
        assert!(text.starts_with("start"), "{text}");
        assert!(text.ends_with("end"), "{text}");
        assert!(text.contains("99968 bytes omitted"), "{text}");
    }

    #[test]
    fn escapes_count_towards_the_limit() {
        let mut output = Output::new(6000);
        output.push(&[0x1b; 50_000]);
        let json = serde_json::to_string(&output.text()).expect("text must serialize");
        assert!(json.len() < 6100, "{}", json.len());
    }
}
