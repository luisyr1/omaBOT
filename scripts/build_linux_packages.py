#!/usr/bin/env python3
"""Crea un .deb o .rpm desde el tarball Linux ya compilado, sin descargas."""

import argparse
import os
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

import release


ROOT = Path(__file__).resolve().parent.parent
ICONS = {'32x32.png': '32x32', '64x64.png': '64x64', '128x128.png': '128x128',
         '128x128@2x.png': '256x256', 'icon.png': '512x512', 'icon.svg': 'scalable'}


def stage(archive_path, destination, version):
    prefix = f'omabot-{version}-linux-x86_64/'
    mapping = {name: f'usr/bin/{name}' for name in release.BINARIES}
    mapping['LICENSE'] = 'usr/share/doc/omabot/LICENSE'
    mapping['NOTICE'] = 'usr/share/doc/omabot/NOTICE'
    for source, size in ICONS.items():
        extension = 'svg' if source.endswith('.svg') else 'png'
        mapping[f'apps/desktop/src-tauri/icons/{source}'] = f'usr/share/icons/hicolor/{size}/apps/omabot.{extension}'
    with tarfile.open(archive_path, 'r:gz') as archive:
        members = archive.getmembers()
        for source, target in mapping.items():
            matches = [member for member in members if member.name == prefix + source]
            if len(matches) != 1 or not matches[0].isfile():
                raise ValueError(f'Falta o no es un archivo normal en el tarball: {source}')
            path = destination / target
            path.parent.mkdir(parents=True, exist_ok=True)
            with archive.extractfile(matches[0]) as src, path.open('wb') as dst:
                shutil.copyfileobj(src, dst)
            path.chmod(0o755 if source in release.BINARIES else 0o644)
    for source, target in [
        ('packaging/systemd/omabotd-package.service', 'usr/lib/systemd/user/omabotd.service'),
        ('packaging/desktop/omabot-package.desktop', 'usr/share/applications/omabot.desktop'),
        ('packaging/polkit/es.omabot.policy', 'usr/share/polkit-1/actions/es.omabot.policy'),
    ]:
        path = destination / target
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / source, path)
        path.chmod(0o644)
    for path in (destination, *destination.rglob('*')):
        if path.is_dir():
            path.chmod(0o755)


def deb_dependencies(root, payload):
    control = root / 'debian/control'
    control.parent.mkdir()
    control.write_text('Source: omabot\nSection: utils\nPriority: optional\n'
                       'Maintainer: omaBOT\nStandards-Version: 4.0.0\n\n'
                       'Package: omabot\nArchitecture: any\nDescription: Tu equipo de bots\n',
                       encoding='utf-8')
    result = subprocess.run(['dpkg-shlibdeps', '-O', *(str(payload / 'usr/bin' / name)
                                                       for name in release.BINARIES)],
                            cwd=root, check=True, stdout=subprocess.PIPE, text=True).stdout
    lines = result.splitlines()
    if len(lines) != 1 or not lines[0].startswith('shlibs:Depends='):
        raise ValueError('dpkg-shlibdeps no devolvió una lista de dependencias reconocible')
    dependencies = lines[0].removeprefix('shlibs:Depends=').strip()
    if not dependencies:
        raise ValueError('dpkg-shlibdeps no encontró dependencias de ejecución')
    print(f'Dependencias Debian calculadas: {dependencies}')
    return dependencies


def package(archive, output, kind, version):
    tool = 'dpkg-deb' if kind == 'deb' else 'rpmbuild'
    if not shutil.which(tool):
        raise ValueError(f'Falta {tool}; instálalo en el entorno de construcción antes de continuar')
    if kind == 'deb' and not shutil.which('dpkg-shlibdeps'):
        raise ValueError('Falta dpkg-shlibdeps; instálalo en el entorno de construcción antes de continuar')
    if not release.SEMVER.fullmatch(version):
        raise ValueError('La versión no es SemVer válido')
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.omabot-linux-package-', dir=output) as tmp:
        root = Path(tmp)
        payload = root / 'payload'
        stage(archive, payload, version)
        core, separator, suffix = version.partition('-')
        if kind == 'deb':
            deb_version = core + ('~' + suffix if separator else '')
            dependencies = deb_dependencies(root, payload)
            control = payload / 'DEBIAN/control'
            control.parent.mkdir()
            control.parent.chmod(0o755)
            control.write_text(f'Package: omabot\nVersion: {deb_version}\nArchitecture: amd64\n'
                               'Maintainer: omaBOT\n'
                               f'Depends: {dependencies}\n'
                               'Description: Tu equipo de bots\n', encoding='utf-8')
            control.chmod(0o644)
            result = output / f'omabot_{deb_version}_amd64.deb'
            built = root / 'package.deb'
            subprocess.run([tool, '--root-owner-group', '--build', str(payload), str(built)], check=True)
        else:
            if '+' in version:
                raise ValueError('La conversión de metadatos SemVer a RPM requiere una decisión')
            rpm_release = '0.' + suffix.replace('-', '.') if separator else '1'
            for name in ('BUILD', 'BUILDROOT', 'RPMS', 'SOURCES', 'SPECS', 'SRPMS'):
                (root / name).mkdir()
            shutil.move(str(payload), str(root / 'SOURCES/payload'))
            subprocess.run([tool, '-bb', str(ROOT / 'packaging/linux/omabot.spec'),
                            '--define', f'_topdir {root}', '--define', f'omabot_version {core}',
                            '--define', f'omabot_release {rpm_release}'], check=True)
            built = list((root / 'RPMS/x86_64').glob('*.rpm'))
            if len(built) != 1:
                raise ValueError('rpmbuild no produjo exactamente un paquete x86_64')
            result = output / built[0].name
            built = built[0]
        built.chmod(0o644)
        # Enlace atómico sin reemplazo: no sigue ni pisa un destino existente.
        os.link(built, result, follow_symlinks=False)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--formato', choices=('deb', 'rpm'), required=True)
    parser.add_argument('--tarball', type=Path, required=True)
    parser.add_argument('--salida', type=Path, required=True)
    args = parser.parse_args()
    try:
        print(package(args.tarball, args.salida.resolve(), args.formato, release.workspace_version()))
    except (OSError, ValueError, release.ReleaseError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'No se pudo preparar el paquete: {error}\n')


if __name__ == '__main__':
    main()
