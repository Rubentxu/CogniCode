#!/usr/bin/env bash
# Gate a publication on the complete certification selection.
#
# A publication is not scoped by the batch: it demands the whole test scope,
# the whole mutant scope and every declared prerequisite present. This script
# is the single check the publication paths call before making anything
# public; it requires GATE_CERTIFICATION=publish so the caller cannot forget
# which certification it is asking for.
set -uo pipefail

SCRIPT_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REPO_ROOT="${SCRIPT_ROOT}"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo-root)
      [ "$#" -ge 2 ] || { echo "usage: $0 [--repo-root <path>]" >&2; exit 2; }
      REPO_ROOT="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
done
REPO_ROOT="$(cd "${REPO_ROOT}" && pwd)"

if [ "${GATE_CERTIFICATION:-}" != "publish" ]; then
  printf 'BLOCKED: publication requires GATE_CERTIFICATION=publish (got %s)\n' \
    "${GATE_CERTIFICATION:-unset}" >&2
  exit 3
fi

RADIUS_RC=0
RADIUS="$(python3 "${SCRIPT_ROOT}/scripts/gate_scope.py" \
  --repo-root "${REPO_ROOT}" --base HEAD --certification publish)" || RADIUS_RC=$?

radius_field() {
  printf '%s\n' "${RADIUS}" | sed -n "s/^$1=//p"
}

R_STATUS="$(radius_field status)"
R_CERT="$(radius_field certification)"
R_FULL="$(radius_field test-scope-full)"
R_MODE="$(radius_field mutant-mode)"
R_BLOCKED="$(radius_field blocked)"
R_BLOCKED_REASONS="$(radius_field blocked-reasons)"
R_MUTANT_SCOPE="$(radius_field mutant-scope)"
R_WORKSPACE="$(radius_field workspace)"

if [ "${RADIUS_RC}" -ne 0 ] || [ "${R_STATUS}" != "ok" ]; then
  printf 'BLOCKED: the complete publication certification could not be selected: %s\n' \
    "$(radius_field reason)" >&2
  exit 3
fi

missing=""
if [ "${R_CERT}" != "complete" ]; then
  missing="${missing} certification=${R_CERT:-unset}"
fi
if [ "${R_FULL}" != "true" ]; then
  missing="${missing} test-scope-full=${R_FULL:-unset}"
fi
if [ "${R_MODE}" != "full" ]; then
  missing="${missing} mutant-mode=${R_MODE:-unset}"
fi
if [ "${R_BLOCKED}" = "true" ]; then
  missing="${missing} blocked-prerequisites: ${R_BLOCKED_REASONS}"
fi
if [ "${R_MUTANT_SCOPE}" != "${R_WORKSPACE}" ]; then
  missing="${missing} mutant-scope=${R_MUTANT_SCOPE:-empty} != workspace=${R_WORKSPACE:-empty}"
fi

if [ -n "${missing}" ]; then
  printf 'BLOCKED: publication requires the complete certification; missing:%s\n' "${missing}" >&2
  exit 3
fi

printf 'CERTIFIED: publication allowed with the complete certification (%s)\n' \
  "${R_MUTANT_SCOPE}"
exit 0
