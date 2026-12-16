#!/usr/bin/env python3
"""Del menú simulado a la decisión de bienvenida, sin Tauri ni servicios.

Comprobación visual pendiente con dobles a 480 y 1280 px de ancho:
abrir omaBOT desde el menú, comprobar el icono y una sola ventana sin
terminal. Debe verse «¿Con qué IA quieres trabajar?» con «Elige una IA»
activo y «Volver a comprobar» accesible sin desplazamiento horizontal.
Esta prueba no renderiza Svelte ni comprueba el menú real de Omarchy.
"""

from pathlib import Path
import shutil
import subprocess
import unittest
from unittest.mock import patch

if __package__:
    from . import test_desktop_launcher as launcher
else:
    import test_desktop_launcher as launcher


ONBOARDING = Path(__file__).resolve().parents[1] / "apps/desktop/src/lib/onboarding.ts"

# El doble recibe la misma respuesta inicial que daría el daemon tras
# sembrar el perfil vacío. La selección de la guía sí usa código de la app.
DESKTOP_DOUBLE = """
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

assert.equal(process.argv.length, 2);
assert.ok(!process.stdin.isTTY && !process.stdout.isTTY && !process.stderr.isTTY);
assert.ok(!existsSync(join(process.env.XDG_DATA_HOME, 'omabot', 'omabot.sqlite')));
Object.defineProperty(globalThis, 'localStorage', { value: { getItem: () => null } });

const guide = await import(process.env.ONBOARDING);
const bot = { id: 'coordi', is_front: true, engine: 'default' };
const front = guide.onboardingBot({ onboarding_bot_id: bot.id }, [bot]);
assert.equal(front?.id, bot.id);
assert.equal(guide.guideInSettings(front.id), false);
assert.equal(guide.guideEngine(front.id), undefined);
console.log(front.id, guide.resumeGuideAt(guide.guideProgress(front.id)));
"""


class FirstLaunchOmarchy(unittest.TestCase):
    def test_empty_profile_opens_engine_selection(self):
        menu = launcher.DesktopLauncher()
        self.addCleanup(menu.doCleanups)
        menu.setUp()
        node = shutil.which("node")
        self.assertIsNotNone(node, "Se necesita Node 26 para ejecutar la guía")
        menu.env.update(NODE=node, ONBOARDING=ONBOARDING.as_uri())
        menu.binary.with_suffix(".mjs").write_text(DESKTOP_DOUBLE, encoding="utf-8")
        menu.binary.write_text('#!/bin/sh\nexec "$NODE" "$0.mjs" "$@"\n', encoding="utf-8")

        # Reutiliza las comprobaciones de visibilidad, icono y Exec. Desconecta
        # también la terminal de quien ejecuta la prueba de forma interactiva.
        def launch(*args, **kwargs):
            try:
                result = subprocess.run(
                    *args, **kwargs, start_new_session=True, stdin=subprocess.DEVNULL,
                    capture_output=True, text=True,
                )
            except subprocess.CalledProcessError as error:
                self.fail(error.stderr or str(error))
            self.assertEqual(result.stdout, "coordi engine\n")
            return result

        with patch.object(launcher, "subprocess") as runner:
            runner.run.side_effect = launch
            menu.open_from_menu()
            runner.run.assert_called_once()


if __name__ == "__main__":
    unittest.main()
