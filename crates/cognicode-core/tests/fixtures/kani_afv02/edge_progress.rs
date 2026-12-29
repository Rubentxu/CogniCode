#![allow(unused_variables)]
pub fn step(used: i32, limit: i32) -> i32 {
    if used <= limit { used + 1 } else { used }
}

#[kani::proof]
fn check_step() {
    let limit: i32 = kani::any();
    let used: i32 = kani::any();
    kani::assume(1 <= limit && limit <= 255 && 0 <= used && used <= limit);
    kani::cover!(used == limit, "full");
    kani::cover!(used < limit, "free slot");
    let y = step(used, limit);
    assert!((used < limit && y == used + 1) || (used == limit && y == used));
}
