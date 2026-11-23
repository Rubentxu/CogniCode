# cognicode-governed-improvement

The governed-improvement loop, outside `cognicode-core`.

Decision-004 (*El bucle de mejora gobernada no vive en cognicode-core:
CogniCode aporta hechos y Guard decide*) moved the governed-improvement
modules out of the core. They live here instead.

This crate is a workspace member but **not** a default member: the default
build of the product does not compile it, and `cognicode-core` does not
publish it. Build it explicitly:

```bash
cargo build -p cognicode-governed-improvement
cargo nextest run -p cognicode-governed-improvement
```

## What is here

| Module | What it is |
| --- | --- |
| `application::ai` | The read-only AI support (e79/e80b) and its `domain::ai` vocabulary. |
| `application::evidence_bundle` | The derived operational aggregation of work results (e69). |
| `application::policy_gate` | The only authority that turns a bundle into a decision (e69). |
| `application::local_ci` | The local CI vertical orchestration (e70). |
| `application::portable_execution` | The portable execution seam (e75). |
| `application::self_hosting` | CogniCode evaluating CogniCode (e76). |
| `application::historical_replay` | The immutable OPTIMIZE/CONFIRM replay split (e81). |
| `application::shadow_evaluation` | Shadow evaluation and failure-regime diagnosis (e82). |
| `application::governed_improvement` | The governed self-improvement path (e83). |
| `application::change_proposal` | Intent-only proposals and trials (e72). |
| `application::promotion_authority` | The promotion authority (e73). |
| `application::software_world` | The software world foundation (e71). |

## What it depends on, and what it grants

The crate depends on `cognicode-core` for the canonical vocabulary it
composes — the evidence kernel, the kernel identifiers, the domain value
objects — and for nothing else. It reads facts and derives proposals.

It grants no authority of its own: the gate decides, the permit is issued by
the promotion authority, and the authority to apply lives outside this crate.
