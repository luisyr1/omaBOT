"""Respuestas de registro ficticias y fechas fijas para el control de edad."""
from contextlib import redirect_stderr, redirect_stdout
from datetime import datetime, timezone
from importlib.util import module_from_spec, spec_from_file_location
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch
from urllib.error import HTTPError, URLError

spec = spec_from_file_location("edad", Path(__file__).with_name("edad-dependencias.py"))
edad = module_from_spec(spec)
spec.loader.exec_module(edad)

CARGO = ("crates.io", "ejemplo", "2.0.0", "publico")
NPM = ("npm", "@ficticio/ejemplo", "2.0.0", "publico")
NOW = datetime(2026, 12, 5, tzinfo=timezone.utc)
OLD = "2026-11-28T00:00:00Z"
NEW = "2026-12-03T00:00:00Z"


def crate(date):
    return {"version": {"crate": "ejemplo", "num": "2.0.0", "created_at": date}}


class EdadDependencias(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)

    def review(self, added, fetch, days=7, strict=False):
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()) as err:
            status = edad.review(added, days, strict, self.directory, fetch, NOW)
        return status, err.getvalue()

    def test_solo_versiones_externas_nuevas_de_cargo(self):
        local = '[[package]]\nname = "local"\nversion = "1"\n'
        dep = '[[package]]\nname = "ejemplo"\nversion = "{}"\nsource = "{}"\n'
        source = "registry+https://github.com/rust-lang/crates.io-index"
        before = local + dep.format("1.0.0", source)
        after = before + dep.format("2.0.0", source)
        self.assertEqual(edad.cargo_versions(after) - edad.cargo_versions(before), {CARGO})

    def test_npm_alias_anidado_y_duplicado(self):
        dep = {"name": "@ficticio/ejemplo", "version": "2.0.0",
               "resolved": edad.NPM + "@ficticio/ejemplo/-/ejemplo-2.0.0.tgz"}
        lock = {"lockfileVersion": 3, "packages": {
            "": {}, "node_modules/alias": dep,
            "node_modules/otro/node_modules/alias": dep, "node_modules/local": {"link": True},
        }}
        self.assertEqual(edad.npm_versions(json.dumps(lock)), {NPM})
        del lock["packages"]["node_modules/alias"]
        self.assertEqual(edad.npm_versions(json.dumps(lock)), {NPM})

    def test_excepcion_solo_vale_para_la_version_exacta_y_hasta_su_fecha(self):
        fetch = Mock(return_value=crate(NEW))
        after = datetime(2026, 12, 6, tzinfo=timezone.utc)
        with patch.dict(edad.EXCEPTIONS, {CARGO[:3]: after}, clear=True):
            self.assertEqual(self.review({CARGO}, fetch, strict=True), (0, ""))
        for name, exceptions in (
            ("otra versión", {("crates.io", "ejemplo", "2.0.1"): after}),
            ("otro registro", {("npm", "ejemplo", "2.0.0"): after}),
            ("caducada", {CARGO[:3]: NOW}),
        ):
            with self.subTest(name), patch.dict(edad.EXCEPTIONS, exceptions, clear=True):
                self.assertEqual(self.review({CARGO}, fetch)[0], 1)
        other_source = (*CARGO[:3], "otro:git")
        with patch.dict(edad.EXCEPTIONS, {CARGO[:3]: after}, clear=True):
            self.assertEqual(self.review({other_source}, fetch)[0], 1)

    def test_cargo_joven_falla_con_explicacion_incluso_en_local(self):
        fetch = Mock(return_value=crate(NEW))
        status, message = self.review({CARGO}, fetch, days=3)
        self.assertEqual(status, 1)
        self.assertIn("ejemplo@2.0.0", message)
        self.assertIn("2.00 días", message)
        self.assertIn("3 días completos", message)
        fetch.assert_called_once_with("https://crates.io/api/v1/crates/ejemplo/2.0.0")

    def test_npm_usa_fecha_de_la_version_no_del_paquete(self):
        fetch = Mock(return_value={"time": {"created": OLD, "2.0.0": NEW}})
        self.assertEqual(self.review({NPM}, fetch, strict=True)[0], 1)
        fetch.assert_called_once_with(edad.NPM + "%40ficticio%2Fejemplo")

    def test_umbral_exacto_y_reutilizacion_de_cache_sin_red(self):
        fetch = Mock(return_value=crate(OLD))
        self.assertEqual(self.review({CARGO}, fetch), (0, ""))
        offline = Mock(side_effect=edad.Unavailable("sin red"))
        self.assertEqual(self.review({CARGO}, offline, strict=True), (0, ""))
        self.assertEqual(self.review({CARGO}, offline, days=8)[0], 1)
        offline.assert_not_called()

    def test_sin_red_cambia_la_politica_segun_el_entorno(self):
        fetch = Mock(side_effect=edad.Unavailable("sin red"))
        local, warning = self.review({CARGO}, fetch)
        ci, error = self.review({CARGO}, fetch, strict=True)
        self.assertEqual((local, ci), (0, 1))
        self.assertIn("Aviso", warning)
        self.assertIn("Error", error)

    def test_version_ausente_y_origen_no_publico_fallan_en_local(self):
        fetch = Mock(return_value={"time": {"1.0.0": OLD}})
        self.assertEqual(self.review({NPM}, fetch)[0], 1)
        self.assertEqual(self.review({(*NPM[:3], "otro:git")}, fetch)[0], 1)
        self.assertEqual(fetch.call_count, 1)

    def test_distingue_caida_de_registro_de_version_no_encontrada(self):
        for exc in (URLError("sin red"), HTTPError("https://example.invalid", 503, "", {}, None)):
            with patch.object(edad, "urlopen", side_effect=exc), self.assertRaises(edad.Unavailable):
                edad.registry_json("https://example.invalid")
        not_found = HTTPError("https://example.invalid", 404, "", {}, None)
        with patch.object(edad, "urlopen", side_effect=not_found), self.assertRaises(ValueError):
            edad.registry_json("https://example.invalid")


if __name__ == "__main__":
    unittest.main()
