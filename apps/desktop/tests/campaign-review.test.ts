import assert from 'node:assert/strict';
import test from 'node:test';
import { findUnsourcedFigures, sampleBrandProfiles } from '../src/lib/brand-campaign.ts';
import {
  acceptProposal, campaignReviewStorageKey, createCampaignReview, defaultCampaignBrief, describeFlag, dismissProposal,
  editCampaignPiece, editedChannels, pieceClipboardText, pieceCopyNotice, proposeCampaignOfferChanges, rebriefCampaignReview, restoreCampaignReview,
} from '../src/lib/campaign-review.ts';
import type { CampaignOffer } from '../src/lib/campaign-offer-change.ts';

const [north, south] = sampleBrandProfiles();

test('la revisión parte de las tres piezas de la ficha con su versión', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  assert.equal(review.profileId, 'marca-norte');
  assert.deepEqual(review.campaign.brand, { id: 'marca-norte', name: 'Norte Legal (ficticia)', version: 3 });
  assert.deepEqual(review.campaign.pieces.map(piece => piece.channel), ['landing', 'email', 'post']);
  for (const piece of review.campaign.pieces) {
    assert.deepEqual(piece.review, [{ kind: 'unsourced_fact', factId: 'n-clientes', text: 'Más de 500 despachos lo usan' }]);
  }
});

test('editar una pieza solo cambia esa pieza y recalcula sus avisos de términos prohibidos', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const [landing, email] = review.campaign.pieces;
  const edited = editCampaignPiece(review, north, email.id, 'body', 'Demo gratis para su despacho');
  const editedEmail = edited.campaign.pieces[1];
  assert.equal(editedEmail.body, 'Demo gratis para su despacho');
  assert.deepEqual(editedEmail.review.map(flag => flag.kind), ['unsourced_fact', 'banned_term']);
  assert.deepEqual(edited.campaign.pieces[0], landing, 'las demás piezas no cambian');

  const cleaned = editCampaignPiece(edited, north, email.id, 'body', 'Demo para su despacho');
  assert.deepEqual(cleaned.campaign.pieces[1].review.map(flag => flag.kind), ['unsourced_fact'], 'quitar el término quita su aviso');
  assert.equal(editCampaignPiece(review, north, 'no-existe', 'title', 'x'), review);
  assert.equal(editCampaignPiece(review, south, email.id, 'title', 'x'), review, 'no se edita con la ficha de otra marca');
});

test('el texto copiado es solo título y cuerpo, sin avisos internos', () => {
  const piece = createCampaignReview(north, defaultCampaignBrief()).campaign.pieces[1];
  const text = pieceClipboardText(piece);
  assert.ok(text.startsWith('Asunto: Lanzamiento de primavera\n\n'));
  assert.ok(text.includes('https://example.com/norte/demo'));
  assert.ok(!text.includes('Más de 500 despachos'), 'la cifra sin fuente no se afirma ni se copia');
});

test('los avisos se describen en español para quien revisa', () => {
  assert.match(describeFlag({ kind: 'banned_term', term: 'gratis' }), /Término prohibido.*«gratis»/);
  assert.match(describeFlag({ kind: 'unsourced_fact', factId: 'x', text: 'Cifra' }), /Cifra sin fuente.*«Cifra»/);
});

test('el borrador guardado se restaura con sus ediciones y avisos recalculados', () => {
  const review = createCampaignReview(south, { launch: 'Sabor nuevo', startDate: '2027-05-01' });
  const edited = editCampaignPiece(review, south, review.campaign.pieces[2].id, 'title', 'Un milagro de sabor');
  const restored = restoreCampaignReview(JSON.stringify(edited));
  assert.deepEqual(restored, edited);
  assert.deepEqual(restored?.campaign.pieces[2].review, [{ kind: 'banned_term', term: 'milagro' }]);
  assert.equal(campaignReviewStorageKey('canal-1'), 'omabot.brand-campaign-review.v1:canal-1');
});

