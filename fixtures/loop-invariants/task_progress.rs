// AFV-10 (CGH-368) independent fixture: backlog task-state draining.
//
// Pure scalar local state only (no I/O, no heap): `completed` tasks
// already done plus `remaining` tasks still open, advanced one task
// per iteration until nothing remains. Certified under the
// rust-loop-v1 profile in
// crates/cognicode-core/tests/it/afv10_loop_invariance.rs with:
//   pre:       done <= total && total <= 50
//   invariant: completed + remaining == total && remaining <= total
//   variant:   remaining
//   post:      out == total
// Only this operation is claimed certified; the fixture asserts
// nothing about task storage, ordering or persistence.

pub fn drain_tasks(done: usize, total: usize) -> usize {
    let mut completed: usize = done;
    let mut remaining: usize = total - done;
    while remaining > 0 {
        remaining -= 1;
        completed += 1;
    }
    completed
}
