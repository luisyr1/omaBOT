<script lang="ts">
  // Decisiones de la persona con componentes reales y datos ficticios. `?view=`: chat, inbox (en
  // el panel), bandeja (a toda la ventana), panel o editor. La API responde aquí y apunta cada decisión en `window.__decisions.calls`.
  import AgentEditor from '../../src/lib/AgentEditor.svelte';
  import Chat from '../../src/lib/Chat.svelte';
  import InboxView from '../../src/lib/InboxView.svelte';
  import RightPanel from '../../src/lib/RightPanel.svelte';
  import { api } from '../../src/lib/api';
  import { languagePreference } from '../../src/lib/i18n';
  import { farewell } from '../../src/lib/motion';
  import { store } from '../../src/lib/store.svelte';
  import type { AttentionItem, Bot, Question } from '../../src/lib/types';

  const view = new URLSearchParams(location.search).get('view') ?? 'chat';
  const bot = { id: 'coordi', name: 'Coordi', engine: 'fake', is_front: true, mascot_seed: 1, created_at_ms: 0,
    mascot: { kind: 'gota', material: 'solido', eyes: 'puntos', gaze: 'frente', color: '#9ece6a', accessory: 'headset' } } as unknown as Bot;
  store.bots = [bot];
  store.channels = [{ id: 'general', name: 'general', created_at_ms: 0 }];
  store.current = 'general';
  store.view = { kind: 'chat' };
  store.connection = { state: 'connected', socket: 'prueba', capabilities: ['bot_update_checked', 'bot_update_composite'] };
  store.status = { bots: 1 } as typeof store.status;
  store.teamLoad = 'ready';
  store.engines = { engines: [], default_engine: 'fake', checked_at_ms: 0 };
  store.loadLastUsage = async () => {};
  store.messages.general = Array.from({ length: 30 }, (_, i) => ({ id: `m${i}`, channel_id: 'general', bot_id: 'coordi',
    text: `Mensaje ${i}`, created_at_ms: Date.now() - (60 - i) * 60_000, streaming: false, attachments: [] }));

  const calls: string[] = [];
  let mode: 'ok' | 'gone' | 'fail' = 'ok';
  let pending: Question[] = [];
  let items: AttentionItem[] = [];
  /** Decide una petición: la quita de lo pendiente, como omabotd. */
  const decide = (what: string, ref: string) => async () => {
    calls.push(`${what}:${ref}`);
    await new Promise((resolve) => setTimeout(resolve, 30));
    if (mode === 'fail') throw new Error('el servicio no respondió a tiempo y no se sabe por qué; se ha intentado durante varios segundos');
    pending = pending.filter((q) => q.id !== ref);
    items = items.filter((item) => item.ref_id !== ref);
    if (mode === 'gone') throw new Error('la pregunta ya no está pendiente');
  };
  const fake = api as unknown as Record<string, (...args: any[]) => Promise<unknown>>;
  fake.answerQuestion = (id: string, text: string) => decide(text, id)();
  fake.react = async (id: string, emoji: string) => { await decide(emoji, id)(); return { reactions: [] }; };
  for (const name of ['acceptProfileProposal', 'sendDraft', 'dismissAttention', 'approveMerge']) fake[name] = (id: string) => decide(name, id)();
  fake.sendMessage = async (_channel: string, text: string) => { calls.push(`mensaje:${text}`); return { delivery: 'started', reply_id: 'r', bot_id: 'coordi' }; };
  fake.listQuestions = async () => pending;
  fake.attention = async () => ({ count: items.length, items, unread: [] });
  fake.listDrafts = async () => ['draft-1', 'draft-2'].map((id) => ({ id, kind: 'issue', title: `Borrador ${id}`, body: 'Texto', target: 'ejemplo/web', state: 'open', bot_id: 'coordi', created_at_ms: 0, origin: 'event' }));
  fake.mergeReadiness = async () => ({ task_id: 't', repo: 'o/r', pr_number: 7, pr_url: 'https://forja.example/7', pr_title: 'Cambio', head: 'rama', base: 'main', head_sha: 'abc1234',
    draft: false, merged: false, open: true, ci: 'success', conflicts: false, changes_requested: false, ready: true });
  let releaseReadiness: (() => void) | undefined;
  let waitingReadiness = false;
  fake.provideSecret = (id: string) => decide('secreto', id)();
  fake.getBotFiles = async () => ['SOUL.md', 'AGENTS.md'].map(name => ({ name, content: '', exists: false, max_bytes: 16384, path: '' }));
  fake.getBotEditSnapshot = async () => ({ bot, files: ['SOUL.md', 'AGENTS.md'].map(name => ({ name, content: '', exists: false, max_bytes: 16384, path: '' })) });
  fake.updateBot = async (_id: string, spec: unknown) => { Object.assign(window, { __saved: spec }); return bot; };
  store.saveAgent = (async (_id: string, spec: unknown) => { Object.assign(window, { __saved: spec }); return bot; }) as unknown as typeof store.saveAgent;
  store.openBot = (async () => true) as unknown as typeof store.openBot;

  const permission = (id: string, risk = 'low'): Question => ({ id, bot_id: 'coordi', channel_id: 'general', question: 'Permiso', options: ['Permitir', 'Denegar'],
    on_expiry: 'Denegar', urgency: 'normal', state: 'pending', created_at_ms: 0, approval: { action: 'abrir', scope: id },
    explain: { tool: 'Web', request: `https://ejemplo.test/${id}`, summary: `Abre ${id}`, risk, effect: 'internet' } }) as unknown as Question;
  const yesNo = (id: string): Question => ({ id, bot_id: 'coordi', channel_id: 'general', question: `¿Seguimos con ${id}?`, options: ['Sí', 'No'], urgency: 'normal', state: 'pending', created_at_ms: 0 });
  const item = (kind: string, id: string, more: Partial<AttentionItem> = {}): AttentionItem =>
    ({ key: `${kind}:${id}`, kind, title: `Petición ${id}`, bot_id: 'coordi', ref_id: id, urgency: 'normal', created_at_ms: 0, ...more });

  function show(questions: Question[], next: AttentionItem[] = []) {
    calls.length = 0;
    mode = 'ok';
    pending = questions;
    items = next;
    store.questions = questions;
    store.attention = next;
    store.attentionLoad = { kind: 'ready' };
  }
  Object.assign(window, { __decisions: {
    calls,
    language: (value: 'es' | 'en') => languagePreference.set(value),
    movePrHead() {
      items = items.map((item) => item.kind === 'pr_ready' ? { ...item, head_sha: 'def5678' } : item);
      store.attention = items;
    },
    replacePrHead() {
      const previous = fake.mergeReadiness;
      fake.mergeReadiness = async () => {
        const old = await previous() as Record<string, unknown>;
        waitingReadiness = true;
        await new Promise<void>((resolve) => { releaseReadiness = resolve; });
        waitingReadiness = false;
        return { ...old, head_sha: 'def5678' };
      };
      items = items.map((item) => item.kind === 'pr_ready'
        ? { ...item, key: 'pr_ready:t:def5678', head_sha: 'def5678' } : item);
      store.attention = items;
    },
    readinessWaiting: () => waitingReadiness,
    releaseReadiness: () => releaseReadiness?.(),
    /** Como `permissions`, y además se pueden conceder para la sesión. */
    grantable(...risks: string[]) { show(risks.map((risk, i) => ({ ...permission(`p${i + 1}`, risk), grantable: true }))); },
    approvals(...risks: string[]) {
      const asked = risks.map((risk, i) => ({ ...permission(`p${i + 1}`, risk), grantable: true }) as Question);
      show(asked, asked.map(({ id }) => item('approval', id, { key: `question:${id}`, options: ['Permitir', 'Denegar'], grantable: true })));
    },
    permissions(...risks: string[]) { show(risks.map((risk, i) => permission(`p${i + 1}`, risk))); },
    yesNo() { show([yesNo('q1')]); },
    secret() { show([{ ...yesNo('s1'), options: [], secret: { name: 'NOTAS_TOKEN' } } as unknown as Question]); },
    /** omabotd responderá que otro cliente ya la resolvió. */
    resolvedElsewhere() { mode = 'gone'; },
    /** La respuesta no sale: la petición sigue pendiente. */
    failing(on: boolean) { mode = on ? 'fail' : 'ok'; },
    inbox(kind: 'proposal' | 'question' | 'draft' | 'pr') {
      const two = [`${kind}-1`, `${kind}-2`];
      show(kind === 'question' ? two.map(yesNo) : [], kind === 'pr'
        ? [item('pr_ready', 't', { key: 'pr_ready:t:abc1234', task_id: 't', pr_number: 7, head_sha: 'abc1234' })]
        : two.map((id) => item(kind, id, kind === 'proposal' ? { source: 'profile' } : kind === 'question' ? { options: ['Sí', 'No'] } : {})));
    },
    /** El PR trae informe de pruebas de su cabecera (`own`) o de otra anterior, con nombres largos. */
    evidence(own: boolean) {
      const plain = fake.mergeReadiness;
      fake.mergeReadiness = async () => ({ ...await plain(),
        jobs: { total: 2, success: 2, pending: 0, failure: 0, skipped_names: ['uno', 'dos', 'tres', 'n'.repeat(80)], skipped_names_truncated: false },
        test_report: { head_sha: own ? 'abc1234' : 'def5678', attempt: 2, state: 'passed', passed: 41, failed: 0, omitted: 1, unknown: 0, unreported_jobs: ['Imagen'],
          omitted_cases: [{ name: 'navegador_'.repeat(12), reason: 'Falta Chromium' }],
          artifacts: [{ name: 'captura.png', provenance: 'CI escritorio', state: 'available' }, { name: 'traza.zip', provenance: 'CI escritorio', state: 'expired' }] } });
    },
    quote() { store.setDraft('general', '', 'm3'); },
    draft: () => $state.snapshot(store.draftOf('general')),
    farewell() { farewell(document.querySelector('#secretos')); },
  } });
</script>

<div style="height: 100vh; display: grid; overflow: auto">
  {#if view === 'chat'}<Chat />
  {:else if view === 'inbox'}<div style="width: min(420px, 100vw)"><InboxView compact /></div>
  {:else if view === 'bandeja'}<InboxView />
  {:else if view === 'panel'}<RightPanel onClose={() => {}} />
  {:else if view === 'editor'}<AgentEditor botId="coordi" />
  {:else}<div id="secretos"><input type="password" /><input value="de serie" /><textarea></textarea></div>{/if}
</div>
