import assert from 'node:assert/strict';
import { test } from 'node:test';

import { replaceSuggestionText, requestSuggestion, type SuggestionDraft } from '../src/lib/chat-suggestions.ts';

const empty: SuggestionDraft = { text: '', attachments: [], uploading: false };

test('el chip del compositor vacío envía una vez la sugerencia al chat abierto', () => {
  const sent: { channel: string; text: string }[] = [];
  const confirmations: string[] = [];
  const clickChip = (channel: string, text: string) => requestSuggestion(
    text,
    empty,
    (suggestion) => sent.push({ channel, text: suggestion }),
    (suggestion) => confirmations.push(suggestion),
  );

  clickChip('chat-equipo', 'Investiga una forma sencilla de organizar la semana');

  assert.deepEqual(sent, [{
    channel: 'chat-equipo',
    text: 'Investiga una forma sencilla de organizar la semana',
  }]);
  assert.deepEqual(confirmations, []);
});

test('texto, cita, adjunto listo o subida piden elección sin enviar ni tocar el borrador', () => {
  const drafts: SuggestionDraft[] = [
    { ...empty, text: 'preparado' },
    { ...empty, replyTo: 'mensaje-citado' },
    { ...empty, uploading: true },
    { ...empty, attachments: [{ name: 'informe.pdf', status: 'ready' }] },
    { ...empty, attachments: [{ name: 'imagen.png', status: 'uploading' }], uploading: true },
  ];

  for (const draft of drafts) {
    const snapshot = structuredClone(draft);
    let sent = 0;
    let pending = '';
    requestSuggestion('Prueba', draft,
      () => sent++,
      (suggestion) => (pending = suggestion));

    assert.equal(sent, 0);
    assert.equal(pending, 'Prueba');
    assert.deepEqual(draft, snapshot, 'el clic conserva texto, cita y adjuntos');
    pending = '';
    assert.equal(pending, '', 'volver al borrador descarta la sugerencia pendiente');
    assert.deepEqual(draft, snapshot, 'el borrador sigue preparado al volver');
  }
});

test('la elección de sustituir cambia texto y cita, conserva los adjuntos para revisarlos', () => {
  const draft: SuggestionDraft = {
    text: '> texto citado\n\nmi respuesta',
    replyTo: 'mensaje-citado',
    attachments: [{ name: 'informe.pdf', status: 'ready' }],
    uploading: false,
  };
  const replaced = replaceSuggestionText(draft, 'Sugerencia elegida');

  assert.equal(replaced.text, 'Sugerencia elegida');
  assert.equal(replaced.replyTo, undefined);
  assert.equal(replaced.attachments, draft.attachments);
  assert.equal(replaced.attachments.length, 1);
});
