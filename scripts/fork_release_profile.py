"""Fork-owned release profile for MBanucu/herdr.

This module is the single source of truth for fork-only release identity:
repository, canonical four-asset set/names, and manifest endpoints. Upstream
release scripts consume the profile through their existing helpers, while
upstream workflow structure and provenance safeguards stay aligned with
herdrdev/herdr. See docs/decisions/fork-release-update-contract.md.
"""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class ForkReleaseProfile:
    repository: str
    asset_targets: tuple[str, ...]
    expected_asset_names: tuple[tuple[str, str], ...]
    stable_manifest_url: str
    preview_manifest_url: str
    stable_manifest_path: str = "distribution/latest.json"
    preview_manifest_path: str = "distribution/preview.json"

    def asset_names(self) -> dict[str, str]:
        return dict(self.expected_asset_names)

    @property
    def assets(self) -> frozenset[str]:
        return frozenset(name for _, name in self.expected_asset_names)

    def asset_url(self, tag: str, target: str, repo: str | None = None) -> str:
        return (
            f"https://github.com/{repo or self.repository}/releases/download/"
            f"{tag}/{self.asset_names()[target]}"
        )


FORK_RELEASE_PROFILE = ForkReleaseProfile(
    repository="MBanucu/herdr",
    asset_targets=(
        "linux-x86_64",
        "linux-aarch64",
        "windows-x86_64",
        "termux-aarch64",
    ),
    expected_asset_names=(
        ("linux-x86_64", "herdr-linux-x86_64"),
        ("linux-aarch64", "herdr-linux-aarch64"),
        ("windows-x86_64", "herdr-windows-x86_64.zip"),
        ("termux-aarch64", "herdr-termux-aarch64"),
    ),
    stable_manifest_url=(
        "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/"
        "distribution/latest.json"
    ),
    preview_manifest_url=(
        "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/"
        "distribution/preview.json"
    ),
)

FORK_RELEASE_REPOSITORY = FORK_RELEASE_PROFILE.repository
REPOSITORY = FORK_RELEASE_REPOSITORY
ASSET_TARGETS = FORK_RELEASE_PROFILE.asset_targets
EXPECTED_ASSET_NAMES = FORK_RELEASE_PROFILE.asset_names()
ASSETS = FORK_RELEASE_PROFILE.assets
STABLE_MANIFEST_URL = FORK_RELEASE_PROFILE.stable_manifest_url
PREVIEW_MANIFEST_URL = FORK_RELEASE_PROFILE.preview_manifest_url
STABLE_MANIFEST_PATH = FORK_RELEASE_PROFILE.stable_manifest_path
PREVIEW_MANIFEST_PATH = FORK_RELEASE_PROFILE.preview_manifest_path
WINDOWS_ASSET_FORMAT = "zip"
