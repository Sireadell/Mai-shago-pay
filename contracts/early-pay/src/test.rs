extern crate std;

use soroban_sdk::{
    auth::{Context, ContractContext},
    contract, contractimpl, contracttype, symbol_short,
    testutils::{Address as _, Ledger as _},
    token::{StellarAssetClient, TokenClient},
    vec, Address, BytesN, Env, IntoVal, Map, String, Vec,
};
use stellar_accounts::smart_account::{ContextRule, ContextRuleType, Signer};

use crate::{EarlyPay, EarlyPayClient, EarlyPayError, Positions, Request};
use invoice_credit::{InstallParams, InvoiceCredit as Ic, InvoiceCreditClient as IcClient, InvoiceStatus};

const DAY: u64 = 86_400;
const NOW: u64 = 1_765_800_000;

// ---------- a small stand-in for a Blend v2 pool ----------
// Same `submit` interface and request types. Collateral and debt are counted
// one for one (XLM priced at 1 USDC), and a borrow may not exceed the collateral.

#[contracttype]
#[derive(Clone)]
enum PoolKey {
    Usdc,
    Xlm,
    Col(Address),
    Debt(Address),
}

#[contract]
pub struct MockPool;

/// Lets the agent pay bills long before they are due.
const ANY_DAY: u64 = u64::MAX;

#[contractimpl]
impl MockPool {
    pub fn __constructor(e: &Env, usdc: Address, xlm: Address) {
        e.storage().instance().set(&PoolKey::Usdc, &usdc);
        e.storage().instance().set(&PoolKey::Xlm, &xlm);
    }
    fn get(e: &Env, k: &PoolKey) -> i128 {
        e.storage().instance().get(k).unwrap_or(0)
    }
    /// Adds interest to a borrower's debt.
    pub fn accrue(e: &Env, who: Address, amount: i128) {
        let k = PoolKey::Debt(who);
        let d = Self::get(e, &k);
        e.storage().instance().set(&k, &(d + amount));
    }
    pub fn submit(
        e: &Env,
        from: Address,
        spender: Address,
        to: Address,
        requests: Vec<Request>,
    ) -> Positions {
        spender.require_auth();
        if from != spender {
            from.require_auth();
        }
        let me = e.current_contract_address();
        let usdc: Address = e.storage().instance().get(&PoolKey::Usdc).unwrap();
        let xlm: Address = e.storage().instance().get(&PoolKey::Xlm).unwrap();
        for r in requests.iter() {
            let ck = PoolKey::Col(from.clone());
            let dk = PoolKey::Debt(from.clone());
            let col = Self::get(e, &ck);
            let debt = Self::get(e, &dk);
            match r.request_type {
                2 => {
                    assert_eq!(r.address, xlm);
                    TokenClient::new(e, &xlm).transfer(&spender, &me, &r.amount);
                    e.storage().instance().set(&ck, &(col + r.amount));
                }
                3 => {
                    assert!(col - r.amount >= debt, "would not cover the debt");
                    TokenClient::new(e, &xlm).transfer(&me, &to, &r.amount);
                    e.storage().instance().set(&ck, &(col - r.amount));
                }
                4 => {
                    assert_eq!(r.address, usdc);
                    assert!(debt + r.amount <= col, "not enough collateral");
                    TokenClient::new(e, &usdc).transfer(&me, &to, &r.amount);
                    e.storage().instance().set(&dk, &(debt + r.amount));
                }
                5 => {
                    TokenClient::new(e, &usdc).transfer(&spender, &me, &r.amount);
                    if r.amount > debt {
                        TokenClient::new(e, &usdc).transfer(&me, &to, &(r.amount - debt));
                        e.storage().instance().set(&dk, &0i128);
                    } else {
                        e.storage().instance().set(&dk, &(debt - r.amount));
                    }
                }
                _ => panic!("bad request"),
            }
        }
        Self::get_positions(e, from)
    }
    pub fn get_positions(e: &Env, address: Address) -> Positions {
        let mut liabilities = Map::new(e);
        let d = Self::get(e, &PoolKey::Debt(address.clone()));
        if d > 0 {
            liabilities.set(3u32, d);
        }
        let mut collateral = Map::new(e);
        let c = Self::get(e, &PoolKey::Col(address));
        if c > 0 {
            collateral.set(0u32, c);
        }
        Positions {
            liabilities,
            collateral,
            supply: Map::new(e),
        }
    }
}

