import tempfile
import types
import unittest
from io import StringIO
from pathlib import Path
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("resumen-fallos-rust.py")
resumen_fallos = types.ModuleType("resumen_fallos_rust")
exec(compile(SCRIPT.read_text(encoding="utf-8"), str(SCRIPT), "exec"), resumen_fallos.__dict__)

# Registro ficticio con el formato de `cargo test` reciente y con una prueba de formato antiguo.
REGISTRO_NUEVO = """\
running 3 tests
test ejemplo::correcta ... ok
test ejemplo::falla_igual ... FAILED
test otro::falla_antigua ... FAILED

failures:

---- ejemplo::falla_igual stdout ----
thread 'ejemplo::falla_igual' panicked at src/lib.rs:3:5:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- otro::falla_antigua stdout ----
thread 'otro::falla_antigua' panicked at 'mensaje ficticio', src/otro.rs:9:9
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

failures:
    ejemplo::falla_igual
    otro::falla_antigua

test result: FAILED. 1 passed; 2 failed; 0 ignored
error: test failed, to rerun pass `-p ejemplo --lib`
"""

# Formato real de Rust 1.100: identificador de hilo y ubicación del pánico en la misma línea.
REGISTRO_REAL = """\
     Running tests/cancel.rs (target/debug/deps/cancel-5f3a)

running 1 test
test shutdown_cancels_running_turns ... FAILED

failures:

---- shutdown_cancels_running_turns stdout ----
thread 'shutdown_cancels_running_turns' (2987560) panicked at crates/omabotd/tests/cancel.rs:194:14:
timeout leyendo del daemon: Elapsed(())
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

failures:
    shutdown_cancels_running_turns

test result: FAILED. 0 passed; 1 failed; 0 ignored
"""

# Dos binarios con una prueba del mismo nombre: no deben fusionarse.
REGISTRO_DOS_BINARIOS = """\
     Running unittests src/lib.rs (target/debug/deps/omabot_store-1a2b)
test casos::repite ... FAILED

failures:

---- casos::repite stdout ----
thread 'casos::repite' (111) panicked at src/lib.rs:10:5:
primer binario

failures:
    casos::repite

     Running tests/integra.rs (target/debug/deps/integra-3c4d)
test casos::repite ... FAILED

failures:

---- casos::repite stdout ----
thread 'casos::repite' (222) panicked at tests/integra.rs:20:9:
segundo binario

failures:
    casos::repite
"""

# La prueba relanza cargo: su pánico es «running 1 test» y el error real está en el hijo.
REGISTRO_HIJO = """\
     Running tests/relanza.rs (target/debug/deps/relanza-9e8d)

running 1 test
test relanza::padre ... FAILED

failures:

---- relanza::padre stdout ----
thread 'relanza::padre' (3001) panicked at tests/relanza.rs:5:5:
running 1 test
test hijo::falla ... FAILED

failures:

---- hijo::falla stdout ----
thread 'hijo::falla' (3002) panicked at src/hijo.rs:7:9:
expected 3, got 4

failures:
    hijo::falla

test result: FAILED. 0 passed; 1 failed; 0 ignored

failures:
    relanza::padre

test result: FAILED. 0 passed; 1 failed; 0 ignored
"""

# Igual, pero el hijo no deja ningún pánico que mostrar.
REGISTRO_HIJO_SIN_ERROR = """\
     Running tests/relanza.rs (target/debug/deps/relanza-9e8d)

running 1 test
test relanza::padre ... FAILED

failures:

---- relanza::padre stdout ----
thread 'relanza::padre' (3001) panicked at tests/relanza.rs:5:5:
running 1 test

failures:
    relanza::padre

test result: FAILED. 0 passed; 1 failed; 0 ignored
"""

REGISTRO_COMPILACION = """\
   Compiling ejemplo v0.1.0
error[E0425]: cannot find value `x` in this scope
error: could not compile `ejemplo` (lib test) due to 1 previous error
"""


