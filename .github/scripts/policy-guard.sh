#!/usr/bin/env bash
# Server-side projection of the local git-control policy (GCTL-MSG-002,
# conventional-commits, forbidden-trailers, identity-policy).
#
# WHY THIS EXISTS
#   GitHub builds squash-merge commits server-side from the PR title and
#   body, so no local hook ever sees the message that lands on main.
#   PR #805 landed a "Generated with Claude Code" footer that way. This
#   guard validates exactly what the hosting will write: the composed
#   squash message (title + body) and every commit the PR carries.
#
# SOURCE OF TRUTH
#   The git-control config (~/.config/git-control/config.toml) owns the
#   dictionary. This script mirrors its ENFORCED block rules only — the
#   terms the hosting can evaluate. It does NOT mirror `cursor` (severity
#   warn: a false positive, the product has a pagination cursor.rs) nor
#   `pi`. If the config's dictionary changes, sync this file and say so in
#   the commit message. It also mirrors the engine's merge-header
#   exemption: git's default merge headers ("Merge ...") are exempt from
#   the conventional rule locally, so they are exempt here too
#   (synced 2026-12-09, PR #1021).
#
# IDENTITY ALLOWLIST
#   The addresses allowed to sign are stored here as the SHA-256 digest of
#   the LOWERCASED address, never in clear: this repository is public and an
#   address is personal data. The digest is what the guard compares.
#
#   A digest of an address is NOT a secret. The space of addresses is small
#   and enumerable, so anybody can reverse a digest by brute force. The list
#   keeps the addresses out of the public repository; it is obfuscation, not
#   a cryptographic control, and it must not be described as one.
#
#   To add an address, run:
#     printf '%s' "$ADDRESS" | tr '[:upper:]' '[:lower:]' \
#       | openssl dgst -sha256 | awk '{print $NF}'
#
# usage: policy-guard.sh <pr-number>   (on a GitHub runner, gh + GITHUB_TOKEN)
set -euo pipefail

pr="${1:?pr number required}"
repo="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY required}"

# ── The policy, mirrored from the git-control config ────────────────────
types='feat|fix|docs|refactor|perf|test|build|ci|chore|release|evidence|cert'
agent_terms='generated with|claude|anthropic|codex|openai|mcode|opencode|zcode|copilot|gemini|aider|cody'

# The digests of the addresses allowed to sign, one per line.
allowed_email_hashes='c853101b9f176a22fae8b872330ee9ee779aeb50d9b618943949d90ee6146b8f
f099d455df0089853cdcd21f73ea32eda69799999ced82abe92e0c030a2166e5
34756f5e857841ed7887f0dc6b43b52b0ec236b9308bf4ea6d87d2de2126e2b0
5c64949dbfc0342b075f2498dfacd073e80fdf0a577fabf429d42f71dc5e7398
7a2f8017980d621969cce60c729276c33bc5ff774274f7d14bc14def3553d025
c6ab26d0f9779ea796971a3606463f60089fa360bd4896b0c06e4a0c34c148e8
4b7a7ed2d3cefe264666df456e8be8ca19457382e06314adb353cd59590c6187
17b05e3e232d62104c57b6adddf39c295605560ed0e537a563489967cba08fa9
6a5049f6f6eacb1d3ebd30a9c8df5e53134fb59f6a3dbb1ae7acbc8f2d4814ae
3c205d8fc749f72977b9331e3179773c315bb1f4860c366de2abe9ec9337730b'

# The list may also arrive from the environment — a repository variable, for
# instance — so changing it does not need an edit of this file. The workflow
# does not set it: the built-in list is the one the gate uses, and a runner
# that lost it would deny every commit instead of failing open.
allowed_email_hashes="${POLICY_GUARD_ALLOWED_EMAIL_HASHES:-$allowed_email_hashes}"

# The digest of an address. It is lowercased first, so the comparison stays
# case-insensitive exactly as the anchored regex it replaces was.
email_digest() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]' | openssl dgst -sha256 | awk '{print $NF}'
}

