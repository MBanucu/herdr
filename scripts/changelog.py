#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from dataclasses import dataclass
from datetime import date
from pathlib import Path
from typing import Any

try:
    from scripts.fork_release_profile import FORK_RELEASE_PROFILE
except ModuleNotFoundError:  # executed directly from scripts/
    from fork_release_profile import FORK_RELEASE_PROFILE

DEFAULT_LIVE_MANIFEST_URL = FORK_RELEASE_PROFILE.stable_manifest_url

SECTION_RE = re.compile(r"^##\s+(?:\[(?P<bracketed>[^\]]+)\]|(?P<plain>.+?))\s*$", re.MULTILINE)
VERSION_WITH_DATE_RE = re.compile(r"^(?P<version>.+?)\s+-\s+\d{4}-\d{2}-\d{2}$")
DEFAULT_RELEASE_REPO = FORK_RELEASE_PROFILE.repository
DEFAULT_LATEST_JSON_PATH = Path(FORK_RELEASE_PROFILE.stable_manifest_path)
DEFAULT_PRODUCT_ANNOUNCEMENT_PATH = Path("docs/next/product-announcement.json")
PROTOCOL_SOURCE_PATH = Path("src/protocol/wire.rs")
ENDPOINT_PROTOCOL_SOURCE_PATH = Path("src/protocol/endpoint.rs")
CORE_ASSET_TARGETS = FORK_RELEASE_PROFILE.asset_targets
REQUIRED_ASSET_TARGETS = FORK_RELEASE_PROFILE.asset_targets
ASSET_TARGETS = FORK_RELEASE_PROFILE.asset_targets
EXPECTED_ASSET_NAMES = FORK_RELEASE_PROFILE.asset_names()
UPSTREAM_RELEASE_REPO = "herdrdev/herdr"
UPSTREAM_ASSET_TARGETS = (
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
    "windows-x86_64",
)
UPSTREAM_EXPECTED_ASSET_NAMES = {
    "linux-x86_64": "herdr-linux-x86_64",
    "linux-aarch64": "herdr-linux-aarch64",
    "macos-x86_64": "herdr-macos-x86_64",
    "macos-aarch64": "herdr-macos-aarch64",
    "windows-x86_64": "herdr-windows-x86_64.zip",
}
RELEASE_ASSET_URL_RE = re.compile(
    r"^https://github\.com/(?P<repo>[^/\s]+/[^/\s]+)/releases/download/"
    r"(?P<tag>[^/\s]+)/(?P<name>[^/\s]+)$"
)
DOWNLOAD_URL_RE = re.compile(
    r"https://github\.com/(?P<repo>[^/\s]+/[^/\s]+)/releases/download/"
    r"(?P<tag>[^/\s)\"']+)/"
)
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
SEMVER_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")


@dataclass(frozen=True)
class Section:
    title: str
    start: int
    end: int
    body_start: int


class ChangelogError(ValueError):
    pass


def normalize_title(raw_title: str) -> str:
    title = raw_title.strip()
    match = VERSION_WITH_DATE_RE.match(title)
    if match:
        title = match.group("version").strip()
    if title.startswith("[") and title.endswith("]"):
        title = title[1:-1].strip()
    return title


def normalize_version(version: str) -> str:
    return version.strip().removeprefix("v")


def parse_version(version: str) -> tuple[int, int, int]:
    normalized = normalize_version(version)
    parts = normalized.split(".")
    if len(parts) != 3:
        raise ChangelogError(f"invalid version: {version}")
    try:
        return tuple(int(part) for part in parts)  # type: ignore[return-value]
    except ValueError as exc:
        raise ChangelogError(f"invalid version: {version}") from exc


def parse_sections(text: str) -> list[Section]:
    matches = list(SECTION_RE.finditer(text))
    sections: list[Section] = []

    for index, match in enumerate(matches):
        title = normalize_title(match.group("bracketed") or match.group("plain") or "")
        end = matches[index + 1].start() if index + 1 < len(matches) else len(text)
        body_start = match.end()
        if body_start < len(text) and text[body_start : body_start + 1] == "\n":
            body_start += 1
        sections.append(Section(title=title, start=match.start(), end=end, body_start=body_start))

    return sections


def find_section(text: str, wanted_title: str) -> Section:
    for section in parse_sections(text):
        if section.title == wanted_title:
            return section
    raise ChangelogError(f"section not found: {wanted_title}")


def extract_section_body(text: str, wanted_title: str) -> str:
    section = find_section(text, wanted_title)
    body = text[section.body_start : section.end].strip("\n")
    if not body.strip():
        raise ChangelogError(f"section is empty: {wanted_title}")
    return body + "\n"


def prepare_release(text: str, version: str, release_date: str) -> str:
    unreleased = None
    existing_version = False

    for section in parse_sections(text):
        if section.title == "Unreleased":
            unreleased = section
        if section.title == version:
            existing_version = True

    if existing_version:
        raise ChangelogError(f"version already exists in changelog: {version}")
    if unreleased is None:
        raise ChangelogError("missing Unreleased section")

    unreleased_body = text[unreleased.body_start : unreleased.end].strip("\n")
    if not unreleased_body.strip():
        raise ChangelogError("Unreleased section is empty")

    prefix = text[: unreleased.start].rstrip("\n")
    suffix = text[unreleased.end :].strip("\n")

    rebuilt = f"## Unreleased\n\n## [{version}] - {release_date}\n\n{unreleased_body}"
    if suffix:
        rebuilt += f"\n\n{suffix}"

    if prefix:
        return f"{prefix}\n\n{rebuilt}\n"
    return rebuilt + "\n"


