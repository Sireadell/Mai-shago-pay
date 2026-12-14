extern crate std;

use soroban_sdk::{
    auth::{Context, ContractContext},
    symbol_short,
    testutils::{Address as _, Ledger as _, MuxedAddress as MuxedTest},
    vec, Address, BytesN, Env, IntoVal, String, Symbol, Val, Vec,
};
use stellar_accounts::smart_account::{ContextRule, ContextRuleType, Signer};

use crate::{
    InstallParams, InvoiceCredit, InvoiceCreditClient, InvoiceError, InvoiceStatus,
    MAX_OPEN_PER_SUPPLIER,
};

const DAY: u64 = 86_400;
const NOW: u64 = 1_765_800_000;

struct Setup<'a> {
    e: Env,
    c: InvoiceCreditClient<'a>,
    account: Address,
    token: Address,
    rule: ContextRule,
    supplier: Address,
    confirmer: Address,
    signers: Vec<Signer>,
}

fn rule(e: &Env, id: u32, ty: ContextRuleType) -> ContextRule {
    ContextRule {
        id,
        context_type: ty,
        name: String::from_str(e, "agent pays suppliers"),
        signers: Vec::new(e),
        signer_ids: Vec::new(e),
        policies: Vec::new(e),
        policy_ids: Vec::new(e),
        valid_until: None,
    }
}

fn setup<'a>() -> Setup<'a> {
    let e = Env::default();
    e.mock_all_auths();
    e.ledger().set_timestamp(NOW);
    let id = e.register(InvoiceCredit, ());
    let c = InvoiceCreditClient::new(&e, &id);
    let account = Address::generate(&e);
    let token = Address::generate(&e);
    // An account (G...) address, so tests can mux it per invoice.
    let supplier = <soroban_sdk::MuxedAddress as MuxedTest>::generate(&e).address();
    let confirmer = Address::generate(&e);
    let rule = rule(&e, 7, ContextRuleType::CallContract(token.clone()));
    let signers = vec![&e, Signer::Delegated(Address::generate(&e))];
    c.install(&InstallParams { receipt_confirmer: Some(confirmer.clone()) }, &rule, &account);
    Setup { e, c, account, token, rule, supplier, confirmer, signers }
}

fn transfer_val(e: &Env, token: &Address, from: &Address, to: Val, amount: i128) -> Context {
    Context::Contract(ContractContext {
        contract: token.clone(),
        fn_name: symbol_short!("transfer"),
        args: vec![e, from.into_val(e), to, amount.into_val(e)],
    })
}

fn transfer(e: &Env, token: &Address, from: &Address, to: &Address, amount: i128) -> Context {
    transfer_val(e, token, from, to.into_val(e), amount)
}

fn err(code: InvoiceError) -> Result<(), Result<soroban_sdk::Error, soroban_sdk::InvokeError>> {
    Err(Ok(soroban_sdk::Error::from_contract_error(code as u32)))
}

impl<'a> Setup<'a> {
    fn memo(&self, s: &str) -> String {
        String::from_str(&self.e, s)
    }
    fn invoice(&self, amount: i128, due_in_days: u64) -> u32 {
        self.c.record_invoice(
            &self.account,
            &self.supplier,
            &amount,
            &(NOW + due_in_days * DAY),
            &self.memo("20 bags of rice"),
        )
    }
    fn confirmed(&self, amount: i128, due_in_days: u64) -> u32 {
        let id = self.invoice(amount, due_in_days);
        self.c.confirm_invoice(&self.account, &id);
        id
    }
    fn pay(&self, amount: i128) -> Result<(), Result<soroban_sdk::Error, soroban_sdk::InvokeError>> {
        let ctx = transfer(&self.e, &self.token, &self.account, &self.supplier, amount);
        self.c.try_enforce(&ctx, &self.signers, &self.rule, &self.account).map(|_| ()).map_err(|e| e)
    }
}

// ---------- recording and confirming ----------

