// AFV-02 (CGH-360) Kani harness over the scalar logic of the real
// product function `QueuePolicy::admits`
// (crates/cognicode-core/src/application/change_tracking/scheduling.rs).
// The logic is copied stand-alone (ConsumerClass as a bool: agent
// vs CI) because this fixture is a single-file Kani crate; the
// parity lane manifest records that provenance explicitly and a
// linked-original harness inside the crate remains future work.
#![allow(unused_variables)]

pub struct QueuePolicy {
    pub capacity: usize,
    pub ci_reserved: usize,
}

impl QueuePolicy {
    pub fn admits(&self, agent: bool, agent_active: usize, ci_active: usize) -> bool {
        let total = agent_active.saturating_add(ci_active);
        if total >= self.capacity {
            return false;
        }
        if agent {
            agent_active < self.capacity.saturating_sub(self.ci_reserved)
        } else {
            true
        }
    }
}

#[kani::proof]
fn check_admits() {
    let capacity: usize = kani::any();
    let ci_reserved: usize = kani::any();
    let agent_active: usize = kani::any();
    let ci_active: usize = kani::any();
    kani::assume(capacity <= 255 && ci_reserved <= 255);
    kani::assume(agent_active <= 255 && ci_active <= 255);
    kani::cover!(ci_reserved >= 1, "reserve in play");
    let policy = QueuePolicy {
        capacity,
        ci_reserved,
    };
    let total = agent_active.saturating_add(ci_active);
    let agent_ok = policy.admits(true, agent_active, ci_active);
    assert!(!agent_ok || total < capacity);
    assert!(!agent_ok || agent_active + ci_reserved < capacity || ci_reserved > capacity);
    let ci_ok = policy.admits(false, agent_active, ci_active);
    assert!(!ci_ok || total < capacity);
}
