#![feature(register_tool)]
#![allow(unused_variables)]
// CGH-376 anti-over-approval counterexample (not a comparable
// sheet): both contracts claim a saturating operation equals
// the plain mathematical operation, which is false at the
// bounds (usize::MAX.saturating_add(1) == usize::MAX, not
// usize::MAX + 1; 0_usize.saturating_sub(1) == 0, not -1). With
// the upstream std extern specs resolved (clamp semantics),
// Flux must reject both postconditions (E0999). If these were
// accepted, the saturating model would be over-approving.
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(usize[@a], usize[@b]) -> usize{v: v == a + b})]
pub fn sat_add_eq_plain(a: usize, b: usize) -> usize {
    a.saturating_add(b)
}
#[flux::opts(check_overflow = "strict")]
#[flux::sig(fn(usize[@a], usize[@b]) -> usize{v: v == a - b})]
pub fn sat_sub_eq_plain(a: usize, b: usize) -> usize {
    a.saturating_sub(b)
}
