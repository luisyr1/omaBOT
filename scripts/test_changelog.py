import subprocess
import tempfile
import unittest
from pathlib import Path

import changelog


class ChangelogTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / "repo"
        self.root.mkdir()
        self.git("init", "-q", "-b", "main")

    def git(self, *args):
        subprocess.run(
            ["git", "-c", "user.name=Prueba", "-c", "user.email=prueba@example.invalid",
             "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", "-C", str(self.root), *args],
            check=True, capture_output=True,
        )

    def commit(self, message):
        self.git("commit", "-q", "--allow-empty", "-m", message)

    def test_groups_by_tag_and_omits_merges_and_bodies(self):
        self.commit("añade la base\n\nCuerpo privado\n\nBot: Ficticio")
        self.git("tag", "v0.1.0")
        self.git("checkout", "-q", "-b", "rama")
        self.commit("corrige un fallo")
        self.git("checkout", "-q", "main")
        self.git("merge", "-q", "--no-ff", "-m", "Merge de prueba", "rama")
        self.git("tag", "otra-etiqueta")
        self.assertEqual(
            changelog.generate(self.root),
            "# Cambios de omaBOT\n\n## Sin versión\n\n- Corrige un fallo\n\n## v0.1.0\n\n- Añade la base\n",
        )

    def test_tag_on_head_has_no_pending_section(self):
        self.commit("Primera")
        self.git("tag", "v0.1.0-alpha.1")
        self.assertEqual(changelog.generate(self.root), "# Cambios de omaBOT\n\n## v0.1.0-alpha.1\n\n- Primera\n")

    def test_email_in_subject_fails_without_repeating_it(self):
        self.commit("Avisa a persona@example.invalid")
        with self.assertRaises(changelog.ChangelogError) as raised:
            changelog.generate(self.root)
        self.assertNotIn("persona", str(raised.exception))

    def test_shallow_or_missing_history_fails(self):
        self.commit("Una")
        self.commit("Dos")
        shallow = self.root.parent / "parcial"
        subprocess.run(["git", "clone", "-q", "--depth", "1", self.root.as_uri(), str(shallow)], check=True, capture_output=True)
        for path in (shallow, self.root.parent / "ausente"):
            with self.assertRaises(changelog.ChangelogError):
                changelog.generate(path)


if __name__ == "__main__":
    unittest.main()
