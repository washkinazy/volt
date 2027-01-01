# Releases and COPR

Release Please updates `VERSION`, Cargo metadata, the release manifest, and
`packaging/waynotice.spec`. Merging the generated release PR creates a `vX.Y.Z`
tag and automatically submits builds to `washkinazy/wayland-utils` for Fedora 45
and Rawhide on x86_64.

Release Please uses `RELEASE_PLEASE_TOKEN`. The `COPR_CONFIG` Actions secret must
contain credentials for an account with permission to build in the COPR project.
The workflow checks that the tag points to a commit on `main` and that the
package version matches the tag. It submits the verified commit hash to COPR for
an rpkg build with network access to fetch locked crates.

Cargo, code, and packaging changes run the Fedora build matrix, including RPM
build and package tests. Generated version-only PRs still validate release
metadata. Markdown-only changes use the required lightweight PR check and skip
builds, tests, and release automation.

To rebuild an existing release, run **Actions → Build COPR release** from
`main` and enter its tag. Check COPR for build completion and published
artifacts.