def read_protocol_version(source_path: Path = PROTOCOL_SOURCE_PATH) -> int:
    content = source_path.read_text(encoding="utf-8")
    match = re.search(r"pub const PROTOCOL_VERSION: u32 = (\d+);", content)
    if not match:
        raise ChangelogError(f"could not read PROTOCOL_VERSION from {source_path}")
    return int(match.group(1))


def read_endpoint_protocol_generation(
    source_path: Path = ENDPOINT_PROTOCOL_SOURCE_PATH,
) -> int:
    content = source_path.read_text(encoding="utf-8")
    match = re.search(r"pub const ENDPOINT_PROTOCOL_GENERATION: u32 = (\d+);", content)
    if not match:
        raise ChangelogError(
            f"could not read ENDPOINT_PROTOCOL_GENERATION from {source_path}"
        )
    return int(match.group(1))


def normalize_announcement(value: Any, label: str) -> dict[str, str] | None:
    if value is None:
        return None
    if not isinstance(value, dict):
        raise ChangelogError(f"{label} announcement must be an object")

    allowed_keys = {"id", "title", "body"}
    extra_keys = sorted(set(value) - allowed_keys)
    if extra_keys:
        raise ChangelogError(
            f"{label} announcement has unsupported field(s): {', '.join(extra_keys)}"
        )

    announcement: dict[str, str] = {}
    for key in ("id", "title", "body"):
        field_value = value.get(key)
        if not isinstance(field_value, str) or not field_value.strip():
            raise ChangelogError(f"{label} announcement is missing non-empty string field: {key}")
        announcement[key] = field_value.strip()

    if not re.fullmatch(r"[a-z0-9][a-z0-9._-]*", announcement["id"]):
        raise ChangelogError(
            f"{label} announcement has invalid id; use lowercase letters, numbers, dots, underscores, or dashes"
        )

    return announcement


def infer_protocol_from_notes(notes: str) -> int | None:
    match = re.search(r"protocol(?: is now)? version (\d+)", notes, flags=re.IGNORECASE)
    if match is None:
        return None
    return int(match.group(1))


def reject_preview_urls(value: Any, label: str) -> None:
    if isinstance(value, str):
        if "/releases/download/preview-" in value or "preview.json" in value:
            raise ChangelogError(f"{label} contains a preview URL: {value}")
    elif isinstance(value, dict):
        for item in value.values():
            reject_preview_urls(item, label)
    elif isinstance(value, list):
        for item in value:
            reject_preview_urls(item, label)


def reject_mismatched_release_urls(value: Any, label: str, version: str) -> None:
    expected_tag = f"v{normalize_version(version)}"
    if isinstance(value, str):
        for match in DOWNLOAD_URL_RE.finditer(value):
            tag = match.group("tag")
            if tag != expected_tag:
                raise ChangelogError(
                    f"{label} contains release URL tag {tag} that does not match {expected_tag}"
                )
    elif isinstance(value, dict):
        for item in value.values():
            reject_mismatched_release_urls(item, label, version)
    elif isinstance(value, list):
        for item in value:
            reject_mismatched_release_urls(item, label, version)


def release_origin_for_assets(
    value: Any, version: str, label: str
) -> tuple[str, dict[str, str]]:
    if not isinstance(value, dict) or not value:
        raise ChangelogError(f"{label} must be an object with at least one asset URL")

    normalized_version = normalize_version(version)
    expected_tag = f"v{normalized_version}"
    origins: set[str] = set()
    normalized: dict[str, str] = {}

    for target, raw_url in value.items():
        if not isinstance(target, str) or not target.strip():
            raise ChangelogError(f"{label} contains an invalid asset target")
        if target not in ASSET_TARGETS and target not in UPSTREAM_ASSET_TARGETS:
            raise ChangelogError(f"{label} has unsupported asset target {target}")
        if not isinstance(raw_url, str) or not raw_url.strip():
            raise ChangelogError(f"{label} is missing asset URL for {target}")
        url = raw_url.strip()
        reject_preview_urls(url, f"{label} asset {target}")
        match = RELEASE_ASSET_URL_RE.fullmatch(url)
        if not match:
            if target in {"macos-x86_64", "macos-aarch64"}:
                raise ChangelogError(f"{label} has unsupported asset target {target}")
            raise ChangelogError(f"{label} has invalid asset URL for {target}: {url}")
        repo = match.group("repo")
        tag = match.group("tag")
        name = match.group("name")
        if repo == DEFAULT_RELEASE_REPO:
            origin = "fork"
            expected_name = EXPECTED_ASSET_NAMES.get(target)
            if expected_name is None:
                raise ChangelogError(f"{label} has unsupported asset target {target}")
        elif repo == UPSTREAM_RELEASE_REPO:
            origin = "upstream"
            if target == "termux-aarch64":
                raise ChangelogError(
                    f"{label} contains fork-only asset target termux-aarch64"
                )
            expected_name = UPSTREAM_EXPECTED_ASSET_NAMES.get(target)
            if expected_name is None:
                raise ChangelogError(f"{label} has unsupported asset target {target}")
        else:
            raise ChangelogError(
                f"{label} uses unsupported release repository {repo} for {target}"
            )
        if tag != expected_tag:
            raise ChangelogError(
                f"{label} asset {target} URL tag {tag} does not match {expected_tag}"
            )
        if name != expected_name:
            raise ChangelogError(
                f"{label} asset {target} URL name {name} does not match {expected_name}"
            )
        normalized[target] = url
        origins.add(origin)

    if len(origins) != 1:
        raise ChangelogError(f"{label} mixes release origins")
    origin = next(iter(origins))
    if origin == "fork":
        missing = [target for target in ASSET_TARGETS if target not in normalized]
        if missing:
            raise ChangelogError(
                f"{label} is missing asset URL for {', '.join(missing)}"
            )
        ordered = {target: normalized[target] for target in ASSET_TARGETS}
    else:
        ordered = {
            target: normalized[target]
            for target in UPSTREAM_ASSET_TARGETS
            if target in normalized
        }
    return origin, ordered


