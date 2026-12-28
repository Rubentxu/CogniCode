#!/usr/bin/env bash
# The gate's lanes: which features are turned on, and where. A single owner.
#
# WHAT THIS FILE IS
#
# The gate ran with the default features. The code behind a feature that is not
# default was compiled by no lane: `ownership`, `program-analysis-server`,
# `contract-store`, `test-support` and `evidence-cli-ladybug` (in
# `cognicode-core`), `petgraph-adapter` (in
# `cognicode-graph-algos`) and the four of `cognicode-mcp`. Measured over the
# base `670a774b`: around 8900 lines and 217 tests lived behind the features
# that were off the default build then, and none of them was compiled or run.
# A green gate did not look at that code.
#
# WHY ONE FILE AND NOT TWO LISTS IN TWO SCRIPTS
#
# Because two scripts that name the same lane are two sources of truth, and the
# second one rots: the gate turns on what the contract says and the contract
# watches what the gate says, and if each one has its own list, the contract
# watches a list nobody runs. Both routes —the feature step of
# `scripts/test-gate.sh` and the contract `scripts/ci/test_feature_lanes.py`—
# load this file.
#
# WHAT IT DECLARES
#
#   FEATURE_LANE_PACKAGES   the packages whose test binaries run in the feature
#                           lane. They are the packages that declare a feature
#                           that is not default.
#
#   FEATURE_LANE_FEATURES   the inventory: one `package:feature` entry per
#                           feature that is not default and that the lane TURNS
#                           ON. The gate turns it into cargo's `--features`.
#
# THE INVENTORY IS THE DECISION
#
# A feature that appears in `FEATURE_LANE_FEATURES` ENTERS the gate: it is
# compiled and its tests are run. A feature declared in a `Cargo.toml` and
# absent from the inventory is a feature nobody looks at, and the contract
# `scripts/ci/test_feature_lanes.py` fails: the gate does not let a feature
# hide behind a `cfg`.
#
# The other way out —retiring a feature— is retiring its code with it: a
# feature that no longer exists is declared in no `Cargo.toml` and has nothing
# to enter. That is why this file has no list of retirements: retiring is
# deleting code, and a list of retired features that outlives the code that
# justified it is a list that lies.
#
# WHAT THE LANE NEEDS FROM THE MACHINE
#
# Nothing native: the lane that used to turn on `cognicode-cli/ladybug` —
# and with it the LadybugDB native library (`lbug` 0.19, linked against
# OpenSSL, which on some machines dies with
# `mold: fatal: library not found: crypto`) — was retired with the adapter
# in CGH-212.04.01; the evidence store lives in cognicode-explorer now.
# Every feature left in the inventory below is pure Rust.

# The packages of the feature lane: the ones that declare a feature that is
# not default. `cognicode-cli` left this list with CGH-212.04.02 when the
# `multimodal` passthrough retired, and returned with CGH-333: the CLI
# declares `measure-alloc`, the opt-in counting global allocator the FSQ-09
# essay builds its instrumented binary with, and a declared feature the lane
# does not turn on is code the gate never compiles. `cognicode-mcp`'s
# `measure-alloc` enters the lane for the same reason: it is pure Rust and
# only swaps the global allocator when built in.
# `cognicode-domain` left this list with the packaging unit (CGH-219): the crate is gone, its
# features are `cognicode-core`'s features now, and the core lanes below
# turn them on over the merged code.
FEATURE_LANE_PACKAGES="cognicode-cli cognicode-core cognicode-graph-algos cognicode-mcp"

# The inventory: every feature that is not default and that the lane turns on.
FEATURE_LANE_FEATURES="
cognicode-cli:measure-alloc
cognicode-core:contract-store
cognicode-core:evidence-cli-ladybug
cognicode-core:ownership
cognicode-core:program-analysis-server
cognicode-core:test-support
cognicode-graph-algos:petgraph-adapter
cognicode-mcp:contract-store
cognicode-mcp:evidence-cli-ladybug
cognicode-mcp:measure-alloc
cognicode-mcp:ownership
cognicode-mcp:program-analysis-server
"
