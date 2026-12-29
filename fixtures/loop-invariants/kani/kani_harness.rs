// AFV-10 (CGH-368) Kani comparable harnesses (Kani 0.69.0 standalone).
// Run: kani --default-unwind 12 kani_harness.rs   (sufficient for n <= 10)
//      kani --default-unwind 3  kani_harness.rs   (insufficient unwinding)
// See ../run-oracles.sh and ../evidence/ for the executed logs.

pub fn count_double(n: usize) -> usize {
    let mut i: usize = 0;
    let mut acc: usize = 0;
    while i < n {
        acc += 2;
        i += 1;
    }
    acc
}

/// Bound mutant: `i <= n` overshoots by one iteration.
pub fn count_double_mutant(n: usize) -> usize {
    let mut i: usize = 0;
    let mut acc: usize = 0;
    while i <= n {
        acc += 2;
        i += 1;
    }
    acc
}

#[kani::proof]
fn check_count_double() {
    let n: usize = kani::any();
    kani::assume(n <= 10);
    assert_eq!(count_double(n), 2 * n);
}

#[kani::proof]
fn check_count_double_mutant() {
    let n: usize = kani::any();
    kani::assume(n <= 10);
    assert_eq!(count_double_mutant(n), 2 * n);
}
