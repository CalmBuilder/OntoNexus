"""Run with python3 -B -m unittest discover -s scripts -p test_app_upgrade.py."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import app_upgrade as upgrade


class UpgradeTests(unittest.TestCase):
    def setUp(self):
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        self.stack.enter_context(patch.object(upgrade, "ROOT", self.root))
        self.stack.enter_context(patch.object(upgrade, "BACKUPS", self.root / ".app/backups"))
        self.stack.enter_context(patch.dict(os.environ, {"ONTONEXUS_DATA_DIR": "data"}))
        self.stack.enter_context(contextlib.redirect_stderr(io.StringIO()))
        for d in (".app", "data", "migrations", "web"):
            (self.root / d).mkdir()
        for i in (1, 3):
            (self.root / f"migrations/{i:04}_sample.sql").write_text(f"SELECT {i};")
        self.migrations = upgrade.migrations()

    def run_tool(self, *args):
        result = io.StringIO()
        with patch("sys.argv", ["app_upgrade.py", *args]), contextlib.redirect_stdout(result):
            upgrade.main()
        return result.getvalue().strip()

    def ledger(self, *rows):
        def query(tool, *args, **kwargs):
            self.assertEqual(tool, "psql")
            self.assertIn(b"BEGIN READ ONLY", kwargs["input"])
            kwargs["stdout"].write(("\n".join(["2048", *rows]) + "\n").encode())
        return patch.object(upgrade, "pg", query)

    def test_fresh_existing_and_pending(self):
        with self.ledger():
            self.assertEqual(self.run_tool("plan", "changed"), "init")
        first = "1|t|" + self.migrations[1]
        with self.ledger(first):
            self.assertEqual(self.run_tool("plan", "current"), "backup")
            with self.assertRaisesRegex(ValueError, "未执行"):
                self.run_tool("verify")
        with self.ledger(first, "3|t|" + self.migrations[3]):
            self.assertEqual(self.run_tool("plan", "current"), "current")
            self.assertEqual(self.run_tool("plan", "changed"), "backup")
            self.run_tool("verify")

    def test_dirty_unknown_and_edited_versions_block_upgrade(self):
        for row in ("untracked", "1|f|" + self.migrations[1], "1|t|changed", "4|t|future"):
            with self.subTest(row=row), self.ledger(row), self.assertRaises(ValueError):
                self.run_tool("plan", "changed")

    def test_duplicate_migration_number(self):
        (self.root / "migrations/0003_again.sql").touch()
        with self.assertRaisesRegex(ValueError, "重复"):
            upgrade.migrations()

    def test_different_migration_target_is_rejected(self):
        with patch.dict(os.environ, {"ONTONEXUS_DATABASE_URL": "postgres://localhost/db1",
                                     "ONTONEXUS_MIGRATION_URL": "postgres://localhost/db2"}):
            with self.assertRaisesRegex(ValueError, "同一个数据库"):
                upgrade.pg_command()

    def test_version_mismatch_is_rejected_before_build(self):
        (self.root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.2.0"\n')
        (self.root / "web/package.json").write_text('{"version":"0.1.1"}')
        with self.assertRaisesRegex(ValueError, "版本不一致"):
            self.run_tool("version")

    def test_low_space_blocks_pending_upgrade(self):
        with self.ledger("1|t|" + self.migrations[1]), patch("shutil.disk_usage") as usage:
            usage.return_value.free = 0
            with self.assertRaisesRegex(ValueError, "MiB"):
                self.run_tool("plan", "changed")

    def test_launcher_rebuilds_existing_binary_before_any_service_change(self):
        """Exercise the real dispatch and build lock without a Docker daemon or Rust."""
        (self.root / "bin").mkdir()
        for name in ("crates", "web/src/docs", "scripts", ".app/bin"):
            (self.root / name).mkdir(parents=True)
        (self.root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.2.0"\n')
        (self.root / "Cargo.lock").touch()
        binary = self.root / ".app/bin/ontonexus-server"
        binary.write_bytes(b"installed program")
        binary.chmod(0o700)
        stub = self.root / "scripts/app_upgrade.py"
        stub.write_text('import sys\nassert sys.argv[1] in ("space", "version")\n')
        for command, status in (("cargo", 79), ("docker", 80)):
            tool = self.root / "bin" / command
            tool.write_text(f"#!/bin/sh\necho {command} >> calls\nexit {status}\n")
            tool.chmod(0o700)
        script = self.root / "app.sh"
        script.write_bytes(Path(upgrade.__file__).resolve().parents[1].joinpath("app.sh").read_bytes())
        env = {"HOME": str(self.root), "PATH": f"{self.root}/bin:/usr/bin:/bin"}
        for args in ([], ["start"], ["restart"], ["restart", "api"]):
            with self.subTest(args=args):
                result = subprocess.run(["bash", script, *args], cwd=self.root, env=env,
                                        capture_output=True, timeout=10)
                self.assertEqual(result.returncode, 79, result.stderr)
                self.assertEqual(binary.read_bytes(), b"installed program")
        self.assertEqual((self.root / "calls").read_text().splitlines(), ["cargo"] * 4)

    def test_archive_matches_cli_and_does_not_include_key(self):
        def dump(tool, *args, **kw):
            if tool == "pg_dump":
                kw["stdout"].write(b"fixture")
            else:
                self.assertEqual(tool, "pg_restore")
                self.assertEqual(kw["stdin"].read(), b"fixture")
        (self.root / "data/secret.key").write_bytes(b"sample-key")
        (self.root / "data/note").write_bytes(b"sample-data")
        with patch.object(upgrade, "pg", dump), contextlib.redirect_stdout(io.StringIO()):
            upgrade.backup(1024, self.migrations, "test")
        archive, = upgrade.BACKUPS.glob("*.tar.gz")
        self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
        self.assertEqual(archive.with_name(archive.name + ".sha256").read_text().split()[0],
                         upgrade.digest(archive))
        with tarfile.open(archive) as tar:
            manifest = json.load(tar.extractfile("manifest.json"))
            self.assertEqual(manifest["schema_version"], 2)
            self.assertNotIn("data/secret.key", tar.getnames())
            self.assertEqual(tar.extractfile("data/note").read(), b"sample-data")
            self.assertEqual(manifest["checksums"]["pg_dump.custom"],
                             "sha256:" + hashlib.sha256(b"fixture").hexdigest())

    def test_failure_leaves_no_published_backup(self):
        with patch.object(upgrade, "pg", side_effect=subprocess.CalledProcessError(1, "pg_dump")):
            with self.assertRaises(subprocess.CalledProcessError):
                upgrade.backup(1024, self.migrations, "test")
        self.assertEqual(list(upgrade.BACKUPS.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
