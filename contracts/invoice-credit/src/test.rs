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
    order: u32,
}

/// Lets the agent pay bills long before they are due.
const ANY_DAY: u64 = u64::MAX;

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
    setup_with(ANY_DAY)
}

fn setup_with<'a>(pay_early_secs: u64) -> Setup<'a> {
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
    c.install(
        &InstallParams {
            receipt_confirmer: Some(confirmer.clone()), pay_early_secs
        },
        &rule,
        &account,
    );
    // A large standing order so tests that aren't about orders can invoice freely.
    let order = c.raise_order(
        &account,
        &supplier,
        &1_000_000_000,
        &String::from_str(&e, "standing order"),
    );
    Setup {
        e,
        c,
        account,
        token,
        rule,
        supplier,
        confirmer,
        signers,
        order,
    }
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
            &self.order,
            &amount,
            &(NOW + due_in_days * DAY),
            &self.memo("20 bags of rice"),
        )
    }
    fn confirmed(&self, amount: i128, due_in_days: u64) -> u32 {
        let id = self.invoice(amount, due_in_days);
        self.c.confirm_invoice(&self.account, &id, &amount);
        id
    }
    fn pay(
        &self,
        amount: i128,
    ) -> Result<(), Result<soroban_sdk::Error, soroban_sdk::InvokeError>> {
        let ctx = transfer(&self.e, &self.token, &self.account, &self.supplier, amount);
        self.c
            .try_enforce(&ctx, &self.signers, &self.rule, &self.account)
            .map(|_| ())
            .map_err(|e| e)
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
        s.c.try_record_invoice(&s.account, &s.supplier, &s.order, &0, &due, &m)
            .map(|_| ()),
        err(InvoiceError::AmountNotPositive)
    );
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.supplier, &s.order, &10, &NOW, &m)
            .map(|_| ()),
        err(InvoiceError::DueDateInPast)
    );
    let long = String::from_str(&s.e, &"a".repeat(65));
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.supplier, &s.order, &10, &due, &long)
            .map(|_| ()),
        err(InvoiceError::MemoTooLong)
    );
    assert_eq!(
        s.c.try_record_invoice(&s.account, &s.account, &s.order, &10, &due, &m)
            .map(|_| ()),
        err(InvoiceError::SupplierIsAccount)
    );
    let other = Address::generate(&s.e);
    assert_eq!(
        s.c.try_record_invoice(&other, &s.supplier, &s.order, &10, &due, &m)
            .map(|_| ()),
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
    s.c.confirm_invoice(&s.account, &id, &100);
    assert_eq!(s.e.auths()[0].0, s.account);
    assert_eq!(
        s.c.get_invoice(&s.account, &id).status,
        InvoiceStatus::Confirmed
    );
    assert_eq!(s.c.owed(&s.account, &s.supplier), 100);
    assert_eq!(s.c.open_invoices(&s.account, &s.supplier), vec![&s.e, id]);
}

#[test]
fn receipt_confirm_needs_the_confirmer_and_keeps_the_hash() {
    let s = setup();
    let id = s.invoice(100, 7);
    let hash = BytesN::from_array(&s.e, &[7u8; 32]);
    s.c.confirm_by_receipt(&s.account, &id, &hash, &100);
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
    c.install(
        &InstallParams {
            receipt_confirmer: None, pay_early_secs: ANY_DAY
        },
        &rule(&e, 1, ContextRuleType::CallContract(token)),
        &account,
    );
    let po = c.raise_order(&account, &supplier, &100, &String::from_str(&e, "po"));
    let id = c.record_invoice(
        &account,
        &supplier,
        &po,
        &10,
        &(NOW + DAY),
        &String::from_str(&e, "x"),
    );
    let r = c.try_confirm_by_receipt(&account, &id, &BytesN::from_array(&e, &[0u8; 32]), &10);
    assert_eq!(r.map(|_| ()), err(InvoiceError::NoReceiptConfirmer));
}

#[test]
fn cannot_confirm_twice_or_after_reject() {
    let s = setup();
    let id = s.confirmed(100, 7);
    assert_eq!(
        s.c.try_confirm_invoice(&s.account, &id, &100).map(|_| ()),
        err(InvoiceError::NotPending)
    );
    let id2 = s.invoice(50, 7);
    s.c.reject_invoice(&s.account, &id2);
    assert_eq!(
        s.c.try_confirm_invoice(&s.account, &id2, &50).map(|_| ()),
        err(InvoiceError::NotPending)
    );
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
    assert_eq!(
        s.c.open_invoices(&s.account, &s.supplier),
        vec![&s.e, sooner, later]
    );
    assert_eq!(s.pay(70), Ok(()));
    assert_eq!(
        s.c.get_invoice(&s.account, &sooner).status,
        InvoiceStatus::Settled
    );
    assert_eq!(s.c.get_invoice(&s.account, &later).paid, 20);
    assert_eq!(
        s.c.open_invoices(&s.account, &s.supplier),
        vec![&s.e, later]
    );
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
    assert_eq!(
        s.c.get_invoice(&s.account, &later).status,
        InvoiceStatus::Settled
    );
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
        s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account)
            .map(|_| ())
    };
    assert_eq!(pay_to(&s.supplier, id, 51), err(InvoiceError::MoreThanOwed));
    let other = <soroban_sdk::MuxedAddress as MuxedTest>::generate(&s.e).address();
    assert_eq!(pay_to(&other, id, 10), err(InvoiceError::WrongSupplier));
    assert_eq!(
        pay_to(&s.supplier, pending, 10),
        err(InvoiceError::NotPayable)
    );
    assert_eq!(
        pay_to(&s.supplier, 999, 10),
        err(InvoiceError::InvoiceNotFound)
    );
}

