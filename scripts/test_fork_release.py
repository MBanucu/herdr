from __future__ import annotations

import json
import unittest
from pathlib import Path
from unittest import mock

from scripts import changelog, fork_release_profile, preview, release


REPO_ROOT = Path(__file__).resolve().parents[1]


def release_assets_with_digests(version: str = "0.1.1") -> list[dict[str, str]]:
    urls = changelog.default_release_assets(version)
    return [
        {
            "name": name,
            "url": urls[target],
            "digest": f"sha256:{digest * 64}",
        }
        for target, name, digest in (
            ("linux-x86_64", "herdr-linux-x86_64", "a"),
            ("linux-aarch64", "herdr-linux-aarch64", "b"),
            ("windows-x86_64", "herdr-windows-x86_64.zip", "e"),
            ("termux-aarch64", "herdr-termux-aarch64", "f"),
        )
    ]


def release_sha256() -> dict[str, str]:
    return {
        "linux-x86_64": "a" * 64,
        "linux-aarch64": "b" * 64,
        "windows-x86_64": "e" * 64,
        "termux-aarch64": "f" * 64,
    }


class ForkReleaseProfileTests(unittest.TestCase):
    def test_profile_defines_fork_repository_four_assets_and_manifest_endpoints(self) -> None:
        profile = fork_release_profile.FORK_RELEASE_PROFILE
        self.assertEqual(profile.repository, "MBanucu/herdr")
        self.assertEqual(
            profile.asset_targets,
            ("linux-x86_64", "linux-aarch64", "windows-x86_64", "termux-aarch64"),
        )
        self.assertEqual(
            profile.asset_names(),
            {
                "linux-x86_64": "herdr-linux-x86_64",
                "linux-aarch64": "herdr-linux-aarch64",
                "windows-x86_64": "herdr-windows-x86_64.zip",
                "termux-aarch64": "herdr-termux-aarch64",
            },
        )
        self.assertFalse(any("macos" in target for target in profile.asset_targets))
        self.assertFalse(any("macos" in name for name in profile.assets))
        self.assertEqual(
            fork_release_profile.STABLE_MANIFEST_URL,
            "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/distribution/latest.json",
        )
        self.assertEqual(
            fork_release_profile.PREVIEW_MANIFEST_URL,
            "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/distribution/preview.json",
        )
        self.assertEqual(
            profile.asset_url("preview-test", "termux-aarch64"),
            "https://github.com/MBanucu/herdr/releases/download/preview-test/herdr-termux-aarch64",
        )

    def test_release_scripts_consume_fork_profile(self) -> None:
        profile = fork_release_profile.FORK_RELEASE_PROFILE
        self.assertEqual(preview.DEFAULT_REPO, profile.repository)
        self.assertEqual(preview.ASSET_TARGETS, profile.asset_targets)
        self.assertEqual(preview.EXPECTED_ASSET_NAMES, profile.asset_names())
        self.assertEqual(changelog.DEFAULT_RELEASE_REPO, profile.repository)
        self.assertEqual(changelog.DEFAULT_LIVE_MANIFEST_URL, profile.stable_manifest_url)
        self.assertEqual(changelog.ASSET_TARGETS, profile.asset_targets)
        self.assertEqual(changelog.REQUIRED_ASSET_TARGETS, profile.asset_targets)
        self.assertEqual(changelog.EXPECTED_ASSET_NAMES, profile.asset_names())
        self.assertEqual(release.DEFAULT_REPO, profile.repository)
        self.assertEqual(release.ASSETS, set(profile.assets))

    def test_changelog_manifest_generation_enforces_four_asset_fork_profile(self) -> None:
        payload = {
            "tagName": "v0.1.1",
            "isDraft": False,
            "isPrerelease": False,
            "body": "### Fixed\n- One\n",
            "assets": release_assets_with_digests(),
        }
        manifest = changelog.manifest_from_release_payload(payload, "0.1.1")
        self.assertEqual(
            manifest["assets"],
            changelog.default_release_assets("0.1.1"),
        )
        self.assertEqual(manifest["sha256"]["termux-aarch64"], "f" * 64)
        self.assertNotIn("macos-x86_64", manifest["assets"])
        self.assertNotIn("macos-aarch64", manifest["assets"])

        missing_termux = dict(payload)
        missing_termux["assets"] = [
            asset for asset in payload["assets"] if asset["name"] != "herdr-termux-aarch64"
        ]
        with self.assertRaisesRegex(changelog.ChangelogError, "missing asset herdr-termux-aarch64"):
            changelog.manifest_from_release_payload(missing_termux, "0.1.1")

        extra_macos = dict(payload)
        extra_macos["assets"] = [
            *payload["assets"],
            {
                "name": "herdr-macos-aarch64",
                "url": "https://example.com/macos-aarch64",
                "digest": "sha256:" + "c" * 64,
            },
        ]
        with self.assertRaisesRegex(changelog.ChangelogError, "unexpected asset herdr-macos-aarch64"):
            changelog.manifest_from_release_payload(extra_macos, "0.1.1")

        uppercase_digest = dict(payload)
        uppercase_digest["assets"] = [
            {
                **asset,
                "digest": "sha256:" + asset["digest"].removeprefix("sha256:").upper(),
            }
            for asset in payload["assets"]
        ]
        with self.assertRaisesRegex(changelog.ChangelogError, "missing a SHA-256 digest"):
            changelog.manifest_from_release_payload(uppercase_digest, "0.1.1")

    def test_changelog_canonical_manifest_rejects_macos_targets(self) -> None:
        assets = changelog.default_release_assets("0.1.1")
        sha256 = {
            "linux-x86_64": "a" * 64,
            "linux-aarch64": "b" * 64,
            "windows-x86_64": "e" * 64,
            "termux-aarch64": "f" * 64,
        }
        with self.assertRaisesRegex(changelog.ChangelogError, "unsupported asset target macos-aarch64"):
            changelog.canonicalize_manifest(
                {
                    "version": "0.1.1",
                    "protocol": changelog.read_protocol_version(),
                    "notes": "### Fixed\n- One",
                    "assets": {**assets, "macos-aarch64": "https://example.com/macos"},
                    "sha256": sha256,
                },
                "test manifest",
            )

    def test_published_preview_requires_exact_four_asset_set(self) -> None:
        profile = fork_release_profile.FORK_RELEASE_PROFILE
        payload = {
            "tag_name": "preview-test",
            "draft": False,
            "prerelease": True,
            "immutable": True,
            "assets": [
                {"name": name} for name in sorted(profile.assets)
            ],
        }

        def published(gate_payload: dict) -> str:
            with (
                mock.patch.object(release, "resolve", return_value="abc123"),
                mock.patch.object(release, "git", return_value="abc123\trefs/tags/preview-test"),
                mock.patch.object(
                    release.subprocess,
                    "check_output",
                    return_value=json.dumps(gate_payload),
                ),
            ):
                return release.published_preview("preview-test", profile.repository)

        self.assertEqual(published(payload), "abc123")
        extra_asset = {
            **payload,
            "assets": [*payload["assets"], {"name": "herdr-macos-aarch64"}],
        }
        with self.assertRaisesRegex(ValueError, "exact required assets"):
            published(extra_asset)
        missing_asset = {
            **payload,
            "assets": payload["assets"][:-1],
        }
        with self.assertRaisesRegex(ValueError, "exact required assets"):
            published(missing_asset)


