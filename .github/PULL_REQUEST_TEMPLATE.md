## Summary

<!-- What does this change, and why? Link the issue it closes, e.g.
"Closes #123". -->

## How it was tested

- [ ] `cargo test --workspace`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo fmt --all --check`
- [ ] Ran against a fake root: `tune --root <dir> ...`
- [ ] Ran on a real system (distro and init system: )

<!-- Paste relevant output, e.g. the plan from `tune set ... --dry-run`. -->

## Checklist

- [ ] Commits are small and scoped, e.g. `feat(core): ...`, `fix(tui): ...`.
- [ ] Docs and help text are updated if behaviour changed.
- [ ] Modules still read only through `Ctx` and return intents; they never
      write files or run programs themselves.
- [ ] No new path or program is allowed in the executor, or this PR explains
      why it is needed.
