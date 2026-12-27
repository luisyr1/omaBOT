import assert from 'node:assert/strict';
import test from 'node:test';
import { sampleBrandProfiles } from '../src/lib/brand-campaign.ts';
import { assetRequirements, campaignAssets, exportCampaignPiece, selectCampaignAsset } from '../src/lib/campaign-assets.ts';
import {
  acceptProposal, campaignDiscardWarning, createCampaignReview, defaultCampaignBrief, editCampaignPiece, editedChannels, emptyCampaignOffer,
  proposeCampaignOfferChanges, rebriefCampaignReview, restoreCampaignReview,
} from '../src/lib/campaign-review.ts';

const [north, south] = sampleBrandProfiles();
const brief = defaultCampaignBrief();
const [logo, image, video] = campaignAssets(north.id);

test('el logotipo tiene alternativa, la imagen la necesita y el vídeo pide requisitos por destino', () => {
  for (const channel of ['email', 'post', 'landing'] as const) {
    assert.deepEqual(assetRequirements(channel, logo), []);
    assert.match(assetRequirements(channel, image)[0], /texto alternativo/);
    assert.deepEqual(assetRequirements(channel, { ...image, alt: '  ' }), assetRequirements(channel, image));
  }
  assert.match(assetRequirements('email', video)[0], /miniatura.*enlace/);
  assert.match(assetRequirements('post', video)[0], /subtítulos.*portada/);
  assert.match(assetRequirements('landing', video)[0], /subtítulos.*transcripción/);
});

test('aisla marcas al seleccionar, restaurar, exportar y cambiar de ficha', () => {
  const review = selectCampaignAsset(createCampaignReview(south, brief), 'post', campaignAssets(south.id)[1].id);
  assert.deepEqual(editedChannels(review, south), ['post']);
  assert.equal(selectCampaignAsset(review, 'email', video.id), review);
  const forged = { ...review, assets: { ...review.assets, email: video.id } };
  assert.deepEqual(restoreCampaignReview(JSON.stringify(forged)), review);
  assert.equal(JSON.parse(exportCampaignPiece(forged, 'email')).asset, null);
  assert.doesNotMatch(exportCampaignPiece(review, 'post'), /marca-norte/);
  assert.deepEqual(rebriefCampaignReview(review, north, brief).review, createCampaignReview(north, brief));
  assert.deepEqual(selectCampaignAsset(review, 'post', '').assets, {});
});

test('avisa por el formulario solo y por propuestas recuperadas sin ediciones ni recursos', () => {
  const review = createCampaignReview(north, brief);
  const empty = emptyCampaignOffer();
  const before = { ...empty, offer: brief.launch };
  const after = { ...empty, offer: 'Lanzamiento de otoño' };
  assert.equal(campaignDiscardWarning(review, north, south.id, empty, empty), null);
  assert.ok(campaignDiscardWarning(review, north, south.id, before, empty)?.hasOffer);
  assert.ok(campaignDiscardWarning(review, north, south.id, empty, after)?.hasOffer);
  const pending = proposeCampaignOfferChanges(review, north, before, after).review;
  const reopened = restoreCampaignReview(JSON.stringify(pending));
  assert.ok(reopened);
  assert.deepEqual(editedChannels(reopened, north), [], 'mirar solo las ediciones dejaba perder las propuestas');
  const warning = campaignDiscardWarning(reopened, north, south.id, empty, empty);
  assert.deepEqual(warning?.pending, ['landing', 'email', 'post']);
  assert.deepEqual(reopened.proposals, pending.proposals);
  const prepared = rebriefCampaignReview(reopened, north, brief).review;
  const again = restoreCampaignReview(JSON.stringify(prepared));
  assert.ok(again);
  assert.equal(again.proposals.email?.offerChanges?.[0].after, after.offer);
  assert.deepEqual(again.proposals, pending.proposals);
  const moved = rebriefCampaignReview(again, north, { ...brief, startDate: '2027-04-04' }).review;
  assert.deepEqual(moved.proposals, pending.proposals);
  assert.equal(campaignDiscardWarning(moved, north, north.id, empty, empty), null);
  const changed = campaignDiscardWarning(moved, north, north.id, empty, empty, 'Nuevo lanzamiento');
  assert.deepEqual(changed?.pending, ['landing', 'email', 'post']);
  assert.deepEqual(rebriefCampaignReview(reopened, south, brief).review, createCampaignReview(south, brief));
});

