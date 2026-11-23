#!/usr/bin/env bash
# The gate's lanes: which features are turned on, and where. A single owner.
#
# WHAT THIS FILE IS
#
# The gate ran with the default features. The code behind a feature that is not
# default was compiled by no lane: `multimodal`, `ownership`,
# `program-analysis-server`, `contract-store`, `test-support` and
# `evidence-cli-ladybug` (in `cognicode-core`), `ladybug` and `multimodal` (in
# `cognicode-cli`), `petgraph-adapter` (in `cognicode-graph-algos`),
# `multimodal` and `multimodal-9ports` (in `cognicode-ladybug`) and the five of
# `cognicode-mcp`. Measured over the base `670a774b`: around 8900 lines and
# 217 tests lived behind those features, and none of them was compiled or run.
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
# The lane turns on `cognicode-cli/ladybug` and with it the native library of
# LadybugDB (`lbug` 0.19), which links against OpenSSL. A machine with the
# OpenSSL runtime and without the development package cannot resolve `-lssl`:
# measured on 2026-11-22, the link dies with
# `mold: fatal: library not found: crypto`. The repository already knows it:
# the receipt of the 2026-11-19 block in `docs/roadmap/JOURNAL.md` uses the
# `libssl-dev` extracted without root and the gate with `LIBRARY_PATH` pointing
# there.

# The packages of the feature lane: the ones that declare a feature that is
# not default.
FEATURE_LANE_PACKAGES="cognicode-cli cognicode-core cognicode-domain cognicode-graph-algos cognicode-ladybug cognicode-mcp"

# The inventory: every feature that is not default and that the lane turns on.
FEATURE_LANE_FEATURES="
cognicode-cli:cognicode-ladybug
cognicode-cli:ladybug
cognicode-cli:multimodal
cognicode-core:contract-store
cognicode-core:evidence-cli-ladybug
cognicode-core:multimodal
cognicode-core:ownership
cognicode-core:program-analysis-server
cognicode-core:test-support
cognicode-domain:contract-store
cognicode-domain:evidence-cli-ladybug
cognicode-domain:multimodal
cognicode-domain:ownership
cognicode-domain:program-analysis-server
cognicode-domain:test-support
cognicode-graph-algos:petgraph-adapter
cognicode-ladybug:multimodal
cognicode-ladybug:multimodal-9ports
cognicode-mcp:contract-store
cognicode-mcp:evidence-cli-ladybug
cognicode-mcp:multimodal
cognicode-mcp:ownership
cognicode-mcp:program-analysis-server
"