// ---------- setup: a shop, its invoice policy, a supplier, Blend, early pay ----------

struct T<'a> {
    e: Env,
    ic: IcClient<'a>,
    ep: EarlyPayClient<'a>,
    pool: MockPoolClient<'a>,
    usdc: TokenClient<'a>,
    shop: Address,
    supplier: Address,
    financier: Address,
    token_rule: ContextRule,
    order: u32,
}

fn setup<'a>() -> T<'a> {
    let e = Env::default();
    e.mock_all_auths();
    e.ledger().set_timestamp(NOW);
    let admin = Address::generate(&e);
    let usdc_id = e.register_stellar_asset_contract_v2(admin.clone()).address();
    let xlm_id = e.register_stellar_asset_contract_v2(admin.clone()).address();
    let pool_id = e.register(MockPool, (usdc_id.clone(), xlm_id.clone()));
    // Blend's lenders: the pool holds USDC to lend.
    StellarAssetClient::new(&e, &usdc_id).mint(&pool_id, &1_000_000);
    let ic_id = e.register(Ic, ());
    let ic = IcClient::new(&e, &ic_id);
    let financier = Address::generate(&e);
    StellarAssetClient::new(&e, &xlm_id).mint(&financier, &10_000);
    let ep_id = e.register(
        EarlyPay,
        (
            financier.clone(),
            pool_id.clone(),
            usdc_id.clone(),
            xlm_id.clone(),
            ic_id.clone(),
            200u32,
        ),
    );
    let shop = Address::generate(&e);
    // A contract address, so it can hold the test USDC without a trustline.
    let supplier = Address::generate(&e);
    let confirmer = Address::generate(&e);
    let token_rule = ContextRule {
        id: 7,
        context_type: ContextRuleType::CallContract(usdc_id.clone()),
        name: String::from_str(&e, "agent pays suppliers"),
        signers: Vec::new(&e),
        signer_ids: Vec::new(&e),
        policies: Vec::new(&e),
        policy_ids: Vec::new(&e),
        valid_until: None,
    };
    ic.install(
        &InstallParams {
            receipt_confirmer: Some(confirmer.clone()), pay_early_secs: ANY_DAY
        },
        &token_rule,
        &shop,
    );
    let order = ic.raise_order(&shop, &supplier, &100_000, &String::from_str(&e, "rice"));
    T {
        ep: EarlyPayClient::new(&e, &ep_id),
        pool: MockPoolClient::new(&e, &pool_id),
        usdc: TokenClient::new(&e, &usdc_id),
        e,
        ic,
        shop,
        supplier,
        financier,
        token_rule,
        order,
    }
}

impl<'a> T<'a> {
    fn bill(&self, amount: i128, received: Option<i128>, tag: u8) -> u32 {
        let id = self.ic.record_invoice(
            &self.shop,
            &self.supplier,
            &self.order,
            &amount,
            &(NOW + 30 * DAY),
            &String::from_str(&self.e, "20 bags of rice"),
        );
        if let Some(r) = received {
            self.ic
                .confirm_by_receipt(&self.shop, &id, &BytesN::from_array(&self.e, &[tag; 32]), &r);
        }
        id
    }
    /// The shop's agent pays `to`, checked by the shop's own invoice policy,
    /// then the USDC moves.
    fn shop_pays(&self, to: &Address, amount: i128) -> bool {
        let ctx = Context::Contract(ContractContext {
            contract: self.usdc.address.clone(),
            fn_name: symbol_short!("transfer"),
            args: vec![&self.e, self.shop.into_val(&self.e), to.into_val(&self.e), amount.into_val(&self.e)],
        });
        let signers = vec![&self.e, Signer::Delegated(Address::generate(&self.e))];
        if self.ic.try_enforce(&ctx, &signers, &self.token_rule, &self.shop).is_err() {
            return false;
        }
        StellarAssetClient::new(&self.e, &self.usdc.address).mint(&self.shop, &amount);
        self.usdc.transfer(&self.shop, to, &amount);
        true
    }
}

