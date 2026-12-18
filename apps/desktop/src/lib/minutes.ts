export type MinutesStatus = 'accepted' | 'pending' | 'rejected';

export interface MinutesEntry {
  status: MinutesStatus;
  text: string;
  owner?: string;
  due_date?: string;
  line_start: number;
  line_end: number;
  excerpt: string;
}

export interface MinutesDraft {
  source: string;
  version: string;
  source_text: string;
  partial_transcript: boolean;
  entries: MinutesEntry[];
}

/** Solo reconoce etiquetas explícitas. El contenido citado nunca se ejecuta ni se interpreta. */
export async function parseTextMinutes(source: string, text: string): Promise<MinutesDraft> {
  const lines = text.split(/\r?\n/);
  const entries: MinutesEntry[] = [];
  let partial = !text.trim();
  lines.forEach((line, index) => {
    const match = /^\s*(ACUERDO|PENDIENTE):\s*(.*)\s*$/i.exec(line);
    if (!match) {
      if (line.trim()) partial = true;
      return;
    }
    const content = match[2].trim();
    if (!content) {
      partial = true;
      return;
    }
    entries.push({
      status: match[1].toUpperCase() === 'ACUERDO' ? 'accepted' : 'pending',
      text: content,
      line_start: index + 1,
      line_end: index + 1,
      excerpt: line,
    });
  });
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  const hash = Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
  return {
    source: source.trim() || 'acta-pegada.txt',
    version: `sha256:${hash}`,
    source_text: text,
    partial_transcript: partial,
    entries,
  };
}

export function chooseMinutesEntry(entries: MinutesEntry[], index: number, status: MinutesStatus) {
  return entries.map((entry, current) => current === index ? { ...entry, status } : entry);
}
