export type ChromiumRun = {
  error?: { code?: string };
  status: number | null;
  stderr?: string | null;
  stdout?: string | null;
};

export function chromiumUnavailable(run: ChromiumRun): boolean {
  if (run.error?.code === 'ENOENT') return true;
  return run.status === null && run.error?.code === 'EPERM'
    && (run.stderr ?? '').includes('setsockopt: Operation not permitted');
}

export function chromiumTitle(stdout?: string | null): string {
  return stdout?.match(/<title>(.*?)<\/title>/)?.[1] ?? '(vacío)';
}

export function chromiumFailure(run: ChromiumRun): string {
  return [
    `Chromium no terminó correctamente (${run.error?.code ?? 'sin código'}); título: ${chromiumTitle(run.stdout)}`,
    run.stderr ?? '',
  ].join('\n');
}
