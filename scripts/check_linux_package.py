#!/usr/bin/env python3
"""Inspecciona un paquete ya construido sin instalarlo ni necesitar permisos."""

import argparse
import io
import os
import re
import shutil
import stat
import subprocess
import tarfile
import tempfile
from email import policy
from email.parser import BytesParser
from pathlib import Path, PurePosixPath

import build_linux_packages

FILES = {'/usr/bin/omabot', '/usr/bin/omabotd', '/usr/bin/omabot-desktop',
         '/usr/lib/systemd/user/omabotd.service', '/usr/share/applications/omabot.desktop',
         '/usr/share/polkit-1/actions/es.omabot.policy',
         '/usr/share/doc/omabot/LICENSE', '/usr/share/doc/omabot/NOTICE',
         *(f'/usr/share/icons/hicolor/{size}/apps/omabot.{ext}' for size, ext in
           [('32x32', 'png'), ('64x64', 'png'), ('128x128', 'png'), ('256x256', 'png'),
            ('512x512', 'png'), ('scalable', 'svg')])}
DIRECTORIES = {'/'} | {str(parent) for path in FILES for parent in PurePosixPath(path).parents}
ROOT = Path(__file__).resolve().parent.parent


def run(*args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE).stdout


def canonical(path):
    if path in ('.', './', '/'):
        return '/'
    if path.startswith('./'):
        path = path[1:]
    if not path.startswith('/'):
        raise ValueError('Ruta de paquete no reconocida')
    parts = path.rstrip('/').split('/')[1:]
    if any(part in ('', '.', '..') for part in parts):
        raise ValueError('Ruta de paquete no reconocida')
    return '/' + '/'.join(parts)


def check_paths(paths):
    names = [canonical(path) for path in paths]
    if len(names) != len(set(names)):
        raise ValueError('El paquete contiene rutas repetidas')
    normalized = set(names)
    missing = FILES - normalized
    if missing:
        raise ValueError(f'Faltan archivos: {sorted(missing)}')
    extra = normalized - FILES - DIRECTORIES
    if extra:
        raise ValueError(f'El paquete contiene archivos no autorizados: {sorted(extra)}')


def check_entries(entries):
    check_paths(path for path, *_ in entries)
    for path, kind, mode, uid, gid, data in entries:
        path = canonical(path)
        expected_kind = 'file' if path in FILES else 'dir'
        expected_mode = 0o755 if kind == 'dir' or path.startswith('/usr/bin/') else 0o644
        if kind != expected_kind or mode != expected_mode or uid != 0 or gid != 0:
            raise ValueError(f'Tipo, propietario o permisos inesperados: {path}')
        expected_file = {
            '/usr/lib/systemd/user/omabotd.service': ROOT / 'packaging/systemd/omabotd-package.service',
            '/usr/share/applications/omabot.desktop': ROOT / 'packaging/desktop/omabot-package.desktop',
            '/usr/share/polkit-1/actions/es.omabot.policy': ROOT / 'packaging/polkit/es.omabot.policy',
        }.get(path)
        if expected_file is not None and data != expected_file.read_bytes():
            raise ValueError(f'Contenido inesperado: {path}')


def cpio_entries(data):
    offset = 0
    entries = []
    while True:
        header = data[offset:offset + 110]
        if len(header) != 110 or header[:6] not in (b'070701', b'070702'):
            raise ValueError('Cabecera cpio no reconocida')
        try:
            fields = [int(header[i:i + 8], 16) for i in range(6, 110, 8)]
        except ValueError as error:
            raise ValueError('Cabecera cpio dañada') from error
        mode, uid, gid, size, namesize = fields[1], fields[2], fields[3], fields[6], fields[11]
        offset += 110
        name_bytes = data[offset:offset + namesize]
        if len(name_bytes) != namesize or not name_bytes.endswith(b'\0'):
            raise ValueError('Nombre cpio dañado')
        name = name_bytes[:-1].decode('utf-8')
        offset = (offset + namesize + 3) & ~3
        contents = data[offset:offset + size]
        if len(contents) != size:
            raise ValueError('Contenido cpio incompleto')
        if header[:6] == b'070702' and sum(contents) & 0xffffffff != fields[12]:
            raise ValueError('La suma de cpio no coincide')
        offset = (offset + size + 3) & ~3
        if name == 'TRAILER!!!':
            if any(data[offset:]):
                raise ValueError('Datos no esperados tras el final de cpio')
            return entries
        kind = 'file' if stat.S_ISREG(mode) else 'dir' if stat.S_ISDIR(mode) else 'other'
        if kind == 'file' and fields[4] != 1:
            raise ValueError('El paquete contiene enlaces físicos')
        entries.append((name, kind, stat.S_IMODE(mode), uid, gid, contents))


