// AFV-02 (CGH-360) control mutant of `queue_admits.rs`: the
// `total >= capacity` guard is removed, so admission past capacity
// becomes reachable. The harness assertion below is EXPECTED TO
// FAIL under Kani; the parity lane counts a matched expected
// failure as agreement, not as a discrepancy.
#![allow(unused_variables)]

pub struct QueuePolicy {
    pub capacity: usize,
    pub ci_reserved: usize,
}

impl QueuePolicy {
    pub fn admits(&self, agent: bool, agent_active: usize, ci_active: usize) -> bool {
        if agent {
            agent_active < self.capacity.saturating_sub(self.ci_reserved)
        } else {
            true
        }
    }
}

#[kani::proof]
fn check_admits_mutant() {
    let capacity: usize = kani::any();
    let ci_reserved: usize = kani::any();
    let agent_active: usize = kani::any();
    let ci_active: usize = kani::any();
    kani::assume(capacity <= 255 && ci_reserved <= 255);
    kani::assume(agent_active <= 255 && ci_active <= 255);
    let policy = QueuePolicy {
        capacity,
        ci_reserved,
    };
    let total = agent_active.saturating_add(ci_active);
    let ci_ok = policy.admits(false, agent_active, ci_active);
    assert!(!ci_ok || total < capacity);
}
