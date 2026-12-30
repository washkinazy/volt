# Working on Volt

Volt is a Rust on-screen display for Wayland media controls and keyboard locks.
Target Fedora and standalone Niri first. Read [README.md](README.md) for the
scope and command behavior. Follow Vigil's branch, review, and validation pattern.

- Keep application code here and session startup and personal preferences in
  the dotfiles repository. Preserve unrelated work.
- For the local prototype, use `just install` to install to `~/.local/bin/volt`.
  Set up the remote repository and PR workflow after the prototype is stable.
  Add Fedora RPM and COPR publishing when the suite is ready for packaging.
- Do not select a license or claim compatibility with untested compositors.

## Branch and review workflow

1. Work on a feature branch. Use `codex/` for agent-created branches unless the
   user requests another prefix. Keep fixes on the same branch.
2. Read the affected code and define scope, assumptions, and acceptance checks.
   For substantial changes headed to a PR, assign planning and implementation
   to separate agents where available.
3. Test and review the diff for correctness, security, and maintainability.
   Assign testing and final audit to separate agents where available. Address
   findings and rerun the affected checks.
4. After the remote workflow is set up, open a draft PR against `main` with a
   Conventional Commit title, a change summary, and validation results. Mark it
   ready after the required checks pass on the reviewed head. If the base
   advances, update the branch and rerun validation. Confirm the merge and sync
   local `main` before calling the PR complete.

When CI is added, use a lightweight required check for Markdown-only PRs so
they can auto-merge. Skip builds, tests, Release Please, and COPR for
Markdown-only changes. Mixed changes retain normal validation. Release Please
will own version bumps once release automation is configured.

## Architecture and implementation

- Keep backend calls and LED state sampling independent of Wayland rendering.
- Use a non-interactive Wayland overlay layer for the transient OSD. Scope its
  socket and instance to the Wayland session and serialize media commands.
- Read only published lock LED state. Do not capture keystrokes or request
  broader input-device access.
- Keep `Cargo.lock` and document native dependencies. Use typed argument lists
  for subprocesses. Keep first-party Rust free of unsafe code unless an
  integration needs a narrowly scoped, reviewed exception with documented
  invariants.

## Validation

Run the checks appropriate to the change once the Rust project exists:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
cargo build --workspace --locked --offline
cargo doc --workspace --no-deps --locked --offline
```

- Report missing tools, unavailable dependencies, and blocked checks. Run
  `cargo audit --deny unsound --deny yanked` after dependency updates. Keep
  RustSec auditing in CI when the hosted workflow is added.
- Use fixtures to check backend parsing, input LED transitions, and IPC.
  Smoke-test rendering and dismissal on an isolated compositor. Use synthetic
  controls so tests preserve live audio and brightness.