#[test]
fn supplier_is_paid_early_from_blend_and_the_shop_repays_blend() {
    let t = setup();
    t.ep.deposit_collateral(&5_000);
    // 1,000 billed, 900 counted into stock: only 900 can ever be paid.
    let id = t.bill(1_000, Some(900), 1);
    let paid = t.ep.advance(&t.shop, &id);
    assert_eq!(paid, 882); // 900 less the 2% discount
    assert_eq!(t.usdc.balance(&t.supplier), 882);
    assert_eq!(t.pool.get_positions(&t.ep.address).liabilities.get(3), Some(882));
    let adv = t.ep.get_advance(&t.shop, &id).unwrap();
    assert_eq!((adv.face, adv.advanced), (900, 882));
    // The shop's policy now refuses to pay the supplier for this bill...
    assert!(!t.shop_pays(&t.supplier, 1));
    // ...and pays the early-pay contract only what arrived.
    assert!(!t.shop_pays(&t.ep.address, 901));
    assert!(t.shop_pays(&t.ep.address, 900));
    assert_eq!(t.ic.get_invoice(&t.shop, &id).status, InvoiceStatus::Settled);
    // Blend charged 5 in interest; repaying clears the debt.
    t.pool.accrue(&t.ep.address, &5);
    assert_eq!(t.ep.repay(), 887);
    assert_eq!(t.pool.get_positions(&t.ep.address).liabilities.len(), 0);
    // The financier keeps the margin and takes the collateral back.
    assert_eq!(t.ep.take_margin(), 13);
    assert_eq!(t.usdc.balance(&t.financier), 13);
    t.ep.withdraw_collateral(&5_000);
}

#[test]
fn only_stock_checked_invoices_can_be_advanced() {
    let t = setup();
    t.ep.deposit_collateral(&5_000);
    let pending = t.bill(1_000, None, 0);
    assert!(t.ep.try_advance(&t.shop, &pending).is_err());
    let owner_only = t.bill(500, None, 0);
    t.ic.confirm_invoice(&t.shop, &owner_only, &500);
    assert!(t.ep.try_advance(&t.shop, &owner_only).is_err());
    assert_eq!(t.usdc.balance(&t.supplier), 0);
    assert_eq!(t.pool.get_positions(&t.ep.address).liabilities.len(), 0);
}

#[test]
fn an_invoice_is_advanced_once() {
    let t = setup();
    t.ep.deposit_collateral(&5_000);
    let id = t.bill(1_000, Some(1_000), 2);
    t.ep.advance(&t.shop, &id);
    assert_eq!(
        t.ep.try_advance(&t.shop, &id),
        Err(Ok(soroban_sdk::Error::from_contract_error(
            EarlyPayError::AlreadyAdvanced as u32
        )))
    );
    assert_eq!(t.usdc.balance(&t.supplier), 980);
}

#[test]
fn advance_needs_the_supplier_to_sign() {
    let t = setup();
    t.ep.deposit_collateral(&5_000);
    let id = t.bill(1_000, Some(1_000), 3);
    t.e.set_auths(&[]);
    assert!(t.ep.try_advance(&t.shop, &id).is_err());
}