def normalize_assets(value: Any, label: str, version: str) -> dict[str, str]:
    _, ordered = release_origin_for_assets(value, version, label)
    return ordered


def reject_unsupported_asset_targets(value: Any, label: str) -> None:
    if not isinstance(value, dict):
        return
    unsupported = sorted(
        set(value) - set(ASSET_TARGETS) - set(UPSTREAM_ASSET_TARGETS)
    )
    if unsupported:
        raise ChangelogError(f"{label} has unsupported asset target {unsupported[0]}")


def normalize_sha256(
    value: Any,
    label: str,
    asset_targets: tuple[str, ...],
    *,
    required: bool = True,
) -> dict[str, str] | None:
    if value is None:
        if required:
            raise ChangelogError(f"{label} must be an object")
        return None
    if not isinstance(value, dict):
        raise ChangelogError(f"{label} must be an object")

    missing_targets = [target for target in asset_targets if target not in value]
    if missing_targets:
        raise ChangelogError(f"{label} has invalid SHA-256 for {missing_targets[0]}")
    extra_targets = sorted(set(value) - set(asset_targets))
    if extra_targets:
        raise ChangelogError(
            f"{label} has SHA-256 for unexpected asset target {extra_targets[0]}"
        )

    checksums: dict[str, str] = {}
    for target in asset_targets:
        checksum = value.get(target)
        if not isinstance(checksum, str) or SHA256_RE.fullmatch(
            checksum.strip()
        ) is None:
            raise ChangelogError(f"{label} has invalid SHA-256 for {target}")
        checksums[target] = checksum.strip()
    return checksums


