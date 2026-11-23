# cognicode-domain

The domain layer of CogniCode, as a crate of its own: the value objects, the aggregates, the services and the ports that describe what the code means, with no grammar and no protocol attached.

## What it holds

Pure domain logic — entities, value objects, aggregates, services and traits — with no parser, no storage and no transport. The rules that guard it:

- no `tree-sitter` grammar: the ports name the shape of a parse, and the parser adapter owns the tree type;
- no `lsp-types`: the ports name the shape of a file system, and the adapter owns the key type;
- no upward import: the domain imports nothing from the application, infrastructure or interface layers.

## Features

The features of `cognicode-core` are the features of this crate, and the core forwards them. The default is the core's default.

| Feature | Enables |
|---|---|
| `persistence` | Durable snapshots and content hashing (default). |
| `multimodal` | The generic graph layer and the docs-source adapter. |
| `ownership` | CODEOWNERS parsing and git-blame authorship; calls the `git` CLI. |
| `evidence-kernel` | The evidence kernel types, ports and in-memory stores. |
| `program-analysis-server` | Server-side data-flow, interprocedural summaries and taint. |
| `contract-store` | The contract generate and validate tools; no store adapter ships yet. |
| `test-support` | Test utilities such as `MockClock`; not covered by the policy. |
| `evidence-cli-ladybug` | The `evidence` CLI subcommands bound to the LadybugDB store; for the workspace binaries. |

## Where it is used

`cognicode-core` depends on this crate and re-exports it, so the published path `cognicode_core::domain` keeps answering for every consumer that already spells it. The CLI, the MCP server and the guard keep their imports unchanged.
