#!/usr/bin/env python3
"""Instala, actualiza y retira dos paquetes en una máquina desechable y aislada."""

import argparse
import os
import re
import selectors
import sqlite3
import subprocess
import tempfile
import time
import urllib.request
from pathlib import Path


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def output(*args):
    return run(*args, stdout=subprocess.PIPE, text=True).stdout.strip()


def require_absent(kind, name):
    env = os.environ.copy()
    env['LC_ALL'] = 'C'
    if kind == 'deb':
        result = subprocess.run(['dpkg-query', '-W', '-f=${Status}', name], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        absent = (result.returncode == 1 and not result.stdout and
                  result.stderr.strip() == f'dpkg-query: no packages found matching {name}')
    else:
        result = subprocess.run(['rpm', '-q', name], env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True)
        absent = (result.returncode == 1 and not result.stderr and
                  result.stdout.strip() == f'package {name} is not installed')
    if not absent:
        raise RuntimeError('No se puede confirmar que el paquete esté ausente; usa un sistema limpio')


def check_embedded_web(env):
    web = subprocess.Popen(['/usr/bin/omabot', 'web'], env=env, stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL, text=True)
    try:
        with selectors.DefaultSelector() as selector:
            selector.register(web.stdout, selectors.EVENT_READ)
            if not selector.select(timeout=15):
                raise RuntimeError('La interfaz web no anunció su puerto')
            line = web.stdout.readline()
        prefix = 'Interfaz web local: '
        if not line.startswith(prefix):
            raise RuntimeError('La interfaz web no pudo iniciarse')
        # El fragmento contiene un token: no se registra ni se envía en la petición.
        address = line[len(prefix):].split('#', 1)[0].strip()
        if not address.startswith('http://127.0.0.1:'):
            raise RuntimeError('La interfaz web no escucha en el equipo local')
        with urllib.request.urlopen(address, timeout=5) as response:
            if response.status != 200 or b'<html' not in response.read().lower():
                raise RuntimeError('La interfaz web incrustada no responde')
    finally:
        web.terminate()
        web.wait(timeout=10)


def newer(kind, old, new):
    if kind == 'deb':
        return subprocess.run(['dpkg', '--compare-versions', old, 'lt', new]).returncode == 0
    def split_evr(value):
        match = re.fullmatch(r'([0-9]+):([0-9A-Za-z.+~_]+)-([0-9A-Za-z.+~_]+)', value)
        if not match:
            raise ValueError('Versión RPM no reconocida')
        return int(match[1]), match[2], match[3]
    before, after = split_evr(old), split_evr(new)
    if before[0] != after[0]:
        return before[0] < after[0]
    for left, right in zip(before[1:], after[1:], strict=True):
        comparison = int(output('rpm', '--eval', f'%{{lua:print(rpm.vercmp("{left}","{right}"))}}'))
        if comparison:
            return comparison < 0
    return False


def start_daemon(env):
    daemon = subprocess.Popen(['/usr/bin/omabotd'], env=env, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL)
    for _ in range(100):
        if Path(env['OMABOT_SOCKET']).is_socket():
            return daemon
        if daemon.poll() is not None:
            raise RuntimeError('El daemon no ha arrancado')
        time.sleep(0.1)
    daemon.terminate()
    daemon.wait(timeout=30)
    raise RuntimeError('El daemon no ha abierto su socket')


def stop_daemon(daemon):
    daemon.terminate()
    daemon.wait(timeout=30)
    if daemon.returncode != 0:
        raise RuntimeError('El daemon no terminó de forma ordenada')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--maquina-desechable', action='store_true', required=True)
    parser.add_argument('old')
    parser.add_argument('new')
    args = parser.parse_args()
    old, new = (str(Path(value).resolve(strict=True)) for value in (args.old, args.new))
    deb = old.endswith('.deb') and new.endswith('.deb')
    rpm = old.endswith('.rpm') and new.endswith('.rpm')
    if os.geteuid() != 0 or not (deb or rpm):
        parser.error('Se necesitan root y dos paquetes del mismo formato')
    for package in (old, new):
        run('python3', '-B', str(Path(__file__).with_name('check_linux_package.py')),
            '--sin-recalcular-dependencias', package)
    if deb:
        name = output('dpkg-deb', '-f', old, 'Package')
        new_name = output('dpkg-deb', '-f', new, 'Package')
        if name != 'omabot' or new_name != name:
            parser.error('Solo se admite el paquete omabot')
        version = lambda path: output('dpkg-deb', '-f', path, 'Version')
        require_absent('deb', name)
        install = lambda path: run('dpkg', '-i', path)
        remove = lambda: run('dpkg', '--remove', name)
        purge = lambda: run('dpkg', '--purge', name)
    else:
        name = output('rpm', '-qp', '--qf', '%{NAME}', old)
        new_name = output('rpm', '-qp', '--qf', '%{NAME}', new)
        if name != 'omabot' or new_name != name:
            parser.error('Solo se admite el paquete omabot')
        version = lambda path: output('rpm', '-qp', '--qf', '%{EPOCHNUM}:%{VERSION}-%{RELEASE}', path)
        require_absent('rpm', name)
        install = lambda path: run('dnf', 'install', '-y', path)
        remove = lambda: run('rpm', '-e', name)
        purge = lambda: None  # RPM no tiene una operación de purga separada.
    if name != 'omabot' or new_name != name or not newer('deb' if deb else 'rpm', version(old), version(new)):
        parser.error('Se necesitan dos versiones ascendentes del paquete omabot')

    with tempfile.TemporaryDirectory(prefix='omabot-paquete-') as tmp:
        root = Path(tmp)
        for directory in ('home', 'data', 'xdg-data', 'config', 'runtime', 'state'):
            (root / directory).mkdir(mode=0o700)
        sentinel = root / 'data' / 'conservar.txt'
        sentinel.write_text('datos ficticios', encoding='utf-8')
        env = os.environ.copy()
        env.update(HOME=str(root / 'home'), OMABOT_DATA_DIR=str(root / 'data'),
                   OMABOT_SOCKET=str(root / 'runtime' / 'daemon.sock'), OMABOT_ENGINE='fake',
                   OMABOT_SECRETS='memory', XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_DATA_HOME=str(root / 'xdg-data'), XDG_RUNTIME_DIR=str(root / 'runtime'),
                   XDG_STATE_HOME=str(root / 'state'))
        install(old)
        daemon = start_daemon(env)
        try:
            run('/usr/bin/omabot', 'status', env=env)
            run('/usr/bin/omabot', 'bots', 'create', '--name', 'PaquetePrueba', '--engine', 'fake', env=env)
            install(new)
            if daemon.poll() is not None:
                raise RuntimeError('La actualización ha parado el daemon anterior')
            result = run('/usr/bin/omabot', 'status', env=env, text=True,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            if 'La CLI es ' not in result.stderr:
                raise RuntimeError('Falta el aviso de versiones distintas')
            check_embedded_web(env)
            stop_daemon(daemon)
            daemon = start_daemon(env)
            bots = run('/usr/bin/omabot', 'bots', env=env, text=True, stdout=subprocess.PIPE).stdout
            if 'PaquetePrueba' not in bots:
                raise RuntimeError('La versión nueva no lee los datos de la anterior')
            remove()
            purge()
            if daemon.poll() is not None or sentinel.read_text(encoding='utf-8') != 'datos ficticios':
                raise RuntimeError('La retirada ha parado el daemon o cambiado los datos')
            stop_daemon(daemon)
            with sqlite3.connect((root / 'data/omabot.sqlite').as_uri() + '?mode=ro', uri=True) as db:
                if db.execute("SELECT count(*) FROM bots WHERE name='PaquetePrueba'").fetchone()[0] != 1:
                    raise RuntimeError('La retirada no conservó la base de datos')
            install(new)
            daemon = start_daemon(env)
            bots = run('/usr/bin/omabot', 'bots', env=env, text=True, stdout=subprocess.PIPE).stdout
            if 'PaquetePrueba' not in bots:
                raise RuntimeError('La reinstalación no recuperó los datos')
            stop_daemon(daemon)
            remove()
            purge()
        finally:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=30)
    print('Instalación, actualización y retirada comprobadas en esta máquina desechable.')


if __name__ == '__main__':
    main()
