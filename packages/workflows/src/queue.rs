pub const STREAMS: usize = 8;
const RESERVED: usize = 2;

pub fn can_start_automation(automation: usize) -> bool {
    automation < STREAMS - RESERVED
}

#[derive(Default)]
pub struct Rotation {
    turns: u8,
}

impl Rotation {
    pub fn prefer_pending_work(&self) -> bool {
        self.turns >= 3
    }

    pub fn dispatched(&mut self, interactive: bool) {
        self.turns = if interactive {
            self.turns.saturating_add(1)
        } else {
            0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn human_messages_have_reserved_capacity_and_do_not_starve_other_work() {
        assert!(can_start_automation(5));
        assert!(!can_start_automation(6));
        let mut order = Rotation::default();
        for _ in 0..3 {
            assert!(!order.prefer_pending_work());
            order.dispatched(true);
        }
        assert!(order.prefer_pending_work());
        order.dispatched(false);
        assert!(!order.prefer_pending_work());
    }
}
