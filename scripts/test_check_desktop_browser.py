import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch


SCRIPT = Path(__file__).with_name('check-desktop-browser.sh')


class BrowserTempTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.tools = self.root / 'bin'
        self.tools.mkdir()
        self.long_tmp = self.root / ('x' * 110)
        self.long_tmp.mkdir()
        self.log = self.root / 'calls'
        self.env = dict(os.environ, TMPDIR=str(self.long_tmp),
                        PATH=f'{self.tools}:/usr/bin:/bin', TEST_LOG=str(self.log),
                        OMABOT_BROWSER_OMISSIONS=str(self.root / 'omissions'))

    def short_base(self, suffix=''):
        for base in ('/tmp', os.environ.get('XDG_RUNTIME_DIR', '')):
            if not base.startswith('/') or len(os.fsencode(base)) + 9 > 18:
                continue
            try:
                directory = tempfile.TemporaryDirectory(prefix='ob', dir=base)
            except OSError:
                continue
            if len(os.fsencode(directory.name + suffix)) > 18:
                directory.cleanup()
                continue
            self.addCleanup(directory.cleanup)
            return directory.name
        self.skipTest('No hay base temporal corta escribible para esta prueba')

    def double(self, name, body):
        path = self.tools / name
        path.write_text('#!/bin/bash\nset -eu\n' + body + '\n')
        path.chmod(0o700)

    def run_script(self, *args, runtime=''):
        return subprocess.run(['bash', str(SCRIPT), runtime, *args], cwd=self.root, env=self.env,
                              text=True, capture_output=True, check=False, timeout=5)

    def test_long_tmpdir_is_private_and_cleaned_even_on_failure(self):
        runtime = self.short_base()
        self.double('npm', 'printf "%s\\n" "$TMPDIR" >> "$TEST_LOG"\n'
                    'stat -c "%a" "$TMPDIR" >> "$TEST_LOG"\nexit "${TEST_EXIT:-0}"')
        for status in (0, 7):
            with self.subTest(status=status):
                self.env['TEST_EXIT'] = str(status)
                result = self.run_script(runtime=runtime)
                self.assertEqual(result.returncode, status, result.stderr)
                temp, mode = self.log.read_text().splitlines()[-2:]
                self.assertLessEqual(len(os.fsencode(temp)), 27)
                self.assertEqual(mode, '700')
                self.assertFalse(Path(temp).exists())
                self.assertTrue(self.long_tmp.is_dir())

    def test_no_short_directory_runs_real_selector_and_propagates_failures(self):
        scripts = self.root / 'scripts'
        scripts.mkdir()
        for name in ('check-desktop-browser.sh', 'check-desktop-light.py'):
            shutil.copyfile(SCRIPT.parent / name, scripts / name)
        desktop = self.root / 'apps' / 'desktop'
        tests = desktop / 'tests'
        tests.mkdir(parents=True)
        (tests / 'ordinary.test.ts').write_text('ordinary')
        (tests / 'mixed.test.ts').write_text("spawnSync('chromium', []);")
        (tests / 'view.browser.ts').write_text("spawnSync('chromedriver', []);")
        self.double('mktemp', 'exit 1')
        self.double('node', 'printf "%s\\n" "$@" > "$TEST_LOG"\nexit "$TEST_EXIT"')
        self.env['OMABOT_BROWSER_OMISSIONS'] = str(self.root / 'omissions')
        for status in (0, 9):
            self.env['TEST_EXIT'] = str(status)
            result = subprocess.run(['bash', str(scripts / SCRIPT.name), ''], cwd=desktop,
                                    env=self.env, text=True, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, status, result.stderr)
            self.assertIn('tests/ordinary.test.ts', self.log.read_text())
            self.assertNotIn('tests/mixed.test.ts', self.log.read_text())
            self.assertIn('Omitido: tests/mixed.test.ts', result.stdout)
            self.assertIn('Omitido: tests/view.browser.ts', result.stdout)
            self.assertIn('Se omiten 2 ficheros', result.stdout)
            self.assertIn('Se omiten 2 ficheros', (self.root / 'omissions').read_text())

    def test_selected_node_failure_is_propagated(self):
        runtime = self.short_base()
        self.double('node', 'printf "%s\\n" "$@" > "$TEST_LOG"\nexit 7')
        result = self.run_script('--selected', 'tests/mixed.test.ts', runtime=runtime)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertEqual(self.log.read_text().splitlines()[-1], 'tests/mixed.test.ts')

    def test_child_inherits_locale_without_changes(self):
        runtime = self.short_base()
        self.double('npm', 'printf "%s\\n" "${LC_ALL-<sin definir>}" > "$TEST_LOG"')
        for locale in ('C.UTF-8', None):
            with self.subTest(locale=locale):
                if locale is None:
                    self.env.pop('LC_ALL', None)
                else:
                    self.env['LC_ALL'] = locale
                result = self.run_script(runtime=runtime)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.log.read_text().strip(), locale or '<sin definir>')

    def test_fifo_runtime_does_not_block(self):
        root = self.short_base('/f')
        fifo = Path(root) / 'f'
        os.mkfifo(fifo)
        self.double('mktemp', 'exit 1')
        result = self.run_script('--selected', 'tests/example.browser.ts', runtime=str(fifo))
        self.assertEqual(result.returncode, 0)
        self.assertIn('sin carpeta temporal corta permitida', result.stdout.lower())

    def test_denied_short_base_skips_only_tests_that_need_it(self):
        with patch.dict(os.environ, {'XDG_RUNTIME_DIR': ''}), \
             patch('tempfile.TemporaryDirectory', side_effect=PermissionError):
            with self.assertRaises(unittest.SkipTest):
                self.short_base()
        self.test_no_short_directory_runs_real_selector_and_propagates_failures()

    def test_short_base_checks_actual_length_and_fifo_suffix(self):
        too_long = Mock(name='/12345678901234567')
        too_long.name = '/12345678901234567'
        valid = Mock()
        valid.name = '/run/ob/short'
        with patch.dict(os.environ, {'XDG_RUNTIME_DIR': '/run/ob'}), \
             patch('tempfile.TemporaryDirectory', side_effect=[too_long, valid]):
            self.assertEqual(self.short_base('/f'), valid.name)
        too_long.cleanup.assert_called_once()

    def test_selected_without_short_base_records_omission(self):
        self.double('mktemp', 'exit 1')
        result = self.run_script('--selected', 'tests/example.browser.ts')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Se omiten 1 ficheros', (self.root / 'omissions').read_text())

    def test_parent_omission_report_is_not_modified(self):
        parent_report = self.root / 'parent-report'
        parent_report.write_text('control principal\n')
        with patch.dict(os.environ, {'OMABOT_BROWSER_OMISSIONS': str(parent_report)}):
            inner = BrowserTempTests('test_selected_without_short_base_records_omission')
            result = unittest.TestResult()
            inner.run(result)
        self.assertTrue(result.wasSuccessful(), result.errors or result.failures)
        self.assertEqual(parent_report.read_text(), 'control principal\n')

if __name__ == '__main__':
    unittest.main()
