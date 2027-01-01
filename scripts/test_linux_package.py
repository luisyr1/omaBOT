import contextlib
import io
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, call, patch

import build_linux_packages as build
import check_linux_package as check
import test_linux_package_install as install


ROOT = Path(__file__).resolve().parent.parent
FILES = sorted(check.FILES)
POLICY = (check.ROOT / 'packaging/polkit/es.omabot.policy').read_bytes()


class PackageTests(unittest.TestCase):
    def test_package_configuration(self):
        self.assertEqual(set(build.ICONS.values()), {'32x32', '64x64', '128x128', '256x256', '512x512', 'scalable'})
        unit = (ROOT / 'packaging/systemd/omabotd-package.service').read_text()
        self.assertIn('\nExecStart=/usr/bin/omabotd\n', unit)
        for protection in ('NoNewPrivileges=yes', 'PrivateTmp=yes', 'ProtectSystem=strict',
                           'RestrictAddressFamilies=', 'SystemCallFilter='):
            self.assertIn(protection, unit)
        desktop = (ROOT / 'packaging/desktop/omabot-package.desktop').read_text()
        self.assertIn('\nExec=/usr/bin/omabot-desktop %u\n', desktop)

    def test_inspection_rejects_missing_or_unsafe_files(self):
        check.check_paths(FILES)
        for files in (FILES[:-1], FILES + ['/etc/omabot.conf'], FILES + ['/usr/../etc/x'],
                      FILES + ['/usr/share/omabot-web/index.html'],
                      FILES + ['/usr/lib/omabot/gstreamer-1.0/plugin.so']):
            with self.assertRaises(ValueError):
                check.check_paths(files)

    def test_artifact_entries_reject_links_duplicates_permissions_and_modified_units(self):
        unit = (ROOT / 'packaging/systemd/omabotd-package.service').read_bytes()
        desktop = (ROOT / 'packaging/desktop/omabot-package.desktop').read_bytes()
        entries = [(name, 'file', 0o755 if name.startswith('/usr/bin/') else 0o644, 0, 0,
                    unit if name.endswith('.service') else desktop if name.endswith('.desktop') else
                    POLICY if name.endswith('.policy') else b'x')
                   for name in FILES]
        check.check_entries(entries)
        for change in (
            entries + [entries[0]],
            [('.usr/bin/omabot', *entry[1:]) if entry[0] == '/usr/bin/omabot' else entry for entry in entries],
            [(entry[0], 'other', *entry[2:]) if entry[0] == '/usr/bin/omabot' else entry for entry in entries],
            [(entry[0], entry[1], 0o644, *entry[3:]) if entry[0] == '/usr/bin/omabot' else entry for entry in entries],
            [(entry[0], entry[1], entry[2], 1000, *entry[4:]) if entry[0] == '/usr/bin/omabot' else entry for entry in entries],
            [(*entry[:5], b'otra unidad') if entry[0].endswith('.service') else entry for entry in entries],
            [(*entry[:5], b'otra accion') if entry[0].endswith('.policy') else entry for entry in entries],
        ):
            with self.assertRaises(ValueError):
                check.check_entries(change)

    def test_cpio_rejects_truncated_headers(self):
        with self.assertRaises(ValueError):
            check.cpio_entries(b'070701')

        def entry(name, content, mode):
            name_bytes = name.encode() + b'\0'
            fields = (1, mode, 0, 0, 1, 0, len(content), 0, 0, 0, 0, len(name_bytes), 0)
            result = b'070701' + ''.join(f'{value:08x}' for value in fields).encode() + name_bytes
            result += b'\0' * (-len(result) % 4)
            result += content
            return result + b'\0' * (-len(result) % 4)

        data = entry('./usr/bin/omabot', b'binario', 0o100755) + entry('TRAILER!!!', b'', 0)
        self.assertEqual(check.cpio_entries(data), [('./usr/bin/omabot', 'file', 0o755, 0, 0, b'binario')])
        with self.assertRaises(ValueError):
            check.cpio_entries(data + b'contenido oculto')

    def test_rpm_header_and_requires_reject_altered_values(self):
        unit = (ROOT / 'packaging/systemd/omabotd-package.service').read_bytes()
        desktop = (ROOT / 'packaging/desktop/omabot-package.desktop').read_bytes()
        contents = {name: unit if name.endswith('.service') else desktop if name.endswith('.desktop') else
                    POLICY if name.endswith('.policy') else b'x'
                    for name in FILES}
        dump = '\n'.join(f'{name} 1 0 abc {"0100755" if name.startswith("/usr/bin/") else "0100644"} root root 0 0 0 X'
                         for name in FILES)
        check.check_entries(check.rpm_metadata(dump, contents))
        metadata = check.rpm_metadata(dump, contents)
        caps = ''.join(f'{name}\t(none)\n' for name in FILES)
        check.check_rpm_capabilities(caps, metadata)
        with self.assertRaises(ValueError):
            check.check_rpm_capabilities(caps.replace('(none)', 'cap_net_admin=ep', 1), metadata)
        with self.assertRaises(ValueError):
            check.check_rpm_capabilities(caps.split('\n', 1)[1], metadata)
        for altered in (dump.replace('0100755 root root', '0120777 root root', 1),
                        dump.replace('0100755 root root', '0100644 root root', 1),
                        dump.replace('root root', 'user root', 1),
                        dump.replace(' 0 0 0 X', ' 0 0 0 /tmp/otro', 1)):
            with self.assertRaises(ValueError):
                check.check_entries(check.rpm_metadata(altered, contents))
        check.check_rpm_requires('libc.so.6(GLIBC_2.34)(64bit)\nrpmlib(PayloadIsZstd) <= 5.4.18-1\n')
        for invalid in ('/bin/sh\n', '', 'rpmlib(PayloadIsZstd) <= 5.4.18-1\n',
                        'libc.so.6()(64bit)\nrpmlib(Unknown) <= 1\n'):
            with self.assertRaises(ValueError):
                check.check_rpm_requires(invalid)
        computed = 'libc.so.6()(64bit)\nlibm.so.6()(64bit)\n'
        check.compare_rpm_requires(computed + 'rpmlib(PayloadIsZstd) <= 5.4.18-1\n', computed)
        for altered in ('libc.so.6()(64bit)\n', computed + 'libextra.so.1()(64bit)\n'):
            with self.assertRaises(ValueError):
                check.compare_rpm_requires(altered, computed)

    def test_rpm_dependency_calculation_reads_all_three_extracted_binaries(self):
        elf = b'\x7fELF\x02\x01' + b'\0' * 12 + b'\x3e\x00'
        entries = [(f'/usr/bin/{name}', 'file', 0o755, 0, 0, elf)
                   for name in ('omabot', 'omabotd', 'omabot-desktop')]
        with patch.object(check.os.path, 'isfile', return_value=True), \
             patch.object(check.os, 'access', return_value=True), \
             patch.object(check.subprocess, 'run', return_value=SimpleNamespace(
                 stdout='libc.so.6()(64bit)\n')) as tool:
            calculated = check.calculated_rpm_requirements(entries)
        self.assertEqual(calculated, 'libc.so.6()(64bit)')
        self.assertEqual([Path(call.kwargs['input'].strip()).name for call in tool.call_args_list],
                         ['omabot', 'omabotd', 'omabot-desktop'])
        invalid = [(*entry[:5], b'no es ELF') if entry[0].endswith('/omabotd') else entry for entry in entries]
        with tempfile.TemporaryDirectory() as tmp, self.assertRaises(ValueError):
            check.extracted_binaries(invalid, Path(tmp))

    def test_debian_dependencies_must_match_the_calculated_elf_dependencies(self):
        check.check_deb_dependencies('libc6 (>= 2.36), libgtk-3-0', 'libgtk-3-0, libc6 (>= 2.36)')
        for declared in ('', 'libc6 (>= 2.36)', 'libc6 (>= 2.36), libgtk-3-0, extra',
                         'libc6 (>= 2.36), libgtk-3-0, libgtk-3-0'):
            with self.assertRaises(ValueError):
                check.check_deb_dependencies(declared, 'libc6 (>= 2.36), libgtk-3-0')

        def control_tar(control):
            data = io.BytesIO()
            with tarfile.open(fileobj=data, mode='w') as archive:
                member = tarfile.TarInfo('./control')
                member.size = len(control)
                archive.addfile(member, io.BytesIO(control))
            return data.getvalue()

        self.assertEqual(check.deb_control(control_tar(b'Package: omabot\nDepends: libc6\n')), 'libc6')
        for control in (b'Package: omabot\n', b'Package: omabot\nDepends: libc6\nDepends: extra\n'):
            with self.assertRaises(ValueError):
                check.deb_control(control_tar(control))

    def test_skip_dependency_recalculation_still_validates_declarations(self):
        for kind in ('deb', 'rpm'):
            with self.subTest(kind=kind), \
                 patch.object(sys, 'argv', ['check', '--sin-recalcular-dependencias', f'package.{kind}']), \
                 patch.object(check, 'run', return_value=b''), \
                 patch.object(check, 'check_entries'), \
                 patch.object(check, 'extracted_binaries'), \
                 patch.object(check.build_linux_packages, 'deb_dependencies') as deb_calc, \
                 patch.object(check, 'calculated_rpm_requirements') as rpm_calc, \
                 patch.object(check, 'deb_control', return_value='libc6,') if kind == 'deb' else \
                 patch.object(check, 'cpio_entries', return_value=[]), \
                 patch.object(check.tarfile, 'open') if kind == 'deb' else \
                 patch.object(check, 'rpm_metadata', return_value=[]):
                with self.assertRaises(ValueError):
                    check.main()
                deb_calc.assert_not_called()
                rpm_calc.assert_not_called()

    def test_skip_dependency_recalculation_accepts_valid_declarations(self):
        for kind in ('deb', 'rpm'):
            with self.subTest(kind=kind), \
                 patch.object(sys, 'argv', ['check', '--sin-recalcular-dependencias', f'package.{kind}']), \
                 patch.object(check, 'run', return_value=b'libc.so.6()(64bit)\n'), \
                 patch.object(check, 'check_entries'), \
                 patch.object(check, 'check_scripts'), \
                 patch.object(check, 'check_rpm_capabilities'), \
                 patch.object(check, 'extracted_binaries') as binaries, \
                 patch.object(check.build_linux_packages, 'deb_dependencies') as deb_calc, \
                 patch.object(check, 'calculated_rpm_requirements') as rpm_calc, \
                 patch.object(check, 'deb_control', return_value='libc6 (>= 2.36)') if kind == 'deb' else \
                 patch.object(check, 'cpio_entries', return_value=[]), \
                 patch.object(check.tarfile, 'open') if kind == 'deb' else \
                 patch.object(check, 'rpm_metadata', return_value=[]):
                check.main()
                binaries.assert_called_once()
                deb_calc.assert_not_called()
                rpm_calc.assert_not_called()

    def test_inspection_rejects_session_and_home_scripts(self):
        check.check_scripts('')
        for script in ('#!/bin/sh\nupdate-desktop-database /usr/share/applications',
                       'systemctl --user enable omabotd', 'rm -rf "$HOME/omabot"',
                       'find /home -name omabot', 'sudo service omabotd restart'):
            with self.assertRaises(ValueError):
                check.check_scripts(script)

    def test_stage_uses_only_required_regular_files(self):
        version = '1.2.3'
        prefix = f'omabot-{version}-linux-x86_64/'
        sources = list(build.release.BINARIES) + ['LICENSE', 'NOTICE'] + [
            f'apps/desktop/src-tauri/icons/{name}' for name in build.ICONS]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / 'release.tar.gz'
            with tarfile.open(archive, 'w:gz') as tar:
                for source in sources + ['ignored-file']:
                    info = tarfile.TarInfo(prefix + source)
                    info.size = 4
                    tar.addfile(info, io.BytesIO(b'test'))
            build.stage(archive, root / 'stage', version)
            staged = {f'/{path.relative_to(root / "stage").as_posix()}'
                      for path in (root / 'stage').rglob('*') if path.is_file()}
            self.assertEqual(staged, check.FILES)
            self.assertEqual((root / 'stage/usr/bin/omabot').stat().st_mode & 0o777, 0o755)
            self.assertEqual((root / 'stage/usr/lib/systemd/user/omabotd.service').stat().st_mode & 0o777, 0o644)
            for mask in (0o077, 0o002):
                previous = os.umask(mask)
                try:
                    destination = root / f'stage-{mask}'
                    build.stage(archive, destination, version)
                finally:
                    os.umask(previous)
                for directory in (destination, *(p for p in destination.rglob('*') if p.is_dir())):
                    self.assertEqual(directory.stat().st_mode & 0o777, 0o755)
            with self.assertRaises(ValueError):
                build.stage(archive, root / 'other', '1.2.4')

    def test_missing_tool_fails_without_installing_it(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(build.shutil, 'which', return_value=None):
            with self.assertRaisesRegex(ValueError, 'Falta dpkg-deb'):
                build.package(Path(tmp) / 'missing.tar.gz', Path(tmp) / 'out', 'deb', '1.2.3')
            self.assertFalse((Path(tmp) / 'out').exists())

    def test_debian_dependencies_are_derived_from_all_three_binaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with patch.object(build.subprocess, 'run', return_value=SimpleNamespace(
                    stdout='shlibs:Depends=libc6 (>= 2.36), libgtk-3-0\n')) as tool:
                self.assertEqual(build.deb_dependencies(root, root / 'payload'),
                                 'libc6 (>= 2.36), libgtk-3-0')
            command = tool.call_args.args[0]
            self.assertEqual([Path(path).name for path in command[2:]], list(build.release.BINARIES))

    def test_version_comparison_rejects_downgrades(self):
        with patch.object(install.subprocess, 'run', return_value=SimpleNamespace(returncode=1)) as compare:
            self.assertFalse(install.newer('deb', '2', '1'))
            self.assertEqual(compare.call_args.args[0], ['dpkg', '--compare-versions', '2', 'lt', '1'])
        with patch.object(install, 'output', return_value='1'):
            self.assertFalse(install.newer('rpm', '0:2.0-1', '0:1.0-1'))
        self.assertTrue(install.newer('rpm', '0:2.0-1', '1:1.0-1'))
        with self.assertRaises(ValueError):
            install.newer('rpm', '0:1.0"-1', '0:2.0-1')

    def test_only_confirmed_absence_allows_a_package_installation(self):
        cases = [
            ('deb', 0, 'install ok installed', '', False),
            ('deb', 0, 'hold ok installed', '', False),
            ('deb', 0, 'deinstall ok config-files', '', False),
            ('deb', 0, 'install reinstreq half-configured', '', False),
            ('deb', 1, '', 'error de base de datos', False),
            ('deb', 1, '', 'dpkg-query: no packages found matching omabot', True),
            ('rpm', 0, 'omabot-1', '', False),
            ('rpm', 1, '', 'error de base de datos', False),
            ('rpm', 1, 'package omabot is not installed', '', True),
        ]
        for kind, code, stdout, stderr, allowed in cases:
            with self.subTest(kind=kind, stdout=stdout, stderr=stderr), \
                 patch.object(install.subprocess, 'run', return_value=SimpleNamespace(
                     returncode=code, stdout=stdout, stderr=stderr)), \
                 patch.object(install, 'run') as installer:
                try:
                    install.require_absent(kind, 'omabot')
                    install.run('instalar')
                except RuntimeError:
                    pass
                self.assertEqual(installer.called, allowed)

    def test_main_never_installs_when_package_state_is_uncertain(self):
        cases = [('deb', 0, 'hold ok installed', ''),
                 ('deb', 0, 'deinstall ok config-files', ''),
                 ('deb', 1, '', 'database error'),
                 ('rpm', 1, '', 'database error')]
        with tempfile.TemporaryDirectory() as tmp:
            for kind, code, stdout, stderr in cases:
                with self.subTest(kind=kind, stdout=stdout, stderr=stderr):
                    old = Path(tmp) / f'old.{kind}'
                    new = Path(tmp) / f'new.{kind}'
                    old.touch()
                    new.touch()
                    with patch.object(install.os, 'geteuid', return_value=0), \
                         patch.object(sys, 'argv', ['test', '--maquina-desechable', str(old), str(new)]), \
                         patch.object(install, 'output', return_value='omabot'), \
                         patch.object(install.subprocess, 'run', return_value=SimpleNamespace(
                             returncode=code, stdout=stdout, stderr=stderr)), \
                         patch.object(install, 'run') as command:
                        with self.assertRaises(RuntimeError):
                            install.main()
                        self.assertTrue(all(call.args[0] == 'python3' for call in command.call_args_list))

    def test_rpm_installations_use_dnf_with_absolute_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            old, new = (Path(tmp) / name for name in ('old.rpm', 'new.rpm'))
            old.touch()
            new.touch()
            daemon = MagicMock()
            daemon.poll.return_value = None
            database = MagicMock()
            database.__enter__.return_value.execute.return_value.fetchone.return_value = (1,)
            result = SimpleNamespace(stdout='PaquetePrueba', stderr='La CLI es distinta')
            with patch.object(sys, 'argv', ['test', '--maquina-desechable', str(old), str(new)]), \
                 patch.object(install.os, 'geteuid', return_value=0), \
                 patch.object(install, 'output', return_value='omabot'), \
                 patch.object(install, 'require_absent'), patch.object(install, 'newer', return_value=True), \
                 patch.object(install, 'run', return_value=result) as command, \
                 patch.object(install, 'start_daemon', return_value=daemon), \
                 patch.object(install, 'stop_daemon'), patch.object(install, 'check_embedded_web'), \
                 patch.object(install.sqlite3, 'connect', return_value=database), \
                 contextlib.redirect_stdout(io.StringIO()) as output:
                install.main()
            self.assertIn('Instalación, actualización y retirada comprobadas', output.getvalue())
            dnf = [item for item in command.call_args_list if item.args[0] == 'dnf']
            self.assertEqual(dnf, [call('dnf', 'install', '-y', str(old.resolve())),
                                   call('dnf', 'install', '-y', str(new.resolve())),
                                   call('dnf', 'install', '-y', str(new.resolve()))])

    def test_rpm_installation_stops_on_dnf_rejection(self):
        with tempfile.TemporaryDirectory() as tmp:
            old, new = (Path(tmp) / name for name in ('old.rpm', 'new.rpm'))
            old.touch()
            new.touch()

            def reject_dnf(*args, **kwargs):
                if args[0] == 'dnf':
                    raise subprocess.CalledProcessError(1, args)

            with patch.object(sys, 'argv', ['test', '--maquina-desechable', str(old), str(new)]), \
                 patch.object(install.os, 'geteuid', return_value=0), \
                 patch.object(install, 'output', return_value='omabot'), \
                 patch.object(install, 'require_absent'), patch.object(install, 'newer', return_value=True), \
                 patch.object(install, 'run', side_effect=reject_dnf) as command, \
                 patch.object(install, 'start_daemon') as start:
                with self.assertRaises(subprocess.CalledProcessError):
                    install.main()
                self.assertEqual([item for item in command.call_args_list if item.args[0] == 'dnf'],
                                 [call('dnf', 'install', '-y', str(old.resolve()))])
                start.assert_not_called()

    def test_existing_destination_symlink_never_changes_its_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / 'out'
            out.mkdir()
            witness = root / 'outside'
            witness.write_text('conservar')

            def fake_stage(_archive, destination, _version):
                destination.mkdir()
                destination.chmod(0o755)

            def fake_run(command, **_kwargs):
                if command[0] == 'dpkg-deb':
                    payload = Path(command[-2])
                    self.assertEqual((payload / 'DEBIAN').stat().st_mode & 0o777, 0o755)
                    self.assertEqual((payload / 'DEBIAN/control').stat().st_mode & 0o777, 0o644)
                    Path(command[-1]).write_bytes(b'deb')
                else:
                    topdir = Path(command[command.index('--define') + 1].split(' ', 1)[1])
                    target = topdir / 'RPMS/x86_64/omabot-1.2.3-1.x86_64.rpm'
                    target.parent.mkdir()
                    target.write_bytes(b'rpm')

            with patch.object(build.shutil, 'which', return_value='/usr/bin/tool'), \
                 patch.object(build, 'stage', side_effect=fake_stage), \
                 patch.object(build, 'deb_dependencies', return_value='libc6'), \
                 patch.object(build.subprocess, 'run', side_effect=fake_run):
                for kind, name in [('deb', 'omabot_1.2.3_amd64.deb'),
                                   ('rpm', 'omabot-1.2.3-1.x86_64.rpm')]:
                    (out / name).symlink_to(witness)
                    with self.assertRaises(FileExistsError):
                        build.package(root / 'unused', out, kind, '1.2.3')
                    self.assertEqual(witness.read_text(), 'conservar')
                    (out / name).unlink()
                    for mask in (0o077, 0o002):
                        previous = os.umask(mask)
                        try:
                            result = build.package(root / 'unused', out, kind, '1.2.3')
                        finally:
                            os.umask(previous)
                        self.assertEqual(result.stat().st_mode & 0o777, 0o644)
                        result.unlink()

    def check_real_package_modes_with_two_umasks(self, kind):
        version = '1.2.3'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / 'release.tar.gz'
            prefix = f'omabot-{version}-linux-x86_64/'
            sources = list(build.release.BINARIES) + ['LICENSE', 'NOTICE'] + [
                f'apps/desktop/src-tauri/icons/{name}' for name in build.ICONS]
            with tarfile.open(archive, 'w:gz') as tar:
                for source in sources:
                    data = Path('/usr/bin/true').read_bytes() if source in build.release.BINARIES else b'fixture'
                    info = tarfile.TarInfo(prefix + source)
                    info.size = len(data)
                    tar.addfile(info, io.BytesIO(data))
            for mask in (0o077, 0o002):
                previous = os.umask(mask)
                try:
                    result = build.package(archive, root / f'out-{mask}', kind, version)
                finally:
                    os.umask(previous)
                self.assertEqual(result.stat().st_mode & 0o777, 0o644)
                subprocess.run([sys.executable, '-B', str(ROOT / 'scripts/check_linux_package.py'), str(result)], check=True)
                subprocess.run([sys.executable, '-B', str(ROOT / 'scripts/check_linux_package.py'),
                                '--sin-recalcular-dependencias',
                                str(result)], check=True)

    @unittest.skipUnless(all(shutil.which(t) for t in ('dpkg-deb', 'dpkg-shlibdeps')), 'faltan herramientas Debian')
    def test_real_deb_modes_with_two_umasks(self):
        self.check_real_package_modes_with_two_umasks('deb')

    @unittest.skipUnless(all(shutil.which(t) for t in ('rpmbuild', 'rpm', 'rpm2cpio')), 'faltan herramientas RPM')
    def test_real_rpm_modes_with_two_umasks(self):
        self.check_real_package_modes_with_two_umasks('rpm')


if __name__ == '__main__':
    unittest.main()