test('cambiar el lanzamiento conserva las ediciones y deja la versión nueva como propuesta', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const email = review.campaign.pieces[1];
  const edited = editCampaignPiece(review, north, email.id, 'body', 'Texto mío gratis');
  assert.deepEqual(editedChannels(edited, north), ['email']);

  const { review: next, kept, affected } = rebriefCampaignReview(edited, north, { launch: 'Lanzamiento de otoño', startDate: '2027-03-30' });
  assert.deepEqual(kept, ['email']);
  assert.deepEqual(affected, ['email']);
  const [landing, nextEmail] = next.campaign.pieces;
  assert.ok(landing.title.includes('Lanzamiento de otoño'), 'la pieza sin editar toma el texto nuevo');
  assert.equal(nextEmail.body, 'Texto mío gratis', 'la edición se conserva');
  assert.deepEqual(nextEmail.review.map(flag => flag.kind), ['unsourced_fact', 'banned_term'], 'los avisos se recalculan sobre el texto conservado');
  assert.equal(nextEmail.title, 'Asunto: Lanzamiento de primavera', 'el título sin editar de una pieza editada tampoco se pisa');
  assert.equal(next.proposals.email?.title, 'Asunto: Lanzamiento de otoño');
  assert.equal(next.proposals.landing, undefined);
  assert.deepEqual(restoreCampaignReview(JSON.stringify(next)), next, 'la propuesta se guarda y se restaura');

  const accepted = acceptProposal(next, north, 'email');
  assert.equal(accepted.campaign.pieces[1].title, 'Asunto: Lanzamiento de otoño');
  assert.deepEqual(accepted.campaign.pieces[1].review.map(flag => flag.kind), ['unsourced_fact']);
  assert.deepEqual(accepted.proposals, {});
  const dismissed = dismissProposal(next, 'email');
  assert.equal(dismissed.campaign.pieces[1].body, 'Texto mío gratis');
  assert.deepEqual(dismissed.proposals, {});
});

test('cambiar solo la fecha conserva las ediciones sin propuesta y mueve las fechas', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const edited = editCampaignPiece(review, north, review.campaign.pieces[2].id, 'title', 'Mi título');
  const { review: next, kept, affected } = rebriefCampaignReview(edited, north, { ...defaultCampaignBrief(), startDate: '2027-04-06' });
  assert.deepEqual(kept, ['post']);
  assert.deepEqual(affected, []);
  assert.equal(next.campaign.pieces[2].title, 'Mi título');
  assert.equal(next.campaign.pieces[2].proposedDate, '2027-04-08');
  assert.deepEqual(next.proposals, {});
});

test('cambiar de ficha parte de cero y no arrastra ediciones de otra marca', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const edited = editCampaignPiece(review, north, review.campaign.pieces[0].id, 'title', 'Mío');
  const result = rebriefCampaignReview(edited, south, defaultCampaignBrief());
  assert.equal(result.review.profileId, 'marca-sur');
  assert.deepEqual(result.kept, []);
  assert.ok(result.review.campaign.pieces.every(piece => piece.title !== 'Mío'));
  assert.deepEqual(editedChannels(edited, south), [], 'otra ficha no cuenta como edición propia');
});

test('un borrador guardado de otra versión de ficha o dañado no se restaura', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const newer = sampleBrandProfiles().map(profile => profile.id === 'marca-norte' ? { ...profile, version: 4 } : profile);
  assert.equal(restoreCampaignReview(JSON.stringify(review), newer), null, 'cambia el identificador de campaña');
  assert.equal(restoreCampaignReview('{no es json'), null);
  assert.equal(restoreCampaignReview(null), null);
  assert.equal(restoreCampaignReview(JSON.stringify({ ...review, profileId: 'otra' })), null);
});

const offer: CampaignOffer = { offer: '', price: '10 €', date: '15 de abril' };

test('el cambio de oferta propone texto solo en las piezas que lo mencionan y conserva original y ediciones', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const email = review.campaign.pieces[1];
  const edited = editCampaignPiece(review, north, email.id, 'body', 'Demo por 10 € hasta el 15 de abril.');
  const { review: next, pieces, report } = proposeCampaignOfferChanges(edited, north, offer, { ...offer, price: '12 €' });

  assert.deepEqual(pieces.map(piece => [piece.channel, piece.status]), [['landing', 'unaffected'], ['email', 'proposed'], ['post', 'unaffected']]);
  assert.deepEqual(next.campaign, edited.campaign, 'ningún texto cambia hasta aceptar');
  assert.deepEqual(next.proposals.email, {
    title: email.title, body: 'Demo por 12 € hasta el 15 de abril.', offerChanges: [{ field: 'price', before: '10 €', after: '12 €' }],
  });
  assert.deepEqual(report.unplaced, []);
  assert.deepEqual(editedChannels(next, north), ['email'], 'el original sigue siendo el que genera la ficha');
  assert.deepEqual(restoreCampaignReview(JSON.stringify(next)), next, 'la propuesta de oferta se guarda y se restaura');

  const accepted = acceptProposal(next, north, 'email');
  assert.equal(accepted.campaign.pieces[1].body, 'Demo por 12 € hasta el 15 de abril.');
  assert.deepEqual(accepted.proposals, {});
  assert.equal(dismissProposal(next, 'email').campaign.pieces[1].body, 'Demo por 10 € hasta el 15 de abril.', 'mantener mi texto no lo toca');
});

