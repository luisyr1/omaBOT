import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { developerRulesRequest, isDeveloper, judgeHelp, judgeLabel, parsePermissionRule, ruleText } from '../src/lib/permissionrules.ts';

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