#[test]
fn record_numbers_invoices_and_starts_pending() {
    let s = setup();
    let a = s.invoice(100, 7);
    let b = s.invoice(50, 7);
    assert_eq!((a, b), (1, 2));
    let inv = s.c.get_invoice(&s.account, &a);
    assert_eq!(inv.status, InvoiceStatus::Pending);
    assert_eq!(s.c.owed(&s.account, &s.supplier), 0);
}

#[test]
fn record_rejects_bad_input() {
    let s = setup();
    let due = NOW + DAY;
    let m = s.memo("x");
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.supplier, &0, &due, &m).map(|_| ()),
        err(InvoiceError::AmountNotPositive)
    );
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.supplier, &10, &NOW, &m).map(|_| ()),
        err(InvoiceError::DueDateInPast)
    );
    let long = String::from_str(&s.e, &"a".repeat(65));
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.supplier, &10, &due, &long).map(|_| ()),
        err(InvoiceError::MemoTooLong)
    );
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.account, &10, &due, &m).map(|_| ()),
        err(InvoiceError::SupplierIsAccount)
    );
    let other = Address::generate(&s.e);
    assert_eq!(
        s.c.try_record_invoice(&other, &s.supplier, &10, &due, &m).map(|_| ()),
        err(InvoiceError::NotInstalled)
    );
}

#[test]
fn record_needs_the_supplier_to_sign() {
    let s = setup();
    s.invoice(100, 7);
    let auths = s.e.auths();
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].0, s.supplier);
}

#[test]
fn owner_confirm_opens_the_debt() {
    let s = setup();
    let id = s.invoice(100, 7);
    s.c.confirm_invoice(&s.account, &id);
    assert_eq!(s.e.auths()[0].0, s.account);
    assert_eq!(s.c.get_invoice(&s.account, &id).status, InvoiceStatus::Confirmed);
    assert_eq!(s.c.owed(&s.account, &s.supplier), 100);
    assert_eq!(s.c.open_invoices(&s.account, &s.supplier), vec![&s.e, id]);
}

#[test]
fn receipt_confirm_needs_the_confirmer_and_keeps_the_hash() {
    let s = setup();
    let id = s.invoice(100, 7);
    let hash = BytesN::from_array(&s.e, &[7u8; 32]);
    s.c.confirm_by_receipt(&s.account, &id, &hash);
    assert_eq!(s.e.auths()[0].0, s.confirmer);
    let inv = s.c.get_invoice(&s.account, &id);
    assert_eq!(inv.receipt, Some(hash));
    assert_eq!(inv.confirmation, crate::Confirmation::Receipt);
}

#[test]
fn receipt_confirm_refused_without_a_confirmer() {
    let e = Env::default();
    e.mock_all_auths();
    e.ledger().set_timestamp(NOW);
    let c = InvoiceCreditClient::new(&e, &e.register(InvoiceCredit, ()));
    let account = Address::generate(&e);
    let token = Address::generate(&e);
    let supplier = Address::generate(&e);
    c.install(&InstallParams { receipt_confirmer: None }, &rule(&e, 1, ContextRuleType::CallContract(token)), &account);
    let id = c.record_invoice(&account, &supplier, &10, &(NOW + DAY), &String::from_str(&e, "x"));
    let r = c.try_confirm_by_receipt(&account, &id, &BytesN::from_array(&e, &[0u8; 32]));
    assert_eq!(r.map(|_| ()), err(InvoiceError::NoReceiptConfirmer));
}

#[test]
fn cannot_confirm_twice_or_after_reject() {
    let s = setup();
    let id = s.confirmed(100, 7);
    assert_eq!(s.c.try_confirm_invoice(&s.account, &id).map(|_| ()), err(InvoiceError::NotPending));
    let id2 = s.invoice(50, 7);
    s.c.reject_invoice(&s.account, &id2);
    assert_eq!(s.c.try_confirm_invoice(&s.account, &id2).map(|_| ()), err(InvoiceError::NotPending));
    assert_eq!(s.c.owed(&s.account, &s.supplier), 100);
}

// ---------- paying ----------

