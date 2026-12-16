#!/usr/bin/env python3
"""Prueba desechable de aperturas de archivos con Landlock (Linux x86_64/aarch64)."""

import ctypes as c
import errno
import os
from pathlib import Path
import platform
import struct
import subprocess
import sys
import tempfile


SKIP = 77
CREATE_RULESET, ADD_RULE, RESTRICT_SELF = 444, 445, 446
VERSION, PATH_BENEATH, NO_NEW_PRIVS = 1, 1, 38
ACCESS = (1 << 1) | (1 << 2)  # WRITE_FILE | READ_FILE, desde ABI 1.


def checked(result, operation, *, probe=False):
    if result >= 0:
        return result
    code = c.get_errno()
    if probe and code in {errno.ENOSYS, errno.EOPNOTSUPP, errno.EPERM, errno.EACCES}:
        print(f'Omitida: {operation}: {errno.errorcode[code]} (kernel o entorno)')
        raise SystemExit(SKIP)
    raise OSError(code, operation)


def child(root):
    libc = c.CDLL(None, use_errno=True)
    libc.syscall.restype = c.c_long
    call = libc.syscall
    abi = checked(call(CREATE_RULESET, None, c.c_size_t(0), VERSION), 'consultar ABI', probe=True)
    print(f'ABI Landlock: {abi}', flush=True)
    if abi < 1:
        print('Omitida: se requiere ABI 1 como mínimo')
        return SKIP

    allowed = root / 'permitido' / 'prueba'
    denied = root / 'fuera' / 'prueba'
    # Control positivo en ambos archivos antes de aplicar nuestra capa.
    for path in (allowed, denied):
        os.close(os.open(path, os.O_RDONLY))
        os.close(os.open(path, os.O_WRONLY))

    attr = c.c_uint64(ACCESS)  # Primer campo de landlock_ruleset_attr.
    ruleset = checked(call(CREATE_RULESET, c.byref(attr), c.c_size_t(c.sizeof(attr)), 0), 'crear reglas')
    try:
        parent = os.open(allowed.parent, os.O_PATH | os.O_CLOEXEC)
        try:
            # landlock_path_beneath_attr es una estructura UAPI empaquetada.
            rule = c.create_string_buffer(struct.pack('=Qi', ACCESS, parent))
            checked(call(ADD_RULE, ruleset, PATH_BENEATH, c.byref(rule), 0), 'añadir regla')
        finally:
            os.close(parent)
        checked(libc.prctl(NO_NEW_PRIVS, c.c_ulong(1), c.c_ulong(0), c.c_ulong(0), c.c_ulong(0)), 'no_new_privs')
        checked(call(RESTRICT_SELF, ruleset, 0), 'aplicar reglas')
    finally:
        os.close(ruleset)

    for flags in (os.O_RDONLY, os.O_WRONLY):
        os.close(os.open(allowed, flags))
        try:
            fd = os.open(denied, flags)
        except PermissionError as exc:
            if exc.errno != errno.EACCES:
                raise
        else:
            os.close(fd)
            raise RuntimeError('Landlock no denegó la apertura fuera del directorio')
    print('OK: lectura y escritura permitidas dentro y denegadas fuera (EACCES).')
    return 0


def main():
    if sys.platform != 'linux' or platform.machine() not in {'x86_64', 'aarch64'} or c.sizeof(c.c_void_p) != 8:
        print('Omitida: esta prueba solo conoce las llamadas de Linux x86_64/aarch64 de 64 bits')
        return SKIP
    if len(sys.argv) == 3 and sys.argv[1] == '--child':
        return child(Path(sys.argv[2]))
    with tempfile.TemporaryDirectory(prefix='omabot-landlock-') as name:
        root = Path(name)
        for directory in ('permitido', 'fuera'):
            (root / directory).mkdir()
            (root / directory / 'prueba').write_text('dato ficticio', encoding='utf-8')
        return subprocess.run(
            [sys.executable, __file__, '--child', name], timeout=10, check=False,
        ).returncode


if __name__ == '__main__':
    sys.exit(main())
