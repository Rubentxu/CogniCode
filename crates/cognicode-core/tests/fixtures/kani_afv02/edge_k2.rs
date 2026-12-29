#![allow(unused_variables)]
pub fn step(used: i32, limit: i32) -> i32 {
    if used <= limit { used + 1 } else { used }
}

#[kani::proof]
fn check_prefix() {
    let limit: i32 = kani::any();
    kani::assume(1 <= limit && limit <= 255);
    kani::cover!(limit == 1, "smallest limit");
    let x0: i32 = 0;
    let x1 = step(x0, limit);
    assert!(x1 <= limit);
    let x2 = step(x1, limit);
    assert!(x2 <= limit);
}
