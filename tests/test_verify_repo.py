"""Unit tests for scripts/verify_repo.py."""

from __future__ import annotations

import pathlib
import sys
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT / "scripts"))

import verify_repo  # noqa: E402


class VerifyRepoTests(unittest.TestCase):
    def test_current_repository_passes(self) -> None:
        errors = verify_repo.verify_repo(REPO_ROOT)
        self.assertEqual(errors, [], f"Expected zero errors, got: {errors}")

    def test_missing_required_files_are_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            errors = verify_repo.verify_repo(root)
            self.assertTrue(
                any("SPEC.md" in err for err in errors),
                f"Expected missing SPEC.md error, got: {errors}",
            )
            self.assertTrue(
                any("ROADMAP.md" in err for err in errors),
                f"Expected missing ROADMAP.md error, got: {errors}",
            )

    def test_secret_leak_is_caught(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "README.md").write_text("# Demo\n", encoding="utf-8")
            (root / "SPEC.md").write_text(
                "\n".join(verify_repo.REQUIRED_SPEC_SECTIONS) + "\n",
                encoding="utf-8",
            )
            (root / "CONTRIBUTING.md").write_text(
                "-D warnings ROADMAP.md verify_repo.py\n",
                encoding="utf-8",
            )
            (root / "ROADMAP.md").write_text(
                "\n".join(f"- [ ] **M0.{i} — Task {i}**" for i in range(1, 6)) + "\n",
                encoding="utf-8",
            )
            (root / ".gitignore").write_text("/target/\n", encoding="utf-8")
            ci_dir = root / ".github" / "workflows"
            ci_dir.mkdir(parents=True)
            (ci_dir / "ci.yml").write_text(
                "verify_repo.py cargo clippy -D warnings cargo test\n",
                encoding="utf-8",
            )
            leaked_token = "ghp_" + "A1b2C3d4E5f6G7h8I9j0K1l2M3"
            (root / "notes.txt").write_text(f"token={leaked_token}\n", encoding="utf-8")

            errors = verify_repo.verify_repo(root)
            self.assertTrue(
                any("Potential secret token detected in notes.txt" in err for err in errors),
                f"Expected secret detection error, got: {errors}",
            )


if __name__ == "__main__":
    unittest.main()
