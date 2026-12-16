"""Salidas ficticias de binutils para el informe de tamaño: no compila nada."""
from contextlib import redirect_stderr, redirect_stdout
from importlib.util import module_from_spec, spec_from_file_location
from io import StringIO
from pathlib import Path
from subprocess import CompletedProcess
import tempfile
import unittest
from unittest.mock import patch

spec = spec_from_file_location("tamano", Path(__file__).with_name("tamano-binarios.py"))
tamano = module_from_spec(spec)
spec.loader.exec_module(tamano)

SIZE = """omabotd  :
section              size       addr
.rodata           3000000      12288
.text             6000000    4096000
.bss              9000000   12000000
.comment              100          0
.symtab           8000000          0
Total            26000100
"""
NM = """0000000000001000 0000000000000100 t <omabotd::hub::Hub>::handle
0000000000001000 0000000000000100 t alias_de_la_misma_direccion
0000000000002000 0000000000000040 T sqlite3_step
0000000000003000 0000000000000020 r una_constante
                 U free
"""
NO_SYMBOLS = "nm: target/release/omabotd: no symbols\n"


class Tamano(unittest.TestCase):
    def test_los_presupuestos_salen_del_documento(self):
        text = tamano.BUDGETS.read_text(encoding="utf-8")
        for _, row in tamano.BINARIES:
            tamano.budget(text, row)  # la tabla real se puede leer
        table = "| Métrica | Presupuesto |\n| A | < 1,5 MB | x |\n| B | Sin presupuesto | x |\n| C | poco |"
        self.assertEqual(tamano.budget(table, "A"), 1_500_000)
        self.assertIsNone(tamano.budget(table, "B"))
        for row in ("C", "D"):
            with self.assertRaises(ValueError):
                tamano.budget(table, row)

    def test_solo_cuenta_las_secciones_que_se_distribuyen(self):
        self.assertEqual(tamano.sections(SIZE), [(".text", 6_000_000), (".rodata", 3_000_000)])

    def test_funciones_sin_alias_ni_datos(self):
        self.assertEqual(
            tamano.functions(NM),
            [("<omabotd::hub::Hub>::handle", 256), ("sqlite3_step", 64)],
        )

    def test_crate_de_cada_funcion(self):
        for name, expected in (
            ("tokio::runtime::park", "tokio"),
            ("<omabotd::hub::Hub>::handle::{closure#0}", "omabotd"),
            ("<serde_json::Value as core::fmt::Debug>::fmt", "serde_json"),
            ("<&mut reqwest::Client as core::fmt::Debug>::fmt", "reqwest"),
            ("<dyn omabot_forge::Forge>::x", "omabot_forge"),
            ("core::ptr::drop_in_place::<omabotd::hub::Hub>", "core"),
            ("core[1a2b3c]::fmt::write", "core"),
            ("<[u8] as core::fmt::Debug>::fmt", "(otros)"),
            ("sqlite3VdbeExec", tamano.NATIVE),
        ):
            self.assertEqual(tamano.crate(name), expected, name)

    def report(self, size, nm=NM, nm_err="", sections=SIZE, status=0):
        def run(program, *args):
            out, err = {"size": (sections, ""), "nm": (nm, nm_err)}[program]
            return CompletedProcess([program, *args], 0, out, err)

        with (
            patch.object(tamano, "run", run),
            patch.object(tamano, "stripped_size", lambda *_: size),
            redirect_stdout(StringIO()) as out,
            redirect_stderr(StringIO()) as err,
        ):
            self.assertEqual(tamano.main([]), status)
        return out.getvalue() + err.getvalue()

    def test_una_salida_irreconocible_es_un_error(self):
        empty_text = SIZE.replace("6000000", "0")
        for sections in ("", "otro formato\n", empty_text):
            out = self.report(1000, sections=sections, status=1)
            self.assertIn("la salida de `size` no se entiende", out)
        # Un vacío solo vale si `nm` confirma que no hay símbolos (siguiente prueba).
        for nm, nm_err in (
            ("otro formato\n", ""),
            ("", ""),
            (" \n", ""),
            ("", "nm: aviso: otra cosa\n"),
            ("otro formato\n", NO_SYMBOLS),
        ):
            out = self.report(1000, nm=nm, nm_err=nm_err, status=1)
            self.assertIn("la salida de `nm` no se entiende", out)

    def test_pasarse_avisa_sin_fallar(self):
        text = tamano.BUDGETS.read_text(encoding="utf-8")
        limit = tamano.budget(text, "Binario del daemon")
        self.assertIn("AVISO: se pasa 1,00 MB", self.report(limit + 1_000_000))
        self.assertNotIn("AVISO", self.report(limit - 1))

    def test_sin_simbolos_explica_como_tener_el_desglose(self):
        out = self.report(1000, nm="", nm_err=NO_SYMBOLS)
        self.assertIn("Sin símbolos", out)
        self.assertIn(".text", out)

    def test_sin_binarios_falla(self):
        with tempfile.TemporaryDirectory() as empty:
            with redirect_stdout(StringIO()), redirect_stderr(StringIO()) as err:
                self.assertEqual(tamano.main(["--dir", empty]), 1)
        self.assertIn("error:", err.getvalue())


if __name__ == "__main__":
    unittest.main()