class ForkManifestInvariantTests(unittest.TestCase):
    def build_manifest(self, **overrides) -> dict:
        args = {
            "version": "0.1.2",
            "notes": "### Fixed\n- Two",
            "assets": changelog.default_release_assets("0.1.2"),
            "sha256": {
                "linux-x86_64": "c" * 64,
                "linux-aarch64": "d" * 64,
                "windows-x86_64": "1" * 64,
                "termux-aarch64": "2" * 64,
            },
            "protocol": 22,
            "endpoint_generation": 1,
        }
        args.update(overrides)
        return json.loads(changelog.build_latest_json(**args))

    def test_checked_in_manifests_pass_invariants(self) -> None:
        latest = json.loads(
            (REPO_ROOT / "distribution/latest.json").read_text(encoding="utf-8")
        )
        changelog.validate_latest_manifest(latest)
        self.assertNotIn("preview-", json.dumps(latest))
        self.assertEqual(
            set(latest["releases"][latest["version"]]["assets"]),
            set(latest["assets"]),
        )
        preview_manifest = json.loads(
            (REPO_ROOT / "distribution/preview.json").read_text(encoding="utf-8")
        )
        preview.validate_preview_manifest(preview_manifest)
        self.assertEqual(
            set(preview_manifest["assets"]),
            set(fork_release_profile.ASSET_TARGETS),
        )

    def test_stable_manifest_rejects_preview_urls_under_stable_versions(self) -> None:
        manifest = self.build_manifest()
        manifest["assets"]["termux-aarch64"] = (
            "https://github.com/MBanucu/herdr/releases/download/"
            "preview-2026-12-15-85b6e33a5447/herdr-termux-aarch64"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "preview URL"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["releases"]["0.1.2"]["notes"] = (
            "See preview.json for details"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "preview URL"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["releases"]["0.1.2"]["assets"]["termux-aarch64"] = (
            "https://github.com/MBanucu/herdr/releases/download/"
            "preview-2026-12-15-85b6e33a5447/herdr-termux-aarch64"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "preview URL"):
            changelog.validate_latest_manifest(manifest)

    def test_stable_manifest_rejects_channel_tag_and_repository_mismatches(self) -> None:
        manifest = self.build_manifest()
        manifest["assets"]["linux-x86_64"] = (
            "https://github.com/MBanucu/herdr/releases/download/v0.1.1/herdr-linux-x86_64"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "does not match v0.1.2"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["assets"]["linux-x86_64"] = (
            "https://github.com/herdrdev/herdr/releases/download/v0.1.2/herdr-linux-x86_64"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "mixes release origins"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["assets"]["linux-x86_64"] = (
            "https://github.com/other/herdr/releases/download/v0.1.2/herdr-linux-x86_64"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "unsupported release repository"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["assets"].pop("termux-aarch64")
        manifest["sha256"].pop("termux-aarch64")
        with self.assertRaisesRegex(changelog.ChangelogError, "missing asset URL for termux-aarch64"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["assets"]["macos-aarch64"] = (
            "https://github.com/herdrdev/herdr/releases/download/v0.1.2/herdr-macos-aarch64"
        )
        with self.assertRaisesRegex(changelog.ChangelogError, "mixes release origins"):
            changelog.validate_latest_manifest(manifest)

    def test_stable_manifest_enforces_checksums_and_current_metadata_mirror(self) -> None:
        manifest = self.build_manifest()
        manifest["sha256"]["termux-aarch64"] = "F" * 64
        with self.assertRaisesRegex(changelog.ChangelogError, "invalid SHA-256"):
            changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["sha256"].pop("termux-aarch64")
        with self.assertRaisesRegex(changelog.ChangelogError, "invalid SHA-256"):
            changelog.validate_latest_manifest(manifest)

        for field, value in (
            ("notes", "different notes"),
            ("protocol", 23),
            ("endpoint_generation", 2),
        ):
            with self.subTest(field=field):
                manifest = self.build_manifest()
                manifest["releases"]["0.1.2"][field] = value
                with self.assertRaisesRegex(changelog.ChangelogError, f"{field} must match top-level"):
                    changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest["releases"]["0.1.2"]["assets"] = {
            target: (
                f"https://github.com/herdrdev/herdr/releases/download/v0.1.2/{name}"
            )
            for target, name in changelog.UPSTREAM_EXPECTED_ASSET_NAMES.items()
            if target in {"linux-x86_64", "linux-aarch64", "macos-x86_64", "macos-aarch64"}
        }
        manifest["releases"]["0.1.2"]["sha256"] = {
            target: "8" * 64 for target in manifest["releases"]["0.1.2"]["assets"]
        }
        with self.assertRaisesRegex(changelog.ChangelogError, "assets must match top-level"):
            changelog.validate_latest_manifest(manifest)

    def test_stable_manifest_channel_marker_requirements(self) -> None:
        manifest = self.build_manifest()
        self.assertEqual(manifest["channel"], "stable")
        changelog.validate_latest_manifest(manifest)

        manifest = self.build_manifest()
        manifest.pop("channel")
        with self.assertRaisesRegex(
            changelog.ChangelogError, "must declare channel stable"
        ):
            changelog.validate_latest_manifest(manifest)

        for channel in ("preview", "", None):
            with self.subTest(channel=channel):
                manifest = self.build_manifest()
                manifest["channel"] = channel
                with self.assertRaisesRegex(
                    changelog.ChangelogError, "channel must be stable"
                ):
                    changelog.validate_latest_manifest(manifest)

        upstream_assets = {
            target: (
                f"https://github.com/herdrdev/herdr/releases/download/v0.0.9/"
                f"{name}"
            )
            for target, name in changelog.UPSTREAM_EXPECTED_ASSET_NAMES.items()
        }
        upstream_sha256 = {target: "9" * 64 for target in upstream_assets}
        upstream = {
            "version": "0.0.9",
            "protocol": 20,
            "endpoint_generation": 1,
            "notes": "Imported upstream release",
            "assets": upstream_assets,
            "sha256": upstream_sha256,
            "releases": {
                "0.0.9": {
                    "notes": "Imported upstream release",
                    "protocol": 20,
                    "endpoint_generation": 1,
                    "assets": upstream_assets,
                    "sha256": upstream_sha256,
                }
            },
        }
        changelog.validate_latest_manifest(upstream)
        upstream["channel"] = "preview"
        with self.assertRaisesRegex(
            changelog.ChangelogError, "channel must be stable"
        ):
            changelog.validate_latest_manifest(upstream)

    def test_stable_manifest_preserves_archive_origins_and_legacy_upstream_entries(self) -> None:
        def upstream_assets(version: str) -> dict[str, str]:
            return {
                target: (
                    f"https://github.com/herdrdev/herdr/releases/download/v{version}/"
                    f"{name}"
                )
                for target, name in changelog.UPSTREAM_EXPECTED_ASSET_NAMES.items()
                if target in {"linux-x86_64", "linux-aarch64", "macos-x86_64", "macos-aarch64"}
            }

        legacy_assets = upstream_assets("0.0.8")
        checksum_assets = upstream_assets("0.0.9")
        manifest = self.build_manifest(
            releases={
                "0.0.8": {
                    "notes": "Legacy upstream without checksums",
                    "assets": legacy_assets,
                },
                "0.0.9": {
                    "notes": "Imported upstream release",
                    "protocol": 20,
                    "assets": checksum_assets,
                    "sha256": {
                        target: "9" * 64 for target in checksum_assets
                    },
                },
            }
        )
        self.assertEqual(manifest["releases"]["0.0.9"]["assets"], checksum_assets)
        self.assertNotIn("sha256", manifest["releases"]["0.0.8"])
        self.assertEqual(manifest["releases"]["0.0.8"]["assets"], legacy_assets)

    def test_runtime_and_installer_defaults_use_fork_manifests(self) -> None:
        stable_url = fork_release_profile.STABLE_MANIFEST_URL
        preview_url = fork_release_profile.PREVIEW_MANIFEST_URL
        for path in ("src/update.rs", "src/remote/attach.rs"):
            content = (REPO_ROOT / path).read_text(encoding="utf-8")
            self.assertIn(stable_url, content, path)
            self.assertIn(preview_url, content, path)
            self.assertNotIn("https://herdr.dev/latest.json", content, path)
            self.assertNotIn("https://herdr.dev/preview.json", content, path)
        install_ps1 = (REPO_ROOT / "distribution/install.ps1").read_text(encoding="utf-8")
        self.assertIn(stable_url, install_ps1)
        self.assertIn(preview_url, install_ps1)
        self.assertNotIn("https://herdr.dev/latest.json", install_ps1)
        self.assertNotIn("https://herdr.dev/preview.json", install_ps1)
        self.assertIn("Release manifest channel", install_ps1)
        self.assertNotIn("using preview during the stable-channel rollout", install_ps1)
        self.assertNotIn("$ManifestUrl -match", install_ps1)
        install_cmd = (REPO_ROOT / "distribution/install.cmd").read_text(encoding="utf-8")
        self.assertIn(
            "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/distribution/install.ps1",
            install_cmd,
        )
        install_sh = (REPO_ROOT / "distribution/install.sh").read_text(encoding="utf-8")
        self.assertIn(stable_url, install_sh)
        self.assertIn(preview_url, install_sh)
        self.assertNotIn("https://herdr.dev/latest.json", install_sh)
        self.assertNotIn("https://herdr.dev/preview.json", install_sh)
        android_rs = (REPO_ROOT / "src/platform/android.rs").read_text(encoding="utf-8")
        self.assertIn(
            "self-update is disabled for Android/Termux builds",
            android_rs,
        )


class ForkWorkflowContractTests(unittest.TestCase):
    def setUp(self) -> None:
        workflows = REPO_ROOT / ".github" / "workflows"
        self.workflows = workflows
        self.preview = (workflows / "preview.yml").read_text(encoding="utf-8")
        self.release = (workflows / "release.yml").read_text(encoding="utf-8")
        self.termux = (workflows / "termux-aarch64.yml").read_text(encoding="utf-8")

    def test_standalone_termux_channel_publishing_is_retired(self) -> None:
        self.assertFalse((self.workflows / "termux-release.yml").exists())
        self.assertNotIn('tags: ["termux-*"]', self.termux)
        self.assertNotIn("termux-release.yml", self.termux)
        self.assertIn("workflow_call:", self.termux)
        self.assertIn("workflow_dispatch:", self.termux)
        self.assertNotIn("push:", self.termux)

    def test_release_workflows_enforce_fork_repository_admin_gates_and_no_macos(self) -> None:
        for workflow in (self.preview, self.release):
            self.assertIn("github.repository == 'MBanucu/herdr'", workflow)
            self.assertIn("Require repository admins for publishing and reruns", workflow)
            self.assertIn('for actor in "$GITHUB_ACTOR" "$GITHUB_TRIGGERING_ACTOR"', workflow)
            self.assertIn("uses: ./.github/workflows/termux-aarch64.yml", workflow)
            self.assertNotIn("herdr-macos-x86_64", workflow)
            self.assertNotIn("herdr-macos-aarch64", workflow)
            self.assertNotIn("x86_64-apple-darwin", workflow)
            self.assertNotIn("aarch64-apple-darwin", workflow)
            self.assertNotIn("macos-latest", workflow)
            self.assertNotIn("termux-release", workflow)
        self.assertIn("needs.preflight.outputs.should_publish == 'true'", self.preview)

    def _files_entries(self, workflow: str, step_name: str) -> list[str]:
        step_index = workflow.index(f"- name: {step_name}")
        after_files = workflow[step_index:].split("files: |", 1)[1]
        entries: list[str] = []
        for line in after_files.splitlines()[1:]:
            if not line.strip():
                continue
            if line.startswith("            "):
                entries.append(line.strip())
            else:
                break
        return entries

    def test_preview_and_stable_release_asset_lists_are_canonical_four_assets(self) -> None:
        self.assertEqual(
            self._files_entries(self.preview, "Create preview draft"),
            [
                "artifacts/herdr-linux-x86_64/herdr-linux-x86_64",
                "artifacts/herdr-linux-aarch64/herdr-linux-aarch64",
                "artifacts/herdr-termux-aarch64/herdr-termux-aarch64",
                "artifacts/herdr-windows-x86_64.zip/herdr-windows-x86_64.zip",
            ],
        )
        self.assertEqual(
            self._files_entries(self.release, "Create release"),
            [
                "herdr-linux-x86_64/herdr-linux-x86_64",
                "herdr-linux-aarch64/herdr-linux-aarch64",
                "herdr-windows-x86_64.zip/herdr-windows-x86_64.zip",
                "herdr-termux-aarch64",
            ],
        )
        self.assertNotIn("herdr-aarch64-linux-android/herdr.sha256", self.release)

    def test_preview_and_stable_verify_immutable_release_contracts(self) -> None:
        self.assertIn("Verify immutable preview release contract", self.preview)
        self.assertIn("Verify immutable stable release contract", self.release)
        self.assertIn('"herdr-termux-aarch64": .["termux-aarch64"]', self.preview)
        self.assertIn(".immutable // false", self.preview)
        self.assertIn(".immutable // false", self.release)
        self.assertNotIn("glob('artifacts/herdr-*/*.sha256')", self.preview)
        self.assertIn("path = pathlib.Path('artifacts') / artifact", self.preview)

    def test_termux_build_receives_channel_identity_inputs(self) -> None:
        for workflow in (self.preview, self.release):
            termux_job = workflow[workflow.index("  termux:"):]
            job_block = termux_job.split("\n\n", 1)[0]
            self.assertIn("uses: ./.github/workflows/termux-aarch64.yml", job_block)
            self.assertIn("with:", job_block)
        preview_termux = self.preview[self.preview.index("  termux:"):]
        preview_termux = preview_termux.split("\n\n", 1)[0]
        self.assertIn("build_channel: preview", preview_termux)
        self.assertIn("build_id: ${{ needs.preflight.outputs.build_id }}", preview_termux)
        self.assertIn("build_commit: ${{ needs.preflight.outputs.commit }}", preview_termux)
        release_termux = self.release[self.release.index("  termux:"):]
        release_termux = release_termux.split("\n\n", 1)[0]
        self.assertIn("build_channel: stable", release_termux)
        self.assertIn("build_commit: ${{ github.sha }}", release_termux)
        self.assertIn("workflow_call:", self.termux)
        for input_name in ("build_channel:", "build_id:", "build_commit:"):
            self.assertIn(input_name, self.termux)
        self.assertIn("HERDR_BUILD_CHANNEL: ${{ inputs.build_channel }}", self.termux)
        self.assertIn("HERDR_BUILD_ID: ${{ inputs.build_id }}", self.termux)
        self.assertIn("HERDR_BUILD_COMMIT: ${{ inputs.build_commit }}", self.termux)

    def test_fork_workflows_generate_and_validate_manifests(self) -> None:
        self.assertIn("Update fork preview manifest", self.preview)
        self.assertIn("Commit fork preview manifest", self.preview)
        self.assertIn("preview.py manifest", self.preview)
        self.assertIn("preview.py validate-manifest", self.preview)
        preview_fork_steps = self.preview[self.preview.index("Update fork preview manifest"):]
        self.assertIn("if: github.repository == 'MBanucu/herdr'", preview_fork_steps[:400])
        self.assertIn("update-fork-latest-json:", self.release)
        self.assertIn("changelog.py sync-latest-json", self.release)
        self.assertIn("changelog.py validate-latest-json", self.release)
        fork_job = self.release[self.release.index("update-fork-latest-json:"):]
        self.assertIn("if: github.repository == 'MBanucu/herdr'", fork_job[:300])


if __name__ == "__main__":
    unittest.main()
