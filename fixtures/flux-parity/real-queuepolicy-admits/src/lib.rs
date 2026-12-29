#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::refined_by(c: int)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConsumerClass {
    #[flux::variant(ConsumerClass[0])]
    Agent,
    #[flux::variant(ConsumerClass[1])]
    Ci,
}
#[flux::refined_by(cap: int, res: int)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueuePolicy {
    #[flux::field(usize[cap])]
    pub capacity: usize,
    #[flux::field(usize[res])]
    pub ci_reserved: usize,
}
impl QueuePolicy {
    #[flux::opts(check_overflow = "strict")]
    #[flux::sig(fn(&QueuePolicy[@cap, @res], ConsumerClass[@class], usize[@agent_active], usize[@ci_active]) -> bool{v: v}
        requires cap >= 1 && agent_active + ci_active < cap && class == 1)]
    #[must_use]
    pub fn admits(&self, class: ConsumerClass, agent_active: usize, ci_active: usize) -> bool {
        let total = agent_active.saturating_add(ci_active);
        if total >= self.capacity {
            return false;
        }
        match class {
            ConsumerClass::Agent => agent_active < self.capacity.saturating_sub(self.ci_reserved),
            ConsumerClass::Ci => true,
        }
    }
}
