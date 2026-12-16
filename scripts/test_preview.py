import json
import os
import subprocess
import tempfile
import unittest
from unittest import mock
from pathlib import Path

import scripts.conventional_commits as conventional_commits
import scripts.preview as preview


class PreviewNotesTests(unittest.TestCase):
    def test_notes_contain_only_build_and_comparison_link(self):
        self.assertEqual(
            preview.build_notes("previous-sha", "current-sha", "2026-09-16-abcdef123456", "herdrdev/herdr"),
            "Preview build 2026-09-16-abcdef123456\n\n"
            "[View changes](https://github.com/herdrdev/herdr/compare/previous-sha...current-sha)\n",
        )

    def test_build_manifest_archives_assets_with_selected_source_generation(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "preview.json"
            commit = "abcdef1234567890abcdef1234567890abcdef12"
            notes = preview.build_notes(
                "previous-sha", commit, "2026-06-02-abcdef123456", preview.DEFAULT_REPO
            )
            content = preview.build_manifest(
                output=output,
                repo=preview.DEFAULT_REPO,
                tag="preview-2026-06-02-abcdef123456",
                build_id="2026-06-02-abcdef123456",
                commit=commit,
                built_at="2026-06-02T03:00:00Z",
                base_version="0.6.6",
                protocol=12,
                notes=notes,
                shas={
                    "linux-x86_64": "b" * 64,
                    "linux-aarch64": "c" * 64,
                    "windows-x86_64": "a" * 64,
                    "termux-aarch64": "d" * 64,
                },
                retain=30,
                endpoint_generation=77,
            )
            data = json.loads(content)
            self.assertEqual(data["channel"], "preview")
            self.assertEqual(data["build_id"], "2026-06-02-abcdef123456")
            self.assertEqual(
                data["endpoint_generation"],
                77,
            )
            self.assertEqual(
                data["assets"]["linux-x86_64"]["sha256"],
                "b" * 64,
            )
            self.assertEqual(set(data["assets"]), {"linux-x86_64", "linux-aarch64", "windows-x86_64", "termux-aarch64"})
            self.assertEqual(
                data["assets"]["windows-x86_64"]["url"],
                "https://github.com/MBanucu/herdr/releases/download/preview-2026-06-02-abcdef123456/herdr-windows-x86_64.zip",
            )
            self.assertEqual(
                data["assets"]["termux-aarch64"]["url"],
                "https://github.com/MBanucu/herdr/releases/download/preview-2026-06-02-abcdef123456/herdr-termux-aarch64",
            )
            self.assertEqual(
                data["assets"]["windows-x86_64"]["sha256"],
                "a" * 64,
            )
            self.assertEqual(data["assets"]["windows-x86_64"]["format"], "zip")
            self.assertIn("2026-06-02-abcdef123456", data["builds"])
            self.assertEqual(
                data["builds"]["2026-06-02-abcdef123456"]["endpoint_generation"],
                77,
            )

    def test_windows_preview_asset_requires_sha256(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(ValueError, "windows-x86_64 requires"):
                preview.build_manifest(
                    output=Path(tmp) / "preview.json",
                    repo=preview.DEFAULT_REPO,
                    tag="preview-test",
                    build_id="test",
                    commit="abcdef",
                    built_at="2026-06-02T03:00:00Z",
                    base_version="0.6.6",
                    protocol=12,
                    notes="test",
                    shas={
                        "linux-x86_64": "a" * 64,
                        "linux-aarch64": "b" * 64,
                        "termux-aarch64": "c" * 64,
                    },
                    retain=1,
                )

    def test_preview_manifest_rejects_policy_violations(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "preview.json"
            commit = "abcdef1234567890abcdef1234567890abcdef12"
            notes = preview.build_notes(
                "previous-sha", commit, "2026-06-02-abcdef123456", preview.DEFAULT_REPO
            )
            base = json.loads(preview.build_manifest(
                output=output,
                repo=preview.DEFAULT_REPO,
                tag="preview-2026-06-02-abcdef123456",
                build_id="2026-06-02-abcdef123456",
                commit=commit,
                built_at="2026-06-02T03:00:00Z",
                base_version="0.6.6",
                protocol=12,
                notes=notes,
                shas={
                    "linux-x86_64": "a" * 64,
                    "linux-aarch64": "b" * 64,
                    "windows-x86_64": "c" * 64,
                    "termux-aarch64": "d" * 64,
                },
                retain=30,
                endpoint_generation=1,
            ))

            def rejects(mutated: dict, message: str) -> None:
                with self.assertRaisesRegex(ValueError, message):
                    preview.validate_preview_manifest(mutated)

            mutated = json.loads(json.dumps(base))
            mutated["assets"]["linux-x86_64"]["url"] = (
                "https://github.com/herdrdev/herdr/releases/download/"
                "preview-2026-06-02-abcdef123456/herdr-linux-x86_64"
            )
            rejects(mutated, "URL must be the fork preview URL")

            mutated = json.loads(json.dumps(base))
            mutated["assets"]["linux-x86_64"]["url"] = (
                "https://github.com/MBanucu/herdr/releases/download/v0.6.6/herdr-linux-x86_64"
            )
            rejects(mutated, "URL must be the fork preview URL")

            mutated = json.loads(json.dumps(base))
            mutated["assets"]["linux-x86_64"]["sha256"] = "A" * 64
            rejects(mutated, "lowercase 64-character SHA-256")

            mutated = json.loads(json.dumps(base))
            mutated["assets"].pop("termux-aarch64")
            rejects(mutated, "missing preview asset termux-aarch64")

            mutated = json.loads(json.dumps(base))
            mutated["assets"]["macos-aarch64"] = dict(mutated["assets"]["linux-x86_64"])
            rejects(mutated, "unexpected preview asset target macos-aarch64")

            mutated = json.loads(json.dumps(base))
            mutated["notes"] = mutated["notes"].replace(
                "2026-06-02-abcdef123456", "other"
            )
            rejects(mutated, "build identifier must match")

            mutated = json.loads(json.dumps(base))
            mutated["builds"]["2026-06-02-abcdef123456"]["assets"]["windows-x86_64"]["sha256"] = "e" * 64
            rejects(mutated, "must match top-level assets")

            mutated = json.loads(json.dumps(base))
            archived_id = "2026-06-01-abcdef123456"
            archived = json.loads(json.dumps(mutated["builds"]["2026-06-02-abcdef123456"]))
            archived["built_at"] = "2026-06-01T03:00:00Z"
            archived["tag"] = f"preview-{archived_id}"
            for target, expected_name in preview.EXPECTED_ASSET_NAMES.items():
                archived["assets"][target]["url"] = (
                    f"https://github.com/MBanucu/herdr/releases/download/"
                    f"preview-{archived_id}/{expected_name}"
                )
            mutated["builds"][archived_id] = archived
            preview.validate_preview_manifest(mutated)
            mutated["builds"][archived_id]["assets"]["termux-aarch64"]["url"] = (
                "https://github.com/MBanucu/herdr/releases/download/"
                "preview-2026-06-02-abcdef123456/herdr-termux-aarch64"
            )
            rejects(mutated, "URL must be the fork preview URL")

    def test_checked_in_preview_manifest_is_valid(self):
        data = json.loads(Path("distribution/preview.json").read_text(encoding="utf-8"))
        preview.validate_preview_manifest(data)
        self.assertEqual(set(data["assets"]), set(preview.ASSET_TARGETS))
        self.assertNotIn("macos-x86_64", data["assets"])
        self.assertNotIn("herdrdev/herdr", json.dumps(data))

    def test_fork_preview_profile_requires_termux_and_omits_macos(self):
        urls = preview.default_asset_urls(preview.DEFAULT_REPO, "preview-test")
        self.assertEqual(set(urls), set(preview.ASSET_TARGETS))
        self.assertNotIn("macos-x86_64", urls)
        self.assertNotIn("macos-aarch64", urls)
        with self.assertRaisesRegex(ValueError, "termux-aarch64 requires"):
            preview.asset_objects(
                urls,
                {
                    "linux-x86_64": "a" * 64,
                    "linux-aarch64": "b" * 64,
                    "windows-x86_64": "c" * 64,
                },
            )
        with self.assertRaisesRegex(ValueError, "unexpected preview asset target: macos-aarch64"):
            preview.asset_objects(
                urls,
                {
                    "linux-x86_64": "a" * 64,
                    "linux-aarch64": "b" * 64,
                    "windows-x86_64": "c" * 64,
                    "termux-aarch64": "d" * 64,
                    "macos-aarch64": "e" * 64,
                },
            )

    def test_preview_range_base_advances_to_stable_tag(self):
        with (
            mock.patch.object(preview, "latest_stable_tag", return_value="v0.7.0"),
            mock.patch.object(preview, "git_is_ancestor", return_value=True),
        ):
            self.assertEqual(
                preview.preview_range_base("previous-preview", "release"),
                "v0.7.0",
            )

    def test_preview_range_base_keeps_previous_preview_for_unreleased_work(self):
        def is_ancestor(ancestor: str, descendant: str) -> bool:
            return (ancestor, descendant) in {
                ("v0.7.0", "new-feature"),
                ("previous-preview", "new-feature"),
            }

        with (
            mock.patch.object(preview, "latest_stable_tag", return_value="v0.7.0"),
            mock.patch.object(preview, "git_is_ancestor", side_effect=is_ancestor),
        ):
            self.assertEqual(
                preview.preview_range_base("previous-preview", "new-feature"),
                "previous-preview",
            )

    def test_hotfix_preview_uses_stable_base_instead_of_newer_master_preview(self):
        with (
            mock.patch.object(preview, "latest_stable_tag", return_value="v0.7.0"),
            mock.patch.object(preview, "git_is_ancestor", return_value=False),
        ):
            self.assertEqual(preview.preview_range_base("newer-master", "hotfix"), "v0.7.0")

    def test_post_stable_history_bases_range_on_stable_tag(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)

            def git(*args: str) -> str:
                return subprocess.check_output(
                    ["git", *args],
                    cwd=repo,
                    text=True,
                    stderr=subprocess.DEVNULL,
                ).strip()

            git("init")
            git("config", "user.email", "test@example.com")
            git("config", "user.name", "Test User")

            marker = repo / "marker.txt"
            marker.write_text("preview\n", encoding="utf-8")
            git("add", "marker.txt")
            git("commit", "-m", "feat: previous preview")
            previous_preview = git("rev-parse", "HEAD")

            marker.write_text("release\n", encoding="utf-8")
            git("commit", "-am", "release: v0.7.0")
            release = git("rev-parse", "HEAD")
            git("tag", "v0.7.0")

            original_cwd = os.getcwd()
            try:
                os.chdir(repo)
                self.assertEqual(
                    preview.preview_range_base(previous_preview, release),
                    "v0.7.0",
                )
            finally:
                os.chdir(original_cwd)

class ConventionalCommitTests(unittest.TestCase):
    def test_valid_subjects_allow_scopes_and_bang(self):
        self.assertTrue(conventional_commits.valid_subject("fix(update): handle preview"))
        self.assertTrue(conventional_commits.valid_subject("feat!: change config"))
        self.assertFalse(conventional_commits.valid_subject("update preview channel"))

    def test_commit_message_subject_skips_comments(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "COMMIT_EDITMSG"
            path.write_text(
                "\n# Please enter the commit message\n\nfix(update): switch channel\n",
                encoding="utf-8",
            )
            self.assertEqual(
                conventional_commits.commit_message_subject(path),
                "fix(update): switch channel",
            )


if __name__ == "__main__":
    unittest.main()