def rpm_metadata(text, contents):
    entries = []
    for line in text.splitlines():
        fields = line.split()
        if len(fields) != 11:
            raise ValueError('Metadatos RPM incompletos')
        name, _, _, _, raw_mode, owner, group, _, _, _, link = fields
        try:
            mode = int(raw_mode, 8)
        except ValueError as error:
            raise ValueError('Permisos RPM no reconocidos') from error
        if link != 'X':
            raise ValueError('El paquete contiene enlaces')
        kind = 'file' if stat.S_ISREG(mode) else 'dir' if stat.S_ISDIR(mode) else 'other'
        entries.append((name, kind, stat.S_IMODE(mode), 0 if owner == 'root' else -1,
                        0 if group == 'root' else -1, contents.get(canonical(name), b'')))
    return entries


def check_rpm_requires(text):
    library = re.compile(r'(?:lib[A-Za-z0-9_.+\-]+|ld-linux[A-Za-z0-9_.+\-]*)\.so(?:\.[0-9]+)*(?:\([A-Za-z0-9_.+\-]*\))*')
    capability = re.compile(r'rpmlib\((CompressedFileNames|FileDigests|PayloadFilesHavePrefix|PayloadIsXz|PayloadIsZstd|TildeInVersions|RichDependencies)\)\s*(?:[<>=]+\s*[A-Za-z0-9_.+\-]+)?')
    libraries = set()
    for requirement in text.splitlines():
        if library.fullmatch(requirement) or requirement == 'rtld(GNU_HASH)':
            if requirement in libraries:
                raise ValueError('Dependencia RPM repetida')
            libraries.add(requirement)
        elif not capability.fullmatch(requirement):
            raise ValueError(f'Dependencia RPM no reconocida: {requirement}')
    if not any(item.startswith('lib') for item in libraries):
        raise ValueError('Faltan dependencias RPM de los binarios')
    return libraries


def compare_rpm_requires(declared, calculated):
    if check_rpm_requires(declared) != check_rpm_requires(calculated):
        raise ValueError('Las dependencias RPM no coinciden con los tres binarios')


def calculated_rpm_requirements(entries):
    tool = next((path for path in ('/usr/lib/rpm/elfdeps', '/usr/lib/rpm/rpmdeps')
                 if os.path.isfile(path) and os.access(path, os.X_OK)), None)
    if tool is None:
        raise ValueError('Falta elfdeps o rpmdeps para verificar las dependencias')
    with tempfile.TemporaryDirectory(prefix='omabot-inspeccion-rpm-') as tmp:
        payload = extracted_binaries(entries, Path(tmp))
        requirements = set()
        for name in ('omabot', 'omabotd', 'omabot-desktop'):
            binary = payload / 'usr/bin' / name
            result = subprocess.run([tool, '--requires'], input=f'{binary}\n',
                                    stdout=subprocess.PIPE, text=True, check=True)
            requirements.update(result.stdout.splitlines())
    return '\n'.join(sorted(requirements))


def check_rpm_capabilities(text, metadata):
    seen = set()
    for line in text.splitlines():
        parts = line.split('\t')
        if len(parts) != 2:
            raise ValueError('Capacidades RPM incompletas')
        name, capabilities = parts
        name = canonical(name)
        if name in seen or capabilities not in ('', '(none)'):
            raise ValueError('El paquete contiene capacidades de fichero o rutas repetidas')
        seen.add(name)
    if seen != {canonical(path) for path, *_ in metadata}:
        raise ValueError('Las capacidades RPM no cubren todos los archivos')


def check_scripts(scripts):
    if scripts.strip():
        raise ValueError('El paquete contiene scripts de instalación o retirada')


def deb_control(data):
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:*') as archive:
        controls = []
        seen = set()
        for member in archive.getmembers():
            if member.isdir():
                continue
            name = member.name.removeprefix('./')
            if not member.isfile() or name not in ('control', 'md5sums') or name in seen:
                raise ValueError('El paquete contiene scripts o control adicional')
            seen.add(name)
            if name == 'control':
                controls.append(archive.extractfile(member).read())
        if len(controls) != 1:
            raise ValueError('Falta el control Debian')
        message = BytesParser(policy=policy.default).parsebytes(controls[0])
        values = message.get_all('Depends', [])
        if message.defects or len(values) != 1 or not str(values[0]).strip():
            raise ValueError('Las dependencias Debian no están definidas correctamente')
        return str(values[0])


