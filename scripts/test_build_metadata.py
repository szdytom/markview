"""Exercise Cargo's Git dependencies with the reader's real build script."""

import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import unittest


@unittest.skipIf(os.name == "nt", "the Windows build script also requires winresource")
class BuildMetadataTest(unittest.TestCase):
    def test_only_active_revision_rebuilds_the_reader(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
            env.pop("CARGO_BUILD_BUILD_DIR", None)
            env.update(
                GIT_CONFIG_GLOBAL=os.devnull,
                GIT_CONFIG_NOSYSTEM="1",
                CARGO_TARGET_DIR=str(root / "target"),
            )

            def run(*args):
                return subprocess.check_output(args, cwd=root, env=env, text=True).strip()

            def git(*args):
                return run(
                    "git", "-c", "user.name=test", "-c", "user.email=test@example.com", *args
                )

            def check(*, fresh):
                output = run("cargo", "build", "--offline", "--message-format=json")
                [binary] = [
                    item for item in map(json.loads, output.splitlines()) if item.get("executable")
                ]
                self.assertEqual(run(binary["executable"]), git("rev-parse", "HEAD"))
                self.assertEqual(binary["fresh"], fresh)

            git("init", "-q", "-b", "main")
            for name in ("src", "crates", "assets"):
                (root / name).mkdir()
            (root / "Cargo.toml").write_text(
                '[package]\nname="reader"\nversion="0.1.0"\nedition="2024"\n'
            )
            (root / "src/main.rs").write_text(
                'fn main() { println!("{}", env!("MARKVIEW_COMMIT")); }'
            )
            shutil.copyfile(Path(__file__).resolve().parents[1] / "build.rs", root / "build.rs")
            git("commit", "--allow-empty", "-qm", "first")
            check(fresh=False)
            check(fresh=True)
            git("branch", "sibling")
            git("tag", "release")
            git("update-ref", "refs/remotes/origin/next", "HEAD")
            check(fresh=True)
            git("commit", "--allow-empty", "-qm", "second")
            check(fresh=False)
            git("pack-refs", "--all")
            check(fresh=False)
            check(fresh=True)
            git("commit", "--allow-empty", "-qm", "third")
            check(fresh=False)
            git("checkout", "-q", "--detach", "HEAD~")
            check(fresh=False)
            git("branch", "another")
            check(fresh=True)
            git("symbolic-ref", "refs/heads/alias", "refs/heads/main")
            git("symbolic-ref", "HEAD", "refs/heads/alias")
            check(fresh=False)
            git("symbolic-ref", "refs/heads/alias", "refs/heads/another")
            check(fresh=False)


if __name__ == "__main__":
    unittest.main()