# True when the address is one of the allowed ones.
email_allowed() {
  grep -Fxq "$(email_digest "$1")" <<<"$allowed_email_hashes"
}

violations=0
say() { printf '%s\n' "$*" >&2; violations=$((violations + 1)); }

# `term` busca la palabra completa, sin distinguir mayúsculas — el mismo
# criterio del mecanismo local: "claude" no dispara dentro de otra palabra.
has_term() {
  printf '%s' "$1" | grep -iqE "\b($agent_terms)\b"
}

# ── 1. El mensaje que el squash escribirá: título + cuerpo de la PR ──────
title="$(gh api "repos/$repo/pulls/$pr" --jq .title)"
body="$(gh api "repos/$repo/pulls/$pr" --jq .body)"

printf 'pr title: %s\n' "$title" >&2

if has_term "$title"; then
  say "DENY GCTL-MSG-002: the PR TITLE carries an agent name; it becomes the squash commit's header"
fi
if [ -n "$body" ] && has_term "$body"; then
  say "DENY GCTL-MSG-002: the PR BODY carries an agent name or footer; it becomes the squash commit's message body"
fi
if [ -n "$body" ] && printf '%s' "$body" | grep -iqE '^\s*(co-authored-by|co-author)\s*:'; then
  say "DENY GCTL-TRAILER: credit trailers go to AUTHORS.md, not the message"
fi
if ! printf '%s' "$title" | grep -qE "^($types)(\([^)]+\))?!?: .+"; then
  say "DENY GCTL-CONV: the PR title is not a conventional header of the allowed types ($types)"
fi
if [ "${#title}" -gt 120 ]; then
  say "DENY GCTL-CONV: the PR title exceeds header_max (120): ${#title} chars"
fi

# ── 2. Cada commit de la PR: mensaje y autoría ───────────────────────────
while IFS=$'\t' read -r sha msg aemail cemail; do
  if has_term "$msg"; then
    say "DENY GCTL-MSG-002: commit ${sha:0:8} carries an agent name in its message"
  fi
  if printf '%s' "$msg" | grep -iqE '^\s*(co-authored-by|co-author)\s*:'; then
    say "DENY GCTL-TRAILER: commit ${sha:0:8} carries a credit trailer"
  fi
  head_line="$(printf '%s' "$msg" | head -1)"
  # Merge commits carry git's default header ("Merge branch ...",
  # "Merge commit ...", "Merge pull request ..."). The local git-control
  # engine exempts that literal "Merge " prefix from the conventional
  # rule (measured 2026-12-09 with `git-control check --message`:
  # "Merge hotfix into main" ALLOW; "merge branch ..." and
  # "Merged branch ..." DENY). Without this exemption the projection
  # denied 78 historical merge commits the authority allows (PR #1021).
  # The content rules (agent terms, credit trailers) and the identity
  # allowlist still apply to merge commits.
  case "$head_line" in
    "Merge "*) ;;
    *)
      if ! printf '%s' "$head_line" | grep -qE "^($types)(\([^)]+\))?!?: .+"; then
        say "DENY GCTL-CONV: commit ${sha:0:8} header is not conventional: $head_line"
      fi
      ;;
  esac
  if ! email_allowed "$aemail"; then
    say "DENY GCTL-ID: commit ${sha:0:8} author email is not in the allowlist: $aemail"
  fi
  if ! email_allowed "$cemail"; then
    say "DENY GCTL-ID: commit ${sha:0:8} committer email is not in the allowlist: $cemail"
  fi
done < <(gh api "repos/$repo/pulls/$pr/commits" --paginate \
  --jq '.[] | [.sha, (.commit.message | gsub("\t"; " ")), (.commit.author.email // ""), (.commit.committer.email // "")] | @tsv')

if [ "$violations" -gt 0 ]; then
  say "policy-guard: $violations violation(s) — the merge stays blocked"
  exit 1
fi
printf 'policy-guard: ok — the squash message and every commit satisfy the policy\n' >&2
