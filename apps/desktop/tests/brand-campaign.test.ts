import assert from 'node:assert/strict';
import test from 'node:test';
import {
  BrandCampaignError, buildBrandCampaign, citedSources, findMissingMetadata, findUnsourcedFigures, sampleBrandProfiles, type BrandProfile,
} from '../src/lib/brand-campaign.ts';

const brief = { launch: 'Lanzamiento de primavera', startDate: '2027-03-30' };

function profiles(): [BrandProfile, BrandProfile] {
  const [north, south] = sampleBrandProfiles();
  return [north, south];
}

test('cada marca obtiene tres piezas con el mismo identificador de campaña y la ficha usada', () => {
  const [north] = profiles();
  const campaign = buildBrandCampaign(north, brief);
  assert.equal(campaign.campaignId, 'cmp-marca-norte-v3-lanzamiento-de-primavera-2027-03-30');
  assert.deepEqual(campaign.brand, { id: 'marca-norte', name: 'Norte Legal (ficticia)', version: 3 });
  assert.deepEqual(campaign.pieces.map(piece => piece.channel), ['landing', 'email', 'post']);
  assert.deepEqual(campaign.calendar, [
    { channel: 'landing', date: '2027-03-30' },
    { channel: 'email', date: '2027-03-31' },
    { channel: 'post', date: '2027-04-01' },
  ]);
  for (const piece of campaign.pieces) {
    assert.equal(piece.campaignId, campaign.campaignId);
    assert.equal(piece.audience, 'Despachos pequeños');
    assert.equal(piece.cta, 'Solicite una demostración');
    assert.equal(piece.destinationUrl, 'https://example.com/norte/demo');
    assert.ok(piece.body.includes('https://example.com/norte/demo'));
  }
});

test('dos marcas de tonos opuestos no cruzan datos', () => {
  const [north, south] = profiles();
  const a = buildBrandCampaign(north, brief);
  const b = buildBrandCampaign(south, brief);
  assert.notEqual(a.campaignId, b.campaignId);
  const northOnly = [north.name, north.landingUrl, north.cta, north.audience, ...north.sources.map(s => s.label), ...north.facts.map(f => f.text)];
  const southOnly = [south.name, south.landingUrl, south.cta, south.audience, ...south.sources.map(s => s.label), ...south.facts.map(f => f.text)];
  const text = (pieces: typeof a.pieces) => JSON.stringify(pieces);
  for (const value of northOnly) assert.ok(!text(b.pieces).includes(value), `Sur no debe contener «${value}»`);
  for (const value of southOnly) assert.ok(!text(a.pieces).includes(value), `Norte no debe contener «${value}»`);
  assert.ok(a.pieces[1].body.startsWith('Le presentamos'));
  assert.ok(b.pieces[1].body.startsWith('¡Te contamos'));
});

test('una cifra sin fuente se señala para revisión y no se afirma', () => {
  const [north] = profiles();
  const campaign = buildBrandCampaign(north, brief);
  for (const piece of campaign.pieces) {
    assert.ok(piece.body.includes('Reduce un 20 % el tiempo de archivo (fuente: Encuesta interna ficticia 2026)'));
    assert.ok(!piece.body.includes('500 despachos'));
    assert.deepEqual(piece.review, [{ kind: 'unsourced_fact', factId: 'n-clientes', text: 'Más de 500 despachos lo usan' }]);
  }
});

test('una fuente de otra marca no sirve como fuente', () => {
  const [north, south] = profiles();
  const borrowed = { ...north, facts: [{ id: 'x', text: 'Dato prestado', sourceId: south.sources[0].id }] };
  const campaign = buildBrandCampaign(borrowed, brief);
  assert.ok(!campaign.pieces[0].body.includes('Dato prestado'));
  assert.deepEqual(campaign.pieces[0].review, [{ kind: 'unsourced_fact', factId: 'x', text: 'Dato prestado' }]);
});

