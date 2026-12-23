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
            receipt_confirmer: Some(confirmer.clone()),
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
