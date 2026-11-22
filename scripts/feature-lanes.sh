#!/usr/bin/env bash
# Los carriles de la puerta: qué features se encienden y dónde. Un solo dueño.
#
# QUÉ ES ESTE FICHERO
#
# La puerta corría con las features por defecto. El código detrás de una
# feature no default no se compilaba en ningún carril: `multimodal`, `ownership`,
# `program-analysis-server`, `contract-store`, `test-support` y
# `evidence-cli-ladybug` (en `cognicode-core`), `ladybug` y `multimodal` (en
# `cognicode-cli`), `petgraph-adapter` (en `cognicode-graph-algos`),
# `multimodal` y `multimodal-9ports` (en `cognicode-ladybug`) y las cinco de
# `cognicode-mcp`. Medido sobre la base `670a774b`: del orden de 8900 líneas y
# 217 tests vivían detrás de esas features, y ninguno se compilaba ni se
# corría. Una puerta en verde no miraba ese código.
#
# POR QUÉ UN FICHERO Y NO DOS LISTAS EN DOS SCRIPTES
#
# Porque dos scripts que nombran el mismo carril son dos fuentes de verdad, y
# la segunda se pudre: el gate enciende lo que dice el contrato y el contrato
# vigila lo que dice el gate, y si cada uno tiene su propia lista, el contrato
# vigila una lista que nadie corre. Los dos routes —el paso de features de
# `scripts/test-gate.sh` y el contrato `scripts/ci/test_feature_lanes.py`—
# cargan este fichero.
#
# QUÉ DECLARA
#
#   FEATURE_LANE_PACKAGES   los paquetes cuyo binario de test se corre en el
#                           carril de features. Son los paquetes que declaran
#                           una feature no default.
#
#   FEATURE_LANE_FEATURES   el inventario: una entrada `paquete:feature` por
#                           feature no default que el carril ENCIENDE. El
#                           gate la convierte en el `--features` de cargo.
#
# EL INVENTARIO ES LA DECISIÓN
#
# Una feature que aparece en `FEATURE_LANE_FEATURES` ENTRA en la puerta: se
# compila y sus tests se corren. Una feature declarada en un `Cargo.toml` y
# ausente del inventario es una feature que nadie mira, y el contrato
# `scripts/ci/test_feature_lanes.py` falla: la puerta no deja que una feature
# se esconda detrás de un `cfg`.
#
# La otra salida —retirar una feature— es retirar su código con ella: una
# feature que ya no existe no se declara en ningún `Cargo.toml` y no tiene nada
# que entrar. Por eso este fichero no tiene una lista de retiradas: retirarse
# es borrar código, y una lista de feature retiradas que sobrevive al código
# que la justificaba es una lista que miente.
#
# LO QUE EL CARRIL NECESITA DE LA MÁQUINA
#
# El carril enciende `cognicode-cli/ladybug` y con ella la biblioteca nativa
# de LadybugDB (`lbug` 0.19), que enlaza contra OpenSSL. Una máquina con el
# runtime de OpenSSL y sin el paquete de desarrollo no puede resolver
# `-lssl`: medido el 2026-11-22, el enlace muere con
# `mold: fatal: library not found: crypto`. El repo ya lo sabe: el recibo del
# bloque del 2026-11-19 en `docs/roadmap/JOURNAL.md` usa el `libssl-dev`
# extraído sin root y el gate con `LIBRARY_PATH` apuntando allí.

# Los paquetes del carril de features: los que declaran una feature no default.
FEATURE_LANE_PACKAGES="cognicode-cli cognicode-core cognicode-graph-algos cognicode-ladybug cognicode-mcp"

# El inventario: cada feature no default que el carril enciende.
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
cognicode-graph-algos:petgraph-adapter
cognicode-ladybug:multimodal
cognicode-ladybug:multimodal-9ports
cognicode-mcp:contract-store
cognicode-mcp:evidence-cli-ladybug
cognicode-mcp:multimodal
cognicode-mcp:ownership
cognicode-mcp:program-analysis-server
"