class ResumenFallosRustTests(unittest.TestCase):
    def test_extrae_nombres_y_primer_mensaje_de_cada_prueba(self):
        lineas = resumen_fallos.resumen(REGISTRO_NUEVO)

        self.assertEqual(lineas[0], "Pruebas Rust fallidas (2):")
        self.assertEqual(
            lineas[1],
            "- ejemplo::falla_igual: assertion `left == right` failed [src/lib.rs:3:5]",
        )
        self.assertEqual(lineas[2], "- otro::falla_antigua: mensaje ficticio [src/otro.rs:9:9]")
        self.assertEqual(len(lineas), 3)

    def test_formato_real_con_identificador_de_hilo_y_ubicacion(self):
        lineas = resumen_fallos.resumen(REGISTRO_REAL)

        self.assertEqual(
            lineas,
            [
                "Pruebas Rust fallidas (1):",
                "- shutdown_cancels_running_turns (tests/cancel.rs, cancel): "
                "timeout leyendo del daemon: Elapsed(()) "
                "[crates/omabotd/tests/cancel.rs:194:14]",
            ],
        )

    def test_mismo_nombre_en_dos_binarios_no_se_fusiona(self):
        lineas = resumen_fallos.resumen(REGISTRO_DOS_BINARIOS)

        self.assertEqual(lineas[0], "Pruebas Rust fallidas (2):")
        self.assertEqual(
            lineas[1],
            "- casos::repite (unittests src/lib.rs, omabot_store): "
            "primer binario [src/lib.rs:10:5]",
        )
        self.assertEqual(
            lineas[2],
            "- casos::repite (tests/integra.rs, integra): "
            "segundo binario [tests/integra.rs:20:9]",
        )

    def test_prueba_que_relanza_muestra_el_error_del_hijo(self):
        lineas = resumen_fallos.resumen(REGISTRO_HIJO)

        self.assertEqual(lineas[0], "Pruebas Rust fallidas (2):")
        self.assertEqual(
            lineas[1],
            "- relanza::padre (tests/relanza.rs, relanza): "
            "expected 3, got 4 [src/hijo.rs:7:9]",
        )

    def test_prueba_que_relanza_sin_error_del_hijo_lo_dice(self):
        lineas = resumen_fallos.resumen(REGISTRO_HIJO_SIN_ERROR)

        self.assertEqual(
            lineas[1],
            "- relanza::padre (tests/relanza.rs, relanza): "
            "falló el proceso hijo [tests/relanza.rs:5:5]",
        )

    def test_prueba_fallida_sin_detalle_se_lista_igualmente(self):
        registro = "test sin::detalle ... FAILED\n"

        lineas = resumen_fallos.resumen(registro)

        self.assertEqual(
            lineas,
            ["Pruebas Rust fallidas (1):",
             "- sin::detalle: (sin detalle en el registro)"],
        )

    def test_sin_pruebas_fallidas_muestra_los_errores_de_compilacion(self):
        lineas = resumen_fallos.resumen(REGISTRO_COMPILACION)

        self.assertEqual(lineas[0], "No se encontraron pruebas Rust fallidas en el registro.")
        self.assertIn(
            "error: could not compile `ejemplo` (lib test) due to 1 previous error",
            lineas,
        )

    def test_el_resumen_se_acota_en_lineas_y_en_longitud(self):
        bloques = []
        for n in range(30):
            bloques.append(
                f"test m::p{n} ... FAILED\n"
                f"---- m::p{n} stdout ----\n"
                f"thread 'm::p{n}' panicked at src/m.rs:1:1:\n"
                f"{'x' * 500}\n"
            )
        registro = "".join(bloques)

        lineas = resumen_fallos.resumen(registro)

        self.assertLessEqual(len(lineas), resumen_fallos.MAX_LINEAS)
        self.assertEqual(lineas[0], "Pruebas Rust fallidas (30):")
        self.assertIn("… y 10 más.", lineas)
        mensaje = lineas[1].split(": ", 1)[1].split(" [", 1)[0]
        self.assertLessEqual(len(mensaje), resumen_fallos.MAX_MENSAJE)

        acotado = resumen_fallos.resumen(registro, max_pruebas=50, max_lineas=5)

        self.assertEqual(len(acotado), 5)
        self.assertEqual(acotado[-1], "… resumen acotado a 5 líneas.")

    def test_limpia_codigos_de_color(self):
        registro = (
            "\x1b[31mtest c::rojo ... FAILED\x1b[0m\n"
            "---- c::rojo stdout ----\n"
            "thread 'c::rojo' panicked at src/c.rs:1:1:\n"
            "valor esperado\n"
        )

        lineas = resumen_fallos.resumen(registro)

        self.assertEqual(lineas[1], "- c::rojo: valor esperado [src/c.rs:1:1]")

    def test_main_lee_el_registro_y_escribe_el_resumen(self):
        with tempfile.TemporaryDirectory() as directorio:
            registro = Path(directorio) / "pruebas-rust.log"
            registro.write_text(REGISTRO_NUEVO, encoding="utf-8")
            salida = StringIO()

            with patch("sys.stdout", salida):
                codigo = resumen_fallos.main(["resumen-fallos-rust.py", str(registro)])

        self.assertEqual(codigo, 0)
        self.assertTrue(salida.getvalue().startswith("Pruebas Rust fallidas (2):\n"))

    def test_main_sin_registro_no_falla(self):
        with tempfile.TemporaryDirectory() as directorio:
            salida = StringIO()

            with patch("sys.stdout", salida):
                codigo = resumen_fallos.main(
                    ["resumen-fallos-rust.py", str(Path(directorio) / "no-existe.log")]
                )

        self.assertEqual(codigo, 0)
        self.assertIn("No se pudo leer", salida.getvalue())


if __name__ == "__main__":
    unittest.main()
