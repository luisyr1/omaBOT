import importlib.util
import io
import json
from contextlib import closing
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import signal
import tempfile
import unittest
from unittest import mock


SCRIPT = Path(__file__).with_name("base-datos.py")
spec = importlib.util.spec_from_file_location("base_datos", SCRIPT)
base = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = base
spec.loader.exec_module(base)


class PruebasBaseDatos(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="oma base ")
        self.root = Path(self.tmp.name)
        self.data = self.root / "datos con espacios"
        self.data.mkdir()
        self.conn = sqlite3.connect(self.data / "omabot.sqlite")
        self.conn.execute("PRAGMA journal_mode=WAL")
        self.conn.execute("PRAGMA wal_autocheckpoint=0")
        self.conn.execute("CREATE TABLE ficticia (valor TEXT)")
        self.conn.execute("INSERT INTO ficticia VALUES ('dato ficticio')")
        self.conn.commit()
        self.assertTrue((self.data / "omabot.sqlite-wal").exists())
        self.assertTrue((self.data / "omabot.sqlite-shm").exists())

    def tearDown(self):
        self.conn.close()
        self.tmp.cleanup()

    def copy(self, name="copia segura"):
        return base.guardar(self.data, self.root / name)

    def test_guardar_wal_y_recuperar_sin_mezclar_auxiliares(self):
        copia = self.copy()
        manifest = json.loads((copia / base.MANIFEST).read_text())
        self.assertEqual(set(manifest["ficheros"]), {"omabot.sqlite"})
        self.assertEqual(manifest["version_base"], 0)
        self.assertEqual((copia.stat().st_mode & 0o777), 0o700)
        self.assertEqual((copia / "omabot.sqlite").stat().st_mode & 0o777, 0o600)
        with closing(sqlite3.connect(copia / "omabot.sqlite")) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM ficticia").fetchone()[0], "dato ficticio")
        self.assertFalse((copia / "omabot.sqlite-wal").exists())
        self.conn.close()
        anterior = base.recuperar(self.data, copia, confirmacion="sí", process_check=lambda _: None)
        self.assertEqual(base.validar_copia(anterior, self.data, False)[1], 0)
        self.assertFalse((self.data / "omabot.sqlite-wal").exists())
        with closing(sqlite3.connect(self.data / "omabot.sqlite")) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM ficticia").fetchone()[0], "dato ficticio")
        self.conn = sqlite3.connect(self.data / "omabot.sqlite")

    def test_recuperar_conserva_el_wal_actual_en_el_respaldo(self):
        self.conn.close()
        db = self.data / "omabot.sqlite"
        programa = ("import os,sqlite3; c=sqlite3.connect(%r); c.execute('PRAGMA journal_mode=WAL'); "
                    "c.execute('INSERT INTO ficticia VALUES (\"solo en WAL\")'); c.commit(); os._exit(0)" % str(db))
        subprocess.run([sys.executable, "-c", programa], check=True)
        self.assertGreater(Path(f"{db}-wal").stat().st_size, 32)

        nueva = self.root / "nueva-datos"
        nueva.mkdir()
        with closing(sqlite3.connect(nueva / "omabot.sqlite")) as conn:
            conn.execute("CREATE TABLE ficticia (valor TEXT)")
            conn.execute("INSERT INTO ficticia VALUES ('restaurada')")
            conn.commit()
        copia_nueva = base.guardar(nueva, self.root / "copia nueva")
        respaldo = base.recuperar(self.data, copia_nueva, confirmacion="sí", process_check=lambda _: None)

        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM ficticia").fetchall(), [("restaurada",)])
        fuentes, _, _ = base.validar_copia(respaldo, self.data, False)
        with tempfile.TemporaryDirectory(prefix="inspeccion-respaldo-") as temp:
            snapshot = Path(temp) / "respaldo.sqlite"
            base.crear_snapshot(fuentes, snapshot, Path(temp))
            with closing(sqlite3.connect(snapshot)) as conn:
                values = {row[0] for row in conn.execute("SELECT valor FROM ficticia")}
                self.assertEqual(values, {"dato ficticio", "solo en WAL"})
        self.conn = sqlite3.connect(db)

    def test_fallos_en_cada_paso_de_guardar_no_publican_copia(self):
        pasos = ["guardar:provisional", "guardar:copiar:omabot.sqlite", "guardar:copiar:omabot.sqlite-wal",
                 "guardar:copiar:omabot.sqlite-shm", "guardar:verificado", "guardar:manifiesto", "guardar:publicar"]
        for paso in pasos:
            with self.subTest(paso=paso):
                destino = self.root / ("fallo " + paso.rsplit(":", 1)[-1])
                def fallar(actual):
                    if actual == paso:
                        raise OSError("fallo simulado")
                with self.assertRaises(OSError):
                    base.guardar(self.data, destino, hook=fallar)
                self.assertFalse(destino.exists())
                self.assertFalse(list(self.root.glob(".*.provisional-*")))

    def test_fallos_al_apartar_restauran_o_identifican_la_base_original(self):
        copia = self.copy()
        pasos = ["recuperar:confirmada", "recuperar:preparar:copiar:omabot.sqlite",
                 "recuperar:nueva-verificada", "respaldo-actual:omabot.sqlite",
                 "respaldo-actual:copiar:omabot.sqlite", "recuperar:respaldo-preparado",
                 "recuperar:respaldo-publicado", "recuperar:actual-consolidada",
                 "recuperar:antes-reemplazo", "recuperar:reemplazo-hecho"]
        for indice, paso in enumerate(pasos):
            with self.subTest(paso=paso):
                # Cada intento parte de una DB presente con WAL y SHM.
                self.conn.execute("INSERT INTO ficticia VALUES (?)", (f"previo {indice}",))
                self.conn.commit()
                self.conn.close()
                def fallar(actual):
                    if actual == paso:
                        raise OSError("fallo simulado")
                with self.assertRaises((base.ErrorCopia, OSError)):
                    base.recuperar(self.data, copia, confirmacion="sí", hook=fallar, process_check=lambda _: None)
                self.assertEqual(base.sqlite_info(self.data / "omabot.sqlite")[1], "ok")
                self.conn = sqlite3.connect(self.data / "omabot.sqlite")

    def test_no_sobrescribe_destino_ni_sigue_enlaces(self):
        destino = self.root / "ocupado"
        destino.mkdir()
        with self.assertRaises(base.ErrorCopia):
            base.guardar(self.data, destino)
        enlace = self.root / "enlace"
        enlace.symlink_to(destino, target_is_directory=True)
        with self.assertRaises(base.ErrorCopia):
            base.guardar(self.data, enlace)
        with self.assertRaisesRegex(base.ErrorCopia, "fuera de la carpeta de datos"):
            base.guardar(self.data, self.data / "copia")

    def test_rechaza_manifiesto_alterado_y_copia_incompleta(self):
        copia = self.copy()
        manifest_path = copia / base.MANIFEST
        original = json.loads(manifest_path.read_text())
        alterado = json.loads(manifest_path.read_text())
        alterado["ficheros"]["omabot.sqlite"]["sha256"] = "0" * 64
        manifest_path.write_text(json.dumps(alterado))
        with self.assertRaises(base.ErrorCopia):
            base.validar_copia(copia, self.data, False)
        manifest_path.write_text(json.dumps(original))
        (copia / "omabot.sqlite").unlink()
        with self.assertRaises(base.ErrorCopia):
            base.validar_copia(copia, self.data, False)

    def test_sin_confirmacion_no_cambia_la_base(self):
        copia = self.copy()
        original = base.digest(self.data / "omabot.sqlite")
        with self.assertRaises(base.ErrorCopia):
            base.recuperar(self.data, copia, confirmacion="no")
        self.assertEqual(base.digest(self.data / "omabot.sqlite"), original)
        self.assertFalse((self.data / "backups").exists())

    def test_sin_terminal_no_cambia_la_base(self):
        copia = self.copy()
        original = {p.name: base.digest(p) for p in base.fuentes_actuales(self.data)}
        with mock.patch.object(base.sys, "stdin", io.StringIO("")), mock.patch.object(base.sys, "stdout", io.StringIO()):
            with self.assertRaisesRegex(base.ErrorCopia, "terminal"):
                base.recuperar(self.data, copia)
        self.assertEqual({p.name: base.digest(p) for p in base.fuentes_actuales(self.data)}, original)
        self.assertFalse((self.data / "backups").exists())

    def test_sin_espacio_se_detiene_antes_de_copiar(self):
        with mock.patch.object(base.shutil, "disk_usage", return_value=type("Uso", (), {"free": 0})()):
            with self.assertRaisesRegex(base.ErrorCopia, "espacio libre"):
                base.guardar(self.data, self.root / "sin espacio")
        self.assertFalse((self.root / "sin espacio").exists())
        copia = self.copy()
        with mock.patch.object(base.shutil, "disk_usage", return_value=type("Uso", (), {"free": 0})()):
            with self.assertRaisesRegex(base.ErrorCopia, "espacio libre"):
                base.recuperar(self.data, copia, confirmacion="sí")

    def test_copia_cambiada_despues_de_confirmar_no_toca_datos(self):
        copia = self.copy()
        inicial = {p.name: base.digest(p) for p in base.fuentes_actuales(self.data)}
        def cambiar(_):
            with (copia / "omabot.sqlite").open("ab") as f:
                f.write(b"cambio")
        with self.assertRaisesRegex(base.ErrorCopia, "cambió después de mostrar"):
            base.recuperar(self.data, copia, confirmacion="sí", hook=cambiar)
        self.assertEqual({p.name: base.digest(p) for p in base.fuentes_actuales(self.data)}, inicial)

    def test_copia_distinta_con_misma_version_se_rechaza(self):
        copia = self.copy()
        otra_data = self.root / "otra base"
        otra_data.mkdir()
        with closing(sqlite3.connect(otra_data / "omabot.sqlite")) as conn:
            conn.execute("CREATE TABLE ficticia (valor TEXT)")
            conn.execute("INSERT INTO ficticia VALUES ('otra')")
            conn.commit()
        otra = base.guardar(otra_data, self.root / "otra copia")
        original = {p.name: base.digest(p) for p in base.fuentes_actuales(self.data)}

        def sustituir(paso):
            if paso == "recuperar:confirmada":
                copia.rename(self.root / "copia mostrada")
                otra.rename(copia)

        with self.assertRaisesRegex(base.ErrorCopia, "cambió después de mostrar"):
            base.recuperar(self.data, copia, confirmacion="sí", hook=sustituir, process_check=lambda _: None)
        self.assertEqual({p.name: base.digest(p) for p in base.fuentes_actuales(self.data)}, original)

    def test_conjunto_actual_que_aparece_durante_confirmacion_se_rechaza(self):
        copia = self.copy()
        self.conn.close()
        db = self.data / "omabot.sqlite"
        db.unlink()
        for suffix in ("-wal", "-shm"):
            Path(f"{db}{suffix}").unlink(missing_ok=True)

        def crear_actual(paso):
            if paso == "recuperar:confirmada":
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("CREATE TABLE nueva (valor)")
                    conn.execute("INSERT INTO nueva VALUES ('apareció')")
                    conn.commit()

        with self.assertRaisesRegex(base.ErrorCopia, "cambió después de mostrar"):
            base.recuperar(self.data, copia, confirmacion="sí", hook=crear_actual, process_check=lambda _: None)
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM nueva").fetchone()[0], "apareció")
        self.conn = sqlite3.connect(db)

    def test_base_que_aparece_durante_preparacion_no_se_reemplaza(self):
        copia = self.copy()
        self.conn.close()
        db = self.data / "omabot.sqlite"
        db.unlink()
        for suffix in ("-wal", "-shm"):
            Path(f"{db}{suffix}").unlink(missing_ok=True)

        def crear_actual(paso):
            if paso == "recuperar:nueva-verificada":
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("CREATE TABLE nueva (valor)")
                    conn.execute("INSERT INTO nueva VALUES ('durante la preparación')")
                    conn.commit()

        with self.assertRaisesRegex(base.ErrorCopia, "cambió durante la preparación"):
            base.recuperar(self.data, copia, confirmacion="sí", hook=crear_actual, process_check=lambda _: None)
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM nueva").fetchone()[0], "durante la preparación")
        self.assertFalse((self.data / "backups").exists())
        self.conn = sqlite3.connect(db)

    def test_reemplazo_de_base_despues_del_respaldo_se_detecta(self):
        copia = self.copy()
        self.conn.close()
        db = self.data / "omabot.sqlite"
        reemplazo = self.root / "base alternativa.sqlite"
        with closing(sqlite3.connect(reemplazo)) as conn:
            conn.execute("CREATE TABLE ficticia (valor TEXT)")
            conn.execute("INSERT INTO ficticia VALUES ('alternativa')")
            conn.commit()

        def cambiar(paso):
            if paso == "recuperar:respaldo-publicado":
                os.replace(reemplazo, db)

        with self.assertRaisesRegex(base.ErrorCopia, "cambió durante el respaldo"):
            base.recuperar(self.data, copia, confirmacion="sí", hook=cambiar, process_check=lambda _: None)
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM ficticia").fetchone()[0], "alternativa")
        self.assertEqual(len(list((self.data / "backups").glob("pre-recuperacion-*"))), 1)
        self.conn = sqlite3.connect(db)

    def test_base_consolidada_sustituida_antes_del_reemplazo_se_detecta(self):
        copia = self.copy()
        self.conn.close()
        db = self.data / "omabot.sqlite"
        reemplazo = self.root / "base consolidada alternativa.sqlite"
        with closing(sqlite3.connect(reemplazo)) as conn:
            conn.execute("CREATE TABLE ficticia (valor TEXT)")
            conn.execute("INSERT INTO ficticia VALUES ('alternativa consolidada')")
            conn.commit()

        def cambiar(paso):
            if paso == "recuperar:antes-reemplazo":
                os.replace(reemplazo, db)

        with self.assertRaisesRegex(base.ErrorCopia, "base consolidada cambió antes"):
            base.recuperar(self.data, copia, confirmacion="sí", hook=cambiar, process_check=lambda _: None)
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT valor FROM ficticia").fetchone()[0], "alternativa consolidada")
        self.conn = sqlite3.connect(db)

    def test_sigkill_en_cada_fase_deja_una_base_completa(self):
        pasos = ["recuperar:confirmada", "recuperar:preparar:copiar:omabot.sqlite",
                 "recuperar:nueva-verificada", "respaldo-actual:omabot.sqlite",
                 "respaldo-actual:omabot.sqlite-wal", "respaldo-actual:omabot.sqlite-shm",
                 "recuperar:respaldo-preparado", "recuperar:respaldo-publicado",
                 "recuperar:wal-consolidado", "recuperar:wal-retirado", "recuperar:shm-retirado",
                 "recuperar:actual-consolidada", "recuperar:antes-reemplazo",
                 "recuperar:reemplazo-hecho"]
        for paso in pasos:
            with self.subTest(paso=paso), tempfile.TemporaryDirectory(prefix="kill base ") as temp:
                root = Path(temp)
                data = root / "datos"
                data.mkdir()
                db = data / "omabot.sqlite"
                script = ("import os,sqlite3; c=sqlite3.connect(%r); c.execute('PRAGMA journal_mode=WAL'); "
                          "c.execute('PRAGMA wal_autocheckpoint=0'); c.execute('CREATE TABLE t(v)'); "
                          "c.execute('INSERT INTO t VALUES (\"confirmado\")'); c.commit(); os._exit(0)" % str(db))
                subprocess.run([sys.executable, "-c", script], check=True)
                self.assertTrue(Path(f"{db}-wal").exists())
                copia = base.guardar(data, root / "copia")
                programa = (
                    "import importlib.util,os,signal,sys; from pathlib import Path; "
                    f"spec=importlib.util.spec_from_file_location('base_datos',{str(SCRIPT)!r}); "
                    "m=importlib.util.module_from_spec(spec); sys.modules[spec.name]=m; spec.loader.exec_module(m); "
                    "paso=sys.argv[3]; "
                    "hook=lambda actual: os.kill(os.getpid(),signal.SIGKILL) if actual==paso else None; "
                    "m.recuperar(Path(sys.argv[1]),Path(sys.argv[2]),confirmacion='sí',hook=hook,process_check=lambda _:None)"
                )
                child = subprocess.run([sys.executable, "-B", "-c", programa, str(data), str(copia), paso], timeout=10)
                self.assertEqual(child.returncode, -signal.SIGKILL)
                self.assertEqual(base.sqlite_info(db)[1], "ok")
                with closing(sqlite3.connect(db)) as conn:
                    self.assertEqual(conn.execute("SELECT v FROM t").fetchone()[0], "confirmado")

    def test_cerrojo_ocupado_y_fichero_abierto_en_proc(self):
        socket = self.root / "run" / "daemon.sock"
        socket.parent.mkdir()
        env = dict(os.environ, OMABOT_SOCKET=str(socket))
        lock = Path(f"{socket}.lock")
        lock.touch()
        import fcntl
        with lock.open("r+") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = subprocess.run([sys.executable, str(SCRIPT), "guardar", "--datos", str(self.data), "--destino", str(self.root / "uno")], env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("cerrojo ocupado", result.stderr)
        proc = self.root / "proc-simulado"
        (proc / "self" / "fd").mkdir(parents=True)
        custom_socket = self.root / "run" / "socket-configurado-por-la-persona.sock"

        def proceso(pid, comm=None, cmdline=None, executable=None, unreadable=()):
            directory = proc / str(pid)
            directory.mkdir()
            (directory / "fd").mkdir()
            (directory / "stat").write_text(f"{pid} (proceso) S 1 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n")
            if comm is not None:
                (directory / "comm").write_text(comm + "\n")
            if cmdline is not None:
                (directory / "cmdline").write_bytes(cmdline.encode() + b"\0")
            if executable is not None:
                exe = self.root / f"exe-{pid}"
                exe.touch()
                (directory / "exe").symlink_to(exe)
            return directory

        foreign = proceso(98765, "python", executable=True)
        (foreign / "fd" / "3").symlink_to(self.data / "omabot.sqlite")
        real_readlink = os.readlink
        def no_exe_for_foreign(path, *args, **kwargs):
            if str(path) == str(foreign / "exe"):
                raise PermissionError("simulado")
            return real_readlink(path, *args, **kwargs)
        with mock.patch.dict(os.environ, {"OMABOT_SOCKET": str(self.root / "run" / "otro.sock")}), mock.patch.object(base, "PROC_ROOT", proc), mock.patch.object(base.os, "readlink", side_effect=no_exe_for_foreign):
            # El nombre Python y un exe ilegible no ocultan un descriptor de datos.
            with self.assertRaisesRegex(base.ErrorCopia, "ficheros de la carpeta de datos"):
                base.bloqueo_y_comprobacion(self.data, str(custom_socket))
            (foreign / "fd" / "3").unlink()
            descriptores = base.bloqueo_y_comprobacion(self.data, str(custom_socket))
            for descriptor in descriptores:
                os.close(descriptor)
            daemon = proceso(98766, "omabotd", executable=False)
            with self.assertRaisesRegex(base.ErrorCopia, "omabotd de tu usuario"):
                base.bloqueo_y_comprobacion(self.data, str(custom_socket))

        unknown = proceso(98767, executable=False)
        with mock.patch.object(base, "PROC_ROOT", proc), mock.patch.object(base, "identificar_proceso", side_effect=lambda p: "ilegible" if p == unknown else "desaparecido"):
            with self.assertRaisesRegex(base.ErrorCopia, "identificar un proceso"):
                base.comprobar_procesos(self.data)

    def test_sqlite_abierto_bloquea_consolidacion(self):
        self.conn.close()
        db = self.data / "omabot.sqlite"
        bloqueador = sqlite3.connect(db, timeout=0)
        bloqueador.execute("BEGIN IMMEDIATE")
        try:
            with self.assertRaises(base.ErrorCopia):
                base.consolidar_actual(db)
        finally:
            bloqueador.rollback()
            bloqueador.close()
        self.conn = sqlite3.connect(db)

    def test_identifica_proceso_desaparecido_y_vivo_ilegible(self):
        proc = self.root / "proc-falso" / "98765"
        proc.mkdir(parents=True)
        with mock.patch.object(base, "proceso_vivo", return_value=False):
            self.assertEqual(base.identificar_proceso(proc), "desaparecido")
        with mock.patch.object(base, "proceso_vivo", return_value=True):
            self.assertEqual(base.identificar_proceso(proc), "ilegible")

    def test_descriptor_inaccesible_no_se_confunde_con_proceso_desaparecido(self):
        proc = self.root / "proc-falso" / "98766"
        proc.mkdir(parents=True)
        with mock.patch.object(base.os, "scandir", side_effect=PermissionError("simulado")), mock.patch.object(base, "proceso_vivo", return_value=True):
            self.assertTrue(base.comprobar_descriptores(proc, str(self.data), set()))
        with mock.patch.object(base.os, "scandir", side_effect=PermissionError("simulado")), mock.patch.object(base, "proceso_vivo", return_value=False):
            self.assertFalse(base.comprobar_descriptores(proc, str(self.data), set()))

    def test_proceso_real_con_conexion_wal_inactiva_bloquea(self):
        db = self.data / "omabot.sqlite"
        self.conn.commit()
        programa = (
            "import os,sqlite3,sys,time; c=sqlite3.connect(sys.argv[1]); "
            "c.execute('PRAGMA journal_mode=WAL').fetchone(); c.execute('SELECT * FROM ficticia').fetchall(); "
            "os.write(1,b'ready\\n'); time.sleep(30)"
        )
        proceso = subprocess.Popen([sys.executable, "-c", programa, str(db)], stdout=subprocess.PIPE, text=True)
        try:
            self.assertEqual(proceso.stdout.readline().strip(), "ready")
            fd_dir = Path(f"/proc/{proceso.pid}/fd")
            objetivos = [os.readlink(path) for path in fd_dir.iterdir()]
            self.assertTrue(any(objetivo == str(Path(f"{db}-wal")) for objetivo in objetivos), objetivos)
            with self.assertRaisesRegex(base.ErrorCopia, "ficheros de la carpeta de datos"):
                proc_simulado = self.root / "proc-con-un-proceso"
                (proc_simulado / "self" / "fd").mkdir(parents=True)
                (proc_simulado / str(proceso.pid)).symlink_to(Path(f"/proc/{proceso.pid}"), target_is_directory=True)
                with mock.patch.object(base, "PROC_ROOT", proc_simulado):
                    base.comprobar_procesos(self.data)
        finally:
            proceso.terminate()
            proceso.wait(timeout=5)
            proceso.stdout.close()

    def test_datos_obligatorio_y_copia_automatica_explicita(self):
        result = subprocess.run([sys.executable, str(SCRIPT), "guardar", "--destino", str(self.root / "c")], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("base de datos lista", result.stderr)
        auto_dir = self.data / "backups"
        auto_dir.mkdir()
        automatic = auto_dir / "pre-migracion-51.db"
        self.conn.execute("PRAGMA wal_checkpoint(FULL)")
        self.conn.close()
        import shutil
        shutil.copyfile(self.data / "omabot.sqlite", automatic)
        with self.assertRaises(base.ErrorCopia):
            base.validar_copia(automatic, self.data, False)
        self.assertEqual(base.validar_copia(automatic, self.data, True)[1], 0)
        retry = auto_dir / "reintento-2"
        retry.mkdir(mode=0o700)
        retry_copy = retry / "pre-migracion-51.db"
        shutil.copyfile(automatic, retry_copy)
        self.assertEqual(base.validar_copia(retry_copy, self.data, True)[1], 0)
        Path(f"{automatic}-wal").touch()
        with self.assertRaisesRegex(base.ErrorCopia, "auxiliares"):
            base.validar_copia(automatic, self.data, True)


if __name__ == "__main__":
    unittest.main()
