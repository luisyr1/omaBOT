#!/usr/bin/env python3
"""Selecciona ficheros de escritorio para el control ligero desde la base común."""

import os
import re
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
# Los lanzadores del proyecto pasan estos nombres literales a spawn/execFile o
# iteran sobre ellos para comprobar su disponibilidad. Se aplica también a los
# ficheros mixtos, con independencia de su extensión.
BROWSER = re.compile(r"(['\"`])(?:chromium|chromedriver)\1", re.IGNORECASE)
OPTIONS = ['--test', '--import', './tests/open-handles.ts', '--test-timeout=180000']


def changed_files(root):
    def git(*args):
        return subprocess.run(['git', *args], cwd=root, stdout=subprocess.PIPE,
                              check=True).stdout

    base = os.fsdecode(git('merge-base', 'HEAD', 'origin/main')).strip()
    tracked = git('diff', '--name-only', '-z', '--no-renames', base, '--', 'apps/desktop/tests')
    new = git('ls-files', '--others', '--exclude-standard', '-z', '--', 'apps/desktop/tests')
    return {os.fsdecode(name) for name in (tracked + new).split(b'\0') if name}


def select(root, changed):
    desktop = root / 'apps' / 'desktop'
    tests = desktop / 'tests'
    files = sorted({*tests.rglob('*.test.ts'), *tests.rglob('*.browser.ts')})
    ordinary, browser, omitted = [], [], []
    for path in files:
        name = path.relative_to(desktop).as_posix()
        repo_name = path.relative_to(root).as_posix()
        uses_browser = bool(BROWSER.search(path.read_text(encoding='utf-8')))
        if not uses_browser:
            ordinary.append(name)
        elif repo_name in changed:
            browser.append(name)
        else:
            omitted.append(name)
    return ordinary, browser, omitted


def main(runtime='', root=ROOT):
    try:
        ordinary, browser, omitted = select(root, changed_files(root))
    except (OSError, UnicodeError, subprocess.CalledProcessError) as error:
        print(f'No se pudo seleccionar las pruebas de escritorio: {error}', file=sys.stderr)
        return 1
    print(f'Escritorio ligero: {len(ordinary)} ficheros sin navegador y '
          f'{len(browser)} con navegador seleccionados; {len(omitted)} omitidos.', flush=True)
    for name in omitted:
        print(f'  Omitido: {name}', flush=True)
    desktop = root / 'apps' / 'desktop'
    if ordinary:
        result = subprocess.run(['node', *OPTIONS, *ordinary], cwd=desktop, check=False)
        if result.returncode:
            return result.returncode
    if browser:
        result = subprocess.run(['bash', str(root / 'scripts' / 'check-desktop-browser.sh'),
                                 runtime, '--selected', *browser], cwd=desktop, check=False)
        return result.returncode
    return 0


def without_browser(root=ROOT):
    ordinary, _, omitted = select(root, set())
    for name in omitted:
        print(f'  Omitido: {name} (sin carpeta temporal corta permitida)', flush=True)
    summary = f'Se omiten {len(omitted)} ficheros: sin carpeta temporal corta permitida.'
    print(summary, flush=True)
    if os.environ.get('OMABOT_BROWSER_OMISSIONS'):
        with open(os.environ['OMABOT_BROWSER_OMISSIONS'], 'a', encoding='utf-8') as output:
            print(summary, file=output)
    if ordinary:
        return subprocess.run(['node', *OPTIONS, *ordinary], cwd=root / 'apps' / 'desktop',
                              check=False).returncode
    return 0


if __name__ == '__main__':
    if sys.argv[1:] == ['--sin-navegador']:
        sys.exit(without_browser())
    sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else ''))
