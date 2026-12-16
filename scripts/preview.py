#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

try:
    from scripts.fork_release_profile import FORK_RELEASE_PROFILE
except ModuleNotFoundError:  # executed directly from scripts/
    from fork_release_profile import FORK_RELEASE_PROFILE

DEFAULT_REPO = FORK_RELEASE_PROFILE.repository
ASSET_TARGETS = FORK_RELEASE_PROFILE.asset_targets
EXPECTED_ASSET_NAMES = FORK_RELEASE_PROFILE.asset_names()
ENDPOINT_PROTOCOL_SOURCE_PATH = Path("src/protocol/endpoint.rs")
BUILD_ID_RE = re.compile(r"^(?P<day>\d{4}-\d{2}-\d{2})-(?P<short>[0-9a-f]{12})$")
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
BUILT_AT_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
SEMVER_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
NOTES_RE = re.compile(
    r"^Preview build (?P<build_id>\S+)\n\n"
    r"\[View changes\]\(https://github\.com/(?P<repo>[^/\s]+/[^/\s]+)/compare/"
    r"(?P<previous>[A-Za-z0-9._/-]+?)\.\.\.(?P<commit>[0-9a-f]{40})\)$"
)


def run_git(args: list[str]) -> str:
    return subprocess.check_output(["git", *args], text=True).strip()


def normalize_version(version: str) -> str:
    return version.strip().removeprefix("v")


def read_endpoint_protocol_generation(
    source_path: Path = ENDPOINT_PROTOCOL_SOURCE_PATH,
) -> int:
    content = source_path.read_text(encoding="utf-8")
    match = re.search(r"pub const ENDPOINT_PROTOCOL_GENERATION: u32 = (\d+);", content)
    if not match:
        raise ValueError(
            f"could not read ENDPOINT_PROTOCOL_GENERATION from {source_path}"
        )
    return int(match.group(1))


def latest_stable_tag(ref: str | None = None) -> str:
    args = ["describe", "--tags", "--match", "v[0-9]*", "--abbrev=0"]
    if ref:
        args.append(ref)
    return run_git(args)


