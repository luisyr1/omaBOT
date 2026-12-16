"""Comprueba que la guía Arch/Omarchy coincide con los archivos del paquete."""

from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]


class ArchFirstUse(unittest.TestCase):
    def test_documented_commands_match_the_package(self):
        package = (ROOT / "packaging/arch/PKGBUILD").read_text(encoding="utf-8")
        guide = (ROOT / "packaging/arch/README.md").read_text(encoding="utf-8")
        install_guide = (ROOT / "docs/instalar.md").read_text(encoding="utf-8")
        readme = (ROOT / "README.md").read_text(encoding="utf-8")

        self.assertIn('install -Dm755 -t "$usr/bin"', package)
        self.assertIn('"$usr/lib/systemd/user/omabotd.service"', package)
        self.assertIn("ExecStart=/usr/bin/omabotd", package)
        self.assertIn("makepkg -si", guide)
        self.assertIn("systemctl --user enable --now omabotd.service", guide)
        self.assertIn("omabot doctor", guide)
        self.assertIn("systemctl --user disable --now omabotd.service", guide)
        self.assertIn("sudo pacman -R omabot-git", guide)
        self.assertIn("--sin-servicio", guide)
        self.assertIn("../packaging/arch/README.md", install_guide)
        self.assertIn("packaging/arch/README.md", readme)

    def test_installation_guides_have_valid_local_links(self):
        guides = (
            ROOT / "README.md",
            ROOT / "docs/instalar.md",
            ROOT / "packaging/arch/README.md",
        )
        for guide in guides:
            for target in re.findall(r"\]\(([^)]+)\)", guide.read_text(encoding="utf-8")):
                path = target.split("#", 1)[0]
                if path and ":" not in path:
                    with self.subTest(guide=guide.relative_to(ROOT), target=target):
                        self.assertTrue((guide.parent / path).exists())


if __name__ == "__main__":
    unittest.main()
