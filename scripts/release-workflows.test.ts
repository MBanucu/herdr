import { describe, expect, test } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const load = (name: string): any =>
  Bun.YAML.parse(readFileSync(new URL(`../.github/workflows/${name}.yml`, import.meta.url), "utf8"));
const preview = load("preview");
const release = load("release");
const termux = load("termux-aarch64");
const adminGate = release.jobs["validate-release-source"].steps[0];

describe("official publishing workflow boundaries", () => {
  test("publishing is tag-only while normal PR CI remains enabled", () => {
    expect(preview.on).toEqual({ push: { tags: ["preview-*"] } });
    expect(release.on).toEqual({ push: { tags: ["v*"] } });
    expect(load("ci").on.pull_request).toBeDefined();
  });

  test("preview checks do not require a workstation Windows SDK", () => {
    const checks = preview.jobs.preflight.steps.find((step: any) => step.name === "Run checks");
    expect(checks.run.trim().split("\n")).toEqual(["just ci", "just docs-contract-test"]);
    expect(preview.jobs.build.strategy.matrix.include).toContainEqual({
      target: "x86_64-pc-windows-msvc",
      os: "windows-2022",
      name: "herdr-windows-x86_64.zip",
    });
    expect(preview.jobs.publish.needs).toContain("build");
  });

  test("fork workflows publish exactly four assets without macOS or a termux tag channel", () => {
    expect(existsSync(new URL("../.github/workflows/termux-release.yml", import.meta.url))).toBe(false);
    expect(Object.keys(termux.on).sort()).toEqual(["workflow_call", "workflow_dispatch"]);
    expect(termux.on.push).toBeUndefined();
    for (const workflow of [preview, release]) {
      const matrix = workflow.jobs.build.strategy.matrix.include as any[];
      expect(matrix.map((entry) => entry.name)).toEqual([
        "herdr-linux-x86_64",
        "herdr-linux-aarch64",
        "herdr-windows-x86_64.zip",
      ]);
      expect(matrix.map((entry) => entry.target)).not.toContain("x86_64-apple-darwin");
      expect(matrix.map((entry) => entry.target)).not.toContain("aarch64-apple-darwin");
      expect(workflow.jobs.termux.uses).toBe("./.github/workflows/termux-aarch64.yml");
    }
    expect(preview.jobs.publish.if).toContain("github.repository == 'MBanucu/herdr'");
    expect(release.jobs.release.if).toContain("github.repository == 'MBanucu/herdr'");

    const previewFiles = preview.jobs.publish.steps
      .find((step: any) => step.name === "Create preview draft")
      .with.files.trim().split("\n").map((line: string) => line.trim());
    expect(previewFiles).toEqual([
      "artifacts/herdr-linux-x86_64/herdr-linux-x86_64",
      "artifacts/herdr-linux-aarch64/herdr-linux-aarch64",
      "artifacts/herdr-termux-aarch64/herdr-termux-aarch64",
      "artifacts/herdr-windows-x86_64.zip/herdr-windows-x86_64.zip",
    ]);
    const releaseFiles = release.jobs.release.steps
      .find((step: any) => step.name === "Create release")
      .with.files.trim().split("\n").map((line: string) => line.trim());
    expect(releaseFiles).toEqual([
      "herdr-linux-x86_64/herdr-linux-x86_64",
      "herdr-linux-aarch64/herdr-linux-aarch64",
      "herdr-windows-x86_64.zip/herdr-windows-x86_64.zip",
      "herdr-termux-aarch64",
    ]);
  });

  test("fork publishing verifies immutable releases and the four-asset profile", () => {
    expect(preview.jobs.publish.steps.some((step: any) => step.name === "Verify immutable preview release contract")).toBe(true);
    expect(release.jobs.release.steps.some((step: any) => step.name === "Verify immutable stable release contract")).toBe(true);
    const previewRuns = preview.jobs.publish.steps.map((step: any) => step.run ?? "").join("\n");
    expect(previewRuns).toContain('"herdr-termux-aarch64": .["termux-aarch64"]');
    expect(previewRuns).not.toContain("herdr-macos");
  });

  test("fork workflows generate and validate their own manifests", () => {
    const previewNames = preview.jobs.publish.steps.map((step: any) => step.name);
    expect(previewNames).toContain("Update fork preview manifest");
    expect(previewNames).toContain("Commit fork preview manifest");
    const previewManifestStep = preview.jobs.publish.steps.find(
      (step: any) => step.name === "Update fork preview manifest",
    );
    expect(previewManifestStep.if).toBe("github.repository == 'MBanucu/herdr'");
    expect(previewManifestStep.run).toContain("preview.py manifest");
    expect(previewManifestStep.run).toContain("preview.py validate-manifest");
    const releaseForkJob = release.jobs["update-fork-latest-json"];
    expect(releaseForkJob.if).toContain("github.repository == 'MBanucu/herdr'");
    const releaseForkRuns = releaseForkJob.steps.map((step: any) => step.run ?? "").join("\n");
    expect(releaseForkRuns).toContain("changelog.py sync-latest-json");
    expect(releaseForkRuns).toContain("changelog.py validate-latest-json");
  });

  test("each publishing job rechecks both actors before using credentials", () => {
    for (const [workflow, names] of [
      [preview, ["preflight", "publish"]],
      [release, ["validate-release-source", "release", "update-nix-package", "close-released-issues", "update-latest-json", "update-fork-latest-json"]],
    ] as const) {
      for (const name of names) {
        const job = workflow.jobs[name];
        expect(job.if).toContain("github.event_name == 'push'");
        expect(job.if).toContain("startsWith(github.ref, 'refs/tags/");
        expect(job.steps[0]).toEqual(adminGate);
      }
    }
    expect(adminGate.run).toContain('"$GITHUB_ACTOR" "$GITHUB_TRIGGERING_ACTOR"');
    expect(adminGate.env.GH_TOKEN).toBe("${{ github.token }}");
    expect(adminGate.run).not.toContain("ogulcancelik");
  });

  test("release arguments are not interpolated into executable shell text", () => {
    const input = `untrusted'\"$(echo unexpected-command)`;
    for (const args of [
      ["preview", input],
      ["release-prepare", input, input],
      ["release-publish", input, input],
      ["release", input, input],
    ]) {
      const result = spawnSync("just", ["--dry-run", ...args], { encoding: "utf8" });
      expect(result.status).toBe(0);
      expect(result.stdout + result.stderr).not.toContain(input);
      expect(result.stdout + result.stderr).not.toContain("unexpected-command");
    }
  });

  test.skipIf(process.platform === "win32")("admin gate permits admins and fails closed for other roles or API errors", () => {
    const dir = mkdtempSync("/var/tmp/herdr-admin-gate-");
    try {
      writeFileSync(join(dir, "gh"), `#!/bin/sh
case "$2" in
  */collaborators/admin-*/permission) echo admin ;;
  */collaborators/maintainer/permission) echo maintain ;;
  */collaborators/writer/permission) echo write ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
      for (const [actor, trigger, succeeds] of [
        ["admin-one", "admin-two", true],
        ["writer", "admin-two", false],
        ["admin-one", "writer", false],
        ["admin-one", "maintainer", false],
        ["admin-one", "api-error", false],
      ] as const) {
        const result = spawnSync("bash", ["-c", adminGate.run], {
          env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, GITHUB_REPOSITORY: "example/test", GITHUB_ACTOR: actor, GITHUB_TRIGGERING_ACTOR: trigger },
          encoding: "utf8",
        });
        expect(result.status === 0).toBe(succeeds);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
