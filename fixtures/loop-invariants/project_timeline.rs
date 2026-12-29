// AFV-10 (CGH-368) independent fixture: project timeline counter.
//
// Pure scalar local state only: `week` advances from `start_week`
// to `horizon_week`, counting the planned weeks in `planned`.
// Certified under the rust-loop-v1 profile in
// crates/cognicode-core/tests/it/afv10_loop_invariance.rs with:
//   pre:       start_week <= horizon_week && horizon_week <= 52
//   invariant: planned + start_week == week && week <= horizon_week
//   variant:   horizon_week - week
//   post:      out + start_week == horizon_week
// Only this week-counting operation is claimed certified; the
// fixture asserts nothing about calendars, weekends or scheduling
// policy.

pub fn plan_span(start_week: usize, horizon_week: usize) -> usize {
    let mut week: usize = start_week;
    let mut planned: usize = 0;
    while week < horizon_week {
        week += 1;
        planned += 1;
    }
    planned
}