#[test]
fn pays_up_to_what_is_owed() {
    let s = setup();
    let id = s.confirmed(100, 7);
    assert_eq!(s.pay(60), Ok(()));
    assert_eq!(s.c.owed(&s.account, &s.supplier), 40);
    assert_eq!(s.c.get_invoice(&s.account, &id).paid, 60);
    assert_eq!(s.pay(40), Ok(()));
    let inv = s.c.get_invoice(&s.account, &id);
    assert_eq!(inv.status, InvoiceStatus::Settled);
    assert_eq!(inv.settled, NOW);
    assert_eq!(s.c.open_invoices(&s.account, &s.supplier).len(), 0);
}

#[test]
fn refuses_overpaying() {
    let s = setup();
    s.confirmed(100, 7);
    assert_eq!(s.pay(101), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.c.owed(&s.account, &s.supplier), 100);
}

#[test]
fn refuses_paying_twice() {
    let s = setup();
    s.confirmed(100, 7);
    assert_eq!(s.pay(100), Ok(()));
    assert_eq!(s.pay(100), err(InvoiceError::MoreThanOwed));
}

#[test]
fn refuses_unconfirmed_invoice() {
    let s = setup();
    s.invoice(100, 7);
    assert_eq!(s.pay(1), err(InvoiceError::MoreThanOwed));
}

#[test]
fn refuses_supplier_with_no_invoice() {
    let s = setup();
    s.confirmed(100, 7);
    let stranger = Address::generate(&s.e);
    let ctx = transfer(&s.e, &s.token, &s.account, &stranger, 1);
    let r = s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(InvoiceError::MoreThanOwed));
}

#[test]
fn pays_oldest_due_first_across_invoices() {
    let s = setup();
    let later = s.confirmed(100, 20);
    let sooner = s.confirmed(50, 5);
    assert_eq!(s.c.open_invoices(&s.account, &s.supplier), vec![&s.e, sooner, later]);
    assert_eq!(s.pay(70), Ok(()));
    assert_eq!(s.c.get_invoice(&s.account, &sooner).status, InvoiceStatus::Settled);
    assert_eq!(s.c.get_invoice(&s.account, &later).paid, 20);
    assert_eq!(s.c.open_invoices(&s.account, &s.supplier), vec![&s.e, later]);
    assert_eq!(s.c.owed(&s.account, &s.supplier), 80);
}

#[test]
fn muxed_id_pays_that_invoice_only() {
    let s = setup();
    let sooner = s.confirmed(50, 5);
    let later = s.confirmed(100, 20);
    let to = <soroban_sdk::MuxedAddress as MuxedTest>::new(s.supplier.clone(), later as u64);
    let ctx = transfer_val(&s.e, &s.token, &s.account, to.into_val(&s.e), 100);
    s.c.enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(s.c.get_invoice(&s.account, &later).status, InvoiceStatus::Settled);
    assert_eq!(s.c.get_invoice(&s.account, &sooner).paid, 0);
    assert_eq!(s.c.owed(&s.account, &s.supplier), 50);
}

#[test]
fn muxed_id_refuses_overpay_wrong_supplier_and_unconfirmed() {
    let s = setup();
    let id = s.confirmed(50, 5);
    let pending = s.invoice(30, 5);
    let pay_to = |who: &Address, inv: u32, amt: i128| {
        let to = <soroban_sdk::MuxedAddress as MuxedTest>::new(who.clone(), inv as u64);
        let ctx = transfer_val(&s.e, &s.token, &s.account, to.into_val(&s.e), amt);
        s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account).map(|_| ())
    };
    assert_eq!(pay_to(&s.supplier, id, 51), err(InvoiceError::MoreThanOwed));
    let other = <soroban_sdk::MuxedAddress as MuxedTest>::generate(&s.e).address();
    assert_eq!(pay_to(&other, id, 10), err(InvoiceError::WrongSupplier));
    assert_eq!(pay_to(&s.supplier, pending, 10), err(InvoiceError::NotPayable));
    assert_eq!(pay_to(&s.supplier, 999, 10), err(InvoiceError::InvoiceNotFound));
}

