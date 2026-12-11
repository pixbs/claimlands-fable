#!/usr/bin/env bash
# Tests .githooks/pre-push in a throwaway repository: a branch that merged a main commit carrying a
# banned trailer still pushes, while new banned commits (plain or merge) are refused.
# Run: bash .github/policy/test-pre-push.sh   (CI: .github/workflows/policy.yml)
set -euo pipefail

src="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
# Isolate from the caller's repository and git configuration.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

# Built at run time so this file holds no banned text itself.
bot="dependabot""[bot]"
trailer="Co-authored-by: $bot <support@github.com>"

fails=0
pass() { echo "ok   - $1"; }
fail() { echo "FAIL - $1"; fails=$((fails + 1)); }
expect_push() { # expect_push ok|refused <description> <git push args...>
  local want="$1" what="$2" out
  shift 2
  if out="$(git push "$@" 2>&1)"; then got=ok; else got=refused; fi
  if [ "$got" = "$want" ]; then pass "$what"; else fail "$what (push $got, expected $want)"; printf '%s\n' "$out" | sed 's/^/       /'; fi
}

git init -q --bare -b main "$tmp/remote.git"
git init -q -b main "$tmp/work"
cd "$tmp/work"
git config user.name tester
git config user.email tester@example.com
git remote add origin "$tmp/remote.git"
mkdir -p .github .githooks
cp -R "$src/.github/policy" .github/policy
cp "$src/.githooks/pre-push" "$src/.githooks/commit-msg" .githooks/
git add -A
git commit -q -m "initial"
git push -q origin main
git config core.hooksPath .githooks

# A feature branch already on the remote.
git switch -q -c fix/1-range
echo one > a.txt && git add a.txt && git commit -q -m "feature work"
expect_push ok "clean new branch pushes" -u origin fix/1-range

# main gains a squash merge with a banned trailer (as GitHub writes it, bypassing the hooks).
git switch -q main
echo dep > dep.txt && git add dep.txt
git commit -q --no-verify -m "chore(deps): bump something" -m "$trailer"
expect_push refused "a banned commit pushed to main is refused" origin main
git push -q --no-verify origin main
git fetch -q origin

# The branch merges main: the banned commit is already on origin/main, so the push goes through.
git switch -q fix/1-range
git merge -q --no-edit origin/main
expect_push ok "existing branch that merged main pushes" origin fix/1-range
git switch -q -c fix/2-new
expect_push ok "new branch that contains merged main pushes" -u origin fix/2-new
git switch -q main
echo more > b.txt && git add b.txt && git commit -q -m "clean main commit"
expect_push ok "main checks only remote_sha..local_sha" origin main

# New banned commits on the branch are still refused.
git switch -q fix/1-range
echo two > c.txt && git add c.txt
git commit -q --no-verify -m "more work" -m "$trailer"
expect_push refused "new commit with a banned trailer is refused" origin fix/1-range
git reset -q --hard HEAD~1

# A locally authored merge commit is checked too.
git switch -q -c fix/3-side
echo side > d.txt && git add d.txt && git commit -q -m "side work"
git switch -q fix/1-range
git merge -q --no-ff --no-verify -m "merge side" -m "$trailer" fix/3-side
expect_push refused "local merge commit with a banned trailer is refused" origin fix/1-range
git reset -q --hard HEAD~1

# Without origin/main the hook falls back to remote_sha..local_sha and the full history.
git update-ref -d refs/remotes/origin/main
expect_push refused "new branch without origin/main checks its full history" -u origin fix/3-side

if [ "$fails" -gt 0 ]; then
  echo "test-pre-push: $fails failure(s)"
  exit 1
fi
echo "test-pre-push: all passed"
