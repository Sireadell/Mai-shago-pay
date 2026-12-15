// Turns a read invoice plus what the chain says into a payment proposal.
// The proposal is advice: the shop account's own rules still decide.
// Amounts on chain are in stroops (7 decimals); the message is in whole USDC.
const UNIT = 10_000_000n;
const usdc = (stroops) => Number(BigInt(stroops)) / Number(UNIT);

/**
 * @param bill   output of parseInvoiceText / readWithGemini
 * @param chain  { approved: boolean, invoices: [{ id, amount, received, payable, paid, status }] } for this supplier
 * @returns { action: 'pay'|'wait'|'refuse'|'check', amount, invoice, reasons }
 */
export function proposePayment(bill, chain) {
  const reasons = [];
  if (!chain.approved) return { action: 'refuse', amount: 0, invoice: null, reasons: ['this supplier is not on your approved list'] };
  if (bill.pay_to) reasons.push('the message names its own account; Mai Shago ignores it and pays the approved supplier only');
  const open = chain.invoices.filter((i) => ['Pending', 'Confirmed'].includes(i.status));
  if (!open.length) return { action: 'refuse', amount: 0, invoice: null, reasons: [...reasons, 'nothing is owed to this supplier on chain'] };
  // Match by reference, then by amount, then the oldest open bill.
  const byRef = bill.reference != null ? open.find((i) => i.id === bill.reference) : null;
  const byAmt = bill.total != null ? open.find((i) => usdc(i.amount) === bill.total) : null;
  const inv = byRef ?? byAmt ?? open[0];
  if (!byRef && !byAmt) reasons.push(`no bill on chain matches ${bill.total ?? 'this'} USDC; using the oldest open bill (#${inv.id})`);
  if (bill.total != null && usdc(inv.amount) !== bill.total) reasons.push(`the message says ${bill.total} USDC but bill #${inv.id} on chain is ${usdc(inv.amount)} USDC`);
  if (inv.status === 'Pending') {
    return { action: 'wait', amount: 0, invoice: inv.id, reasons: [...reasons, `bill #${inv.id} is not counted in yet; pay after the stock arrives`] };
  }
  const left = usdc(BigInt(inv.payable) - BigInt(inv.paid));
  if (left <= 0) return { action: 'refuse', amount: 0, invoice: inv.id, reasons: [...reasons, `bill #${inv.id} is already paid`] };
  if (usdc(inv.received) < usdc(inv.amount)) reasons.push(`only ${usdc(inv.received)} of ${usdc(inv.amount)} USDC arrived, so pay ${left}`);
  const warn = bill.warnings ?? [];
  return { action: warn.length ? 'check' : 'pay', amount: left, invoice: inv.id, reasons: [...reasons, ...warn] };
}

/** One line for the shop owner, in plain words. */
export function sayProposal(p, supplierName = 'the supplier') {
  if (p.action === 'pay') return `Pay ${p.amount} USDC to ${supplierName} for bill #${p.invoice}.${p.reasons.length ? ' ' + p.reasons.join('; ') + '.' : ''}`;
  if (p.action === 'check') return `I can pay ${p.amount} USDC to ${supplierName} for bill #${p.invoice}, but check first: ${p.reasons.join('; ')}.`;
  if (p.action === 'wait') return `Don't pay yet: ${p.reasons.join('; ')}.`;
  return `Don't pay: ${p.reasons.join('; ')}.`;
}