test('el cambio de oferta propone sobre el original de las piezas sin editar y avisa si la edición ya no lo menciona', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const post = review.campaign.pieces[2];
  let edited = editCampaignPiece(review, north, post.id, 'title', 'Novedad del trimestre');
  edited = editCampaignPiece(edited, north, post.id, 'body', 'Solicite una demostración.');
  const before = { offer: 'Lanzamiento de primavera', price: '', date: '' };
  const { review: next, pieces } = proposeCampaignOfferChanges(edited, north, before, { ...before, offer: 'Lanzamiento de otoño' });

  assert.deepEqual(pieces.map(piece => piece.status), ['proposed', 'proposed', 'review_edit']);
  assert.ok(next.proposals.landing?.title.startsWith('Lanzamiento de otoño | '));
  assert.equal(next.proposals.post, undefined, 'la edición que ya no menciona el valor no recibe texto automático');
  assert.equal(next.campaign.pieces[2].title, 'Novedad del trimestre');
  assert.deepEqual(editedChannels(next, north), ['post'], 'las piezas sin editar siguen sin editar hasta aceptar');
});

test('el cambio de oferta deja en revisión los conflictos de valor base y no pisa propuestas pendientes', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const [landing, email] = review.campaign.pieces;
  let edited = editCampaignPiece(review, north, landing.id, 'body', 'Desde 10 por 10 días.');
  edited = editCampaignPiece(edited, north, email.id, 'body', 'Texto mío por 10 €');
  edited = rebriefCampaignReview(edited, north, { ...defaultCampaignBrief(), launch: 'Lanzamiento de otoño' }).review;
  edited = dismissProposal(edited, 'landing');
  const pending = edited.proposals.email;
  assert.ok(pending, 'el cambio de encargo deja una propuesta en el correo');

  const before = { offer: '', price: '10', date: '10' };
  const conflict = proposeCampaignOfferChanges(edited, north, before, { ...before, price: '12', date: '20' });
  assert.equal(conflict.pieces[0].status, 'review_conflict');
  assert.equal(conflict.review.proposals.landing, undefined, 'con conflicto no se propone texto');

  const kept = proposeCampaignOfferChanges(edited, north, { ...offer }, { ...offer, price: '12 €' });
  assert.equal(kept.pieces[1].status, 'pending_proposal');
  assert.deepEqual(kept.review.proposals.email, pending, 'la propuesta pendiente del encargo no se sustituye');

  const none = proposeCampaignOfferChanges(edited, north, { ...offer }, { ...offer, price: '99 €', date: '1 de mayo' });
  assert.deepEqual(none.report.unplaced.map(change => change.field), ['date'], 'el valor que no aparece en ninguna pieza queda señalado');
});

test('editar una pieza retira su propuesta de oferta para no perder lo escrito después; la del encargo se conserva', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const email = review.campaign.pieces[1];
  const edited = editCampaignPiece(review, north, email.id, 'body', 'Demo por 10 €.');
  const proposed = proposeCampaignOfferChanges(edited, north, offer, { ...offer, price: '12 €' }).review;
  assert.ok(proposed.proposals.email?.offerChanges);
  assert.ok(editCampaignPiece(proposed, north, email.id, 'body', 'Demo por 10 €.').proposals.email, 'sin cambio real no se retira');

  const later = editCampaignPiece(proposed, north, email.id, 'body', 'Demo por 10 €. Frase nueva mía.');
  assert.equal(later.proposals.email, undefined);
  assert.equal(acceptProposal(later, north, 'email').campaign.pieces[1].body, 'Demo por 10 €. Frase nueva mía.');
  const again = proposeCampaignOfferChanges(later, north, offer, { ...offer, price: '12 €' }).review;
  assert.equal(again.proposals.email?.body, 'Demo por 12 €. Frase nueva mía.', 'al volver a pedirla incluye lo nuevo');

  const rebriefed = rebriefCampaignReview(edited, north, { ...defaultCampaignBrief(), launch: 'Otro lanzamiento' }).review;
  assert.ok(editCampaignPiece(rebriefed, north, email.id, 'body', 'Otro texto').proposals.email, 'la propuesta del encargo sigue ahí');
});

