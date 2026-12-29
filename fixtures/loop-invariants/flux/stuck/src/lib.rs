// AFV-10 (CGH-368) Flux comparable attempt: the loop never advances
// `i`, so it diverges for every n > 0, yet the exit postcondition
// `v == n` is the same one Flux proves for `counter`. Flux checks
// refinement safety of reachable exits; it has no separate
// termination/variant obligation. rust-loop-v1 keeps termination a
// separate axis (variant_decrease refuted -> partial correctness
// only). Declared NON-comparable on the termination axis.
#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(usize[@n]) -> usize{v: v == n}
    requires n <= 10)]
pub fn stuck_count(n: usize) -> usize {
    let mut i: usize = 0;
    while i < n {
        let _seen: usize = i;
    }
    i
}
