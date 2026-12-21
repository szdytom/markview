"""Exercise CI test runners and recovery with real scripts and fake tools."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
TOOL = r'''
import json
import os
from pathlib import Path
import sys

name = Path(sys.argv[0]).name
args = sys.argv[1:]
if name == "sudo":
    os.execvp(args[0], args)
key = name
if name == "apt-get":
    key += ":" + ("update" if "update" in args else "install")
if name == "adb":
    key += ":" + args[2]
trace = Path(os.environ["CI_TEST_TRACE"])
calls = [json.loads(line) for line in trace.read_text().splitlines()]
record = dict(key=key, args=args)
if name == "cargo":
    record["update_goldens"] = os.environ.get("MARKVIEW_UPDATE_RENDER_GOLDENS")
if name == "apt-get":
    sources = next(arg.split("=", 1)[1] for arg in args if arg.startswith("Dir::Etc::sourceparts="))
    record["sources"] = {path.name: path.read_text() for path in Path(sources).iterdir()}
with trace.open("a") as output:
    output.write(json.dumps(record) + "\n")
attempt = 1 + sum(call["key"] == key for call in calls)
failures = json.loads(os.environ.get("CI_TEST_FAILURES", "{}"))
if attempt <= failures.get(key, 0):
    print("simulated infrastructure or application failure", file=sys.stderr)
    sys.exit(73)
if name == "adb" and args[2:] == ["shell", "id", "-u"]:
    print(0)
'''


class CiInfrastructureTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)
        self.trace = self.directory / "trace.jsonl"
        self.trace.touch()
        tools = self.directory / "bin"
        tools.mkdir()
        stub = tools / "installer"
        stub.write_text(f"#!{sys.executable}\n" + TOOL)
        stub.chmod(0o755)
        for name in ("sleep", "sudo", "apt-get", "adb", "python3", "cargo", "docker", "podman"):
            (tools / name).symlink_to(stub)
        self.env = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"],
                        RUNNER_TEMP=str(self.directory), CI_TEST_TRACE=str(self.trace))

    def run_script(self, script, *args, failures=None):
        self.env["CI_TEST_FAILURES"] = json.dumps(failures or {})
        return subprocess.run(["bash", str(ROOT / script), *args], cwd=self.directory,
                              env=self.env, capture_output=True, text=True, timeout=10)

    def calls(self, key):
        return [call for line in self.trace.read_text().splitlines()
                if (call := json.loads(line))["key"] == key]

    def test_installer_retries_are_bounded_and_preserve_arguments_and_status(self):
        for failures, expected in ((0, 0), (2, 0), (10, 73)):
            with self.subTest(failures=failures):
                self.trace.write_text("")
                result = self.run_script("scripts/ci_retry.sh", "installer", "a b", "$(false)",
                                         failures={"installer": failures})
                self.assertEqual(result.returncode, expected, result.stderr)
                self.assertEqual(len(self.calls("installer")), min(failures + 1, 4))
                self.assertTrue(all(call["args"] == ["a b", "$(false)"] for call in self.calls("installer")))
                self.assertEqual([call["args"] for call in self.calls("sleep")],
                                 [[str(10 * attempt)] for attempt in range(1, min(failures, 3) + 1)])

    def test_apt_retries_both_phases_without_changing_packages_or_trust(self):
        result = self.run_script("scripts/ci_install_packages.sh", "poppler-utils", "mesa-vulkan-drivers",
                                 failures={"apt-get:update": 1, "apt-get:install": 1})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.calls("apt-get:update")), 2)
        self.assertEqual(len(self.calls("apt-get:install")), 2)
        for call in self.calls("apt-get:update"):
            self.assertIn("--error-on=any", call["args"])
            original = Path("/etc/apt/sources.list.d/ubuntu.sources")
            self.assertEqual(call["sources"], {"ubuntu.sources": original.read_text()} if original.exists() else {})
        for call in self.calls("apt-get:install"):
            self.assertEqual(call["args"][-4:], ["install", "-y", "poppler-utils", "mesa-vulkan-drivers"])
        self.assertNotIn("--allow-unauthenticated", self.trace.read_text())
        self.trace.write_text("")
        result = self.run_script("scripts/ci_install_packages.sh", "xvfb", failures={"apt-get:update": 10})
        self.assertEqual(result.returncode, 73)
        self.assertEqual(len(self.calls("apt-get:update")), 4)
        self.assertEqual(self.calls("apt-get:install"), [])

    def test_regular_ci_propagates_nextest_failures_and_wires_the_junit_report(self):
        workflow = (ROOT / ".github/workflows/checks.yml").read_text()
        command = re.search(r"- name: Run regular tests\n"
                            r"        id: regular-tests\n"
                            r"        run: (.+)", workflow).group(1)
        config = tomllib.loads((ROOT / ".config/nextest.toml").read_text())["profile"]["ci"]
        self.assertEqual(config["retries"], 0)
        report = workflow.split("- name: Upload regular test report\n", 1)[1].split("- name:", 1)[0]
        self.assertIn("if: ${{ !cancelled() && steps.regular-tests.outcome != 'skipped' }}", report)
        self.assertIn(f"path: target/nextest/ci/{config['junit']['path']}", report)
        self.env["CI_TEST_FAILURES"] = '{"cargo": 1}'
        result = subprocess.run(["bash", "-e", "-c", command], cwd=self.directory,
                                env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 73, result.stderr)
        self.assertEqual([call["args"] for call in self.calls("cargo")],
                         [["nextest", "run", "--workspace", "--locked", "--all-targets",
                           "--profile", "ci", "--no-tests", "fail"]])

    def test_golden_runner_never_updates_in_ci_and_propagates_failures(self):
        self.env.update(VK_DRIVER_FILES="test-driver", MARKVIEW_UPDATE_RENDER_GOLDENS="1")
        for args, failures, expected, updates in (
            ([], {}, 0, ["0", "0"]),
            (["--update"], {}, 0, ["1", "1"]),
            ([], {"cargo": 1}, 73, ["0"]),
            (["--invalid"], {}, 2, []),
        ):
            with self.subTest(args=args, failures=failures):
                self.trace.write_text("")
                result = self.run_script("scripts/test_render_goldens.sh", *args, failures=failures)
                self.assertEqual(result.returncode, expected, result.stderr)
                calls = self.calls("cargo")
                self.assertEqual([call["update_goldens"] for call in calls], updates)
                if calls:
                    self.assertEqual(calls[0]["args"], ["test", "-p", "markview-render", "--locked",
                                                      "--test", "golden", "rendering_baselines", "--", "--nocapture"])
                if len(calls) == 2:
                    self.assertEqual(calls[1]["args"], ["test", "-p", "markview", "--locked",
                                                      "--lib", "rendering_baselines", "--", "--nocapture"])

    def test_linked_render_checkouts_only_share_downloads(self):
        self.env["XDG_CACHE_HOME"] = str(self.directory / "cache")
        self.env["MARKVIEW_CONTAINER_ENGINE"] = str(self.directory / "bin/podman")
        image = (ROOT / "ci/render/image").read_text().strip()
        digest = image.split("@sha256:")[1]
        for name in ("tree A", "tree B"):
            root = self.directory / name
            (root / "scripts").mkdir(parents=True)
            (root / "ci/render").mkdir(parents=True)
            (root / ".git").write_text(f"gitdir: /checkout/.git/worktrees/{name}\n")
            (root / "ci/render/image").write_text(image + "\n")
            script = root / "scripts/render-env.sh"
            shutil.copyfile(ROOT / "scripts/render-env.sh", script)
            result = self.run_script(script)
            self.assertEqual(result.returncode, 0, result.stderr)
            args = self.calls("podman")[-1]["args"]
            downloads = self.directory / "cache/markview/render" / digest / "cargo"
            self.assertIn(f"{downloads}:/cargo", args)
            self.assertIn(f"{root}:/workspace", args)
            self.assertIn(f"CARGO_TARGET_DIR=/workspace/target/render/{digest}", args)
            self.assertFalse(any(arg.endswith(":/target") for arg in args))
            self.assertFalse((root / "target").exists())

    def test_render_container_preserves_update_intent_ownership_and_failures(self):
        root = self.directory / "reader source"
        (root / "scripts").mkdir(parents=True)
        (root / "ci/render").mkdir(parents=True)
        script = root / "scripts/render-env.sh"
        shutil.copyfile(ROOT / "scripts/render-env.sh", script)
        image = "ghcr.io/szdytom/markview-render@sha256:" + "a" * 64
        (root / "ci/render/image").write_text(image + "\n")
        cache = self.directory / "build cache"
        self.env["XDG_CACHE_HOME"] = str(cache)
        for engine in ("docker", "podman"):
            self.env["MARKVIEW_CONTAINER_ENGINE"] = str(self.directory / "bin" / engine)
            for args, failures, expected in (([], {}, 0), (["--update"], {}, 0),
                                             ([], {engine: 1}, 73), (["--invalid"], {}, 2),
                                             (["--update", "extra"], {}, 2)):
                with self.subTest(engine=engine, args=args, failures=failures):
                    self.trace.write_text("")
                    result = self.run_script(script, *args, failures=failures)
                    self.assertEqual(result.returncode, expected, result.stderr)
                    calls = self.calls(engine)
                    if expected == 2:
                        self.assertEqual(calls, [])
                        continue
                    self.assertEqual(len(calls), 1)
                    command = calls[0]["args"]
                    self.assertEqual(command[command.index(image):], [image, *args])
                    self.assertEqual(command[command.index("--platform") + 1], "linux/amd64")
                    self.assertEqual(command[command.index("--user") + 1], f"{os.getuid()}:{os.getgid()}")
                    self.assertEqual("--userns=keep-id" in command, engine == "podman")
                    forwarded = [command[i + 1] for i, value in enumerate(command) if value == "--env"]
                    self.assertCountEqual(forwarded, ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY",
                                                      "http_proxy", "https_proxy", "all_proxy", "no_proxy"])
                    mounts = [command[i + 1] for i, value in enumerate(command) if value == "--volume"]
                    self.assertTrue(all(mount.count(":") == 1 for mount in mounts))
                    image_cache = cache / "markview/render" / image.split("@sha256:")[1]
                    self.assertCountEqual(mounts, [f"{root}:/workspace", f"{image_cache}/cargo:/cargo",
                                                  f"{image_cache}/target:/target"])
                    self.assertTrue((image_cache / "cargo").is_dir())
                    self.assertTrue((image_cache / "target").is_dir())

    def test_golden_ci_uses_the_shared_immutable_environment(self):
        image = (ROOT / "ci/render/image").read_text().strip()
        self.assertRegex(image, r"^ghcr\.io/szdytom/markview-render@sha256:[0-9a-f]{64}$")
        workflow = (ROOT / ".github/workflows/golden.yml").read_text()
        self.assertIn("run: bash scripts/render-env.sh", workflow)
        self.assertNotIn("ci_install_packages.sh", workflow)
        self.assertNotIn("rust-toolchain@", workflow)
        dockerfile = (ROOT / "ci/render/Dockerfile").read_text()
        version = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
        self.assertIn(f"rust-{version}-x86_64-unknown-linux-gnu.tar.xz", dockerfile)

    def test_downstream_golden_ci_needs_no_registry_credentials(self):
        workflow = (ROOT / ".github/workflows/golden.yml").read_text()
        self.assertNotIn("packages:", workflow)
        self.assertNotIn("secrets.", workflow)
        self.assertNotIn("docker login", workflow)
        self.assertNotIn("docker/login-action", workflow)
        caller = re.search(r"^  golden:\n(.*?)(?=^  [a-z][\w-]*:)",
                           (ROOT / ".github/workflows/ci.yml").read_text(),
                           re.MULTILINE | re.DOTALL).group(1)
        self.assertNotIn("packages:", caller)
        self.assertNotIn("secrets:", caller)

    def test_fuzz_check_formats_and_lints_the_standalone_workspace(self):
        workflow = (ROOT / ".github/workflows/fuzz.yml").read_text()
        check = workflow.split("\n  smoke:", 1)[0]
        for command in ("cargo +1.100.0 fmt -p markview-fuzz -p mvfuzz -- --check",
                        "cargo +1.100.0 clippy --workspace --all-targets --locked -- -D warnings"):
            self.assertIn(f"        working-directory: fuzz\n        run: {command}\n", check)

    def test_rust_toolchain_and_ci_match_the_workspace_msrv(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        version = manifest["workspace"]["package"]["rust-version"]
        toolchain = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]
        self.assertRegex(version, r"^\d+\.\d+\.\d+$")
        self.assertEqual(toolchain["channel"], version)
        self.assertTrue({"rustfmt", "clippy"} <= set(toolchain["components"]))
        self.assertEqual(manifest["workspace"]["metadata"]["android"]["rust-version"], version)
        for name in ("fuzz/Cargo.toml", "fuzz/fuzzlib/Cargo.toml"):
            with self.subTest(manifest=name):
                package = tomllib.loads((ROOT / name).read_text())["package"]
                self.assertEqual(package["rust-version"], version)
        for path in (ROOT / ".github/workflows").glob("*.yml"):
            with self.subTest(workflow=path.name):
                workflow = path.read_text()
                for channel in re.findall(r"uses: dtolnay/rust-toolchain@(\S+)", workflow):
                    if channel == "nightly":
                        self.assertEqual(path.name, "fuzz.yml")
                    elif channel == "master":
                        self.assertIn("toolchain: ${{ steps.config.outputs.rust-version }}", workflow)
                    else:
                        self.assertEqual(channel, version)
                for channel in re.findall(r"cargo \+([\w.-]+)", workflow):
                    self.assertIn(channel, (version, "nightly"))

    def test_fuzz_shards_cover_every_harness_and_propagate_failures(self):
        workflow = (ROOT / ".github/workflows/fuzz.yml").read_text()
        shards = re.findall(r"^            targets: (.+)$", workflow, re.MULTILINE)
        manifest = tomllib.loads((ROOT / "fuzz/Cargo.toml").read_text())
        self.assertCountEqual([target for shard in shards for target in shard.split()],
                              [target["name"] for target in manifest["bin"]])
        smoke = re.search(r"- name: Build and smoke selected targets \(ASAN\)\n"
                          r"        working-directory: fuzz\n"
                          r"        run: \|\n((?:          .+\n)+)", workflow).group(1)
        for shard in shards:
            for failures, expected in (({}, 0), ({"cargo": 1}, 73)):
                with self.subTest(shard=shard, failures=failures):
                    self.trace.write_text("")
                    self.env.update(FUZZ_TARGETS=shard, CI_TEST_FAILURES=json.dumps(failures))
                    result = subprocess.run(["bash", "-e", "-c", textwrap.dedent(smoke)],
                                            env=self.env, cwd=self.directory,
                                            capture_output=True, text=True, timeout=10)
                    self.assertEqual(result.returncode, expected, result.stderr)
                    targets = shard.split() if expected == 0 else shard.split()[:1]
                    self.assertEqual([call["args"] for call in self.calls("cargo")],
                                     [["+nightly", "fuzz", "run", target, "--", "-runs=100"]
                                      for target in targets])

    def test_web_ci_covers_lint_and_package_consumers(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        web = re.search(r"^  web:\n(.*?)(?=^  [a-z][\w-]*:)",
                        workflow, re.MULTILINE | re.DOTALL).group(1)
        commands = re.findall(r"working-directory: web\n        run: (.+)", web)
        required = ["pnpm install --frozen-lockfile", "pnpm build", "pnpm lint",
                    "pnpm exec playwright install --with-deps chromium",
                    "pnpm test", "pnpm test:packages"]
        for command in required:
            self.assertIn(command, commands)
        self.assertEqual([command for command in commands if command in required], required)
        self.assertNotIn("continue-on-error:", web)
        self.assertNotIn("if:", web)
        gate = workflow.split("\n  ci:\n", 1)[1]
        self.assertIn("web", re.search(r"needs: \[(.+)\]", gate).group(1).split(", "))
        scripts = json.loads((ROOT / "web/package.json").read_text())["scripts"]
        self.assertIn("pnpm typecheck", scripts["lint"])
        self.assertIn("prettier --check", scripts["lint"])

    def test_emulator_retry_gate_rejects_application_failures(self):
        workflow = (ROOT / ".github/workflows/android.yml").read_text()
        gate = re.search(r"- name: Allow a retry only before application tests start\n"
                         r"        if: steps.android-tests.outcome == 'failure'\n"
                         r"        run: \|\n((?:          .+\n)+)", workflow).group(1)
        for failures, expected, started, test_runs in (
            ({"adb:root": 10}, 1, False, 0),
            ({"python3": 10}, 73, True, 1),
            ({"adb:root": 2}, 0, True, 2),
        ):
            with self.subTest(failures=failures):
                self.trace.write_text("")
                result = self.run_script("android/ci-test.sh", "phone", "1198", failures=failures)
                self.assertEqual(result.returncode, expected, result.stderr)
                self.assertEqual(len(self.calls("python3")), test_runs)
                self.assertEqual((self.directory / "markview-android-tests-started").exists(), started)
                decision = subprocess.run(["bash", "-e", "-c", textwrap.dedent(gate)], env=self.env,
                                          capture_output=True, text=True)
                self.assertEqual(decision.returncode == 0, not started)
                if expected == 0:
                    self.assertIn("--layout-only", self.calls("python3")[-1]["args"])
                    self.assertTrue(any(call["args"][-3:] == ["wm", "size", "1198x1600"]
                                        for call in self.calls("adb:shell")))


if __name__ == "__main__":
    unittest.main()