test('una cifra escrita al editar se señala, se recuerda al copiar y se restaura con sus avisos', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const post = review.campaign.pieces[2];
  assert.match(pieceCopyNotice(post), /^Publicación copiado al portapapeles\. No se ha enviado ni publicado nada\.$/);

  const edited = editCampaignPiece(review, north, post.id, 'body', 'Ya lo usan más de 500 despachos, por 10 €.');
  const piece = edited.campaign.pieces[2];
  assert.deepEqual(piece.review, [
    { kind: 'unsourced_fact', factId: 'n-clientes', text: 'Más de 500 despachos lo usan' },
    { kind: 'unsourced_figure', figure: '500' },
  ], 'el precio no cuenta como cifra que afirmar');
  assert.match(describeFlag(piece.review[1]), /Cifra sin fuente en el texto: «500»/);
  assert.match(pieceCopyNotice(piece), /Pendiente de revisión antes de publicar: cifras sin fuente «500»\./);
  assert.equal(pieceClipboardText(piece), `${post.title}\n\nYa lo usan más de 500 despachos, por 10 €.`, 'el texto copiado no lleva avisos');
  assert.deepEqual(restoreCampaignReview(JSON.stringify(edited)), edited, 'los avisos nuevos no impiden restaurar la edición');

  const fixed = editCampaignPiece(edited, north, post.id, 'body', 'Reduce un 20 % el tiempo de archivo (fuente: Encuesta interna ficticia 2026)');
  assert.deepEqual(fixed.campaign.pieces[2].review.map(flag => flag.kind), ['unsourced_fact'], 'la cifra citada con su fuente no se señala');
});

test('el lanzamiento y el nombre de la marca con cifras no dan falso aviso de cifra sin fuente', () => {
  const figures = (flags: { kind: string }[]) => flags.filter(flag => flag.kind === 'unsourced_figure');
  const byLaunch = createCampaignReview(north, { launch: 'Primavera 2027', startDate: '2027-03-30' });
  const byBrand = createCampaignReview({ ...north, name: 'Norte 360' }, defaultCampaignBrief());
  for (const review of [byLaunch, byBrand]) {
    for (const piece of review.campaign.pieces) assert.deepEqual(figures(piece.review), [], `${piece.title}`);
  }
  const email = byLaunch.campaign.pieces[1];
  const edited = editCampaignPiece(byLaunch, north, email.id, 'body', 'Llega Primavera 2027.');
  assert.deepEqual(figures(edited.campaign.pieces[1].review), [], 'al editar se usa el lanzamiento del encargo vigente');
  assert.deepEqual(restoreCampaignReview(JSON.stringify(edited)), edited);
});

test('una cifra suelta igual al lanzamiento o a la marca sigue avisando', () => {
  assert.deepEqual(findUnsourcedFigures('Primavera 2027 con 2027 clientes', north, 'Primavera 2027'), [{ kind: 'unsourced_figure', figure: '2027' }]);
  assert.deepEqual(findUnsourcedFigures('Norte 360 llega a 360 despachos', { ...north, name: 'Norte 360' }), [{ kind: 'unsourced_figure', figure: '360' }]);
  assert.deepEqual(findUnsourcedFigures('Primavera 2027', north, 'primavera 2027'), [{ kind: 'unsourced_figure', figure: '2027' }], 'solo el nombre tal cual');

  const review = createCampaignReview(north, { launch: 'Primavera 2027', startDate: '2027-03-30' });
  const email = review.campaign.pieces[1];
  const edited = editCampaignPiece(review, north, email.id, 'body', 'Primavera 2027: ya somos 2027 clientes.');
  assert.deepEqual(edited.campaign.pieces[1].review.filter(flag => flag.kind === 'unsourced_figure'), [{ kind: 'unsourced_figure', figure: '2027' }]);
});

test('los metadatos que faltan se describen y se recuerdan al copiar', () => {
  assert.match(describeFlag({ kind: 'missing_metadata', field: 'cta' }), /Falta la llamada a la acción/);
  assert.match(describeFlag({ kind: 'missing_metadata', field: 'destinationUrl' }), /Falta el destino.*http o https/);
  const review = createCampaignReview({ ...north, cta: '' }, defaultCampaignBrief());
  assert.match(pieceCopyNotice(review.campaign.pieces[0]), /falta llamada a la acción\./);
});

test('una propuesta guardada con cambios de oferta dañados se restaura como propuesta normal', () => {
  const review = createCampaignReview(north, defaultCampaignBrief());
  const raw = JSON.stringify({ ...review, proposals: { email: { title: 'T', body: 'B', offerChanges: [{ field: 'otro', before: 1 }] } } });
  assert.deepEqual(restoreCampaignReview(raw)?.proposals, { email: { title: 'T', body: 'B' } });
});