#[test]
fn refuses_wrong_payer_token_function_rule_and_amount() {
    let s = setup();
    s.confirmed(100, 7);
    let other = Address::generate(&s.e);
    let try_ctx = |ctx: &Context, rule: &ContextRule| {
        s.c.try_enforce(ctx, &s.signers, rule, &s.account).map(|_| ())
    };
    assert_eq!(
        try_ctx(&transfer(&s.e, &s.token, &other, &s.supplier, 1), &s.rule),
        err(InvoiceError::PayerNotAccount)
    );
    assert_eq!(
        try_ctx(&transfer(&s.e, &other, &s.account, &s.supplier, 1), &s.rule),
        err(InvoiceError::WrongContract)
    );
    assert_eq!(try_ctx(&transfer(&s.e, &s.token, &s.account, &s.supplier, 0), &s.rule), err(InvoiceError::AmountNotPositive));
    assert_eq!(try_ctx(&transfer(&s.e, &s.token, &s.account, &s.supplier, -5), &s.rule), err(InvoiceError::AmountNotPositive));
    let approve = Context::Contract(ContractContext {
        contract: s.token.clone(),
        fn_name: Symbol::new(&s.e, "approve"),
        args: vec![&s.e, s.account.into_val(&s.e), s.supplier.into_val(&s.e), 1i128.into_val(&s.e)],
    });
    assert_eq!(try_ctx(&approve, &s.rule), err(InvoiceError::FunctionNotAllowed));
    let other_rule = rule(&s.e, 99, ContextRuleType::CallContract(s.token.clone()));
    assert_eq!(
        try_ctx(&transfer(&s.e, &s.token, &s.account, &s.supplier, 1), &other_rule),
        err(InvoiceError::WrongRule)
    );
}

#[test]
fn refuses_with_no_signers() {
    let s = setup();
    s.confirmed(100, 7);
    let ctx = transfer(&s.e, &s.token, &s.account, &s.supplier, 1);
    let r = s.c.try_enforce(&ctx, &Vec::new(&s.e), &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(InvoiceError::NoSigners));
}

// ---------- credit record ----------

#[test]
fn credit_record_counts_on_time_and_late() {
    let s = setup();
    s.confirmed(100, 2);
    s.confirmed(40, 3);
    assert_eq!(s.pay(100), Ok(()));
    s.e.ledger().set_timestamp(NOW + 10 * DAY);
    assert_eq!(s.pay(40), Ok(()));
    let r = s.c.credit_record(&s.account, &s.supplier);
    assert_eq!((r.settled, r.on_time, r.late), (2, 1, 1));
    assert_eq!(r.paid_total, 140);
    assert_eq!(r.owed, 0);
}

#[test]
fn write_off_is_supplier_only_and_clears_debt() {
    let s = setup();
    let id = s.confirmed(100, 7);
    assert_eq!(s.pay(30), Ok(()));
    s.c.write_off(&s.account, &id);
    assert_eq!(s.e.auths()[0].0, s.supplier);
    assert_eq!(s.c.owed(&s.account, &s.supplier), 0);
    assert_eq!(s.c.get_invoice(&s.account, &id).status, InvoiceStatus::WrittenOff);
    assert_eq!(s.pay(1), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.c.try_write_off(&s.account, &id).map(|_| ()), err(InvoiceError::NotPayable));
}

#[test]
fn open_list_has_a_limit() {
    let s = setup();
    for _ in 0..MAX_OPEN_PER_SUPPLIER {
        s.confirmed(1, 7);
    }
    let id = s.invoice(1, 7);
    assert_eq!(s.c.try_confirm_invoice(&s.account, &id).map(|_| ()), err(InvoiceError::TooManyOpenInvoices));
}

// ---------- install ----------

#[test]
fn install_rules() {
    let s = setup();
    assert_eq!(
        s.c.try_install(&InstallParams { receipt_confirmer: None }, &s.rule, &s.account).map(|_| ()),
        err(InvoiceError::AlreadyInstalled)
    );
    let fresh = Address::generate(&s.e);
    let bad = rule(&s.e, 3, ContextRuleType::Default);
    assert_eq!(
        s.c.try_install(&InstallParams { receipt_confirmer: None }, &bad, &fresh).map(|_| ()),
        err(InvoiceError::OnlyCallContractAllowed)
    );
}

