# Friendly Fork Runbook

This runbook documents a reusable workflow for maintaining a repository as a **friendly fork**:

- keep tracking upstream;
- keep your downstream changes;
- prevent accidental upstream pushes;
- use predictable downstream versioning.

---

## 1) Decide if the repository is a friendly fork

Use this runbook when all are true:

1. Upstream is still active.
2. You regularly sync upstream changes.
3. You carry local patches/customizations.
4. You are **not** rebranding as a new independent product.

If you are diverging permanently with a new identity, treat it as a hard fork instead.

---

## 2) Configure remotes for safe upstream sync

### Goal
- Fetch from upstream.
- Never push to upstream by accident.

### Commands
```bash
# Add upstream if missing, or update if present
git remote add upstream https://github.com/<upstream-owner>/<upstream-repo>.git 2>/dev/null || \
git remote set-url upstream https://github.com/<upstream-owner>/<upstream-repo>.git

# Make upstream push URL non-pushable
git remote set-url --push upstream DISABLED

# Block direct URL pushes to upstream (local repo config)
git config --local url.DISABLED.pushInsteadOf https://github.com/<upstream-owner>/<upstream-repo>
git config --local --add url.DISABLED.pushInsteadOf https://github.com/<upstream-owner>/<upstream-repo>.git
git config --local --add url.DISABLED.pushInsteadOf git@github.com:<upstream-owner>/<upstream-repo>.git
git config --local --add url.DISABLED.pushInsteadOf ssh://git@github.com/<upstream-owner>/<upstream-repo>.git
```

### Verify
```bash
git remote -v
git fetch --dry-run upstream
```

### Creating PRs via CLI

```bash
gh pr create --repo ibiscum/snapcast-rs --base develop --head <your-branch>
# or
gh pr create --repo ibiscum/snapcast-rs --base main --head <your-branch>
```

### Sync `origin/develop` with `upstream/main`

Use this flow when your fork tracks upstream `main` but your working branch is
`develop`.

```bash
# Get latest refs from both remotes
git fetch --prune origin upstream

# Work on local develop
git checkout develop

# Ensure local develop matches origin/develop first
git merge --ff-only origin/develop

# Merge upstream main into develop
git merge --no-ff upstream/main

# Publish synced develop back to your fork
git push origin develop
```

If conflicts occur, resolve them, then finish the merge with `git commit` and
push again.

---

## 3) Optional extra guard: pre-push hook

Add `.git/hooks/pre-push` to reject pushes to upstream URLs:

```sh
#!/bin/sh
remote_url="${2%/}"
case "$remote_url" in
  https://github.com/<upstream-owner>/<upstream-repo>|https://github.com/<upstream-owner>/<upstream-repo>.git|git@github.com:<upstream-owner>/<upstream-repo>.git|ssh://git@github.com/<upstream-owner>/<upstream-repo>.git)
    echo "Push blocked: refusing to push to $remote_url" >&2
    exit 1
    ;;
esac
exit 0
```

Then:
```bash
chmod +x .git/hooks/pre-push
```

---

## 4) Friendly-fork versioning policy

### Principle
Keep upstream base version intact (`MAJOR.MINOR.PATCH`) and append downstream identity.

### Recommended downstream formats
- Pre-release style (strictly ordered): `X.Y.Z-<fork>.N`
- Build metadata style: `X.Y.Z+<fork>.N` (note: many resolvers treat `+...` as equal precedence)

Example:
- `5.6.3-ibiscum.1`
- `5.6.3-ibiscum.2`

---

## 5) When to increment which part

### A) Upstream releases a new version
Example: upstream `5.6.3 -> 5.6.4`

1. Rebase/merge upstream.
2. Set base version to upstream version.
3. Reset downstream counter to `.1`.

Result: `5.6.4-<fork>.1`

### B) Downstream-only release on same upstream base
Increment downstream counter only.

Example:
- `5.6.4-<fork>.1 -> 5.6.4-<fork>.2`

### C) Do not independently bump upstream major/minor/patch
Only upstream should drive `X.Y.Z` in a friendly fork.

---

## 6) Where to update version metadata

Depends on ecosystem. Typical locations:

- Autotools/C projects: `configure.ac` (`AC_INIT(..., [X.Y.Z], ...)`)
- Package manifests/spec files (`package.json`, `pyproject.toml`, `Cargo.toml`, `*.spec`, etc.)
- Runtime version scripts (`verify-gitversion`-style hooks)
- Docs (`README`, release notes/changelog)

Keep all user-visible version strings consistent.

---

## 7) Release checklist (friendly fork)

1. Sync upstream (`git fetch upstream`, rebase/merge as chosen).
2. Confirm upstream base version.
3. Apply downstream suffix bump.
4. Update changelog/release notes.
5. Run validation/test suite.
6. Tag release in your fork namespace.
7. Publish from your fork remote only.

---

## 8) Suggested repository policy snippet

Add to README:

> This repository is maintained as a friendly fork.  
> Upstream `MAJOR.MINOR.PATCH` is preserved; downstream releases are published as `X.Y.Z-<fork>.N`.

---

## 9) Worked example: dry-run, then promote `develop` to `origin/main`

This example shows a real release flow using a **SemVer pre-release suffix**.

### Example target
- Friendly-fork version: `5.8.2-ibiscum.1`
- Release tag on `main`: `5.8.2-ibiscum.1`

### A) Dry-run first
```bash
git fetch --all --prune
git rev-list --count origin/main..develop
git rev-list --count develop..origin/main
```

Dry-run merge in an isolated worktree:
```bash
tmp=$(mktemp -d)
git worktree add --detach "$tmp" origin/main
( cd "$tmp" && git merge --no-ff --no-commit develop )
( cd "$tmp" && git merge --abort )
git worktree remove --force "$tmp"
rmdir "$tmp"
```

Optional push dry-run:
```bash
git push --dry-run origin develop:main
```

### B) Apply version + changelog updates
1. Set `configure.ac` version:
   - `AC_INIT([shairport-sync], [5.8.2-ibiscum.1], ...)`
2. Update `CHANGELOG.md` with the release version entry.
3. Run validation:
```bash
make -j1 check
```

### C) Promote to `main` and tag
```bash
git checkout main
git merge --ff-only origin/main
git merge --no-ff develop
git tag -a 5.8.2-ibiscum.1 -m "Release 5.8.2-ibiscum.1"
```

### D) Publish
```bash
git push origin main
git push origin 5.8.2-ibiscum.1
```

