from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[1]
INSTALLER = REPO_ROOT / "distribution" / "install.sh"
REQUIRED_COMMANDS = ("awk", "cat", "chmod", "cp", "mkdir", "mktemp", "mv", "rm")
STABLE_MANIFEST_URL = (
    "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/"
    "distribution/latest.json"
)
PREVIEW_MANIFEST_URL = (
    "https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/"
    "distribution/preview.json"
)
FORK_RELEASE_BASE = "https://github.com/MBanucu/herdr/releases/download"
STABLE_VERSION = "9.9.9"
PREVIEW_BUILD_ID = "2026-12-16-69fce95bdd0f"
FORK_ASSET_NAMES = {
    "linux-x86_64": "herdr-linux-x86_64",
    "linux-aarch64": "herdr-linux-aarch64",
    "termux-aarch64": "herdr-termux-aarch64",
    "windows-x86_64": "herdr-windows-x86_64.zip",
}


def fork_asset_url(tag: str, target: str) -> str:
    return f"{FORK_RELEASE_BASE}/{tag}/{FORK_ASSET_NAMES[target]}"


@unittest.skipUnless(os.name == "posix", "Unix installer requires a POSIX host")
class UnixInstallerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory(prefix="herdr-installer-test-")
        self.root = Path(self.temp_dir.name)
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        self.install_dir = self.root / "install"
        self.payload = self.root / "payload"
        self.payload.write_bytes(b"fake-herdr-binary\n")
        self.expected_sha256 = hashlib.sha256(self.payload.read_bytes()).hexdigest()
        self.curl_log = self.root / "curl.log"

        for command in REQUIRED_COMMANDS:
            path = shutil.which(command)
            if path is None:
                self.fail(f"test host is missing required command: {command}")
            (self.bin_dir / command).symlink_to(path)

        self._write_executable(
            "uname",
            """#!/bin/sh
case "$1" in
  -s) echo "${FAKE_UNAME_S:-Linux}" ;;
  -m) echo "${FAKE_UNAME_M:-x86_64}" ;;
  -o)
    [ "${FAKE_UNAME_OS_UNAVAILABLE:-}" != "1" ] || exit 1
    echo "${FAKE_UNAME_OS:-GNU/Linux}"
    ;;
  *) exit 1 ;;
esac
""",
        )
        self._write_executable(
            "curl",
            """#!/bin/sh
: > "$FAKE_CURL_MARKER"
printf '%s\\n' "$@" >> "$FAKE_CURL_LOG"
out=""
previous=""
for argument in "$@"; do
  if [ "$previous" = "-o" ]; then
    out="$argument"
    break
  fi
  previous="$argument"
done
if [ -n "$out" ]; then
  cp "$FAKE_PAYLOAD" "$out"
else
  cat "$FAKE_MANIFEST"
fi
""",
        )

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def _write_executable(self, name: str, content: str) -> None:
        path = self.bin_dir / name
        path.write_text(content, encoding="utf-8")
        path.chmod(0o755)

    def _select_checksum_tool(self, tool: str) -> None:
        if tool == "sha256sum":
            path = shutil.which("sha256sum")
            if path is None:
                self.fail("test host is missing sha256sum")
            link = self.bin_dir / "sha256sum"
            link.unlink(missing_ok=True)
            link.symlink_to(path)
            return

        if tool == "shasum":
            sha256sum = shutil.which("sha256sum")
            if sha256sum is None:
                self.fail("test host is missing sha256sum for the shasum fixture")
            self._write_executable(
                "shasum",
                f"""#!/bin/sh
[ "$1" = "-a" ] && [ "$2" = "256" ] || exit 2
shift 2
exec {sha256sum} "$@"
""",
            )
            return

        if tool == "openssl":
            path = shutil.which("openssl")
            link = self.bin_dir / "openssl"
            if path is not None:
                link.unlink(missing_ok=True)
                link.symlink_to(path)
                return
            sha256sum = shutil.which("sha256sum")
            if sha256sum is None:
                self.fail("test host is missing openssl and sha256sum for the openssl fixture")
            self._write_executable(
                "openssl",
                f"""#!/bin/sh
[ "$1" = "dgst" ] && [ "$2" = "-sha256" ] || exit 2
hash=$({sha256sum} | awk '{{ print $1 }}') || exit 1
echo "SHA256(stdin)= $hash"
""",
            )
            return

        self.fail(f"unknown checksum tool fixture: {tool}")

    def _stable_manifest(
        self, checksum: str | None, include_termux: bool = True
    ) -> dict[str, object]:
        tag = f"v{STABLE_VERSION}"
        manifest: dict[str, object] = {
            "version": STABLE_VERSION,
            "channel": "stable",
            "assets": {
                "linux-x86_64": fork_asset_url(tag, "linux-x86_64"),
            },
        }
        if checksum is not None:
            manifest["sha256"] = {"linux-x86_64": checksum}
        if include_termux:
            manifest["assets"]["termux-aarch64"] = fork_asset_url(
                tag, "termux-aarch64"
            )
            if checksum is not None:
                manifest["sha256"]["termux-aarch64"] = checksum
        return manifest

    def _preview_manifest(
        self, checksum: str | None, include_termux: bool = True
    ) -> dict[str, object]:
        build_id = PREVIEW_BUILD_ID
        tag = f"preview-{build_id}"
        assets: dict[str, object] = {
            "linux-x86_64": {
                "url": fork_asset_url(tag, "linux-x86_64"),
            }
        }
        if checksum is not None:
            assets["linux-x86_64"]["sha256"] = checksum
        if include_termux:
            assets["termux-aarch64"] = {
                "url": fork_asset_url(tag, "termux-aarch64"),
            }
            if checksum is not None:
                assets["termux-aarch64"]["sha256"] = checksum
        return {
            "schema_version": 1,
            "channel": "preview",
            "base_version": "9.9.9",
            "build_id": build_id,
            "commit": "69fce95bdd0f6d86e51f47b29dc719073b44794f",
            "built_at": "2026-12-16T15:49:39Z",
            "protocol": 22,
            "endpoint_generation": 1,
            "notes": f"Preview build {build_id}\n",
            "assets": assets,
            "builds": {
                build_id: {
                    "base_version": "9.9.9",
                    "commit": "69fce95bdd0f6d86e51f47b29dc719073b44794f",
                    "built_at": "2026-12-16T15:49:39Z",
                    "protocol": 22,
                    "endpoint_generation": 1,
                    "tag": f"preview-{build_id}",
                    "assets": {
                        "linux-x86_64": {
                            "url": "https://example.invalid/builds/herdr-linux-x86_64",
                            "sha256": checksum or "0" * 64,
                        }
                    },
                }
            },
        }

    def _write_manifest_data(
        self, manifest: dict[str, object], name: str = "manifest.json"
    ) -> Path:
        path = self.root / name
        path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        return path

    def _write_manifest(self, checksum: str | None, include_termux: bool = True) -> Path:
        return self._write_manifest_data(
            self._stable_manifest(checksum, include_termux=include_termux), "latest.json"
        )

    def _run_installer(
        self,
        checksum: str | None = None,
        tool: str = "sha256sum",
        extra_env: dict[str, str] | None = None,
        include_termux: bool = True,
        manifest_data: dict[str, object] | None = None,
        args: list[str] | None = None,
        use_default_install_dir: bool = False,
    ) -> subprocess.CompletedProcess[str]:
        self._select_checksum_tool(tool)
        manifest = self._write_manifest_data(
            manifest_data
            if manifest_data is not None
            else self._stable_manifest(checksum, include_termux=include_termux)
        )
        self.curl_log.unlink(missing_ok=True)
        (self.root / "curl-called").unlink(missing_ok=True)
        env = {
            **os.environ,
            "PATH": str(self.bin_dir),
            "FAKE_MANIFEST": str(manifest),
            "FAKE_PAYLOAD": str(self.payload),
            "FAKE_CURL_MARKER": str(self.root / "curl-called"),
            "FAKE_CURL_LOG": str(self.curl_log),
        }
        if use_default_install_dir:
            env.pop("HERDR_INSTALL_DIR", None)
        else:
            env["HERDR_INSTALL_DIR"] = str(self.install_dir)
        env.pop("HERDR_CHANNEL", None)
        env.pop("HERDR_MANIFEST_URL", None)
        env.update(extra_env or {})
        return subprocess.run(
            ["/bin/sh", str(INSTALLER), *(args or [])],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def _curl_log_text(self) -> str:
        return self.curl_log.read_text(encoding="utf-8")

    def test_valid_download_uses_each_supported_checksum_tool(self) -> None:
        for tool in ("sha256sum", "shasum", "openssl"):
            with self.subTest(tool=tool):
                shutil.rmtree(self.install_dir, ignore_errors=True)
                for name in ("sha256sum", "shasum", "openssl"):
                    (self.bin_dir / name).unlink(missing_ok=True)

                result = self._run_installer(self.expected_sha256, tool)

                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_default_unix_install_dir_is_home_local_bin(self) -> None:
        home = self.root / "home"
        result = self._run_installer(
            self.expected_sha256,
            extra_env={"HOME": str(home)},
            use_default_install_dir=True,
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            (home / ".local" / "bin" / "herdr").read_bytes(), self.payload.read_bytes()
        )

    def test_termux_default_install_dir_is_prefix_bin(self) -> None:
        home = self.root / "home"
        prefix = self.root / "prefix"
        result = self._run_installer(
            self.expected_sha256,
            extra_env={
                "FAKE_UNAME_OS": "Android",
                "FAKE_UNAME_M": "aarch64",
                "HOME": str(home),
                "PREFIX": str(prefix),
            },
            use_default_install_dir=True,
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            (prefix / "bin" / "herdr").read_bytes(), self.payload.read_bytes()
        )
        self.assertFalse((home / ".local" / "bin" / "herdr").exists())

    def test_default_channel_uses_stable_manifest(self) -> None:
        result = self._run_installer(self.expected_sha256)

        self.assertEqual(result.returncode, 0, result.stderr)
        log = self._curl_log_text()
        self.assertIn(STABLE_MANIFEST_URL, log)
        self.assertNotIn(PREVIEW_MANIFEST_URL, log)
        self.assertIn(fork_asset_url(f"v{STABLE_VERSION}", "linux-x86_64"), log)
        self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_preview_environment_channel_uses_preview_manifest_and_schema(self) -> None:
        result = self._run_installer(
            manifest_data=self._preview_manifest(self.expected_sha256),
            extra_env={"HERDR_CHANNEL": "preview"},
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        log = self._curl_log_text()
        self.assertIn(PREVIEW_MANIFEST_URL, log)
        self.assertNotIn(STABLE_MANIFEST_URL, log)
        self.assertIn(
            fork_asset_url(f"preview-{PREVIEW_BUILD_ID}", "linux-x86_64"), log
        )
        self.assertNotIn("https://example.invalid/builds/herdr-linux-x86_64", log)
        self.assertIn("v9.9.9-preview.2026-12-16-69fce95bdd0f", result.stdout)
        self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_preview_channel_argument_uses_preview_manifest_and_schema(self) -> None:
        for args in (["--channel", "preview"], ["--channel=preview"]):
            with self.subTest(args=args):
                shutil.rmtree(self.install_dir, ignore_errors=True)
                result = self._run_installer(
                    manifest_data=self._preview_manifest(self.expected_sha256),
                    args=args,
                )

                self.assertEqual(result.returncode, 0, result.stderr)
                log = self._curl_log_text()
                self.assertIn(PREVIEW_MANIFEST_URL, log)
                self.assertNotIn(STABLE_MANIFEST_URL, log)
                self.assertEqual(
                    (self.install_dir / "herdr").read_bytes(), self.payload.read_bytes()
                )

    def test_invalid_channel_and_arguments_are_rejected_before_download(self) -> None:
        cases = (
            (
                {"extra_env": {"HERDR_CHANNEL": "nightly"}, "args": []},
                "invalid channel",
            ),
            (
                {"extra_env": {}, "args": ["--channel", "nightly"]},
                "invalid channel",
            ),
            (
                {"extra_env": {}, "args": ["--channel"]},
                "requires a value",
            ),
            (
                {"extra_env": {}, "args": ["--unknown"]},
                "unknown argument",
            ),
            (
                {
                    "extra_env": {"HERDR_CHANNEL": "stable"},
                    "args": ["--channel", "preview"],
                },
                "conflicting channels",
            ),
        )
        for case, message in cases:
            with self.subTest(case=case):
                self.install_dir.mkdir(exist_ok=True)
                installed = self.install_dir / "herdr"
                installed.write_bytes(b"existing-herdr\n")
                result = self._run_installer(
                    self.expected_sha256, **case
                )

                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertFalse((self.root / "curl-called").exists())
                self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_manifest_url_override_does_not_select_channel(self) -> None:
        custom_url = "https://example.invalid/custom/preview.json"
        result = self._run_installer(
            self.expected_sha256,
            extra_env={"HERDR_MANIFEST_URL": custom_url},
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        log = self._curl_log_text()
        self.assertIn(custom_url, log)
        self.assertNotIn(STABLE_MANIFEST_URL, log)
        self.assertNotIn(PREVIEW_MANIFEST_URL, log)
        self.assertIn(fork_asset_url(f"v{STABLE_VERSION}", "linux-x86_64"), log)
        self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_manifest_url_override_with_preview_manifest_requires_explicit_preview(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        result = self._run_installer(
            manifest_data=self._preview_manifest(self.expected_sha256),
            extra_env={"HERDR_MANIFEST_URL": PREVIEW_MANIFEST_URL},
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match selected channel", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_manifest_channel_mismatch_fails(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        stable_with_preview_channel = self._stable_manifest(self.expected_sha256)
        stable_with_preview_channel["channel"] = "preview"
        result = self._run_installer(
            manifest_data=stable_with_preview_channel,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match selected channel", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

        preview_with_stable_channel = self._preview_manifest(self.expected_sha256)
        preview_with_stable_channel["channel"] = "stable"
        result = self._run_installer(
            manifest_data=preview_with_stable_channel,
            extra_env={"HERDR_CHANNEL": "preview"},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match selected channel", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_schema_mismatch_fails_for_both_channels(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        preview_without_channel = self._preview_manifest(self.expected_sha256)
        preview_without_channel["channel"] = "stable"
        result = self._run_installer(
            manifest_data=preview_without_channel,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("schema does not match stable channel", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

        missing_build_id = self._preview_manifest(self.expected_sha256)
        missing_build_id.pop("build_id")
        result = self._run_installer(
            manifest_data=missing_build_id,
            extra_env={"HERDR_CHANNEL": "preview"},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("schema does not match preview channel", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

        stable_without_channel = self._stable_manifest(self.expected_sha256)
        stable_without_channel.pop("channel")
        result = self._run_installer(
            manifest_data=stable_without_channel,
            extra_env={"HERDR_CHANNEL": "preview"},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("schema does not match preview channel", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_stable_rejects_imported_upstream_baseline_with_preview_guidance(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")
        upstream_assets = {
            target: (
                "https://github.com/herdrdev/herdr/releases/download/v0.9.5/"
                f"herdr-{target if target != 'windows-x86_64' else 'windows-x86_64.zip'}"
            )
            for target in (
                "linux-x86_64",
                "linux-aarch64",
                "macos-x86_64",
                "macos-aarch64",
                "windows-x86_64",
            )
        }
        baseline = {
            "version": "0.9.5",
            "protocol": 22,
            "endpoint_generation": 1,
            "notes": "Imported upstream baseline",
            "assets": upstream_assets,
            "sha256": {
                target: "9" * 64 for target in upstream_assets
            },
            "releases": {
                "0.9.5": {
                    "notes": "Imported upstream baseline",
                    "protocol": 22,
                    "endpoint_generation": 1,
                    "assets": upstream_assets,
                    "sha256": {
                        target: "9" * 64 for target in upstream_assets
                    },
                }
            },
        }

        result = self._run_installer(manifest_data=baseline)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no fork stable release is published yet", result.stderr)
        self.assertIn("HERDR_CHANNEL=preview", result.stderr)
        self.assertNotIn("releases/download", self._curl_log_text())
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_stable_rejects_missing_or_wrong_channel_marker(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        missing = self._stable_manifest(self.expected_sha256)
        missing.pop("channel")
        result = self._run_installer(manifest_data=missing)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no fork stable release is published yet", result.stderr)
        self.assertIn("--channel preview", result.stderr)
        self.assertNotIn("releases/download", self._curl_log_text())
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

        for channel in ("preview", "nightly"):
            with self.subTest(channel=channel):
                wrong = self._stable_manifest(self.expected_sha256)
                wrong["channel"] = channel
                result = self._run_installer(manifest_data=wrong)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("does not match selected channel", result.stderr)
                self.assertNotIn("releases/download", self._curl_log_text())
                self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_rejects_non_fork_or_mismatched_asset_urls(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")
        stable_tag = f"v{STABLE_VERSION}"
        preview_tag = f"preview-{PREVIEW_BUILD_ID}"
        stable_bad_urls = {
            "upstream": f"https://github.com/herdrdev/herdr/releases/download/{stable_tag}/herdr-linux-x86_64",
            "other-repo": f"https://github.com/other/herdr/releases/download/{stable_tag}/herdr-linux-x86_64",
            "other-host": f"https://example.invalid/herdr/releases/download/{stable_tag}/herdr-linux-x86_64",
            "wrong-tag": fork_asset_url("v9.9.8", "linux-x86_64"),
            "wrong-name": f"{FORK_RELEASE_BASE}/{stable_tag}/herdr-linux-aarch64",
        }
        for name, url in stable_bad_urls.items():
            with self.subTest(channel="stable", case=name):
                manifest = self._stable_manifest(self.expected_sha256)
                manifest["assets"]["linux-x86_64"] = url
                result = self._run_installer(manifest_data=manifest)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("must be a fork release URL", result.stderr)
                self.assertNotIn("releases/download", self._curl_log_text())
                self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

        preview_bad_urls = {
            "upstream": f"https://github.com/herdrdev/herdr/releases/download/{preview_tag}/herdr-linux-x86_64",
            "other-repo": f"https://github.com/other/herdr/releases/download/{preview_tag}/herdr-linux-x86_64",
            "other-host": f"https://example.invalid/preview/herdr-linux-x86_64",
            "wrong-tag": fork_asset_url(stable_tag, "linux-x86_64"),
            "wrong-name": f"{FORK_RELEASE_BASE}/{preview_tag}/herdr-termux-aarch64",
        }
        for name, url in preview_bad_urls.items():
            with self.subTest(channel="preview", case=name):
                manifest = self._preview_manifest(self.expected_sha256)
                manifest["assets"]["linux-x86_64"]["url"] = url
                result = self._run_installer(
                    manifest_data=manifest,
                    extra_env={"HERDR_CHANNEL": "preview"},
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("must be a fork release URL", result.stderr)
                self.assertNotIn("releases/download", self._curl_log_text())
                self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_rejects_unsupported_target_outside_fork_asset_profile(self) -> None:
        result = self._run_installer(
            self.expected_sha256,
            extra_env={"FAKE_UNAME_S": "Darwin"},
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsupported release target: macos-x86_64", result.stderr)
        self.assertFalse((self.root / "curl-called").exists())

    def test_parser_reads_only_top_level_assets_not_builds(self) -> None:
        preview = self._preview_manifest(self.expected_sha256)
        preview["assets"].pop("linux-x86_64")
        result = self._run_installer(
            manifest_data=preview,
            extra_env={"HERDR_CHANNEL": "preview"},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not include a binary for linux-x86_64", result.stderr)
        self.assertNotIn("https://example.invalid/builds/herdr-linux-x86_64", self._curl_log_text())

        stable = self._stable_manifest(self.expected_sha256, include_termux=False)
        stable["builds"] = {
            "2026-12-16-69fce95bdd0f": {
                "assets": {
                    "termux-aarch64": {
                        "url": "https://example.invalid/builds/herdr-termux-aarch64",
                        "sha256": self.expected_sha256,
                    }
                }
            }
        }
        result = self._run_installer(
            manifest_data=stable,
            extra_env={
                "FAKE_UNAME_OS": "Android",
                "FAKE_UNAME_M": "aarch64",
            },
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not include a binary for termux-aarch64", result.stderr)
        self.assertNotIn("https://example.invalid/builds/herdr-termux-aarch64", self._curl_log_text())

    def test_preview_checksum_mismatch_does_not_replace_existing_binary(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        result = self._run_installer(
            manifest_data=self._preview_manifest("0" * 64),
            extra_env={"HERDR_CHANNEL": "preview"},
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("did not match", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_preview_missing_checksum_fails_without_replacing_existing_binary(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        result = self._run_installer(
            manifest_data=self._preview_manifest(None),
            extra_env={"HERDR_CHANNEL": "preview"},
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("valid SHA-256 checksum", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_android_termux_installs_aarch64_binary(self) -> None:
        result = self._run_installer(
            self.expected_sha256,
            extra_env={
                "FAKE_UNAME_OS": "Android",
                "FAKE_UNAME_M": "aarch64",
            },
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("detected termux/aarch64", result.stdout)
        self.assertIn(
            fork_asset_url(f"v{STABLE_VERSION}", "termux-aarch64"),
            self._curl_log_text(),
        )
        self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_android_termux_preview_installs_aarch64_preview_binary(self) -> None:
        result = self._run_installer(
            manifest_data=self._preview_manifest(self.expected_sha256),
            extra_env={
                "FAKE_UNAME_OS": "Android",
                "FAKE_UNAME_M": "aarch64",
                "HERDR_CHANNEL": "preview",
            },
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("detected termux/aarch64", result.stdout)
        log = self._curl_log_text()
        self.assertIn(PREVIEW_MANIFEST_URL, log)
        self.assertIn(
            fork_asset_url(f"preview-{PREVIEW_BUILD_ID}", "termux-aarch64"), log
        )
        self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_android_termux_requires_manifest_asset(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        result = self._run_installer(
            self.expected_sha256,
            extra_env={
                "FAKE_UNAME_OS": "Android",
                "FAKE_UNAME_M": "aarch64",
            },
            include_termux=False,
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not include a binary for termux-aarch64", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_android_termux_rejects_non_aarch64(self) -> None:
        result = self._run_installer(
            self.expected_sha256,
            extra_env={
                "FAKE_UNAME_OS": "Android",
                "FAKE_UNAME_M": "x86_64",
            },
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsupported Termux architecture", result.stderr)
        self.assertFalse((self.root / "curl-called").exists())

    def test_missing_uname_operating_system_flag_keeps_linux_supported(self) -> None:
        result = self._run_installer(
            self.expected_sha256,
            extra_env={"FAKE_UNAME_OS_UNAVAILABLE": "1"},
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.install_dir / "herdr").read_bytes(), self.payload.read_bytes())

    def test_checksum_mismatch_does_not_replace_existing_binary(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        result = self._run_installer("0" * 64)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("checksum did not match", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")

    def test_missing_checksum_fails_without_replacing_existing_binary(self) -> None:
        self.install_dir.mkdir()
        installed = self.install_dir / "herdr"
        installed.write_bytes(b"existing-herdr\n")

        result = self._run_installer(None)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("valid SHA-256 checksum", result.stderr)
        self.assertEqual(installed.read_bytes(), b"existing-herdr\n")


if __name__ == "__main__":
    unittest.main()