#[test]
fn uninstall_keeps_invoices_and_reinstall_keeps_numbering() {
    let s = setup();
    let id = s.confirmed(100, 7);
    s.c.uninstall(&s.rule, &s.account);
    assert_eq!(s.pay(1), err(InvoiceError::WrongRule));
    let r2 = rule(&s.e, 8, ContextRuleType::CallContract(s.token.clone()));
    s.c.install(&InstallParams { receipt_confirmer: None }, &r2, &s.account);
    assert_eq!(s.c.get_invoice(&s.account, &id).amount, 100);
    assert_eq!(s.invoice(5, 7), id + 1);
}

// ---------- property checks ----------
//
// Random runs of record / confirm / reject / pay / write-off / time passing,
// checked after every step against a plain model of what the shop owes.
// No extra crates: a fixed xorshift generator keeps every run reproducible.

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Clone)]
struct ModelInvoice {
    id: u32,
    amount: i128,
    paid: i128,
    due: u64,
    status: InvoiceStatus,
}

fn model_owed(m: &[ModelInvoice]) -> i128 {
    m.iter()
        .filter(|i| i.status == InvoiceStatus::Confirmed)
        .map(|i| i.amount - i.paid)
        .sum()
}

fn model_open(m: &[ModelInvoice]) -> std::vec::Vec<u32> {
    let mut open: std::vec::Vec<&ModelInvoice> =
        m.iter().filter(|i| i.status == InvoiceStatus::Confirmed).collect();
    open.sort_by_key(|i| (i.due, i.id));
    open.iter().map(|i| i.id).collect()
}

fn check(s: &Setup, m: &[ModelInvoice], step: usize, seed: u64) {
    let at = |what: &str| std::format!("seed {seed} step {step}: {what}");
    let owed = s.c.owed(&s.account, &s.supplier);
    assert!(owed >= 0, "{}", at("owed went negative"));
    assert_eq!(owed, model_owed(m), "{}", at("owed differs from model"));

    let open: std::vec::Vec<u32> = s.c.open_invoices(&s.account, &s.supplier).iter().collect();
    assert_eq!(open, model_open(m), "{}", at("open list not the confirmed invoices by due date"));

    let mut settled = 0u32;
    let mut paid_total = 0i128;
    for mi in m {
        let inv = s.c.get_invoice(&s.account, &mi.id);
        assert!(inv.paid >= 0 && inv.paid <= inv.amount, "{}", at("paid outside 0..=amount"));
        assert_eq!(inv.paid, mi.paid, "{}", at("paid differs from model"));
        assert_eq!(inv.status, mi.status, "{}", at("status differs from model"));
        if inv.status == InvoiceStatus::Settled {
            settled += 1;
            assert_eq!(inv.paid, inv.amount, "{}", at("settled but not fully paid"));
        }
        paid_total += inv.paid;
    }
    let cr = s.c.credit_record(&s.account, &s.supplier);
    assert_eq!(cr.owed, owed, "{}", at("credit record owed differs"));
    assert_eq!(cr.paid_total, paid_total, "{}", at("paid_total differs from sum of payments"));
    assert_eq!(cr.settled, settled, "{}", at("settled count differs"));
    assert_eq!(cr.on_time + cr.late, cr.settled, "{}", at("on_time + late != settled"));
}