#[test]
fn refuses_wrong_payer_token_function_rule_and_amount() {
    let s = setup();
    s.confirmed(100, 7);
    let other = Address::generate(&s.e);
    let try_ctx = |ctx: &Context, rule: &ContextRule| {
        s.c.try_enforce(ctx, &s.signers, rule, &s.account)
            .map(|_| ())
    };
    assert_eq!(
        try_ctx(&transfer(&s.e, &s.token, &other, &s.supplier, 1), &s.rule),
        err(InvoiceError::PayerNotAccount)
    );
    assert_eq!(
        try_ctx(&transfer(&s.e, &other, &s.account, &s.supplier, 1), &s.rule),
        err(InvoiceError::WrongContract)
    );
    assert_eq!(
        try_ctx(
            &transfer(&s.e, &s.token, &s.account, &s.supplier, 0),
            &s.rule
        ),
        err(InvoiceError::AmountNotPositive)
    );
    assert_eq!(
        try_ctx(
            &transfer(&s.e, &s.token, &s.account, &s.supplier, -5),
            &s.rule
        ),
        err(InvoiceError::AmountNotPositive)
    );
    let approve = Context::Contract(ContractContext {
        contract: s.token.clone(),
        fn_name: Symbol::new(&s.e, "approve"),
        args: vec![
            &s.e,
            s.account.into_val(&s.e),
            s.supplier.into_val(&s.e),
            1i128.into_val(&s.e),
        ],
    });
    assert_eq!(
        try_ctx(&approve, &s.rule),
        err(InvoiceError::FunctionNotAllowed)
    );
    let other_rule = rule(&s.e, 99, ContextRuleType::CallContract(s.token.clone()));
    assert_eq!(
        try_ctx(
            &transfer(&s.e, &s.token, &s.account, &s.supplier, 1),
            &other_rule
        ),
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
    assert_eq!(
        s.c.get_invoice(&s.account, &id).status,
        InvoiceStatus::WrittenOff
    );
    assert_eq!(s.pay(1), err(InvoiceError::MoreThanOwed));
    assert_eq!(
        s.c.try_write_off(&s.account, &id).map(|_| ()),
        err(InvoiceError::NotPayable)
    );
}

#[test]
fn open_list_has_a_limit() {
    let s = setup();
    for _ in 0..MAX_OPEN_PER_SUPPLIER {
        s.confirmed(1, 7);
    }
    let id = s.invoice(1, 7);
    assert_eq!(
        s.c.try_confirm_invoice(&s.account, &id, &1).map(|_| ()),
        err(InvoiceError::TooManyOpenInvoices)
    );
}

// ---------- install ----------

#[test]
fn install_rules() {
    let s = setup();
    assert_eq!(
        s.c.try_install(
            &InstallParams {
                receipt_confirmer: None, pay_early_secs: ANY_DAY
            },
            &s.rule,
            &s.account
        )
        .map(|_| ()),
        err(InvoiceError::AlreadyInstalled)
    );
    let fresh = Address::generate(&s.e);
    let bad = rule(&s.e, 3, ContextRuleType::Default);
    assert_eq!(
        s.c.try_install(
            &InstallParams {
                receipt_confirmer: None, pay_early_secs: ANY_DAY
            },
            &bad,
            &fresh
        )
        .map(|_| ()),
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
    s.c.install(
        &InstallParams {
            receipt_confirmer: None, pay_early_secs: ANY_DAY
        },
        &r2,
        &s.account,
    );
    assert_eq!(s.c.get_invoice(&s.account, &id).amount, 100);
    assert_eq!(s.invoice(5, 7), id + 1);
}

// ---------- purchase orders (three-way match) ----------

impl<'a> Setup<'a> {
    fn po(&self, amount: i128) -> u32 {
        self.c.raise_order(
            &self.account,
            &self.supplier,
            &amount,
            &self.memo("PO: 20 bags of rice"),
        )
    }
    fn inv_on(
        &self,
        po: u32,
        amount: i128,
    ) -> Result<u32, Result<soroban_sdk::Error, soroban_sdk::InvokeError>> {
        self.c
            .try_record_invoice(
                &self.account,
                &self.supplier,
                &po,
                &amount,
                &(NOW + 7 * DAY),
                &self.memo("inv"),
            )
            .map(|r| r.unwrap())
            .map_err(|e| e.map(|x| x))
    }
}

#[test]
fn raising_an_order_needs_the_owner_and_good_input() {
    let s = setup();
    let po = s.po(100);
    assert_eq!(s.e.auths()[0].0, s.account);
    let o = s.c.get_order(&s.account, &po);
    assert_eq!((o.amount, o.invoiced, o.open), (100, 0, true));
    let m = s.memo("x");
    assert_eq!(
        s.c.try_raise_order(&s.account, &s.supplier, &0, &m)
            .map(|_| ()),
        err(InvoiceError::AmountNotPositive)
    );
    assert_eq!(
        s.c.try_raise_order(&s.account, &s.account, &10, &m)
            .map(|_| ()),
        err(InvoiceError::SupplierIsAccount)
    );
}

#[test]
fn order_caps_what_the_supplier_can_invoice() {
    let s = setup();
    let po = s.po(100);
    assert!(s.inv_on(po, 60).is_ok());
    assert_eq!(
        s.inv_on(po, 50).map(|_| ()),
        err(InvoiceError::MoreThanOrdered)
    );
    assert!(s.inv_on(po, 40).is_ok());
    assert_eq!(s.c.get_order(&s.account, &po).invoiced, 100);
    assert_eq!(
        s.inv_on(po, 1).map(|_| ()),
        err(InvoiceError::MoreThanOrdered)
    );
}

#[test]
fn invoice_needs_a_real_open_order_for_that_supplier() {
    let s = setup();
    assert_eq!(
        s.inv_on(999, 10).map(|_| ()),
        err(InvoiceError::OrderNotFound)
    );
    let po = s.po(100);
    let other = <soroban_sdk::MuxedAddress as MuxedTest>::generate(&s.e).address();
    let r =
        s.c.try_record_invoice(&s.account, &other, &po, &10, &(NOW + DAY), &s.memo("x"));
    assert_eq!(r.map(|_| ()), err(InvoiceError::WrongSupplier));
    s.c.close_order(&s.account, &po);
    assert_eq!(s.e.auths()[0].0, s.account);
    assert_eq!(s.inv_on(po, 10).map(|_| ()), err(InvoiceError::OrderClosed));
    assert_eq!(
        s.c.try_close_order(&s.account, &po).map(|_| ()),
        err(InvoiceError::OrderClosed)
    );
}

#[test]
fn short_delivery_pays_only_what_arrived() {
    let s = setup();
    let po = s.po(100);
    let id = s.inv_on(po, 100).unwrap();
    // Supplier billed 100 but only 70 worth arrived.
    s.c.confirm_invoice(&s.account, &id, &70);
    let inv = s.c.get_invoice(&s.account, &id);
    assert_eq!((inv.received, inv.payable), (70, 70));
    assert_eq!(s.c.owed(&s.account, &s.supplier), 70);
    assert_eq!(s.pay(71), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.pay(70), Ok(()));
    assert_eq!(
        s.c.get_invoice(&s.account, &id).status,
        InvoiceStatus::Settled
    );
}

#[test]
fn counting_more_than_billed_still_pays_the_invoice_only() {
    let s = setup();
    let id = s.inv_on(s.po(100), 100).unwrap();
    s.c.confirm_invoice(&s.account, &id, &150);
    assert_eq!(s.c.get_invoice(&s.account, &id).payable, 100);
    assert_eq!(s.pay(101), err(InvoiceError::MoreThanOwed));
}

#[test]
fn short_delivery_by_receipt_and_muxed_pay_use_payable() {
    let s = setup();
    let id = s.inv_on(s.po(100), 100).unwrap();
    s.c.confirm_by_receipt(&s.account, &id, &BytesN::from_array(&s.e, &[1u8; 32]), &40);
    let to = <soroban_sdk::MuxedAddress as MuxedTest>::new(s.supplier.clone(), id as u64);
    let pay = |amt: i128| {
        let ctx = transfer_val(&s.e, &s.token, &s.account, to.clone().into_val(&s.e), amt);
        s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account)
            .map(|_| ())
    };
    assert_eq!(pay(41), err(InvoiceError::MoreThanOwed));
    assert_eq!(pay(40), Ok(()));
    assert_eq!(
        s.c.get_invoice(&s.account, &id).status,
        InvoiceStatus::Settled
    );
}

#[test]
fn received_must_be_positive() {
    let s = setup();
    let id = s.invoice(100, 7);
    assert_eq!(
        s.c.try_confirm_invoice(&s.account, &id, &0).map(|_| ()),
        err(InvoiceError::AmountNotPositive)
    );
}

#[test]
fn rejecting_or_writing_off_a_pending_invoice_frees_the_order() {
    let s = setup();
    let po = s.po(100);
    let a = s.inv_on(po, 100).unwrap();
    s.c.reject_invoice(&s.account, &a);
    assert_eq!(s.c.get_order(&s.account, &po).invoiced, 0);
    let b = s.inv_on(po, 100).unwrap();
    s.c.write_off(&s.account, &b);
    assert_eq!(s.c.get_order(&s.account, &po).invoiced, 0);
    assert!(s.inv_on(po, 100).is_ok());
}

#[test]
fn verified_unpaid_lists_confirmed_invoices_by_due_date() {
    let s = setup();
    let later = s.confirmed(100, 20);
    let sooner = s.confirmed(50, 5);
    s.invoice(30, 1); // pending, not verified
    let list = s.c.verified_unpaid(&s.account, &s.supplier);
    let ids: std::vec::Vec<u32> = list.iter().map(|i| i.id).collect();
    assert_eq!(ids, std::vec![sooner, later]);
    assert_eq!(s.pay(50), Ok(()));
    assert_eq!(s.c.verified_unpaid(&s.account, &s.supplier).len(), 1);
}


// ---------- early pay: selling a stock-checked invoice to a lender ----------

impl<'a> Setup<'a> {
    fn by_receipt(&self, amount: i128, received: i128, due_in_days: u64, tag: u8) -> u32 {
        let id = self.invoice(amount, due_in_days);
        self.c.confirm_by_receipt(
            &self.account,
            &id,
            &BytesN::from_array(&self.e, &[tag; 32]),
            &received,
        );
        id
    }
    fn pay_to(
        &self,
        to: &Address,
        amount: i128,
    ) -> Result<(), Result<soroban_sdk::Error, soroban_sdk::InvokeError>> {
        let ctx = transfer(&self.e, &self.token, &self.account, to, amount);
        self.c
            .try_enforce(&ctx, &self.signers, &self.rule, &self.account)
            .map(|_| ())
    }
}

#[test]
fn sold_invoice_is_paid_to_the_lender_only() {
    let s = setup();
    let lender = Address::generate(&s.e);
    let id = s.by_receipt(100, 80, 30, 1);
    assert_eq!(s.c.assign_invoice(&s.account, &id, &lender), 80);
    assert_eq!(s.c.assignee(&s.account, &id), Some(lender.clone()));
    // The supplier can no longer be paid for it.
    assert_eq!(s.pay(1), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.c.open_invoices(&s.account, &s.supplier).len(), 0);
    // The lender can be paid only what arrived.
    assert_eq!(s.pay_to(&lender, 81), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.pay_to(&lender, 80), Ok(()));
    let inv = s.c.get_invoice(&s.account, &id);
    assert_eq!(inv.status, InvoiceStatus::Settled);
    // The supplier's record still counts the bill as paid on time.
    let rec = s.c.credit_record(&s.account, &s.supplier);
    assert_eq!((rec.settled, rec.on_time, rec.owed, rec.paid_total), (1, 1, 0, 80));
    assert_eq!(s.c.open_invoices(&s.account, &lender).len(), 0);
}

#[test]
fn only_a_receipt_confirmed_unpaid_invoice_not_yet_due_can_be_sold() {
    let s = setup();
    let lender = Address::generate(&s.e);
    let pending = s.invoice(100, 30);
    assert_eq!(
        s.c.try_assign_invoice(&s.account, &pending, &lender),
        Err(Ok(soroban_sdk::Error::from_contract_error(
            InvoiceError::NotFinanceable as u32
        )))
    );
    let owner_only = s.confirmed(100, 30);
    assert_eq!(
        s.c.try_assign_invoice(&s.account, &owner_only, &lender),
        Err(Ok(soroban_sdk::Error::from_contract_error(
            InvoiceError::NotFinanceable as u32
        )))
    );
    let overdue = s.by_receipt(100, 100, 2, 2);
    s.e.ledger().set_timestamp(NOW + 3 * DAY);
    assert_eq!(
        s.c.try_assign_invoice(&s.account, &overdue, &lender),
        Err(Ok(soroban_sdk::Error::from_contract_error(
            InvoiceError::NotFinanceable as u32
        )))
    );
}

#[test]
fn an_invoice_is_sold_once_to_someone_else_and_never_written_off() {
    let s = setup();
    let lender = Address::generate(&s.e);
    let id = s.by_receipt(100, 100, 30, 3);
    let bad = |to: &Address| {
        s.c.try_assign_invoice(&s.account, &id, to)
            .map(|_| ())
    };
    assert_eq!(bad(&s.account), err(InvoiceError::BadAssignee));
    assert_eq!(bad(&s.supplier), err(InvoiceError::BadAssignee));
    s.c.assign_invoice(&s.account, &id, &lender);
    assert_eq!(bad(&Address::generate(&s.e)), err(InvoiceError::AlreadyAssigned));
    assert_eq!(
        s.c.try_write_off(&s.account, &id).map(|_| ()),
        err(InvoiceError::InvoiceAssigned)
    );
    // Nor can a lender see it as fundable a second time.
    assert_eq!(s.c.financeable_invoices(&s.account, &s.supplier).invoices.len(), 0);
}

#[test]
fn selling_needs_the_supplier_to_sign() {
    let s = setup();
    let lender = Address::generate(&s.e);
    let id = s.by_receipt(100, 100, 30, 4);
    s.e.set_auths(&[]);
    assert!(s.c.try_assign_invoice(&s.account, &id, &lender).is_err());
}

#[test]
fn muxed_payment_to_the_supplier_for_a_sold_invoice_is_refused() {
    let s = setup();
    let lender = Address::generate(&s.e);
    let id = s.by_receipt(100, 100, 30, 5);
    s.c.assign_invoice(&s.account, &id, &lender);
    let to = soroban_sdk::MuxedAddress::new(&s.supplier, id as u64);
    let ctx = transfer_val(&s.e, &s.token, &s.account, to.into_val(&s.e), 10);
    assert_eq!(
        s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account).map(|_| ()),
        err(InvoiceError::WrongSupplier)
    );
}

