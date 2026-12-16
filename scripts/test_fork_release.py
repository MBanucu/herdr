from __future__ import annotations

import json
import unittest
from pathlib import Path
from unittest import mock

from scripts import changelog, fork_release_profile, preview, release


REPO_ROOT = Path(__file__).resolve().parents[1]


def release_assets_with_digests() -> list[dict[str, str]]:
    return [
        {
            "name": name,
            "url": f"https://example.com/{target}",
            "digest": f"sha256:{digest * 64}",
        }
        for target, name, digest in (
            ("linux-x86_64", "herdr-linux-x86_64", "a"),
            ("linux-aarch64", "herdr-linux-aarch64", "b"),
            ("windows-x86_64", "herdr-windows-x86_64.zip", "e"),
            ("termux-aarch64", "herdr-termux-aarch64", "f"),
        )
    ]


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
            {
                "linux-x86_64": "https://example.com/linux-x86_64",
                "linux-aarch64": "https://example.com/linux-aarch64",
                "windows-x86_64": "https://example.com/windows-x86_64",
                "termux-aarch64": "https://example.com/termux-aarch64",
            },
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


if __name__ == "__main__":
    unittest.main()
