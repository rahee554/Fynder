## Summary

<!-- What changes, and why. Link the task or issue, for example SF-02 or #123. -->

## How it was checked

<!-- Commands you ran and their results. Include measurements for performance changes. -->

## Checklist

- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes.
- [ ] `cargo test --workspace` passes.
- [ ] `cargo build --release` passes.
- [ ] Every new `unsafe` block has a `// SAFETY:` comment.
- [ ] No new dependency, or the pull request explains why it is needed and checks its licence.
- [ ] Tests do not touch the desktop or real user files, and do not use the network.
- [ ] CHANGELOG.md has an entry under Unreleased, if the change is visible to users.
- [ ] docs/DECISIONS.md has an entry, if a design decision changed.