def git_is_ancestor(ancestor: str, descendant: str) -> bool:
    result = subprocess.run(
        ["git", "merge-base", "--is-ancestor", ancestor, descendant],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    return result.returncode == 0


def read_json(path: Path) -> dict[str, Any] | None:
    if not path.exists():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def previous_preview_commit(path: Path) -> str | None:
    data = read_json(path)
    if not data:
        return None
    commit = data.get("commit")
    return commit if isinstance(commit, str) and commit.strip() else None


def preview_range_base(previous: str, commit: str) -> str:
    try:
        stable = latest_stable_tag(commit)
    except subprocess.CalledProcessError:
        return previous
    if not git_is_ancestor(previous, commit):
        return stable
    if git_is_ancestor(previous, stable) and git_is_ancestor(stable, commit):
        return stable
    return previous


def build_notes(previous: str, commit: str, build_id: str, repo: str) -> str:
    compare = f"https://github.com/{repo}/compare/{previous}...{commit}"
    return f"Preview build {build_id}\n\n[View changes]({compare})\n"


def default_asset_urls(repo: str, tag: str) -> dict[str, str]:
    return {
        target: f"https://github.com/{repo}/releases/download/{tag}/{EXPECTED_ASSET_NAMES[target]}"
        for target in ASSET_TARGETS
    }


def read_sha_file(path: Path | None) -> dict[str, str]:
    if path is None:
        return {}
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise SystemExit("sha file must be a JSON object")
    return {str(key): str(value) for key, value in data.items()}


def asset_objects(urls: dict[str, str], shas: dict[str, str]) -> dict[str, dict[str, str]]:
    unexpected = sorted(set(shas) - set(ASSET_TARGETS))
    if unexpected:
        raise ValueError(f"unexpected preview asset target: {unexpected[0]}")
    assets: dict[str, dict[str, str]] = {}
    for target in ASSET_TARGETS:
        url = urls[target]
        sha = shas.get(target)
        if not sha or not re.fullmatch(r"[0-9a-f]{64}", sha):
            raise ValueError(f"{target} requires a lowercase 64-character SHA-256 digest")
        entry = {"url": url, "sha256": sha}
        if target == "windows-x86_64":
            entry["format"] = "zip"
        assets[target] = entry
    return assets


def _verify_commit_identity(day: str, commit: str, build_id: str, label: str) -> None:
    probe = subprocess.run(
        ["git", "cat-file", "-e", f"{commit}^{{commit}}"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    if probe.returncode != 0:
        return
    date_result = subprocess.run(
        ["git", "show", "-s", "--format=%cs", commit],
        capture_output=True,
        text=True,
        check=False,
    )
    if date_result.returncode == 0 and date_result.stdout.strip() != day:
        raise ValueError(
            f"{label} build_id date {day} does not match commit date {date_result.stdout.strip()}"
        )
    tag_result = subprocess.run(
        ["git", "rev-parse", "-q", "--verify", f"refs/tags/preview-{build_id}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if tag_result.returncode == 0 and tag_result.stdout.strip() != commit:
        raise ValueError(
            f"{label} tag preview-{build_id} does not point at commit {commit}"
        )


def _validate_build_id(value: Any, label: str, commit: Any) -> str:
    if not isinstance(value, str) or not BUILD_ID_RE.fullmatch(value):
        raise ValueError(f"{label} must use <commit-date>-<12-hex-short-sha>")
    if not isinstance(commit, str) or not COMMIT_RE.fullmatch(commit):
        raise ValueError(f"{label}.commit must be a lowercase 40-character SHA")
    match = BUILD_ID_RE.fullmatch(value)
    assert match is not None
    short = match.group("short")
    if not commit.startswith(short):
        raise ValueError(f"{label} short SHA does not match commit {commit}")
    _verify_commit_identity(match.group("day"), commit, value, label)
    return value


def _validate_preview_assets(
    value: Any, label: str, build_id: str, repo: str
) -> dict[str, dict[str, str]]:
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be an object")
    missing = [target for target in ASSET_TARGETS if target not in value]
    if missing:
        raise ValueError(f"{label} is missing preview asset {', '.join(missing)}")
    extra = sorted(set(value) - set(ASSET_TARGETS))
    if extra:
        raise ValueError(f"{label} has unexpected preview asset target {extra[0]}")

    validated: dict[str, dict[str, str]] = {}
    for target in ASSET_TARGETS:
        entry = value.get(target)
        entry_label = f"{label}.{target}"
        if not isinstance(entry, dict):
            raise ValueError(f"{entry_label} must be an object")
        allowed_keys = {"url", "sha256"}
        if target == "windows-x86_64":
            allowed_keys.add("format")
        extra_keys = sorted(set(entry) - allowed_keys)
        if extra_keys:
            raise ValueError(
                f"{entry_label} has unsupported field(s): {', '.join(extra_keys)}"
            )
        expected_url = (
            f"https://github.com/{repo}/releases/download/"
            f"preview-{build_id}/{EXPECTED_ASSET_NAMES[target]}"
        )
        url = entry.get("url")
        if not isinstance(url, str) or url != expected_url:
            raise ValueError(
                f"{entry_label} URL must be the fork preview URL {expected_url}"
            )
        sha = entry.get("sha256")
        if not isinstance(sha, str) or not SHA256_RE.fullmatch(sha):
            raise ValueError(
                f"{entry_label} requires a lowercase 64-character SHA-256 digest"
            )
        if target == "windows-x86_64":
            if entry.get("format") != "zip":
                raise ValueError(f"{entry_label} must set format to zip")
        elif "format" in entry:
            raise ValueError(f"{entry_label} must not set format")
        validated[target] = dict(entry)
    return validated


def _validate_build_entry(
    value: Any, label: str, build_key: str, repo: str
) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be an object")
    allowed_keys = {
        "base_version",
        "commit",
        "built_at",
        "protocol",
        "endpoint_generation",
        "tag",
        "assets",
    }
    extra_keys = sorted(set(value) - allowed_keys)
    if extra_keys:
        raise ValueError(
            f"{label} has unsupported field(s): {', '.join(extra_keys)}"
        )
    missing_keys = sorted(allowed_keys - set(value))
    if missing_keys:
        raise ValueError(
            f"{label} is missing required field(s): {', '.join(missing_keys)}"
        )
    base_version = value.get("base_version")
    if not isinstance(base_version, str) or not SEMVER_RE.fullmatch(base_version):
        raise ValueError(f"{label}.base_version must be semver")
    _validate_build_id(build_key, label, value.get("commit"))
    built_at = value.get("built_at")
    if not isinstance(built_at, str) or not BUILT_AT_RE.fullmatch(built_at):
        raise ValueError(f"{label}.built_at must be a UTC timestamp")
    for field in ("protocol", "endpoint_generation"):
        field_value = value.get(field)
        if not isinstance(field_value, int) or isinstance(field_value, bool):
            raise ValueError(f"{label}.{field} must be an integer")
    expected_tag = f"preview-{build_key}"
    if value.get("tag") != expected_tag:
        raise ValueError(f"{label}.tag must be {expected_tag}")
    _validate_preview_assets(
        value.get("assets"), f"{label}.assets", build_key, repo
    )
    return value


def validate_preview_manifest(
    manifest: Any, repo: str = DEFAULT_REPO
) -> None:
    if repo != DEFAULT_REPO:
        raise ValueError(
            f"preview manifest must use fork repository {DEFAULT_REPO}, got {repo}"
        )
    if not isinstance(manifest, dict):
        raise ValueError("preview manifest must be an object")
    allowed_keys = {
        "schema_version",
        "channel",
        "base_version",
        "build_id",
        "commit",
        "built_at",
        "protocol",
        "endpoint_generation",
        "notes",
        "assets",
        "builds",
    }
    extra_keys = sorted(set(manifest) - allowed_keys)
    if extra_keys:
        raise ValueError(
            f"preview manifest has unsupported field(s): {', '.join(extra_keys)}"
        )
    missing_keys = sorted(allowed_keys - set(manifest))
    if missing_keys:
        raise ValueError(
            f"preview manifest is missing required field(s): {', '.join(missing_keys)}"
        )
    if manifest.get("schema_version") != 1:
        raise ValueError("preview manifest schema_version must be 1")
    if manifest.get("channel") != "preview":
        raise ValueError("preview manifest channel must be preview")
    base_version = manifest.get("base_version")
    if not isinstance(base_version, str) or not SEMVER_RE.fullmatch(base_version):
        raise ValueError("preview manifest base_version must be semver")
    build_id = manifest.get("build_id")
    commit = manifest.get("commit")
    _validate_build_id(build_id, "preview manifest", commit)
    built_at = manifest.get("built_at")
    if not isinstance(built_at, str) or not BUILT_AT_RE.fullmatch(built_at):
        raise ValueError("preview manifest built_at must be a UTC timestamp")
    for field in ("protocol", "endpoint_generation"):
        field_value = manifest.get(field)
        if not isinstance(field_value, int) or isinstance(field_value, bool):
            raise ValueError(f"preview manifest {field} must be an integer")

    notes = manifest.get("notes")
    if not isinstance(notes, str) or not notes.strip():
        raise ValueError("preview manifest notes must be non-empty")
    notes_match = NOTES_RE.fullmatch(notes.strip())
    if notes_match is None:
        raise ValueError(
            "preview notes must contain only the build identifier and comparison link"
        )
    if notes_match.group("repo") != repo:
        raise ValueError(
            f"preview notes comparison link must use fork repository {repo}"
        )
    if notes_match.group("build_id") != build_id:
        raise ValueError("preview notes build identifier must match manifest build_id")
    if notes_match.group("commit") != commit:
        raise ValueError("preview notes comparison commit must match manifest commit")

    assets = _validate_preview_assets(
        manifest.get("assets"), "preview manifest assets", build_id, repo
    )
    builds = manifest.get("builds")
    if not isinstance(builds, dict) or not builds:
        raise ValueError("preview manifest builds must be a non-empty object")
    if build_id not in builds:
        raise ValueError("preview manifest builds must contain the active build")
    for build_key, build in builds.items():
        if not isinstance(build_key, str) or not BUILD_ID_RE.fullmatch(build_key):
            raise ValueError(f"preview manifest build key is invalid: {build_key}")
        _validate_build_entry(build, f"builds.{build_key}", build_key, repo)

    active = builds[build_id]
    for field in (
        "base_version",
        "commit",
        "built_at",
        "protocol",
        "endpoint_generation",
    ):
        if active.get(field) != manifest.get(field):
            raise ValueError(
                f"preview manifest builds.{build_id}.{field} must match top-level {field}"
            )
    if active.get("assets") != assets:
        raise ValueError(
            f"preview manifest builds.{build_id}.assets must match top-level assets"
        )


def build_manifest(
    output: Path,
    repo: str,
    tag: str,
    build_id: str,
    commit: str,
    built_at: str,
    base_version: str,
    protocol: int,
    notes: str,
    shas: dict[str, str],
    retain: int,
    endpoint_generation: int | None = None,
) -> str:
    if repo != DEFAULT_REPO:
        raise ValueError(
            f"preview manifest must use fork repository {DEFAULT_REPO}, got {repo}"
        )
    urls = default_asset_urls(repo, tag)
    assets = asset_objects(urls, shas)
    current = read_json(output) or {}
    builds = current.get("builds") if isinstance(current.get("builds"), dict) else {}
    builds = dict(builds)
    if endpoint_generation is None:
        endpoint_generation = read_endpoint_protocol_generation()
    builds[build_id] = {
        "base_version": normalize_version(base_version),
        "commit": commit,
        "built_at": built_at,
        "protocol": protocol,
        "endpoint_generation": endpoint_generation,
        "tag": tag,
        "assets": assets,
    }
    ordered_builds = {
        key: builds[key]
        for key in sorted(
            builds,
            key=lambda key: str(builds[key].get("built_at", "")),
            reverse=True,
        )[:retain]
    }
    manifest = {
        "schema_version": 1,
        "channel": "preview",
        "base_version": normalize_version(base_version),
        "build_id": build_id,
        "commit": commit,
        "built_at": built_at,
        "protocol": protocol,
        "endpoint_generation": endpoint_generation,
        "notes": notes.strip(),
        "assets": assets,
        "builds": ordered_builds,
    }
    validate_preview_manifest(manifest)
    return json.dumps(manifest, indent=2) + "\n"


def cmd_notes(args: argparse.Namespace) -> int:
    previous = args.previous or previous_preview_commit(Path(args.manifest)) or latest_stable_tag()
    notes = build_notes(previous, args.commit, args.build_id, args.repo)
    Path(args.output).write_text(notes, encoding="utf-8")
    return 0


def cmd_manifest(args: argparse.Namespace) -> int:
    notes = Path(args.notes).read_text(encoding="utf-8")
    shas = read_sha_file(Path(args.sha_file) if args.sha_file else None)
    content = build_manifest(
        output=Path(args.output),
        repo=args.repo,
        tag=args.tag,
        build_id=args.build_id,
        commit=args.commit,
        built_at=args.built_at,
        base_version=args.base_version,
        protocol=args.protocol,
        notes=notes,
        shas=shas,
        retain=args.retain,
        endpoint_generation=args.endpoint_generation,
    )
    Path(args.output).write_text(content, encoding="utf-8")
    return 0


def cmd_validate_manifest(args: argparse.Namespace) -> int:
    manifest = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    validate_preview_manifest(manifest, repo=args.repo)
    print(f"preview manifest ({args.manifest}): OK")
    return 0


def cmd_current_commit(args: argparse.Namespace) -> int:
    commit = previous_preview_commit(Path(args.manifest))
    if commit:
        print(commit)
    return 0


def cmd_range_base(args: argparse.Namespace) -> int:
    print(preview_range_base(args.previous, args.commit))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Preview channel release helpers")
    sub = parser.add_subparsers(required=True)

    notes = sub.add_parser("notes")
    notes.add_argument("--manifest", default="distribution/preview.json")
    notes.add_argument("--previous")
    notes.add_argument("--commit", required=True)
    notes.add_argument("--build-id", required=True)
    notes.add_argument("--repo", default=DEFAULT_REPO)
    notes.add_argument("--output", required=True)
    notes.set_defaults(func=cmd_notes)

    manifest = sub.add_parser("manifest")
    manifest.add_argument("--output", default="distribution/preview.json")
    manifest.add_argument("--repo", default=DEFAULT_REPO)
    manifest.add_argument("--tag", required=True)
    manifest.add_argument("--build-id", required=True)
    manifest.add_argument("--commit", required=True)
    manifest.add_argument("--built-at", required=True)
    manifest.add_argument("--base-version", required=True)
    manifest.add_argument("--protocol", required=True, type=int)
    manifest.add_argument("--endpoint-generation", required=True, type=int)
    manifest.add_argument("--notes", required=True)
    manifest.add_argument("--sha-file")
    manifest.add_argument("--retain", type=int, default=30)
    manifest.set_defaults(func=cmd_manifest)

    validate_manifest = sub.add_parser("validate-manifest")
    validate_manifest.add_argument("--manifest", default="distribution/preview.json")
    validate_manifest.add_argument("--repo", default=DEFAULT_REPO)
    validate_manifest.set_defaults(func=cmd_validate_manifest)

    current = sub.add_parser("current-commit")
    current.add_argument("--manifest", default="distribution/preview.json")
    current.set_defaults(func=cmd_current_commit)

    range_base = sub.add_parser("range-base")
    range_base.add_argument("--previous", required=True)
    range_base.add_argument("--commit", required=True)
    range_base.set_defaults(func=cmd_range_base)

    args = parser.parse_args()
    try:
        return args.func(args)
    except (ValueError, OSError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