#[test]
fn no_advance_beyond_the_collateral() {
    let t = setup();
    t.ep.deposit_collateral(&500);
    let id = t.bill(1_000, Some(1_000), 4);
    assert!(t.ep.try_advance(&t.shop, &id).is_err());
    // Nothing was sold: the supplier can still be paid directly.
    assert_eq!(t.ic.assignee(&t.shop, &id), None);
    assert!(t.shop_pays(&t.supplier, 1_000));
}

#[test]
fn margin_waits_until_blend_is_repaid() {
    let t = setup();
    t.ep.deposit_collateral(&5_000);
    let id = t.bill(1_000, Some(1_000), 5);
    t.ep.advance(&t.shop, &id);
    assert_eq!(
        t.ep.try_take_margin(),
        Err(Ok(soroban_sdk::Error::from_contract_error(
            EarlyPayError::StillOwed as u32
        )))
    );
    assert!(t.ep.try_withdraw_collateral(&5_000).is_err());
}

#[test]
fn only_the_financier_moves_collateral_and_margin() {
    let t = setup();
    t.e.set_auths(&[]);
    assert!(t.ep.try_deposit_collateral(&100).is_err());
    assert!(t.ep.try_take_margin().is_err());
}

#[test]
fn discount_has_a_ceiling() {
    let e = Env::default();
    let a = || Address::generate(&e);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        e.register(EarlyPay, (a(), a(), a(), a(), a(), 2_001u32));
    }));
    assert!(r.is_err());
}

// ---------- property check: random runs against a simple model ----------
// Bills are recorded, counted in, owner-confirmed or left pending; bills are
// sold for early pay; the shop's agent pays the supplier or the early-pay
// contract; Blend charges interest; time passes; the financier deposits,
// withdraws and takes the margin. After every step the contracts must agree
// with a model kept in plain Rust: who holds what, what Blend is owed, and
// that money for a sold bill only ever reaches the early-pay contract.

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

#[derive(Clone, Copy, PartialEq)]
enum Conf {
    Pending,
    Owner,
    Receipt,
}

struct ModelBill {
    id: u32,
    conf: Conf,
    sold: bool,
    /// What the supplier had already been paid on the bill when it was sold.
    paid_before_sale: i128,
}

#[derive(Default)]
struct Model {
    debt: i128,
    collateral: i128,
    ep_cash: i128,
    supplier: i128,
    financier_usdc: i128,
    financier_xlm: i128,
    paid_to_ep: i128,
    paid_to_supplier: i128,
    bills: std::vec::Vec<ModelBill>,
}

fn unpaid(t: &T, id: u32) -> i128 {
    let i = t.ic.get_invoice(&t.shop, &id);
    i.payable - i.paid
}

fn check_model(t: &T, m: &Model, step: usize, seed: u64) {
    let at = |what: &str| std::format!("seed {seed} step {step}: {what}");
    let p = t.pool.get_positions(&t.ep.address);
    assert_eq!(p.liabilities.get(3).unwrap_or(0), m.debt, "{}", at("Blend debt"));
    assert_eq!(p.collateral.get(0).unwrap_or(0), m.collateral, "{}", at("collateral"));
    assert_eq!(t.usdc.balance(&t.ep.address), m.ep_cash, "{}", at("early-pay cash"));
    assert_eq!(t.usdc.balance(&t.supplier), m.supplier, "{}", at("supplier balance"));
    assert_eq!(t.usdc.balance(&t.financier), m.financier_usdc, "{}", at("financier USDC"));
    let (mut on_sold, mut on_kept) = (0i128, 0i128);
    for b in &m.bills {
        let inv = t.ic.get_invoice(&t.shop, &b.id);
        assert!(inv.paid <= inv.payable, "{}", at("paid past what arrived"));
        let assignee = t.ic.assignee(&t.shop, &b.id);
        if b.sold {
            assert_eq!(assignee, Some(t.ep.address.clone()), "{}", at("sold bill lost its buyer"));
            assert!(t.ep.get_advance(&t.shop, &b.id).is_some(), "{}", at("sold bill has no advance"));
            on_sold += inv.paid - b.paid_before_sale;
            on_kept += b.paid_before_sale;
        } else {
            assert_eq!(assignee, None, "{}", at("unsold bill has a buyer"));
            on_kept += inv.paid;
        }
    }
    // Once a bill is sold, every payment on it goes to the early-pay contract, never the supplier.
    assert_eq!(on_sold, m.paid_to_ep, "{}", at("payments on sold bills"));
    assert_eq!(on_kept, m.paid_to_supplier, "{}", at("payments on kept bills"));
}

