// AFV-10 (CGH-368) Flux comparable: plain counter. Flux infers the
// loop invariant (`i <= n`) by liquid inference and proves the
// postcondition without any loop annotation. Comparable with the
// inductive VCs of rust-loop-v1 on this operation.
#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(usize[@n]) -> usize{v: v == n}
    requires n <= 10)]
pub fn count_to(n: usize) -> usize {
    let mut i: usize = 0;
    while i < n {
        i += 1;
    }
    i
}