#[test]
fn other_bills_from_the_supplier_stay_payable_to_the_supplier() {
    let s = setup();
    let lender = Address::generate(&s.e);
    let sold = s.by_receipt(100, 100, 10, 6);
    let kept = s.by_receipt(60, 60, 20, 7);
    s.c.assign_invoice(&s.account, &sold, &lender);
    assert_eq!(s.pay(61), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.pay(60), Ok(()));
    assert_eq!(s.c.get_invoice(&s.account, &kept).status, InvoiceStatus::Settled);
    assert_eq!(s.c.get_invoice(&s.account, &sold).status, InvoiceStatus::Confirmed);
    assert_eq!(s.c.owed(&s.account, &s.supplier), 100);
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
    payable: i128,
    paid: i128,
    due: u64,
    status: InvoiceStatus,
}

fn model_owed(m: &[ModelInvoice]) -> i128 {
    m.iter()
        .filter(|i| i.status == InvoiceStatus::Confirmed)
        .map(|i| i.payable - i.paid)
        .sum()
}

fn model_open(m: &[ModelInvoice]) -> std::vec::Vec<u32> {
    let mut open: std::vec::Vec<&ModelInvoice> = m
        .iter()
        .filter(|i| i.status == InvoiceStatus::Confirmed)
        .collect();
    open.sort_by_key(|i| (i.due, i.id));
    open.iter().map(|i| i.id).collect()
}