/// Counts of what a run did, so the long run can show it covered the cases.
#[derive(Default)]
struct Seen {
    advanced: u32,
    advance_refused: u32,
    paid: u32,
    pay_refused: u32,
    margins: u32,
}

fn run_early_pay_property(seed: u64, steps: usize, seen: &mut Seen) {
    let t = setup();
    let order = t.ic.raise_order(&t.shop, &t.supplier, &10_000_000, &String::from_str(&t.e, "stock"));
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut m = Model { financier_xlm: 10_000, ..Default::default() };
    let mut receipts = 0u32;

    for step in 0..steps {
        match rng.below(12) {
            // a new bill: counted in, confirmed by the owner, or still pending
            0 | 1 | 2 => {
                let amount = 1 + rng.below(1_000) as i128;
                let id = t.ic.record_invoice(
                    &t.shop,
                    &t.supplier,
                    &order,
                    &amount,
                    &(t.e.ledger().timestamp() + 30 * DAY),
                    &String::from_str(&t.e, "restock"),
                );
                let conf = match rng.below(3) {
                    0 => {
                        receipts += 1;
                        let mut h = [0u8; 32];
                        h[..4].copy_from_slice(&receipts.to_be_bytes());
                        h[4..12].copy_from_slice(&seed.to_be_bytes());
                        let got = 1 + rng.below(amount as u64) as i128;
                        // A supplier can have only so many confirmed, unpaid bills open;
                        // past that the confirmation is refused and the bill stays pending.
                        if t.ic.try_confirm_by_receipt(&t.shop, &id, &BytesN::from_array(&t.e, &h), &got).is_ok() { Conf::Receipt } else { Conf::Pending }
                    }
                    1 => {
                        let got = 1 + rng.below(amount as u64) as i128;
                        if t.ic.try_confirm_invoice(&t.shop, &id, &got).is_ok() { Conf::Owner } else { Conf::Pending }
                    }
                    _ => Conf::Pending,
                };
                m.bills.push(ModelBill { id, conf, sold: false, paid_before_sale: 0 });
            }
            // the supplier sells a bill for early pay
            3 | 4 => {
                if m.bills.is_empty() {
                    continue;
                }
                let k = rng.below(m.bills.len() as u64) as usize;
                let id = m.bills[k].id;
                let inv = t.ic.get_invoice(&t.shop, &id);
                let left = inv.payable - inv.paid;
                let adv = left * 9_800 / 10_000;
                let should = m.bills[k].conf == Conf::Receipt
                    && !m.bills[k].sold
                    && left > 0
                    && inv.due >= t.e.ledger().timestamp()
                    && adv > 0
                    && m.debt + adv <= m.collateral;
                let r = t.ep.try_advance(&t.shop, &id);
                assert_eq!(r.is_ok(), should, "seed {seed} step {step}: advance of bill {id} (left {left}, debt {}, collateral {})", m.debt, m.collateral);
                if should { seen.advanced += 1 } else { seen.advance_refused += 1 }
                if should {
                    assert_eq!(r.unwrap().unwrap(), adv, "seed {seed} step {step}: advance amount");
                    m.bills[k].sold = true;
                    m.bills[k].paid_before_sale = inv.paid;
                    m.debt += adv;
                    m.supplier += adv;
                }
            }
            // the shop's agent pays the supplier, or the early-pay contract
            5 | 6 | 7 => {
                let to_ep = rng.below(2) == 0;
                let owed: i128 = m
                    .bills
                    .iter()
                    .filter(|b| b.conf != Conf::Pending && b.sold == to_ep)
                    .map(|b| unpaid(&t, b.id))
                    .sum();
                // Sometimes exactly what is owed, sometimes less, sometimes too much.
                let amount = match rng.below(4) {
                    0 => owed,
                    1 => owed + 1 + rng.below(50) as i128,
                    _ => 1 + rng.below(owed.max(1) as u64) as i128,
                };
                let to = if to_ep { t.ep.address.clone() } else { t.supplier.clone() };
                let ok = t.shop_pays(&to, amount);
                assert_eq!(ok, amount > 0 && amount <= owed, "seed {seed} step {step}: pay {amount} to {} (owed {owed})", if to_ep { "early pay" } else { "supplier" });
                if ok { seen.paid += 1 } else { seen.pay_refused += 1 }
                if ok {
                    if to_ep {
                        m.ep_cash += amount;
                        m.paid_to_ep += amount;
                    } else {
                        m.supplier += amount;
                        m.paid_to_supplier += amount;
                    }
                }
            }
            // Blend charges interest
            8 => {
                let i = rng.below(20) as i128;
                t.pool.accrue(&t.ep.address, &i);
                m.debt += i;
            }
            // anyone repays Blend; the financier tries to take the margin
            9 => {
                let kept = t.ep.repay();
                let want = if m.ep_cash > 0 { m.ep_cash.min(m.debt) } else { 0 };
                assert_eq!(kept, want, "seed {seed} step {step}: repay");
                m.debt -= kept;
                m.ep_cash -= kept;
                let r = t.ep.try_take_margin();
                assert_eq!(r.is_ok(), m.debt == 0, "seed {seed} step {step}: margin with debt {}", m.debt);
                if m.debt == 0 {
                    seen.margins += 1;
                    m.financier_usdc += m.ep_cash;
                    m.ep_cash = 0;
                }
            }
            // the financier adds or takes back collateral
            10 => {
                if rng.below(2) == 0 && m.financier_xlm > 0 {
                    let a = 1 + rng.below(m.financier_xlm.min(2_000) as u64) as i128;
                    t.ep.deposit_collateral(&a);
                    m.collateral += a;
                    m.financier_xlm -= a;
                } else {
                    let a = 1 + rng.below(1_000) as i128;
                    let should = a <= m.collateral && m.collateral - a >= m.debt;
                    let r = t.ep.try_withdraw_collateral(&a);
                    assert_eq!(r.is_ok(), should, "seed {seed} step {step}: withdraw {a}");
                    if should {
                        m.collateral -= a;
                        m.financier_xlm += a;
                    }
                }
            }
            // time passes
            _ => {
                let days = rng.below(8);
                t.e.ledger().set_timestamp(t.e.ledger().timestamp() + days * DAY);
            }
        }
        check_model(&t, &m, step, seed);
    }
}

#[test]
fn property_random_runs_keep_early_pay_straight() {
    // FUZZ_SEEDS / FUZZ_STEPS make this the long run in CI (see fuzz.yml).
    let env = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (seeds, steps) = (env("FUZZ_SEEDS", 40), env("FUZZ_STEPS", 60) as usize);
    let first = env("FUZZ_FIRST_SEED", 1);
    let mut seen = Seen::default();
    for seed in first..first + seeds {
        run_early_pay_property(seed, steps, &mut seen);
    }
    std::eprintln!(
        "early pay: {seeds} runs x {steps} steps: {} advances, {} refused; {} payments, {} refused; {} margins taken",
        seen.advanced, seen.advance_refused, seen.paid, seen.pay_refused, seen.margins
    );
    assert!(seen.advanced > 0 && seen.advance_refused > 0 && seen.paid > 0 && seen.pay_refused > 0);
}
