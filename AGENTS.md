# Working on Waynotice

Waynotice is a Rust notification daemon and on-screen display for Wayland.
Target Fedora and standalone Niri first. Read [README.md](README.md) for usage,
command behavior, and local setup.

- Keep application code here and session startup and personal preferences in
  the dotfiles repository. Preserve unrelated work.
- Use `just install` for a local development build. Keep Fedora package
  availability current in the README.
- Claim compatibility only with tested compositors.

## README pattern

- Start with one sentence that names the app's job and the desktop integration
  users need to know. Describe how Waynotice follows the GTK theme when documenting
  appearance.
- Put day-to-day usage first. Explain session startup, keyboard bindings, and
  saved settings in the order users encounter them. Document paths and runtime
  behavior when users need them to set up, customize, or remove the app.
- Give local development, local installation, and the Fedora RPM separate
  sections. List the host tools and commands for development and keep native
  container build dependencies in the Containerfile. State the host runtime
  requirements for running the result.
- Show the COPR repository and install command when a package is published.
  Link to the separate release setup guide. Keep development and installation
  instructions in sync with the recipes when their commands or requirements change.

## Local development

- Use `just check` and `just test` for the local Podman build loop. The Fedora
  image supplies native build dependencies. The recipes cache Cargo downloads
  and build outputs in `target/podman/`.
- Use `just run` to launch a debug build in a Wayland session and `just install`
  to install a release build. The executable uses the host's GTK 4 and layer
  shell libraries at runtime. Use an isolated compositor and synthetic controls
  when exercising the OSD or media actions during validation.
- Verify install and uninstall with a temporary `HOME`, `XDG_DATA_HOME`, and
  `XDG_CONFIG_HOME` so the check leaves the active session and its settings alone.

## Branch and review workflow

1. Work on a feature branch. Use `codex/` for agent-created branches unless the
   user requests another prefix. Keep fixes on the same branch.
2. Read the affected code and define scope, assumptions, and acceptance checks.
   For substantial changes headed to a PR, assign planning and implementation
   to separate agents where available.
3. Test and review the diff for correctness, security, and maintainability.
   Assign testing and final audit to separate agents where available. Address
   findings and rerun the affected checks.
4. Open a draft PR against `main` with a
   Conventional Commit title, a change summary, and validation results. Mark it
   ready after the required checks pass on the reviewed head. If the base
   advances, update the branch and rerun validation. Confirm the merge and sync
   local `main` before calling the PR complete.

The main ruleset requires the `CI` check. Markdown-only changes run a
lightweight gate and skip builds, tests, and Release Please. Mixed changes
retain normal validation. Owner-authored PRs and Cargo-only Dependabot PRs
can auto-merge after validation. Release Please owns version bumps.

## Architecture and implementation

- Keep backend calls and LED state sampling independent of Wayland rendering.
- Use GTK widgets and the active GTK theme for app popups and history.
  Apply Do Not Disturb only to app notifications. Exercise D-Bus ownership and
  tray registration on an isolated session bus before changing a live session.
- Use a non-interactive Wayland overlay layer for the transient OSD. Scope its
  socket and instance to the Wayland session and serialize media commands.
- Read only published lock LED state. Do not capture keystrokes or request
  broader input-device access.
- Keep `Cargo.lock` and declare native build dependencies in the Containerfile.
  Use typed argument lists for subprocesses. Keep first-party Rust free of
  unsafe code unless an integration needs a narrowly scoped, reviewed exception
  with documented invariants.

## Validation

Run the checks appropriate to the change in a Fedora environment with the native
build dependencies available. Fetch locked dependencies before the offline checks.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
cargo build --workspace --locked --offline
cargo doc --workspace --no-deps --locked --offline
```

- Report missing tools, unavailable dependencies, and blocked checks. Run
  `cargo audit --deny unsound --deny yanked` after dependency updates. Keep
  RustSec auditing in CI.
- Use fixtures to check backend parsing, input LED transitions, and IPC.
  Smoke-test rendering and dismissal on an isolated compositor. Use synthetic
  controls so tests preserve live audio and brightness.