fn check(s: &Setup, m: &[ModelInvoice], step: usize, seed: u64) {
    let at = |what: &str| std::format!("seed {seed} step {step}: {what}");
    let owed = s.c.owed(&s.account, &s.supplier);
    assert!(owed >= 0, "{}", at("owed went negative"));
    assert_eq!(owed, model_owed(m), "{}", at("owed differs from model"));

    let open: std::vec::Vec<u32> = s.c.open_invoices(&s.account, &s.supplier).iter().collect();
    assert_eq!(
        open,
        model_open(m),
        "{}",
        at("open list not the confirmed invoices by due date")
    );

    let mut settled = 0u32;
    let mut paid_total = 0i128;
    for mi in m {
        let inv = s.c.get_invoice(&s.account, &mi.id);
        assert!(
            inv.paid >= 0 && inv.paid <= inv.amount,
            "{}",
            at("paid outside 0..=amount")
        );
        assert!(inv.payable <= inv.amount, "{}", at("payable above invoice"));
        assert_eq!(
            inv.payable,
            mi.payable,
            "{}",
            at("payable differs from model")
        );
        assert!(
            inv.paid <= inv.payable || inv.status == InvoiceStatus::Pending,
            "{}",
            at("paid above payable")
        );
        assert_eq!(inv.paid, mi.paid, "{}", at("paid differs from model"));
        assert_eq!(inv.status, mi.status, "{}", at("status differs from model"));
        if inv.status == InvoiceStatus::Settled {
            settled += 1;
            assert_eq!(
                inv.paid,
                inv.payable,
                "{}",
                at("settled but payable not fully paid")
            );
        }
        paid_total += inv.paid;
    }
    let cr = s.c.credit_record(&s.account, &s.supplier);
    assert_eq!(cr.owed, owed, "{}", at("credit record owed differs"));
    assert_eq!(
        cr.paid_total,
        paid_total,
        "{}",
        at("paid_total differs from sum of payments")
    );
    assert_eq!(cr.settled, settled, "{}", at("settled count differs"));
    assert_eq!(
        cr.on_time + cr.late,
        cr.settled,
        "{}",
        at("on_time + late != settled")
    );
}