fn run_property(seed: u64, steps: usize) {
    let s = setup();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut m: std::vec::Vec<ModelInvoice> = std::vec::Vec::new();

    for step in 0..steps {
        match rng.below(10) {
            // record a new invoice
            0 | 1 => {
                let amount = 1 + rng.below(1_000) as i128;
                let days = 1 + rng.below(30);
                // Due is measured from the current ledger time, since time moves on.
                let due = s.e.ledger().timestamp() + days * DAY;
                let id = s.c.record_invoice(&s.account, &s.supplier, &amount, &due, &s.memo("stock"));
                m.push(ModelInvoice { id, amount, paid: 0, due, status: InvoiceStatus::Pending });
            }
            // confirm a pending invoice (refused once the open list is full)
            2 | 3 => {
                let pending: std::vec::Vec<usize> =
                    (0..m.len()).filter(|&i| m[i].status == InvoiceStatus::Pending).collect();
                if let Some(&i) = pending.get(rng.below(pending.len().max(1) as u64) as usize) {
                    let full = model_open(&m).len() as u32 >= MAX_OPEN_PER_SUPPLIER;
                    let r = s.c.try_confirm_invoice(&s.account, &m[i].id);
                    if full {
                        assert!(r.is_err(), "seed {seed} step {step}: confirm past the open limit");
                    } else {
                        assert!(r.is_ok(), "seed {seed} step {step}: confirm refused");
                        m[i].status = InvoiceStatus::Confirmed;
                    }
                }
            }
            // reject a pending invoice
            4 => {
                let pending: std::vec::Vec<usize> =
                    (0..m.len()).filter(|&i| m[i].status == InvoiceStatus::Pending).collect();
                if let Some(&i) = pending.get(rng.below(pending.len().max(1) as u64) as usize) {
                    s.c.reject_invoice(&s.account, &m[i].id);
                    m[i].status = InvoiceStatus::Rejected;
                }
            }
            // plain payment: allowed only for 0 < amount <= owed, oldest due first
            5 | 6 => {
                let owed = model_owed(&m);
                let amount = rng.below(owed as u64 + 200) as i128 - 50;
                let r = s.pay(amount);
                if amount > 0 && amount <= owed {
                    assert!(r.is_ok(), "seed {seed} step {step}: valid pay {amount} refused");
                    let mut left = amount;
                    for id in model_open(&m) {
                        if left == 0 {
                            break;
                        }
                        let mi = m.iter_mut().find(|i| i.id == id).unwrap();
                        let part = left.min(mi.amount - mi.paid);
                        mi.paid += part;
                        left -= part;
                        if mi.paid == mi.amount {
                            mi.status = InvoiceStatus::Settled;
                        }
                    }
                } else {
                    assert!(r.is_err(), "seed {seed} step {step}: bad pay {amount} allowed (owed {owed})");
                }
            }
            // payment to one invoice's own address
            7 => {
                if m.is_empty() {
                    continue;
                }
                let i = rng.below(m.len() as u64) as usize;
                let left = m[i].amount - m[i].paid;
                let amount = rng.below(left.max(0) as u64 + 100) as i128 - 20;
                let to = <soroban_sdk::MuxedAddress as MuxedTest>::new(s.supplier.clone(), m[i].id as u64);
                let ctx = transfer_val(&s.e, &s.token, &s.account, to.into_val(&s.e), amount);
                let r = s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
                let ok = m[i].status == InvoiceStatus::Confirmed && amount > 0 && amount <= left;
                if ok {
                    assert!(r.is_ok(), "seed {seed} step {step}: valid invoice pay refused");
                    m[i].paid += amount;
                    if m[i].paid == m[i].amount {
                        m[i].status = InvoiceStatus::Settled;
                    }
                } else {
                    assert!(r.is_err(), "seed {seed} step {step}: bad invoice pay allowed");
                }
            }
            // supplier writes off what is left
            8 => {
                if m.is_empty() {
                    continue;
                }
                let i = rng.below(m.len() as u64) as usize;
                let r = s.c.try_write_off(&s.account, &m[i].id);
                match m[i].status {
                    InvoiceStatus::Pending | InvoiceStatus::Confirmed => {
                        assert!(r.is_ok(), "seed {seed} step {step}: write-off refused");
                        m[i].status = InvoiceStatus::WrittenOff;
                    }
                    _ => assert!(r.is_err(), "seed {seed} step {step}: write-off of closed invoice"),
                }
            }
            // time passes (some invoices become late)
            _ => {
                let t = s.e.ledger().timestamp() + rng.below(10) * DAY;
                s.e.ledger().set_timestamp(t);
            }
        }
        check(&s, &m, step, seed);
    }
}

#[test]
fn property_random_runs_keep_the_books_straight() {
    for seed in 1..=60 {
        run_property(seed, 80);
    }
}
