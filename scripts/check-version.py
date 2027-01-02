#!/usr/bin/env python3
"""Validate the release version without updating manifests or dependencies."""

import argparse
import json
import re
import subprocess
import tomllib
from pathlib import Path


def verify_manifest(path, version):
    try:
        manifest = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError) as error:
        raise SystemExit(f"Could not read the Release Please manifest: {error}") from error
    if manifest != {".": version}:
        raise SystemExit("VERSION and Release Please manifest differ")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--tag")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    version = (root / "VERSION").read_text().strip()
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise SystemExit(f"Invalid release version: {version}")
    verify_manifest(root / ".release-please-manifest.json", version)
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    if package["version"] != version:
        raise SystemExit("VERSION and Cargo package version differ")
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    entries = [
        item for item in lock["package"]
        if "source" not in item and item["name"] == package["name"]
    ]
    if len(entries) != 1 or entries[0]["version"] != version:
        raise SystemExit(f"Cargo.lock version mismatch for {package['name']}")
    spec_version = subprocess.check_output(
        ["rpmspec", "--query", "--srpm", "--qf", "%{VERSION}",
         str(root / "packaging" / f"{package['name']}.spec")],
        text=True,
    )
    if spec_version != version:
        raise SystemExit("RPM and Cargo versions differ")
    if args.tag and args.tag != f"v{version}":
        raise SystemExit(f"Tag {args.tag} does not match v{version}")
    print(f"Release versions agree: {version}")


if __name__ == "__main__":
    main()