test('un término excluido se señala sin cambiar el texto', () => {
  const [, south] = profiles();
  const campaign = buildBrandCampaign(south, { ...brief, launch: 'Sabor Milagro' });
  for (const piece of campaign.pieces) {
    assert.ok(piece.body.includes('Sabor Milagro'));
    assert.deepEqual(piece.review, [{ kind: 'banned_term', term: 'milagro' }]);
  }
});

test('un término excluido en la audiencia también se señala', () => {
  const [, south] = profiles();
  const campaign = buildBrandCampaign({ ...south, audience: 'Fans del snack milagro' }, brief);
  for (const piece of campaign.pieces) {
    assert.equal(piece.audience, 'Fans del snack milagro');
    assert.ok(!piece.body.toLowerCase().includes('milagro'));
    assert.deepEqual(piece.review, [{ kind: 'banned_term', term: 'milagro' }]);
  }
});

test('el resultado es determinista y no altera la ficha', () => {
  const [north] = profiles();
  const before = structuredClone(north);
  assert.deepEqual(buildBrandCampaign(north, brief), buildBrandCampaign(north, brief));
  assert.deepEqual(north, before);
});

test('una cifra escrita en el texto sin fuente en la ficha se señala; lo citado, fechas, importes y enlaces no', () => {
  const [north] = profiles();
  const text = [
    'Más de 500 despachos y un 30 % menos de papeleo; 1.200 descargas.',
    'Reduce un 20 % el tiempo de archivo (fuente: Encuesta interna ficticia 2026)',
    'Desde 10 € hasta el 15 de abril o el 2027-04-30. https://example.com/norte/demo2',
  ].join('\n');
  assert.deepEqual(findUnsourcedFigures(text, north), [
    { kind: 'unsourced_figure', figure: '500' },
    { kind: 'unsourced_figure', figure: '30 %' },
    { kind: 'unsourced_figure', figure: '1.200' },
  ]);
  const borrowed = findUnsourcedFigures('9 de cada 10 lo repetirían', north);
  assert.deepEqual(borrowed.map(flag => flag.kind === 'unsourced_figure' && flag.figure), ['9', '10'], 'la cifra con fuente de otra marca no cuenta');
});

test('una pieza sin audiencia, llamada a la acción o destino válido lo señala', () => {
  const [north] = profiles();
  const campaign = buildBrandCampaign({ ...north, audience: ' ', cta: '', landingUrl: 'javascript:alert(1)' }, brief);
  for (const piece of campaign.pieces) {
    assert.deepEqual(piece.review.filter(flag => flag.kind === 'missing_metadata'), [
      { kind: 'missing_metadata', field: 'audience' },
      { kind: 'missing_metadata', field: 'cta' },
      { kind: 'missing_metadata', field: 'destinationUrl' },
    ]);
  }
  assert.deepEqual(findMissingMetadata({ audience: 'A', cta: 'B', destinationUrl: 'https://example.com/x' }), []);
});

test('la procedencia de cada pieza son las fuentes de su ficha que cita el texto', () => {
  const [north, south] = profiles();
  const piece = buildBrandCampaign(north, brief).pieces[0];
  assert.deepEqual(citedSources(piece, north), [{ id: 'n-encuesta', label: 'Encuesta interna ficticia 2026' }]);
  assert.deepEqual(citedSources({ title: piece.title, body: 'Texto sin cifras' }, north), [], 'si se borra la cifra, deja de citarse');
  assert.deepEqual(citedSources(piece, south), [], 'otra ficha no aporta fuentes');
});

test('rechaza fechas, versiones y lanzamientos no válidos', () => {
  const [north] = profiles();
  assert.throws(() => buildBrandCampaign(north, { ...brief, startDate: '2027-02-30' }), BrandCampaignError);
  assert.throws(() => buildBrandCampaign(north, { ...brief, launch: '  ' }), BrandCampaignError);
  assert.throws(() => buildBrandCampaign({ ...north, version: 0 }, brief), BrandCampaignError);
});