fn run_property(seed: u64, steps: usize) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    // A third of the runs may pay any time; the rest only close to the due date.
    let early = if seed % 3 == 0 {
        ANY_DAY
    } else {
        rng.below(20) * DAY
    };
    let s = setup_with(early);
    let mut m: std::vec::Vec<ModelInvoice> = std::vec::Vec::new();

    for step in 0..steps {
        match rng.below(10) {
            // record a new invoice
            0 | 1 => {
                let amount = 1 + rng.below(1_000) as i128;
                let days = 1 + rng.below(30);
                // Due is measured from the current ledger time, since time moves on.
                let due = s.e.ledger().timestamp() + days * DAY;
                let id = s.c.record_invoice(
                    &s.account,
                    &s.supplier,
                    &s.order,
                    &amount,
                    &due,
                    &s.memo("stock"),
                );
                m.push(ModelInvoice {
                    id,
                    amount,
                    payable: 0,
                    paid: 0,
                    due,
                    status: InvoiceStatus::Pending,
                });
            }
            // confirm a pending invoice (refused once the open list is full)
            2 | 3 => {
                let pending: std::vec::Vec<usize> = (0..m.len())
                    .filter(|&i| m[i].status == InvoiceStatus::Pending)
                    .collect();
                if let Some(&i) = pending.get(rng.below(pending.len().max(1) as u64) as usize) {
                    let full = model_open(&m).len() as u32 >= MAX_OPEN_PER_SUPPLIER;
                    // Sometimes the delivery is short, sometimes the count is over the invoice.
                    let received = 1 + rng.below(m[i].amount as u64 + 50) as i128;
                    let r = s.c.try_confirm_invoice(&s.account, &m[i].id, &received);
                    if full {
                        assert!(
                            r.is_err(),
                            "seed {seed} step {step}: confirm past the open limit"
                        );
                    } else {
                        assert!(r.is_ok(), "seed {seed} step {step}: confirm refused");
                        m[i].status = InvoiceStatus::Confirmed;
                        m[i].payable = received.min(m[i].amount);
                    }
                }
            }
            // reject a pending invoice
            4 => {
                let pending: std::vec::Vec<usize> = (0..m.len())
                    .filter(|&i| m[i].status == InvoiceStatus::Pending)
                    .collect();
                if let Some(&i) = pending.get(rng.below(pending.len().max(1) as u64) as usize) {
                    s.c.reject_invoice(&s.account, &m[i].id);
                    m[i].status = InvoiceStatus::Rejected;
                }
            }
            // plain payment: allowed only for 0 < amount <= what is due, oldest first
            5 | 6 => {
                let owed = model_owed(&m);
                let amount = rng.below(owed as u64 + 200) as i128 - 50;
                let r = s.pay(amount);
                let until = s.e.ledger().timestamp().saturating_add(early);
                let due_now: i128 = m
                    .iter()
                    .filter(|i| i.status == InvoiceStatus::Confirmed && i.due <= until)
                    .map(|i| i.payable - i.paid)
                    .sum();
                if amount > 0 && amount <= due_now {
                    assert!(
                        r.is_ok(),
                        "seed {seed} step {step}: valid pay {amount} refused"
                    );
                    let mut left = amount;
                    for id in model_open(&m) {
                        if left == 0 {
                            break;
                        }
                        let mi = m.iter_mut().find(|i| i.id == id).unwrap();
                        let part = left.min(mi.payable - mi.paid);
                        mi.paid += part;
                        left -= part;
                        if mi.paid == mi.payable {
                            mi.status = InvoiceStatus::Settled;
                        }
                    }
                } else {
                    assert!(
                        r.is_err(),
                        "seed {seed} step {step}: bad pay {amount} allowed (owed {owed})"
                    );
                }
            }
            // payment to one invoice's own address
            7 => {
                if m.is_empty() {
                    continue;
                }
                let i = rng.below(m.len() as u64) as usize;
                let left = m[i].payable - m[i].paid;
                let amount = rng.below(left.max(0) as u64 + 100) as i128 - 20;
                let to = <soroban_sdk::MuxedAddress as MuxedTest>::new(
                    s.supplier.clone(),
                    m[i].id as u64,
                );
                let ctx = transfer_val(&s.e, &s.token, &s.account, to.into_val(&s.e), amount);
                let r = s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
                let ok = m[i].status == InvoiceStatus::Confirmed
                    && amount > 0
                    && amount <= left
                    && m[i].due <= s.e.ledger().timestamp().saturating_add(early);
                if ok {
                    assert!(
                        r.is_ok(),
                        "seed {seed} step {step}: valid invoice pay refused"
                    );
                    m[i].paid += amount;
                    if m[i].paid == m[i].payable {
                        m[i].status = InvoiceStatus::Settled;
                    }
                } else {
                    assert!(
                        r.is_err(),
                        "seed {seed} step {step}: bad invoice pay allowed"
                    );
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
                    _ => assert!(
                        r.is_err(),
                        "seed {seed} step {step}: write-off of closed invoice"
                    ),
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
    // FUZZ_SEEDS / FUZZ_STEPS make this the long run in CI (see fuzz.yml).
    let env = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (seeds, steps) = (env("FUZZ_SEEDS", 60), env("FUZZ_STEPS", 80) as usize);
    let first = env("FUZZ_FIRST_SEED", 1);
    for seed in first..first + seeds {
        run_property(seed, steps);
    }
}

// ---------- paying only when due ----------

#[test]
fn a_bill_is_not_paid_before_it_is_due() {
    let s = setup_with(0);
    let id = s.confirmed(100, 7);
    assert_eq!(s.pay(100), err(InvoiceError::NotDueYet));
    assert_eq!(s.pay(1), err(InvoiceError::NotDueYet));
    let to = <soroban_sdk::MuxedAddress as MuxedTest>::new(s.supplier.clone(), id as u64);
    let ctx = transfer_val(&s.e, &s.token, &s.account, to.into_val(&s.e), 100);
    assert_eq!(
        s.c.try_enforce(&ctx, &s.signers, &s.rule, &s.account)
            .map(|_| ()),
        err(InvoiceError::NotDueYet)
    );
    s.e.ledger().set_timestamp(NOW + 7 * DAY);
    assert_eq!(s.pay(100), Ok(()));
}

#[test]
fn only_the_due_part_can_be_paid() {
    let s = setup_with(0);
    s.confirmed(40, 1);
    s.confirmed(60, 30);
    s.e.ledger().set_timestamp(NOW + DAY);
    assert_eq!(s.pay(41), err(InvoiceError::NotDueYet));
    assert_eq!(s.pay(101), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.pay(40), Ok(()));
    assert_eq!(s.c.owed(&s.account, &s.supplier), 60);
}

#[test]
fn the_owner_can_allow_paying_some_days_early() {
    let s = setup_with(3 * DAY);
    s.confirmed(100, 7);
    s.e.ledger().set_timestamp(NOW + 4 * DAY - 1);
    assert_eq!(s.pay(100), err(InvoiceError::NotDueYet));
    s.e.ledger().set_timestamp(NOW + 4 * DAY);
    assert_eq!(s.pay(100), Ok(()));
}

// ---------- receipt confirmer ----------

/// Calls confirm_by_receipt with only `who` signing (no blanket auth).
fn receipt_as(
    s: &Setup,
    who: &Address,
    account: &Address,
    id: u32,
    receipt: &BytesN<32>,
    received: i128,
) -> bool {
    use soroban_sdk::testutils::{MockAuth, MockAuthInvoke};
    let args = (account.clone(), id, receipt.clone(), received).into_val(&s.e);
    s.c.mock_auths(&[MockAuth {
        address: who,
        invoke: &MockAuthInvoke {
            contract: &s.c.address,
            fn_name: "confirm_by_receipt",
            args,
            sub_invokes: &[],
        },
    }])
    .try_confirm_by_receipt(account, &id, receipt, &received)
    .is_ok()
}

#[test]
fn only_the_chosen_confirmer_can_confirm_by_receipt() {
    let s = setup();
    let id = s.invoice(100, 7);
    let hash = BytesN::from_array(&s.e, &[3u8; 32]);
    let stranger = Address::generate(&s.e);
    // Not the shop account, not a stranger. (The supplier is a G-account,
    // which this mock can't sign for; it is just another non-confirmer.)
    assert!(!receipt_as(&s, &s.account, &s.account, id, &hash, 100));
    assert!(!receipt_as(&s, &stranger, &s.account, id, &hash, 100));
    assert_eq!(
        s.c.get_invoice(&s.account, &id).status,
        InvoiceStatus::Pending
    );
    // The confirmer chosen at install can.
    assert!(receipt_as(&s, &s.confirmer, &s.account, id, &hash, 100));
    assert_eq!(
        s.c.get_invoice(&s.account, &id).status,
        InvoiceStatus::Confirmed
    );
}

#[test]
fn a_confirmer_cannot_confirm_another_shops_invoice() {
    let s = setup();
    // A second shop on the same contract, with its own confirmer.
    let shop2 = Address::generate(&s.e);
    let confirmer2 = Address::generate(&s.e);
    let rule2 = rule(&s.e, 1, ContextRuleType::CallContract(s.token.clone()));
    s.c.install(
        &InstallParams {
            receipt_confirmer: Some(confirmer2.clone()), pay_early_secs: ANY_DAY
        },
        &rule2,
        &shop2,
    );
    let po2 = s.c.raise_order(&shop2, &s.supplier, &100, &s.memo("po"));
    let id2 =
        s.c.record_invoice(&shop2, &s.supplier, &po2, &100, &(NOW + DAY), &s.memo("x"));
    let hash = BytesN::from_array(&s.e, &[4u8; 32]);
    assert!(!receipt_as(&s, &s.confirmer, &shop2, id2, &hash, 100));
    assert!(receipt_as(&s, &confirmer2, &shop2, id2, &hash, 100));
}

#[test]
fn one_receipt_confirms_one_invoice() {
    let s = setup();
    let a = s.invoice(100, 7);
    let b = s.invoice(100, 8);
    let hash = BytesN::from_array(&s.e, &[5u8; 32]);
    s.c.confirm_by_receipt(&s.account, &a, &hash, &100);
    assert_eq!(s.c.receipt_invoice(&s.account, &hash), Some(a));
    let r = s.c.try_confirm_by_receipt(&s.account, &b, &hash, &100);
    assert_eq!(r.map(|_| ()), err(InvoiceError::ReceiptAlreadyUsed));
    assert_eq!(
        s.c.get_invoice(&s.account, &b).status,
        InvoiceStatus::Pending
    );
    // The agent can pay invoice a, but not b.
    assert_eq!(s.pay(101), err(InvoiceError::MoreThanOwed));
    assert_eq!(s.pay(100), Ok(()));
    // A fresh receipt still works for b.
    s.c.confirm_by_receipt(&s.account, &b, &BytesN::from_array(&s.e, &[6u8; 32]), &100);
    assert_eq!(
        s.c.get_invoice(&s.account, &b).status,
        InvoiceStatus::Confirmed
    );
}

#[test]
fn the_same_receipt_hash_is_fine_in_another_shop() {
    let s = setup();
    let shop2 = Address::generate(&s.e);
    let rule2 = rule(&s.e, 1, ContextRuleType::CallContract(s.token.clone()));
    s.c.install(
        &InstallParams {
            receipt_confirmer: Some(s.confirmer.clone()), pay_early_secs: ANY_DAY
        },
        &rule2,
        &shop2,
    );
    let po2 = s.c.raise_order(&shop2, &s.supplier, &100, &s.memo("po"));
    let id2 =
        s.c.record_invoice(&shop2, &s.supplier, &po2, &100, &(NOW + DAY), &s.memo("x"));
    let id1 = s.invoice(100, 7);
    let hash = BytesN::from_array(&s.e, &[8u8; 32]);
    s.c.confirm_by_receipt(&s.account, &id1, &hash, &100);
    s.c.confirm_by_receipt(&shop2, &id2, &hash, &100);
    assert_eq!(s.c.receipt_invoice(&shop2, &hash), Some(id2));
}

#[test]
fn receipt_confirm_refuses_bad_states_and_amounts() {
    let s = setup();
    let h = |n: u8| BytesN::from_array(&s.e, &[n; 32]);
    // Zero or negative received.
    let id = s.invoice(100, 7);
    assert_eq!(
        s.c.try_confirm_by_receipt(&s.account, &id, &h(10), &0)
            .map(|_| ()),
        err(InvoiceError::AmountNotPositive)
    );
    assert_eq!(
        s.c.try_confirm_by_receipt(&s.account, &id, &h(10), &-5)
            .map(|_| ()),
        err(InvoiceError::AmountNotPositive)
    );
    // A refused attempt doesn't burn the receipt.
    assert_eq!(s.c.receipt_invoice(&s.account, &h(10)), None);
    // Already confirmed by the owner.
    let owned = s.confirmed(100, 7);
    assert_eq!(
        s.c.try_confirm_by_receipt(&s.account, &owned, &h(11), &100)
            .map(|_| ()),
        err(InvoiceError::NotPending)
    );
    // Rejected.
    let rej = s.invoice(50, 7);
    s.c.reject_invoice(&s.account, &rej);
    assert_eq!(
        s.c.try_confirm_by_receipt(&s.account, &rej, &h(12), &50)
            .map(|_| ()),
        err(InvoiceError::NotPending)
    );
    // No such invoice.
    assert_eq!(
        s.c.try_confirm_by_receipt(&s.account, &999, &h(13), &50)
            .map(|_| ()),
        err(InvoiceError::InvoiceNotFound)
    );
    // The owner can't confirm a receipt-confirmed invoice again either.
    let r = s.invoice(70, 7);
    s.c.confirm_by_receipt(&s.account, &r, &h(14), &70);
    assert_eq!(
        s.c.try_confirm_invoice(&s.account, &r, &70).map(|_| ()),
        err(InvoiceError::NotPending)
    );
}


// ---------- financeable invoices ----------

#[test]
fn financeable_lists_only_receipt_confirmed_unpaid_not_yet_due() {
    let s = setup();
    let receipt = |n: u8| BytesN::from_array(&s.e, &[n; 32]);
    // Owner-confirmed only: left out, nobody else checked the stock.
    s.confirmed(100, 10);
    // Counted in by the stock app, due in 20 days: in.
    let later = s.invoice(80, 20);
    s.c.confirm_by_receipt(&s.account, &later, &receipt(1), &80);
    // Counted in short, due in 5 days: in, at what arrived.
    let sooner = s.invoice(50, 5);
    s.c.confirm_by_receipt(&s.account, &sooner, &receipt(2), &30);
    // Still pending: left out.
    s.invoice(40, 7);
    // Counted in, due tomorrow, but will be overdue: left out once late.
    let soon_late = s.invoice(20, 1);
    s.c.confirm_by_receipt(&s.account, &soon_late, &receipt(3), &20);

    let f = s.c.financeable_invoices(&s.account, &s.supplier);
    let ids: std::vec::Vec<u32> = f.invoices.iter().map(|i| i.id).collect();
    assert_eq!(ids, std::vec![soon_late, sooner, later]);
    assert_eq!(f.unpaid_total, 20 + 30 + 80);
    assert_eq!(f.as_of, NOW);

    // Two days later the 1-day bill is overdue and drops out.
    s.e.ledger().set_timestamp(NOW + 2 * DAY);
    let f = s.c.financeable_invoices(&s.account, &s.supplier);
    let ids: std::vec::Vec<u32> = f.invoices.iter().map(|i| i.id).collect();
    assert_eq!(ids, std::vec![sooner, later]);
    assert_eq!(f.unpaid_total, 30 + 80);
}

#[test]
fn financeable_shrinks_as_the_shop_pays() {
    let s = setup();
    let id = s.invoice(80, 20);
    s.c.confirm_by_receipt(&s.account, &id, &BytesN::from_array(&s.e, &[9; 32]), &80);
    assert_eq!(s.pay(50), Ok(()));
    let f = s.c.financeable_invoices(&s.account, &s.supplier);
    assert_eq!(f.unpaid_total, 30);
    assert_eq!(s.pay(30), Ok(()));
    let f = s.c.financeable_invoices(&s.account, &s.supplier);
    assert_eq!(f.invoices.len(), 0);
    assert_eq!(f.unpaid_total, 0);
    assert_eq!(f.record.settled, 1);
}