def dependency_set(text):
    parts = [re.sub(r'\s+', ' ', item).strip() for item in text.split(',')]
    package = r'[a-z0-9][a-z0-9+.-]*(?::[a-z0-9-]+)?(?:\s*\((?:<<|<=|=|>=|>>)\s*[A-Za-z0-9.+:~\-]+\))?'
    if (not parts or any(not re.fullmatch(rf'{package}(?:\s*\|\s*{package})*', part) for part in parts)
            or len(parts) != len(set(parts))):
        raise ValueError('Lista de dependencias vacía, repetida o incompleta')
    return set(parts)


def check_deb_dependencies(declared, calculated):
    if dependency_set(declared) != dependency_set(calculated):
        raise ValueError('Las dependencias Debian no coinciden con los tres binarios')


def extracted_binaries(entries, root):
    directory = root / 'payload/usr/bin'
    directory.mkdir(parents=True)
    contents = {canonical(path): data for path, kind, _, _, _, data in entries if kind == 'file'}
    for name in ('omabot', 'omabotd', 'omabot-desktop'):
        path = directory / name
        data = contents[f'/usr/bin/{name}']
        if len(data) < 20 or data[:6] != b'\x7fELF\x02\x01' or data[18:20] != b'\x3e\x00':
            raise ValueError(f'El ejecutable {name} no es un ELF x86_64 reconocible')
        path.write_bytes(data)
        path.chmod(0o755)
    return root / 'payload'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sin-recalcular-dependencias', action='store_true',
                        help='valida las dependencias declaradas sin recalcularlas en el destino')
    parser.add_argument('package')
    args = parser.parse_args()
    if args.package.endswith('.deb'):
        data = run('dpkg-deb', '--fsys-tarfile', args.package)
        with tarfile.open(fileobj=io.BytesIO(data), mode='r:') as archive:
            members = archive.getmembers()
            entries = [(member.name, 'file' if member.isfile() else 'dir' if member.isdir() else 'other',
                        member.mode, member.uid, member.gid,
                        archive.extractfile(member).read() if member.isfile() else b'')
                       for member in members]
            check_entries(entries)
        control = run('dpkg-deb', '--ctrl-tarfile', args.package)
        declared = deb_control(control)
        dependency_set(declared)
        if not args.sin_recalcular_dependencias and not shutil.which('dpkg-shlibdeps'):
            raise ValueError('Falta dpkg-shlibdeps para verificar las dependencias')
        with tempfile.TemporaryDirectory(prefix='omabot-inspeccion-') as tmp:
            root = Path(tmp)
            payload = extracted_binaries(entries, root)
            if not args.sin_recalcular_dependencias:
                calculated = build_linux_packages.deb_dependencies(root, payload)
                check_deb_dependencies(declared, calculated)
        scripts = ''
    elif args.package.endswith('.rpm'):
        entries = cpio_entries(run('rpm2cpio', args.package))
        check_entries(entries)
        contents = {canonical(path): data for path, _, _, _, _, data in entries}
        metadata = rpm_metadata(run('rpm', '-qp', '--dump', args.package).decode(), contents)
        check_entries(metadata)
        caps_query = '[%{FILENAMES}\\t%{FILECAPS}\\n]'
        check_rpm_capabilities(run('rpm', '-qp', '--qf', caps_query, args.package).decode(), metadata)
        if {canonical(path) for path, *_ in entries if canonical(path) in FILES} != {canonical(path) for path, *_ in metadata if canonical(path) in FILES}:
            raise ValueError('El contenido RPM no coincide con su inventario')
        scripts = run('rpm', '-qp', '--scripts', args.package).decode()
        scripts += run('rpm', '-qp', '--triggers', args.package).decode()
        scripts += run('rpm', '-qp', '--filetriggers', args.package).decode()
        requirements = run('rpm', '-qp', '--requires', args.package).decode()
        check_rpm_requires(requirements)
        if args.sin_recalcular_dependencias:
            with tempfile.TemporaryDirectory(prefix='omabot-inspeccion-rpm-') as tmp:
                extracted_binaries(entries, Path(tmp))
        else:
            compare_rpm_requires(requirements, calculated_rpm_requirements(entries))
    else:
        parser.error('Se espera un .deb o .rpm')
    check_scripts(scripts)
    print('Contenido y scripts del paquete comprobados; falta probarlo en un sistema limpio.')


if __name__ == '__main__':
    main()
