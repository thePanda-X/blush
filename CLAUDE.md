# blush

## Version bumps when committing

Every time you commit, check whether the work needs a version bump, and say what you decided.

- Bump after any change users will notice: a `feat`, a `fix`, or a `perf` change.
  Don't bump for `docs`, `test`, `chore`, `ci`, `style`, or a `refactor` that changes no behaviour.
- Pick the level by semver, while the version is still 0.x:
  - Minor (`0.7.0` → `0.8.0`): a new feature, or a change to how something works,
    such as a config key, CLI command, or web sign-in.
  - Patch (`0.8.0` → `0.8.1`): bug fixes and small polish only.
- Put the bump in its own commit, after the work it releases, with the message
  `chore: release vX.Y.Z`. Change `version` in `Cargo.toml`, then run `cargo build`
  so `Cargo.lock` picks it up, and commit both files.
- One bump per batch of commits. If the work since the last `chore: release` commit
  was already released, don't bump again.
- Before deciding, check what's changed since the last release:
  `git log --oneline $(git log --grep='^chore: release' -1 --format=%H)..HEAD`.
