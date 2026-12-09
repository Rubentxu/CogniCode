#!/usr/bin/env python3
"""Contract: the policy guard identifies its allowed signers by digest.

The guard used to carry the ten allowed addresses in clear, in a public
repository. It now carries the SHA-256 digest of the lowercased address and
compares the digest of the address it reads from the pull request.

The guard runs on a GitHub runner against the real API, so this contract
drives it with simulated data: a stub `gh` answers the three calls the guard
makes, out of the environment. No token and no network are involved.

The identities the stub answers with are assembled at runtime, so no
address is written in clear in this file either.

Run: python3 scripts/run_contract_tests.py scripts/ci/test_policy_guard_identity_allowlist.py
"""

from __future__ import annotations

import hashlib
import os
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GUARD = ROOT / ".github" / "scripts" / "policy-guard.sh"
DEADLINE_SECONDS = 60

# The address shape the guard reads. `example.invalid` is reserved by
# RFC 2606 and cannot belong to anybody.
FIXTURE_LOCAL = "contract-probe"
FIXTURE_DOMAIN = "example.invalid"
IDENTITY = f"{FIXTURE_LOCAL}@{FIXTURE_DOMAIN}"
IDENTITY_MIXED_CASE = f"{FIXTURE_LOCAL.upper()}@{FIXTURE_DOMAIN.upper()}"

# An address in clear. The pattern is assembled from its parts so that this
# file does not carry one either.
LOCAL_PART = r"[A-Za-z0-9._%+-]+"
DOMAIN_PART = r"[A-Za-z0-9.-]+"
TLD_PART = r"[A-Za-z]{2,}"
ADDRESS = re.compile(f"{LOCAL_PART}@{DOMAIN_PART}\\.{TLD_PART}")

# A conventional pull request and a conventional commit, so the guard's
# verdict is about the identity and about nothing else.
FIXTURE_TITLE = "fix(core): fixture pull request"
FIXTURE_MESSAGE = "fix(core): fixture commit"
FIXTURE_SHA = "0123456789abcdef0123456789abcdef01234567"

STUB_GH = """#!/usr/bin/env bash
# Stub for `gh`: answers the calls the guard makes, out of the environment.
set -euo pipefail
path=''
jq=''
while [ "$#" -gt 0 ]; do
  case "$1" in
    --jq) jq="$2"; shift 2 ;;
    --paginate) shift ;;
    api) shift ;;
    *) if [ -z "$path" ]; then path="$1"; fi; shift ;;
  esac
done
case "$path" in
  */commits)
    printf '%s\\t%s\\t%s\\t%s\\n' "$STUB_SHA" "$STUB_MESSAGE" "$STUB_AUTHOR" "$STUB_COMMITTER"
    ;;
  *)
    case "$jq" in
      .title) printf '%s\\n' "$STUB_TITLE" ;;
      .body) printf '%s\\n' "$STUB_BODY" ;;
    esac
    ;;
esac
"""


def sha256_hex(value: str) -> str:
    """The digest of a string, as the guard computes it."""
    return hashlib.sha256(value.encode("utf-8")).hexdigest()


def allowlist_digests() -> list[str]:
    """The built-in digest list of the guard, read from the script itself."""
    source = GUARD.read_text(encoding="utf-8")
    match = re.search(r"allowed_email_hashes='([^']*)'", source)
    assert match, "the guard declares no built-in digest list"
    return [line.strip() for line in match.group(1).splitlines() if line.strip()]


def run_guard(identity: str, allowlist: str | None = None) -> tuple[int, str, str]:
    """Run the guard against a stub `gh` that signs with `identity`.

    `allowlist` replaces the built-in digest list, which is how a run is
    driven with an identity whose digest is known without naming any of the
    real addresses.
    """
    with tempfile.TemporaryDirectory() as tmp:
        stub = Path(tmp) / "gh"
        stub.write_text(STUB_GH, encoding="utf-8")
        stub.chmod(0o755)

        env = dict(os.environ)
        env["PATH"] = f"{tmp}{os.pathsep}{env['PATH']}"
        env["GITHUB_REPOSITORY"] = "acme/widgets"
        env["STUB_SHA"] = FIXTURE_SHA
        env["STUB_TITLE"] = FIXTURE_TITLE
        env["STUB_BODY"] = ""
        env["STUB_MESSAGE"] = FIXTURE_MESSAGE
        env["STUB_AUTHOR"] = identity
        env["STUB_COMMITTER"] = identity
        if allowlist is not None:
            env["POLICY_GUARD_ALLOWED_EMAIL_HASHES"] = allowlist

        done = subprocess.run(
            ["bash", str(GUARD), "42"],
            env=env,
            capture_output=True,
            text=True,
            timeout=DEADLINE_SECONDS,
        )
        return done.returncode, done.stdout, done.stderr


def test_the_guard_carries_no_address_in_clear() -> None:
    """The script must not carry an address, not even a generic one."""
    source = GUARD.read_text(encoding="utf-8")
    found = ADDRESS.findall(source)
    assert not found, f"the guard carries addresses in clear: {found}"
    # The only '@' the guard needs is the jq format `@tsv`.
    assert "@" not in source.replace("@tsv", ""), (
        "the guard carries an '@' character: nothing in it needs one, and an "
        "address cannot exist without one"
    )


def test_the_allowlist_is_a_list_of_digests() -> None:
    digests = allowlist_digests()
    assert len(digests) == 10, f"expected the ten allowed identities, found {len(digests)}"
    assert len(set(digests)) == 10, "the digest list carries a duplicate"
    for digest in digests:
        assert re.fullmatch(r"[0-9a-f]{64}", digest), f"not a lowercase hex SHA-256: {digest}"


def test_an_identity_outside_the_allowlist_is_denied() -> None:
    """The verdict does not change: an unknown identity blocks the merge."""
    code, out, err = run_guard(IDENTITY)
    assert code == 1, f"expected exit 1, got {code}: {err}"
    assert out == "", f"the guard wrote to stdout: {out}"
    assert "DENY GCTL-ID" in err, err
    assert "author email is not in the allowlist" in err, err
    assert "committer email is not in the allowlist" in err, err


def test_an_identity_inside_the_allowlist_passes() -> None:
    """An identity whose digest is in the list passes the gate."""
    code, out, err = run_guard(IDENTITY, allowlist=sha256_hex(IDENTITY))
    assert code == 0, f"expected exit 0, got {code}: {err}"
    assert out == "", f"the guard wrote to stdout: {out}"
    assert "DENY" not in err, err
    assert "policy-guard: ok" in err, err


def test_the_identity_comparison_ignores_case() -> None:
    """The digest is taken of the lowercased address, as it always was."""
    code, out, err = run_guard(IDENTITY_MIXED_CASE, allowlist=sha256_hex(IDENTITY))
    assert code == 0, f"expected exit 0, got {code}: {err}"
    assert out == "", f"the guard wrote to stdout: {out}"
    assert "DENY" not in err, err


def test_the_guard_still_enforces_the_other_rules() -> None:
    """Only the identity rule changed."""
    source = GUARD.read_text(encoding="utf-8")
    for rule in ("DENY GCTL-MSG-002", "DENY GCTL-TRAILER", "DENY GCTL-CONV"):
        assert rule in source, f"the guard lost {rule}"
