"""Comprueba sin red los enlaces Markdown de las guías de primer uso."""

import re
import tempfile
import unittest
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
GUIDES = ("docs/instalar.md", "docs/requisitos-linux.md", "docs/servicio.md")


def prose(path):
    fence = None
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if fence:
            if re.fullmatch(r" {0,3}" + fence + r"\s*", line):
                fence = None
            continue
        marker = re.match(r" {0,3}(`{3,}|~{3,})", line)
        if marker:
            run = marker[1]
            fence = run[0] + "{%d,}" % len(run)
        elif not line.startswith(("    ", "\t")):
            yield number, line


def anchors(path):
    for _, line in prose(path):
        title = re.match(r" {0,3}#{1,6}\s+(.+)", line)
        if title:
            # Conserva tildes y los dos guiones de «Qué necesita `--build`».
            yield re.sub(r"[^\w -]", "", title[1].lower().strip()).strip().replace(" ", "-")


DEFINITION = re.compile(r" {0,3}\[(?P<label>[^\[\]]+)\]:\s*(?P<rest>.*)")
DESTINATION = re.compile(
    r"(?:<(?P<angle>[^>]+)>|(?P<url>\S+))"
    r"""(?:\s+(?:"[^"]*"|'[^']*'|\(.*\)))?\s*"""
)
LINK = re.compile(
    r"(?<!\\)\[(?P<text>[^\[\]]*)\]"
    r"(?:\((?:<(?P<angle>[^>]+)>|(?P<url>[^\s)>]+))(?:\s+[^)]*)?\)"
    r"|\[(?P<label>[^\[\]]*)\](?!\())?"
)


def label_key(label):
    return " ".join(label.split()).casefold()


def destinations(source):
    # Una definición puede ir después del enlace. Solo manda la primera de cada
    # etiqueta en este documento y solo se comprueban las que llegan a usarse.
    references = {}
    lines = list(prose(source))
    definitions = set()
    for index, (number, line) in enumerate(lines):
        if number in definitions or not (definition := DEFINITION.fullmatch(line)):
            continue
        rest = definition["rest"]
        end = number
        if not rest and index + 1 < len(lines) and lines[index + 1][0] == number + 1:
            # La ruta puede continuar en la línea inmediata, sin saltar bloques de código.
            end, rest = lines[index + 1]
        destination = DESTINATION.fullmatch(rest.lstrip())
        if destination:
            key = label_key(definition["label"])
            references.setdefault(key, destination["angle"] or destination["url"])
            definitions.update((number, end))

    for number, line in lines:
        if number in definitions:
            continue
        line = re.sub(r"(`+).*?\1", "", line)
        for match in LINK.finditer(line):
            raw = match["angle"] or match["url"]
            if not raw:
                # [leer][doc] usa «doc». [leer][] y [leer] usan «leer».
                raw = references.get(label_key(match["label"] or match["text"]))
            if raw:
                yield number, raw


def broken_links(root, guides=GUIDES):
    for name in guides:
        source = root / name
        for number, raw in destinations(source):
            link = urlsplit(raw)
            if link.scheme or link.netloc:
                continue
            target = (source.parent / unquote(link.path)).resolve() if link.path else source
            if not target.is_relative_to(root) or not target.is_file():
                yield f"{name}:{number} ruta rota {raw}"
            elif link.fragment and unquote(link.fragment) not in anchors(target):
                yield f"{name}:{number} ancla rota {raw}"


class FirstUseLinks(unittest.TestCase):
    def test_published_guides(self):
        self.assertEqual(list(broken_links(ROOT)), [])

    def test_local_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / "uso.md").write_text(
                "# Cómo empezar\n[volver](#cómo-empezar)\n"
                "[válido](guia.md#qu%C3%A9-necesita---build)\n"
                "[externo](https://example.invalid/a#b)\n"
                "````md\n```\n[falso](no.md)\n````\n~~~sh\n[falso](no.md)\n~~~\n"
                "    [falso](no.md)\n`[falso](no.md)`\n"
                "[uno](falta.md)\n[dos](guia.md#solo-ejemplo)\n",
                encoding="utf-8",
            )
            (root / "guia.md").write_text(
                "## Qué necesita `--build`\n```md\n## Solo ejemplo\n```\n", encoding="utf-8"
            )
            errors = list(broken_links(root, ["uso.md"]))
            self.assertEqual(len(errors), 2, errors)
            self.assertIn("ruta rota falta.md", errors[0])
            self.assertIn("ancla rota guia.md#solo-ejemplo", errors[1])

    def test_reference_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / "guia.md").write_text("# Inicio\n", encoding="utf-8")
            for use, label in (("[leer][doc]", "doc"), ("[leer][]", "leer"), ("[leer]", "leer")):
                for destination, problem in (
                    ("guia.md#inicio", None),
                    ("falta.md", "ruta rota"),
                    ("guia.md#falta", "ancla rota"),
                ):
                    with self.subTest(use=use, destination=destination):
                        (root / "uso.md").write_text(
                            f"{use}\n\n[{label}]: {destination}\n", encoding="utf-8"
                        )
                        expected = [f"uso.md:1 {problem} {destination}"] if problem else []
                        self.assertEqual(list(broken_links(root, ["uso.md"])), expected)

    def test_reference_scope_and_code(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / "otra guía.md").write_text("# Inicio\n", encoding="utf-8")
            (root / "uso.md").write_text(
                "# Inicio\n"
                "   [LA   GUÍA]: <otra guía.md#inicio> \"Título\"\n"
                "[la guía]: duplicada.md\n"
                "[web]: https://example.invalid/a#b\n"
                "[volver]: #inicio\n"
                "[ejemplo]: falso.md\n\n"
                "[leer][la guía] [volver][] [externo][web] [ejemplo](#inicio)\n"
                "`[leer][ejemplo]`\n    [ejemplo][]\n"
                "~~~md\n[leer][ejemplo]\n[doc]: no.md\n~~~\n"
                "[leer][doc] [leer][roto] [nota][otro](falta.md)\n\n"
                "[doc]: #inicio\n[roto]:\n  <otra guía.md#falta> 'Título'\n", encoding="utf-8"
            )
            (root / "dos.md").write_text("[web][]\n\n[web]: local.md\n", encoding="utf-8")
            self.assertEqual(list(broken_links(root, ["uso.md", "dos.md"])), [
                "uso.md:15 ancla rota otra guía.md#falta",
                "uso.md:15 ruta rota falta.md",
                "dos.md:1 ruta rota local.md",
            ])


if __name__ == "__main__":
    unittest.main()
