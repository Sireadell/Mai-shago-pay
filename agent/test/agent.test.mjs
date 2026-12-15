import test from 'node:test';
import assert from 'node:assert/strict';
import { parseInvoiceText } from '../read-invoice.mjs';
import { proposePayment, sayProposal } from '../propose.mjs';

const U = 10_000_000n;
const inv = (o) => ({ id: 1, amount: 50n * U, received: 0n, payable: 0n, paid: 0n, status: 'Pending', ...o });

test('reads an English WhatsApp bill', () => {
  const b = parseInvoiceText('Alhaji Musa Provisions\nInvoice #2\n5 bags sugar x 10 = 50\nTotal: 50 USDC\nDue 22 Dec');
  assert.equal(b.total, 50);
  assert.equal(b.reference, 2);
  assert.deepEqual(b.items[0], { item: 'sugar', qty: 5, unit: 'bags', unit_price: 10, amount: 50 });
  assert.equal(b.due, '22 Dec');
  assert.deepEqual(b.warnings, []);
});

test('reads a Hausa bill', () => {
  const b = parseInvoiceText('Shinkafa buhu 10, 100\nWake buhu 4, 40\nJimla 140');
  assert.equal(b.total, 140);
  assert.deepEqual(b.items.map((i) => i.item), ['rice', 'beans']);
  assert.deepEqual(b.warnings, []);
});

test('flags sums that do not add up', () => {
  const b = parseInvoiceText('10 bags rice x 10 = 120\nTotal: 130');
  assert.ok(b.warnings.some((w) => w.includes('is not 120')));
  assert.ok(b.warnings.some((w) => w.includes('add up to 120')));
});

test('flags a changed account and an address in the message', () => {
  const b = parseInvoiceText('Our bank account changed, pay to GD6GUUVQ25RW2PKRWYQR6NJSRH37GJ54R6H3MVMFEGWW7ZMPNSJ56P7Y\nTotal 40');
  assert.ok(b.pay_to);
  assert.equal(b.warnings.length, 2);
});

test('flags pressure to pay before delivery', () => {
  assert.ok(parseInvoiceText('Pay now before it arrives please\nTotal 60').warnings.some((w) => w.includes('before goods')));
});

test('waits on a bill not counted in yet', () => {
  const p = proposePayment(parseInvoiceText('5 bags sugar x 10 = 50'), { approved: true, invoices: [inv()] });
  assert.equal(p.action, 'wait');
});

test('pays only what arrived on a short delivery', () => {
  const p = proposePayment(parseInvoiceText('10 bags rice x 10 = 100'),
    { approved: true, invoices: [inv({ amount: 100n * U, received: 70n * U, payable: 70n * U, status: 'Confirmed' })] });
  assert.equal(p.action, 'pay');
  assert.equal(p.amount, 70);
  assert.match(sayProposal(p, 'Alhaji Musa'), /Pay 70 USDC to Alhaji Musa for bill #1/);
});

test('refuses an unapproved supplier and a bill already paid', () => {
  assert.equal(proposePayment(parseInvoiceText('Total 40'), { approved: false, invoices: [] }).action, 'refuse');
  const paid = inv({ payable: 50n * U, paid: 50n * U, received: 50n * U, status: 'Confirmed' });
  assert.equal(proposePayment(parseInvoiceText('Total 50'), { approved: true, invoices: [paid] }).action, 'refuse');
});

test('a bill with warnings needs a check, never a silent pay', () => {
  const ok = inv({ received: 50n * U, payable: 50n * U, status: 'Confirmed' });
  const p = proposePayment(parseInvoiceText('New account, pay immediately\nTotal 50'), { approved: true, invoices: [ok] });
  assert.equal(p.action, 'check');
  assert.match(sayProposal(p), /check first/);
});

test('matches by reference before amount', () => {
  const a = inv({ id: 1, amount: 50n * U, received: 50n * U, payable: 50n * U, status: 'Confirmed' });
  const b = inv({ id: 2, amount: 50n * U, received: 30n * U, payable: 30n * U, status: 'Confirmed' });
  const p = proposePayment(parseInvoiceText('Invoice #2\nTotal 50'), { approved: true, invoices: [a, b] });
  assert.equal(p.invoice, 2);
  assert.equal(p.amount, 30);
});
