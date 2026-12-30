import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch


SPEC = importlib.util.spec_from_file_location('desktop_light',
                                              Path(__file__).with_name('check-desktop-light.py'))
light = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(light)


class DesktopLightTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.tests = self.root / 'apps/desktop/tests'
        self.tests.mkdir(parents=True)
        (self.tests / 'unit.test.ts').write_text("test('uno', () => {});\n")
        (self.tests / 'mixed.test.ts').write_text("spawnSync('chromium', []);\n")
        (self.tests / 'view.browser.ts').write_text("spawn('chromedriver', []);\n")
        self.tracked = b''
        self.new = b''
        self.calls = []
        self.exit_code = 0

    def run_double(self, command, **kwargs):
        self.calls.append(command)
        if command[:2] == ['git', 'merge-base']:
            return SimpleNamespace(stdout=b'abc123\n', returncode=0)
        if command[:2] == ['git', 'diff']:
            return SimpleNamespace(stdout=self.tracked, returncode=0)
        if command[:2] == ['git', 'ls-files']:
            return SimpleNamespace(stdout=self.new, returncode=0)
        return SimpleNamespace(stdout=b'', returncode=self.exit_code)

    def run_light(self):
        with patch.object(light.subprocess, 'run', side_effect=self.run_double):
            return light.main('', self.root)

    def test_no_desktop_changes_runs_units_and_omits_mixed_and_browser(self):
        self.assertEqual(self.run_light(), 0)
        commands = [c for c in self.calls if c[0] in ('node', 'bash')]
        self.assertEqual(len(commands), 1)
        self.assertIn('tests/unit.test.ts', commands[0])
        self.assertNotIn('tests/mixed.test.ts', commands[0])
        self.assertNotIn('tests/view.browser.ts', commands[0])

    def test_changed_tests_including_untracked_are_selected_once(self):
        self.tracked = b'apps/desktop/tests/mixed.test.ts\0apps/desktop/tests/view.browser.ts\0'
        self.new = b'apps/desktop/tests/view.browser.ts\0'
        self.assertEqual(self.run_light(), 0)
        browser = [c for c in self.calls if c[0] == 'bash'][0]
        self.assertEqual(browser.count('tests/view.browser.ts'), 1)
        self.assertIn('tests/mixed.test.ts', browser)
        git_diff = [c for c in self.calls if c[:2] == ['git', 'diff']][0]
        self.assertIn('abc123', git_diff)
        self.assertNotIn('HEAD', git_diff)

    def test_component_change_does_not_select_browser_files(self):
        self.tracked = b'apps/desktop/src/lib/Ficticio.svelte\0'
        self.assertEqual(self.run_light(), 0)
        self.assertFalse(any(c[0] == 'bash' for c in self.calls))

    def test_counts_are_reported_separately_and_failures_propagate(self):
        self.tracked = b'apps/desktop/tests/mixed.test.ts\0'
        with patch('builtins.print') as output:
            self.exit_code = 7
            self.assertEqual(self.run_light(), 7)
        lines = [str(c.args[0]) for c in output.call_args_list]
        self.assertIn('1 ficheros sin navegador y 1 con navegador seleccionados; 1 omitidos.',
                      lines[0])
        self.assertIn('Omitido: tests/view.browser.ts', '\n'.join(lines))
        self.assertFalse(any(c[0] == 'bash' for c in self.calls))

    def test_failed_base_lookup_fails_instead_of_skipping_tests(self):
        with patch.object(light.subprocess, 'run', side_effect=subprocess.CalledProcessError(1, 'git')):
            self.assertEqual(light.main('', self.root), 1)


if __name__ == '__main__':
    unittest.main()
