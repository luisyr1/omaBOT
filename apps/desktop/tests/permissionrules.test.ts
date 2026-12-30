import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { codexMcpHint, developerRulesRequest, isDeveloper, judgeHelp, judgeLabel, noteAfterChoice, parsePermissionRule, ruleText, severalMcpServers, undeclaredAccepted, undeclaredNote } from '../src/lib/permissionrules.ts';

const tab = readFileSync(new URL('../src/lib/PermissionsTab.svelte', import.meta.url), 'utf8');

test('Permisos ofrece la aplicación al programador y llama a la operación del daemon', () => {
  assert.equal(isDeveloper({ template: 'developer' }), true);
  assert.equal(isDeveloper({ capabilities: ['dev'] }), true);
  assert.equal(isDeveloper({ template: 'reviewer', capabilities: ['review'] }), false);
  assert.equal(isDeveloper({ template: 'planner' }), false);
  assert.equal(isDeveloper({ template: 'developer', capabilities: ['coordination', 'dev'] }), false);
  assert.deepEqual(developerRulesRequest('bot-ficticio'), {
    type: 'apply_developer_permission_rules', bot_id: 'bot-ficticio',
  });
  assert.match(tab, /\{#if developer\}[\s\S]*onclick=\{applyDeveloperRules\}>Aplicar reglas de programador/);
  assert.match(tab, /api\.applyDeveloperPermissionRules\(id\)[\s\S]*show\(res\.rules, res\.claude_allowed_tools\)/);
  assert.equal(ruleText({ tool: 'Edit', scope: 'worktree:Cargo.toml', effect: 'allow' }), 'Edit(worktree:Cargo.toml)');
});

test('rechaza listas pegadas sin partir las comas internas ni los orígenes', () => {
  for (const text of ['Bash(a:*), Bash(b:*)', 'Bash(a:*), Bash(b:*) @persona', 'Read, Edit', 'Read @persona,bot, Edit']) {
    assert.match(String(parsePermissionRule(text)), /añade cada regla por separado/);
  }
  assert.deepEqual(parsePermissionRule('Bash(cargo test --features a,b) @persona,bot'), {
    tool: 'Bash', scope: 'cargo test --features a,b', origins: ['person', 'bot'],
  });
  assert.deepEqual(parsePermissionRule('Edit(docs/{a,b}.md)'), {
    tool: 'Edit', scope: 'docs/{a,b}.md', origins: [],
  });
  assert.deepEqual(parsePermissionRule("Bash(echo ')' 'a,b')"), {
    tool: 'Bash', scope: "echo ')' 'a,b'", origins: [],
  });
});

test('el interruptor dice qué puede aprobar el juez y conserva la API existente', () => {
  assert.equal(judgeLabel, 'Juez de permisos (experimental)');
  assert.match(judgeHelp, /solo puede aprobar lecturas de tres ficheros/);
  assert.match(tab, /\{judgeLabel\} de \{botName\}/);
  assert.match(tab, /\{judgeHelp\}/);
  assert.match(tab, /api\.setApprovalReview\(id, !review\.enabled\)/);
});

test('con Codex dice qué hace de verdad una regla de un servidor MCP', () => {
  assert.match(String(codexMcpHint('codex', 'allow', 'mcp__notas__lista')), /próximo mensaje/);
  assert.match(String(codexMcpHint('codex', 'allow', 'mcp__notas__lista @persona')), /próximo mensaje/);
  for (const text of ['mcp__notas__*', 'mcp__notas', 'mcp__notas__lista(dato)']) {
    assert.match(String(codexMcpHint('codex', 'allow', text)), /no tiene efecto/, text);
  }
  for (const effect of ['ask', 'review', 'deny']) {
    assert.match(String(codexMcpHint('codex', effect, 'mcp__notas__lista')), /no se aplica/, effect);
  }
  for (const [engine, text] of [['codex-app', 'mcp__notas__lista'], ['claude', 'mcp__notas__*'],
    ['codex', 'Bash(git status)'], ['codex', 'mcp__omabot__bot_send'], ['codex', '']]) {
    assert.equal(codexMcpHint(engine, 'allow', text), null, `${engine} ${text}`);
  }
  assert.match(tab, /codexMcpHint\(engine, r\.effect, r\.text\)/);
});

test('avisa al permitir más de un servidor MCP', () => {
  const allow = (text: string) => ({ effect: 'allow', text });
  assert.equal(severalMcpServers([allow('mcp__notas__a'), allow('mcp__NOTAS__b'), allow('Bash(ls)')]), false);
  assert.equal(severalMcpServers([allow('mcp__notas__a'), { effect: 'deny', text: 'mcp__agenda__b' }]), false);
  assert.equal(severalMcpServers([allow('mcp__notas__a'), allow('mcp__agenda__b')]), true);
});

test('una herramienta que no aclara qué hace pide marcarlo, y solo vale para ella', () => {
  const text = 'mcp__notas__lista';
  const note = noteAfterChoice(text, true);
  assert.equal(note, undeclaredNote(text));
  // Una regla anterior, o con otra nota, sale sin marcar.
  assert.equal(undeclaredAccepted('codex', 'allow', text), false);
  assert.equal(undeclaredAccepted('codex', 'allow', text, 'Propuesta de Agenda'), false);
  assert.equal(undeclaredAccepted('codex', 'allow', `${text} @persona`, note), true);
  assert.equal(undeclaredAccepted('codex', 'allow', 'mcp__notas__borra', note), false);
  assert.equal(noteAfterChoice(text, false), undefined);
  for (const [engine, effect, rule] of [['claude', 'allow', text], ['codex', 'deny', text],
    ['codex', 'allow', 'mcp__notas__*'], ['codex', 'allow', `${text}(dato)`], ['codex', 'allow', 'Bash(ls)']]) {
    assert.equal(undeclaredAccepted(engine, effect, rule, note), null, `${engine} ${effect} ${rule}`);
  }
  assert.match(tab, /undeclaredWarning/);
});

test('la nota de la casilla es la misma que reconoce el daemon', () => {
  const rust = readFileSync(new URL('../../../crates/omabot-permissions/src/lib.rs', import.meta.url), 'utf8');
  assert.ok(rust.includes(`"${undeclaredNote('{tool}')}"`));
});
