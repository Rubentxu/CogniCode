# AFV-05 contrast corpus (frozen)

`corpus.json` was written on 2026-12-29, before the formal-selection code it
measures existed on this branch, at base
`447b5d82e16cce6604fa0062a4dd358ba1d529f2`. The relevant sets were labelled
by hand from the two synthetic worlds the integration test builds (a
QueuePolicy-shaped world mirroring
`application/change_tracking/scheduling.rs`, and a Storage-shaped world):
which symbols a reader needs to locate, edit or assess the impact of each
task. Cosmetic helpers and invariants nothing reaches are labelled excluded;
for a body-only change, consumers are excluded because the declared symbol
did not materially change.

Rules for anyone re-measuring:

- Do not edit `corpus.json` to make a run pass. A label change is a new
  corpus with a new `frozen` note, measured from zero.
- Thresholds (`min_recall`, `min_precision`) are part of the frozen file and
  were declared before the formal selection was measured.
- Declared base for every metric: `max_tokens = 1500` under `Utf8UpperBound`
  over the rendered text; JSON size is the exact byte count of the
  serialized formal context; calls are agent-side (1 preparation plus 1 per
  detail fetch).
- If labels ever had to be derived from a selection's own output, that run
  is development, not validation, and must be named as such. These were not.
