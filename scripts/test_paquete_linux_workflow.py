import hashlib
import importlib.util
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock


spec = importlib.util.spec_from_file_location("paquete_anterior", Path(__file__).with_name("paquete-anterior.py"))
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


class PruebaPaqueteAnterior(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.destino = self.root / "anterior"
        self.env = mock.patch.dict(os.environ, {
            "GITHUB_REPOSITORY": "equipo/proyecto", "GITHUB_RUN_ID": "100", "GITHUB_RUN_NUMBER": "100",
            "GITHUB_WORKFLOW": "Paquete de Linux (prueba)", "GITHUB_REF_NAME": "rama",
        })
        self.env.start()
        self.addCleanup(self.env.stop)
        self.jobs = [{"name": nombre, "conclusion": "success"} for nombre in selector.MATRIZ | {"Compilar", selector.VALIDACION}]
        self.jobs.append({"name": "Servicio real en Ubuntu", "conclusion": "failure",
                          "steps": [{"name": nombre, "conclusion": "success"} for nombre in selector.PASOS]})

    def test_seleccion_y_recuperacion(self):
        llamadas = []
        def gh(*args):
            llamadas.append(args)
            if args[:2] == ("run", "list"):
                self.assertIn("rama", args)
                self.assertIn("Paquete de Linux (prueba)", args)
                self.assertIn("databaseId,number", args)
                return json.dumps([{"databaseId": 101, "number": 101}, {"databaseId": 100, "number": 100},
                                   {"databaseId": 99, "number": 99}, {"databaseId": 98, "number": 98}])
            if args[0] == "api" and "/jobs?" in args[-1]:
                return json.dumps([{"jobs": self.jobs}])
            if args[0] == "api":
                return json.dumps([{"artifacts": [{"name": "omabot-linux-x86_64", "expired": "/99/" in args[-1]}]}])
            self.assertEqual(args[:3], ("run", "download", "98"))
            directorio = Path(args[-1])
            archivo = directorio / "omabot-1-linux-x86_64.tar.gz"
            archivo.write_bytes(b"paquete ficticio")
            changelog = directorio / "CHANGELOG.md"
            changelog.write_text("cambios ficticios")
            (directorio / "SHA256SUMS").write_text("".join(
                f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n" for f in (archivo, changelog)
            ))
            return ""

        with mock.patch.object(selector, "gh", side_effect=gh):
            selector.descargar(self.destino)
        self.assertTrue((self.destino / "omabot-1-linux-x86_64.tar.gz").is_file())
        self.assertFalse(any("/101/" in args[-1] for args in llamadas))
        self.assertFalse(any(args[:3] == ("run", "download", "99") for args in llamadas))
        self.assertTrue(selector.base_validada([{"jobs": self.jobs}]))
        sin_validacion = [job for job in self.jobs if job["name"] != selector.VALIDACION]
        self.assertTrue(selector.base_validada([{"jobs": sin_validacion}], False))
        self.assertFalse(selector.base_validada([{"jobs": sin_validacion}]))

    def test_base_exige_cada_trabajo_y_paso_limpio(self):
        for nombre in sorted(selector.MATRIZ | {"Compilar", selector.VALIDACION}):
            for conclusion in ("failure", "skipped"):
                with self.subTest(nombre=nombre, conclusion=conclusion):
                    trabajos = [{**job, "conclusion": conclusion} if job["name"] == nombre else job
                                for job in self.jobs]
                    self.assertFalse(selector.base_validada([{"jobs": trabajos}]))
        for nombre in sorted(selector.PASOS):
            for conclusion in ("failure", "skipped", None):
                with self.subTest(paso=nombre, conclusion=conclusion):
                    pasos = [{"name": paso, "conclusion": conclusion if paso == nombre else "success"}
                             for paso in selector.PASOS if paso != nombre or conclusion is not None]
                    trabajos = [dict(job, steps=pasos) if job["name"] == "Servicio real en Ubuntu" else job
                                for job in self.jobs]
                    self.assertFalse(selector.base_validada([{"jobs": trabajos}]))

    def test_primera_ejecucion_y_descarga_fallida(self):
        with mock.patch.object(selector, "gh", return_value="[]"), self.assertRaisesRegex(ValueError, "No se encontró"):
            selector.descargar(self.destino)
        def gh(*args):
            if args[:2] == ("run", "list"):
                return '[{"databaseId": 98, "number": 98}]'
            if args[0] == "api" and "/jobs?" in args[-1]:
                return json.dumps([{"jobs": self.jobs}])
            if args[0] == "api":
                return '[{"artifacts": [{"name": "omabot-linux-x86_64", "expired": false}]}]'
            (Path(args[-1]) / "parcial").write_text("incompleto")
            raise subprocess.CalledProcessError(1, args)
        with mock.patch.object(selector, "gh", side_effect=gh), self.assertRaises(subprocess.CalledProcessError):
            selector.descargar(self.destino)
        self.assertEqual(list(self.destino.iterdir()), [])

    def test_actualizacion_exige_marcador_validado(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/paquete-linux.yml").read_text()
        guarda = next(line.strip() for line in workflow.splitlines() if line.strip().startswith('[ -f anterior.validado ]'))
        resultado = subprocess.run(["bash", "-c", guarda], cwd=self.root, capture_output=True, text=True)
        self.assertNotEqual(resultado.returncode, 0)
        self.assertIn("No se encontró el último paquete correcto", resultado.stdout)
        (self.root / "anterior.validado").touch()
        self.assertEqual(subprocess.run(["bash", "-c", guarda], cwd=self.root).returncode, 0)


if __name__ == "__main__":
    unittest.main()