def normalize_release_metadata(value: Any, label: str, version: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ChangelogError(f"{label} must be an object")

    allowed_keys = {
        "notes",
        "announcement",
        "assets",
        "sha256",
        "protocol",
        "endpoint_generation",
    }
    extra_keys = sorted(set(value) - allowed_keys)
    if extra_keys:
        raise ChangelogError(f"{label} has unsupported field(s): {', '.join(extra_keys)}")

    reject_preview_urls(value, label)
    reject_mismatched_release_urls(value, label, version)

    notes = value.get("notes")
    if not isinstance(notes, str) or not notes.strip():
        raise ChangelogError(f"{label} is missing non-empty release notes")

    metadata: dict[str, Any] = {"notes": notes.strip()}
    protocol = value.get("protocol")
    if protocol is not None:
        if not isinstance(protocol, int) or isinstance(protocol, bool):
            raise ChangelogError(f"{label}.protocol must be an integer")
        metadata["protocol"] = protocol
    else:
        inferred_protocol = infer_protocol_from_notes(notes)
        if inferred_protocol is not None:
            metadata["protocol"] = inferred_protocol
    endpoint_generation = value.get("endpoint_generation")
    if endpoint_generation is not None:
        if not isinstance(endpoint_generation, int) or isinstance(
            endpoint_generation, bool
        ):
            raise ChangelogError(f"{label}.endpoint_generation must be an integer")
        metadata["endpoint_generation"] = endpoint_generation
    if "assets" in value:
        origin, ordered_assets = release_origin_for_assets(
            value.get("assets"), version, f"{label}.assets"
        )
    else:
        origin = "fork"
        ordered_assets = default_release_assets(version)
    metadata["assets"] = ordered_assets
    if "sha256" in value:
        normalized_sha = normalize_sha256(
            value.get("sha256"),
            f"{label}.sha256",
            tuple(ordered_assets),
            required=True,
        )
        if normalized_sha is not None:
            metadata["sha256"] = normalized_sha
    elif origin == "fork":
        raise ChangelogError(
            f"{label}.sha256 is required for fork release assets"
        )
    announcement = normalize_announcement(value.get("announcement"), label)
    if announcement is not None:
        metadata["announcement"] = announcement
    return metadata


def normalize_releases(value: Any) -> dict[str, dict[str, Any]]:
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise ChangelogError("releases must be an object")

    releases: dict[str, dict[str, Any]] = {}
    for raw_version, raw_metadata in value.items():
        if not isinstance(raw_version, str) or not raw_version.strip():
            raise ChangelogError("releases contains an empty version key")
        version = normalize_version(raw_version)
        if not SEMVER_RE.fullmatch(version):
            raise ChangelogError(f"invalid version: {raw_version}")
        releases[version] = normalize_release_metadata(
            raw_metadata, f"releases.{version}", version
        )

    return {
        version: releases[version]
        for version in sorted(releases, key=parse_version, reverse=True)
    }


def validate_latest_manifest(
    manifest: Any, repo: str = DEFAULT_RELEASE_REPO
) -> None:
    if repo != DEFAULT_RELEASE_REPO:
        raise ChangelogError(
            f"unsupported fork repository {repo}; expected {DEFAULT_RELEASE_REPO}"
        )
    if not isinstance(manifest, dict):
        raise ChangelogError("stable manifest must be an object")

    allowed_root_keys = {
        "version",
        "channel",
        "protocol",
        "endpoint_generation",
        "notes",
        "assets",
        "sha256",
        "announcement",
        "releases",
    }
    extra_root = sorted(set(manifest) - allowed_root_keys)
    if extra_root:
        raise ChangelogError(
            f"stable manifest has unsupported field(s): {', '.join(extra_root)}"
        )
    required_root = {
        "version",
        "protocol",
        "endpoint_generation",
        "notes",
        "assets",
        "sha256",
        "releases",
    }
    missing_root = sorted(required_root - set(manifest))
    if missing_root:
        raise ChangelogError(
            f"stable manifest is missing required field(s): {', '.join(missing_root)}"
        )

    version = manifest.get("version")
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        raise ChangelogError("stable manifest version must be semver")
    protocol = manifest.get("protocol")
    if not isinstance(protocol, int) or isinstance(protocol, bool):
        raise ChangelogError("stable manifest protocol must be an integer")
    endpoint_generation = manifest.get("endpoint_generation")
    if not isinstance(endpoint_generation, int) or isinstance(
        endpoint_generation, bool
    ):
        raise ChangelogError("stable manifest endpoint_generation must be an integer")
    notes = manifest.get("notes")
    if not isinstance(notes, str) or not notes.strip():
        raise ChangelogError("stable manifest notes must be non-empty")
    reject_preview_urls(manifest, "stable manifest")
    reject_mismatched_release_urls(
        {key: value for key, value in manifest.items() if key != "releases"},
        "stable manifest",
        version,
    )

    root_origin, root_assets = release_origin_for_assets(
        manifest.get("assets"), version, "stable manifest assets"
    )
    root_sha256 = normalize_sha256(
        manifest.get("sha256"),
        "stable manifest sha256",
        tuple(root_assets),
        required=True,
    )
    announcement = normalize_announcement(
        manifest.get("announcement"), "stable manifest"
    )

    raw_releases = manifest.get("releases")
    if not isinstance(raw_releases, dict) or not raw_releases:
        raise ChangelogError("stable manifest releases must be a non-empty object")
    normalized_releases = normalize_releases(raw_releases)
    if version not in normalized_releases:
        raise ChangelogError(
            f"stable manifest is missing releases.{version} for current version"
        )

    root_metadata = {
        "notes": notes.strip(),
        "protocol": protocol,
        "endpoint_generation": endpoint_generation,
        "assets": root_assets,
        "sha256": root_sha256,
    }
    if announcement is not None:
        root_metadata["announcement"] = announcement
    current_metadata = normalized_releases[version]
    for field in (
        "notes",
        "protocol",
        "endpoint_generation",
        "assets",
        "sha256",
    ):
        if current_metadata.get(field) != root_metadata.get(field):
            raise ChangelogError(
                f"stable manifest releases.{version}.{field} must match top-level {field}"
            )
    if announcement is not None and current_metadata.get("announcement") != announcement:
        raise ChangelogError(
            f"stable manifest releases.{version}.announcement must match top-level announcement"
        )

    if "channel" in manifest and manifest.get("channel") != "stable":
        raise ChangelogError("stable manifest channel must be stable")
    if root_origin == "fork":
        if manifest.get("channel") != "stable":
            raise ChangelogError(
                "active fork stable manifest must declare channel stable"
            )
        if tuple(root_assets) != ASSET_TARGETS:
            raise ChangelogError("active fork stable entry must contain exactly four assets")


def build_latest_json(
    version: str,
    notes: str,
    assets: dict[str, str],
    sha256: dict[str, str],
    protocol: int | None = None,
    announcement: dict[str, str] | None = None,
    releases: dict[str, Any] | None = None,
    endpoint_generation: int | None = None,
) -> str:
    normalized_version = normalize_version(version)
    if not SEMVER_RE.fullmatch(normalized_version):
        raise ChangelogError(f"invalid version: {version}")
    normalized_notes = notes.strip()
    if not normalized_notes:
        raise ChangelogError("release notes are empty")

    if protocol is None:
        protocol = read_protocol_version()

    origin, ordered_assets = release_origin_for_assets(assets, normalized_version, "assets")
    if origin != "fork":
        raise ChangelogError("active stable release assets must use fork release URLs")
    ordered_sha256 = normalize_sha256(sha256, "sha256", tuple(ordered_assets), required=True)
    assert ordered_sha256 is not None
    normalized_announcement = normalize_announcement(announcement, "root")
    archived_releases = normalize_releases(releases)
    if endpoint_generation is None:
        endpoint_generation = read_endpoint_protocol_generation()
    current_metadata: dict[str, Any] = {
        "notes": normalized_notes,
        "protocol": protocol,
        "endpoint_generation": endpoint_generation,
        "assets": ordered_assets,
        "sha256": ordered_sha256,
    }
    if normalized_announcement is not None:
        current_metadata["announcement"] = normalized_announcement
    archived_releases[normalized_version] = current_metadata
    archived_releases = {
        release_version: archived_releases[release_version]
        for release_version in sorted(archived_releases, key=parse_version, reverse=True)
    }

    manifest: dict[str, Any] = {
        "version": normalized_version,
        "channel": "stable",
        "protocol": protocol,
        "endpoint_generation": endpoint_generation,
        "notes": normalized_notes,
        "assets": ordered_assets,
        "sha256": ordered_sha256,
    }
    if normalized_announcement is not None:
        manifest["announcement"] = normalized_announcement
    manifest["releases"] = archived_releases
    validate_latest_manifest(manifest)
    return json.dumps(manifest, indent=2) + "\n"


def default_release_assets(version: str, repo: str = DEFAULT_RELEASE_REPO) -> dict[str, str]:
    """Return release URLs for the canonical fork asset profile."""
    normalized_version = normalize_version(version)
    tag = f"v{normalized_version}"
    return {
        target: f"https://github.com/{repo}/releases/download/{tag}/{EXPECTED_ASSET_NAMES[target]}"
        for target in CORE_ASSET_TARGETS
    }


def manifest_from_release_payload(
    payload: dict[str, Any], version: str, protocol: int | None = None,
    endpoint_generation: int | None = None,
) -> dict[str, Any]:
    normalized_version = normalize_version(version)
    tag_name = str(payload.get("tagName") or "")
    if normalize_version(tag_name) != normalized_version:
        raise ChangelogError(
            f"GitHub release tag mismatch: expected v{normalized_version}, got {tag_name or '<missing>'}"
        )
    if payload.get("isDraft"):
        raise ChangelogError(f"GitHub release v{normalized_version} is still a draft")
    if payload.get("isPrerelease"):
        raise ChangelogError(f"GitHub release v{normalized_version} is a prerelease")

    notes = str(payload.get("body") or "").strip()
    if not notes:
        raise ChangelogError(f"GitHub release v{normalized_version} has empty release notes")

    assets_list = payload.get("assets")
    if not isinstance(assets_list, list):
        raise ChangelogError("GitHub release response is missing assets")

    release_assets: dict[str, Any] = {}
    for asset in assets_list:
        if isinstance(asset, dict):
            name = asset.get("name")
            if isinstance(name, str) and name not in release_assets:
                release_assets[name] = asset

    expected_names = set(EXPECTED_ASSET_NAMES.values())
    unexpected_names = sorted(name for name in release_assets if name not in expected_names)
    if unexpected_names:
        raise ChangelogError(
            f"GitHub release v{normalized_version} has unexpected asset {unexpected_names[0]}"
        )

    required_names = [EXPECTED_ASSET_NAMES[target] for target in REQUIRED_ASSET_TARGETS]
    missing_assets = [name for name in required_names if name not in release_assets]
    if missing_assets:
        raise ChangelogError(
            f"GitHub release v{normalized_version} is missing asset {missing_assets[0]}"
        )

    manifest_assets: dict[str, str] = {}
    manifest_sha256: dict[str, str] = {}
    for target, asset_name in EXPECTED_ASSET_NAMES.items():
        asset = release_assets.get(asset_name)
        if not isinstance(asset, dict):
            if target not in REQUIRED_ASSET_TARGETS:
                continue
            raise ChangelogError(f"GitHub release v{normalized_version} is missing asset {asset_name}")
        url = str(asset.get("url") or "").strip()
        if not url:
            raise ChangelogError(f"GitHub release asset {asset_name} is missing a download URL")
        digest = str(asset.get("digest") or "").strip()
        digest_match = re.fullmatch(r"sha256:([0-9a-f]{64})", digest)
        if digest_match is None:
            raise ChangelogError(f"GitHub release asset {asset_name} is missing a SHA-256 digest")
        manifest_assets[target] = url
        manifest_sha256[target] = digest_match.group(1)

    origin, ordered_assets = release_origin_for_assets(
        manifest_assets, normalized_version, f"GitHub release v{normalized_version}"
    )
    if origin != "fork":
        raise ChangelogError(
            f"GitHub release v{normalized_version} assets must use fork release URLs"
        )
    ordered_sha256 = normalize_sha256(
        manifest_sha256,
        f"GitHub release v{normalized_version} sha256",
        tuple(ordered_assets),
        required=True,
    )
    assert ordered_sha256 is not None

    return {
        "version": normalized_version,
        "protocol": protocol if protocol is not None else read_protocol_version(),
        "endpoint_generation": endpoint_generation if endpoint_generation is not None else read_endpoint_protocol_generation(),
        "notes": notes,
        "assets": ordered_assets,
        "sha256": ordered_sha256,
    }


def canonicalize_manifest(manifest: dict[str, Any], label: str) -> dict[str, Any]:
    version = manifest.get("version")
    if not isinstance(version, str) or not version.strip():
        raise ChangelogError(f"{label} is missing a string version")
    normalized_version = normalize_version(version)
    if not SEMVER_RE.fullmatch(normalized_version):
        raise ChangelogError(f"{label} has invalid version: {version}")

    notes = manifest.get("notes")
    if not isinstance(notes, str) or not notes.strip():
        raise ChangelogError(f"{label} is missing non-empty release notes")

    protocol = manifest.get("protocol")
    if not isinstance(protocol, int) or isinstance(protocol, bool):
        raise ChangelogError(f"{label} is missing an integer protocol")
    endpoint_generation = manifest.get("endpoint_generation")
    if endpoint_generation is not None and (
        not isinstance(endpoint_generation, int) or isinstance(endpoint_generation, bool)
    ):
        raise ChangelogError(f"{label} endpoint_generation must be an integer")

    reject_preview_urls(manifest, label)
    reject_mismatched_release_urls(
        {key: value for key, value in manifest.items() if key != "releases"},
        label,
        normalized_version,
    )
    assets = manifest.get("assets")
    if not isinstance(assets, dict):
        raise ChangelogError(f"{label} is missing an assets object")

    _, normalized_assets = release_origin_for_assets(
        assets, normalized_version, f"{label} assets"
    )
    normalized_sha256 = normalize_sha256(
        manifest.get("sha256"),
        f"{label} sha256",
        tuple(normalized_assets),
        required=True,
    )
    assert normalized_sha256 is not None

    canonical = {
        "version": normalized_version,
        "protocol": protocol,
        "notes": notes.strip(),
        "assets": normalized_assets,
        "sha256": normalized_sha256,
    }
    if endpoint_generation is not None:
        canonical["endpoint_generation"] = endpoint_generation
    return canonical


def ensure_manifest_matches_expected(
    manifest: dict[str, Any],
    expected_manifest: dict[str, Any],
    label: str,
) -> dict[str, Any]:
    canonical_manifest = canonicalize_manifest(manifest, label)
    canonical_expected = canonicalize_manifest(expected_manifest, "expected release manifest")
    if canonical_manifest != canonical_expected:
        raise ChangelogError(
            f"{label} does not match the published GitHub release manifest for v{canonical_expected['version']}"
        )
    return canonical_manifest


def ensure_current_release_assets_are_mirrored(manifest: dict[str, Any], label: str) -> None:
    canonical = canonicalize_manifest(manifest, label)
    releases = normalize_releases(manifest.get("releases"))
    metadata = releases.get(canonical["version"])
    if metadata is None:
        raise ChangelogError(f"{label} is missing releases.{canonical['version']}")
    for field in ("notes", "protocol", "endpoint_generation", "assets", "sha256"):
        if metadata.get(field) != canonical.get(field):
            raise ChangelogError(
                f"{label} releases.{canonical['version']}.{field} must match top-level {field}"
            )


def load_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        raise ChangelogError(f"file not found: {path}") from exc


def load_json(path: Path) -> dict[str, Any]:
    try:
        content = path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        raise ChangelogError(f"file not found: {path}") from exc

    try:
        data = json.loads(content)
    except json.JSONDecodeError as exc:
        raise ChangelogError(f"invalid JSON in {path}: {exc}") from exc

    if not isinstance(data, dict):
        raise ChangelogError(f"expected JSON object in {path}")
    return data


def archived_releases_from_current_manifest(manifest: dict[str, Any]) -> dict[str, dict[str, Any]]:
    releases = normalize_releases(manifest.get("releases"))
    version = manifest.get("version")
    notes = manifest.get("notes")
    if isinstance(version, str) and version.strip() and isinstance(notes, str) and notes.strip():
        normalized_version = normalize_version(version)
        raw_metadata: dict[str, Any] = {"notes": notes.strip()}
        protocol = manifest.get("protocol")
        if isinstance(protocol, int) and not isinstance(protocol, bool):
            raw_metadata["protocol"] = protocol
        endpoint_generation = manifest.get("endpoint_generation")
        if isinstance(endpoint_generation, int) and not isinstance(
            endpoint_generation, bool
        ):
            raw_metadata["endpoint_generation"] = endpoint_generation
        if "assets" in manifest:
            raw_metadata["assets"] = manifest.get("assets")
        if "sha256" in manifest:
            raw_metadata["sha256"] = manifest.get("sha256")
        if "announcement" in manifest:
            raw_metadata["announcement"] = manifest.get("announcement")
        releases[normalized_version] = normalize_release_metadata(
            raw_metadata, "current root", normalized_version
        )

    return {
        release_version: releases[release_version]
        for release_version in sorted(releases, key=parse_version, reverse=True)
    }


def load_product_announcement(path: Path) -> dict[str, str] | None:
    try:
        content = path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        raise ChangelogError(f"product announcement file not found: {path}") from exc

    try:
        data = json.loads(content)
    except json.JSONDecodeError as exc:
        raise ChangelogError(f"invalid JSON in {path}: {exc}") from exc

    if data is None:
        return None
    return normalize_announcement(data, f"announcement in {path}")


def write_text(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")


def fetch_release_payload(version: str, repo: str) -> dict[str, Any]:
    normalized_version = normalize_version(version)
    command = [
        "gh",
        "release",
        "view",
        f"v{normalized_version}",
        "--repo",
        repo,
        "--json",
        "tagName,isDraft,isPrerelease,body,assets",
    ]
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        stderr = result.stderr.strip() or result.stdout.strip() or "unknown gh error"
        raise ChangelogError(f"failed to read GitHub release v{normalized_version}: {stderr}")

    try:
        payload = json.loads(result.stdout)
    except json.JSONDecodeError as exc:
        raise ChangelogError(f"invalid JSON from gh release view: {exc}") from exc

    if not isinstance(payload, dict):
        raise ChangelogError("unexpected GitHub release payload shape")
    return payload


def fetch_remote_json(url: str, label: str) -> dict[str, Any]:
    command = [
        "curl",
        "-fsSL",
        "--retry",
        "3",
        "--connect-timeout",
        "10",
        "--max-time",
        "20",
        url,
    ]
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        stderr = result.stderr.strip() or result.stdout.strip() or "unknown curl error"
        raise ChangelogError(f"failed to fetch {label}: {stderr}")

    try:
        payload = json.loads(result.stdout)
    except json.JSONDecodeError as exc:
        raise ChangelogError(f"invalid JSON from {label}: {exc}") from exc

    if not isinstance(payload, dict):
        raise ChangelogError(f"expected JSON object from {label}")
    return payload


def verify_asset_urls_resolve(assets: dict[str, str], label: str) -> None:
    for target in ASSET_TARGETS:
        if target not in assets:
            continue
        url = assets[target]
        command = [
            "curl",
            "-fsSIL",
            "--retry",
            "3",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            url,
        ]
        result = subprocess.run(command, capture_output=True, text=True, check=False)
        if result.returncode != 0:
            stderr = result.stderr.strip() or result.stdout.strip() or "unknown curl error"
            raise ChangelogError(f"failed to verify {label} asset {target}: {stderr}")


def ensure_manifest_is_outdated(current_manifest: dict[str, Any], version: str) -> None:
    current_version = current_manifest.get("version")
    if not isinstance(current_version, str):
        raise ChangelogError("distribution/latest.json is missing a string version")

    if parse_version(current_version) >= parse_version(version):
        raise ChangelogError(
            f"distribution/latest.json is already at v{normalize_version(current_version)}; expected something older than v{normalize_version(version)}"
        )


def git_status_lines(path: Path) -> list[str]:
    result = subprocess.run(
        ["git", "status", "--short", "--", str(path)],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return []
    return [line for line in result.stdout.splitlines() if line.strip()]


def cmd_prepare(args: argparse.Namespace) -> int:
    path = Path(args.path)
    original = load_text(path)
    updated = prepare_release(original, normalize_version(args.version), args.date)
    write_text(path, updated)
    return 0


def cmd_extract(args: argparse.Namespace) -> int:
    path = Path(args.path)
    body = extract_section_body(load_text(path), normalize_version(args.version))
    if args.output:
        write_text(Path(args.output), body)
    else:
        sys.stdout.write(body)
    return 0


def cmd_sync_latest_json(args: argparse.Namespace) -> int:
    manifest_path = Path(args.output)
    version = normalize_version(args.version)

    current_manifest = load_json(manifest_path)
    ensure_manifest_is_outdated(current_manifest, version)

    release_payload = fetch_release_payload(version, args.repo)
    new_manifest = manifest_from_release_payload(release_payload, version, args.protocol, args.endpoint_generation)
    announcement_path = Path(args.announcement)
    announcement = load_product_announcement(announcement_path)
    output = build_latest_json(
        version,
        str(new_manifest["notes"]),
        dict(new_manifest["assets"]),
        sha256=dict(new_manifest["sha256"]),
        protocol=int(new_manifest["protocol"]),
        announcement=announcement,
        releases=archived_releases_from_current_manifest(current_manifest),
        endpoint_generation=args.endpoint_generation,
    )
    validate_latest_manifest(json.loads(output))
    write_text(manifest_path, output)
    if announcement is not None:
        write_text(announcement_path, "null\n")

    print(f"updated {manifest_path} from GitHub release v{version}")
    if announcement is not None:
        print(f"included product announcement from {announcement_path}")
        print(f"cleared {announcement_path}")
    status_lines = git_status_lines(manifest_path)
    print("files changed:")
    if status_lines:
        for line in status_lines:
            print(f"  {line}")
    else:
        print(f"  (no git status output for {manifest_path})")

    print("next:")
    print(f"  git diff -- {manifest_path}")
    print(f"  git add {manifest_path}")
    print(f"  git commit -m \"docs: publish release distribution for v{version}\"")
    print("  git push")
    return 0


def cmd_validate_latest_json(args: argparse.Namespace) -> int:
    manifest = load_json(Path(args.manifest))
    validate_latest_manifest(manifest, repo=args.repo)
    print(f"stable manifest ({args.manifest}): OK")
    return 0


def cmd_validate_product_announcement(args: argparse.Namespace) -> int:
    announcement = load_product_announcement(Path(args.path))
    if announcement is None:
        print(f"product announcement ({args.path}): none")
    else:
        print(
            f"product announcement ({args.path}): {announcement['id']} - {announcement['title']}"
        )
    return 0


def cmd_verify_release_state(args: argparse.Namespace) -> int:
    version = normalize_version(args.version)
    release_payload = fetch_release_payload(version, args.repo)
    expected_manifest = manifest_from_release_payload(release_payload, version, args.protocol, args.endpoint_generation)

    local_raw_manifest = load_json(Path(args.output))
    validate_latest_manifest(local_raw_manifest)
    local_manifest = ensure_manifest_matches_expected(
        local_raw_manifest,
        expected_manifest,
        str(args.output),
    )
    ensure_current_release_assets_are_mirrored(local_raw_manifest, str(args.output))
    print(f"GitHub release v{version}: OK")
    print(f"local manifest ({args.output}): OK")

    live_raw_manifest = fetch_remote_json(args.live_url, args.live_url)
    validate_latest_manifest(live_raw_manifest)
    live_manifest = ensure_manifest_matches_expected(
        live_raw_manifest,
        expected_manifest,
        args.live_url,
    )
    ensure_current_release_assets_are_mirrored(live_raw_manifest, args.live_url)
    print(f"live manifest ({args.live_url}): OK")

    verify_asset_urls_resolve(dict(expected_manifest["assets"]), "release")
    print("release asset URLs: OK")

    if local_manifest != live_manifest:
        raise ChangelogError("local and live manifests disagree after individual verification")
    print("local and live manifests agree: OK")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Prepare and extract changelog release notes")
    subparsers = parser.add_subparsers(dest="command", required=True)

    prepare = subparsers.add_parser("prepare", help="Move Unreleased into a versioned section")
    prepare.add_argument("--path", default="CHANGELOG.md")
    prepare.add_argument("--version", required=True)
    prepare.add_argument("--date", default=str(date.today()))
    prepare.set_defaults(func=cmd_prepare)

    extract = subparsers.add_parser("extract", help="Extract a version section body")
    extract.add_argument("--path", default="CHANGELOG.md")
    extract.add_argument("--version", required=True)
    extract.add_argument("--output")
    extract.set_defaults(func=cmd_extract)

    sync_latest_json = subparsers.add_parser(
        "sync-latest-json",
        help="Update distribution/latest.json from a published GitHub release",
    )
    sync_latest_json.add_argument("--version", required=True)
    sync_latest_json.add_argument("--repo", default=DEFAULT_RELEASE_REPO)
    sync_latest_json.add_argument("--output", default=str(DEFAULT_LATEST_JSON_PATH))
    sync_latest_json.add_argument("--announcement", default=str(DEFAULT_PRODUCT_ANNOUNCEMENT_PATH))
    sync_latest_json.add_argument("--protocol", type=int)
    sync_latest_json.add_argument("--endpoint-generation", type=int)
    sync_latest_json.set_defaults(func=cmd_sync_latest_json)

    validate_latest = subparsers.add_parser(
        "validate-latest-json",
        help="Validate stable distribution/latest.json invariants",
    )
    validate_latest.add_argument("--manifest", default=str(DEFAULT_LATEST_JSON_PATH))
    validate_latest.add_argument("--repo", default=DEFAULT_RELEASE_REPO)
    validate_latest.set_defaults(func=cmd_validate_latest_json)

    validate_product_announcement = subparsers.add_parser(
        "validate-product-announcement",
        help="Validate docs/next product announcement JSON",
    )
    validate_product_announcement.add_argument(
        "--path", default=str(DEFAULT_PRODUCT_ANNOUNCEMENT_PATH)
    )
    validate_product_announcement.set_defaults(func=cmd_validate_product_announcement)

    verify_release_state = subparsers.add_parser(
        "verify-release-state",
        help="Verify GitHub release, local manifest, live manifest, and asset URLs all match",
    )
    verify_release_state.add_argument("--version", required=True)
    verify_release_state.add_argument("--repo", default=DEFAULT_RELEASE_REPO)
    verify_release_state.add_argument("--output", default=str(DEFAULT_LATEST_JSON_PATH))
    verify_release_state.add_argument("--live-url", default=DEFAULT_LIVE_MANIFEST_URL)
    verify_release_state.add_argument("--protocol", type=int)
    verify_release_state.add_argument("--endpoint-generation", type=int)
    verify_release_state.set_defaults(func=cmd_verify_release_state)

    return parser


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()

    try:
        return args.func(args)
    except ChangelogError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
