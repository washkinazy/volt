# Releases and COPR

Release Please updates `VERSION`, Cargo metadata, the release manifest, and
`packaging/waynotice.spec`. The release workflow submits new `vX.Y.Z` tags to COPR
when `COPR_PUBLISH_ENABLED` is set to `true`. COPR builds tagged sources using
rpkg with network access to fetch locked crates.

Waynotice uses the 0.x version line while its interface is still evolving.

Before enabling publishing, update the workflow to point at an active COPR
project. The repository needs the existing `RELEASE_PLEASE_TOKEN` and a
`COPR_CONFIG` Actions secret for an account with build access to that project.
The workflow uses a private file for the COPR credentials and removes it on exit.

Cargo, code, and packaging changes run the Fedora build matrix, including RPM
build and package tests. Generated version-only PRs still validate release
metadata. Markdown-only changes use the fast check and skip release automation.

With publishing enabled, run **Actions → Build COPR release** from main and
enter a Waynotice release tag. Check the COPR build for completion and
published artifacts.
