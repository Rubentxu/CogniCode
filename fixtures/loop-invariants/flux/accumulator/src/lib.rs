// AFV-10 (CGH-368) Flux comparable attempt: relational accumulator
// invariant `acc == 2 * i`. Flux 9f00f61 infers loop invariants from
// its qualifier templates; the relational equality between the two
// locals is not inferred, so the postcondition and the strict
// overflow check on `acc += 2` cannot be proved (executed log in
// ../../evidence/). rust-loop-v1 proves the same property from the
// explicit invariant. Declared NON-comparable on this operation:
// inferred-invariant inference vs explicit invariant VCs.
#![feature(register_tool)]
#![allow(unused_variables)]
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(usize[@n]) -> usize{v: v == 2 * n}
    requires n <= 10)]
pub fn count_double(n: usize) -> usize {
    let mut i: usize = 0;
    let mut acc: usize = 0;
    while i < n {
        acc += 2;
        i += 1;
    }
    acc
}
