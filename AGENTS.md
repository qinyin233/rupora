## Agent skills

### Issue tracker

Track issues and specifications in GitHub Issues for `qinyin233/rupora`.
See `docs/agents/issue-tracker.md`.

### Triage labels

Use the five standard triage roles. See `docs/agents/triage-labels.md`.

### Domain docs

Use the single-context layout with root `CONTEXT.md` and `docs/adr/`.
See `docs/agents/domain.md`.

### CI

Validate routine work locally. Dispatch Native Rust CI once for a significant
change or release candidate, and verify the commit. See `docs/QUALITY.md`.

### Releases

Publish a new GitHub Release for major user-facing updates. Tag the commit
verified by Native Rust CI and check the published downloads for all six
targets. Keep prereleases separate from the latest stable release. Routine
changes go directly to `main` after local validation. See `docs/RELEASE.md`.