test('el aviso caduca al editar otra pieza y al volver a editar esa misma pieza', () => {
  const empty = emptyCampaignOffer();
  const start = selectCampaignAsset(createCampaignReview(north, brief), 'email', video.id);
  const post = start.campaign.pieces[2];
  const first = campaignDiscardWarning(start, north, south.id, empty, empty);
  assert.deepEqual(first?.edited, ['email']);
  const edited = editCampaignPiece(start, north, post.id, 'body', 'Mi texto');
  const second = campaignDiscardWarning(edited, north, south.id, empty, empty);
  assert.deepEqual(second?.edited, ['email', 'post']);
  const revised = editCampaignPiece(edited, north, post.id, 'body', 'Mi texto corregido');
  const third = campaignDiscardWarning(revised, north, south.id, empty, empty);
  assert.deepEqual(third?.edited, second?.edited);
  assert.notEqual(third?.review, second?.review);
  assert.equal(campaignDiscardWarning(revised, north, north.id, empty, empty), null);
  assert.equal(restoreCampaignReview(JSON.stringify(revised))?.campaign.pieces[2].body, 'Mi texto corregido');
});

test('rechaza una pieza de otra marca incluso si se sustituye uno de sus identificadores', () => {
  const review = createCampaignReview(south, brief);
  const other = createCampaignReview(north, brief).campaign.pieces[1];
  const own = review.campaign.pieces[1];
  for (const piece of [other, { ...other, id: own.id }, { ...other, campaignId: own.campaignId }]) {
    review.campaign.pieces[1] = piece;
    assert.throws(() => exportCampaignPiece(review, 'email'), /no pertenece/);
  }
});

test('exporta el recurso y la versión aceptada solo en su pieza, sin pisar ediciones ni propuestas', () => {
  const start = createCampaignReview(north, brief);
  const edited = editCampaignPiece(start, north, start.campaign.pieces[1].id, 'body', 'Mi demo por 10 €');
  const before = { offer: 'Demo', price: '10 €', date: '15 de abril' };
  const pending = proposeCampaignOfferChanges(edited, north, before, { ...before, price: '12 €' }).review;
  const selected = selectCampaignAsset(selectCampaignAsset(pending, 'email', video.id), 'post', image.id);
  const original = JSON.parse(exportCampaignPiece(selected, 'email'));
  assert.equal(original.offerVersion, 1);
  assert.equal(original.piece.body, 'Mi demo por 10 €');
  const accepted = acceptProposal(selected, north, 'email');
  const next = rebriefCampaignReview(accepted, north, { ...brief, startDate: '2027-04-02' }).review;
  const restored = restoreCampaignReview(JSON.stringify(next));
  assert.ok(restored);
  const email = JSON.parse(exportCampaignPiece(restored, 'email'));
  assert.equal(email.piece.body, 'Mi demo por 12 €');
  assert.equal(email.offerVersion, 2);
  const renamed = editCampaignPiece(restored, north, email.piece.id, 'title', 'Otro asunto');
  assert.equal(JSON.parse(exportCampaignPiece(renamed, 'email')).offerVersion, 2);
  const manual = editCampaignPiece(renamed, north, email.piece.id, 'body', 'Mi demo por 15 €');
  const saved = restoreCampaignReview(JSON.stringify(manual));
  assert.ok(saved);
  const manualExport = JSON.parse(exportCampaignPiece(saved, 'email'));
  assert.equal(manualExport.offerVersion, null);
  assert.equal(manualExport.offerNeedsReview, true);
  assert.deepEqual(email.asset, video);
  assert.deepEqual(email.requirements, assetRequirements('email', video));
  const post = JSON.parse(exportCampaignPiece(restored, 'post'));
  assert.equal(post.offerVersion, 1);
  assert.deepEqual(post.asset, image);
  assert.deepEqual(rebriefCampaignReview(restored, south, brief).review, createCampaignReview(south, brief));

  const changed = rebriefCampaignReview(restored, north, { ...brief, launch: 'Lanzamiento de otoño' }).review;
  assert.equal(JSON.parse(exportCampaignPiece(changed, 'email')).offerVersion, 2);
  const replaced = acceptProposal(changed, north, 'email');
  const reopened = restoreCampaignReview(JSON.stringify(replaced));
  assert.ok(reopened);
  const exported = JSON.parse(exportCampaignPiece(reopened, 'email'));
  assert.doesNotMatch(exported.piece.body, /12 €/);
  assert.equal(exported.offerVersion, null);
  assert.equal(exported.offerNeedsReview, true);
  assert.deepEqual(exported.asset, video);
});
