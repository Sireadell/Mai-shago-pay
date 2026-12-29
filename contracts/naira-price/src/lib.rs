//! # Naira price
//!
//! Nigerian shops and suppliers price everything in naira, but the shop pays
//! in USDC. This contract lets the owner order, the supplier bill and the stock
//! app count goods in naira, and turns each amount into USDC with the Reflector
//! oracle's live NGN price before it reaches the `invoice-credit` policy.
//!
//! - `order`: the owner's naira order becomes a USDC order cap, at today's price.
//! - `bill`: the supplier's naira bill becomes a USDC bill. The price used is
//!   kept with the bill.
//! - `count_in`: the stock counted in, in naira, becomes USDC at the bill's own
//!   price, so a change in the exchange rate can't make a short delivery look
//!   full.
//!
//! A price older than `max_age` seconds is refused, so a stalled oracle stops
//! new bills instead of pricing them wrongly. `invoice-credit` still checks
//! every signature and limit itself; this contract only converts.
#![no_std]

use soroban_sdk::{
    contract, contractclient, contracterror, contractevent, contractimpl, contracttype,
    panic_with_error, symbol_short, Address, BytesN, Env, String, Symbol,
};

const DAY_IN_LEDGERS: u32 = 17_280;
const TTL_THRESHOLD: u32 = 30 * DAY_IN_LEDGERS;
const TTL_EXTEND_TO: u32 = 120 * DAY_IN_LEDGERS;
/// USDC has 7 decimals.
const USDC_DECIMALS: u32 = 7;
/// Amounts in naira are in kobo (100 kobo = 1 naira).
const KOBO_PER_NAIRA: i128 = 100;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum NairaError {
    /// The oracle has no NGN price.
    NoPrice = 3500,
    /// The oracle's NGN price is older than allowed.
    StalePrice = 3501,
    /// The amount is zero or negative, or too small to be worth a stroop of USDC.
    AmountNotPositive = 3502,
    /// This bill was not made through this contract, so it has no naira price.
    NotANairaBill = 3503,
}

// ---------- Reflector (SEP-40) ----------

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Asset {
    Stellar(Address),
    Other(Symbol),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceData {
    pub price: i128,
    pub timestamp: u64,
}

#[contractclient(name = "OracleClient")]
pub trait Oracle {
    fn lastprice(e: Env, asset: Asset) -> Option<PriceData>;
    fn decimals(e: Env) -> u32;
}

// ---------- invoice-credit ----------

#[contractclient(name = "InvoiceCreditClient")]
pub trait InvoiceCredit {
    fn raise_order(e: Env, smart_account: Address, supplier: Address, amount: i128, memo: String) -> u32;
    fn record_invoice(
        e: Env,
        smart_account: Address,
        supplier: Address,
        order_id: u32,
        amount: i128,
        due: u64,
        memo: String,
    ) -> u32;
    fn confirm_by_receipt(e: Env, smart_account: Address, id: u32, receipt: BytesN<32>, received: i128);
    fn get_config(e: Env, smart_account: Address) -> AccountConfig;
}

/// `invoice-credit`'s per-shop settings, as it stores them.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountConfig {
    pub token: Address,
    pub context_rule_id: u32,
    pub receipt_confirmer: Option<Address>,
    pub next_id: u32,
    pub next_order_id: u32,
    pub pay_early_secs: u64,
}

// ---------- this contract ----------

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pub oracle: Address,
    pub invoice_credit: Address,
    /// Oldest NGN price accepted, in seconds.
    pub max_age: u64,
}

/// One USDC amount worked out from naira.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Quote {
    pub kobo: i128,
    pub usdc: i128,
    /// USD per naira, with `decimals` decimals, as the oracle gave it.
    pub price: i128,
    pub decimals: u32,
    /// When the oracle set the price (Unix seconds).
    pub priced_at: u64,
}

#[contracttype]
#[derive(Clone)]
pub enum Key {
    Config,
    Bill(Address, u32),
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct NairaBill {
    #[topic]
    pub shop: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub kobo: i128,
    pub usdc: i128,
    pub price: i128,
    pub priced_at: u64,
}

fn config(e: &Env) -> Config {
    e.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    e.storage().instance().get(&Key::Config).unwrap()
}

fn to_usdc(e: &Env, kobo: i128, price: i128, decimals: u32) -> i128 {
    if kobo <= 0 {
        panic_with_error!(e, NairaError::AmountNotPositive)
    }
    let usdc = kobo * price * 10i128.pow(USDC_DECIMALS) / (KOBO_PER_NAIRA * 10i128.pow(decimals));
    if usdc <= 0 {
        panic_with_error!(e, NairaError::AmountNotPositive)
    }
    usdc
}

fn live_quote(e: &Env, cfg: &Config, kobo: i128) -> Quote {
    let oracle = OracleClient::new(e, &cfg.oracle);
    let p = match oracle.lastprice(&Asset::Other(symbol_short!("NGN"))) {
        Some(p) => p,
        None => panic_with_error!(e, NairaError::NoPrice),
    };
    let now = e.ledger().timestamp();
    if p.price <= 0 || p.timestamp + cfg.max_age < now {
        panic_with_error!(e, NairaError::StalePrice)
    }
    let decimals = oracle.decimals();
    Quote {
        kobo,
        usdc: to_usdc(e, kobo, p.price, decimals),
        price: p.price,
        decimals,
        priced_at: p.timestamp,
    }
}

#[contract]
pub struct NairaPrice;

#[contractimpl]
impl NairaPrice {
    pub fn __constructor(e: &Env, oracle: Address, invoice_credit: Address, max_age: u64) {
        e.storage().instance().set(
            &Key::Config,
            &Config {
                oracle,
                invoice_credit,
                max_age,
            },
        );
        e.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }

    /// What `kobo` is worth in USDC at the oracle's live price.
    pub fn quote(e: &Env, kobo: i128) -> Quote {
        live_quote(e, &config(e), kobo)
    }

    /// The owner raises an order in naira (through the smart account). The
    /// order's USDC cap is set at today's price. Returns the order number.
    pub fn order(e: &Env, shop: Address, supplier: Address, kobo: i128, memo: String) -> u32 {
        shop.require_auth();
        let cfg = config(e);
        let q = live_quote(e, &cfg, kobo);
        InvoiceCreditClient::new(e, &cfg.invoice_credit).raise_order(&shop, &supplier, &q.usdc, &memo)
    }

    /// The supplier bills in naira against an order. The bill is recorded in
    /// USDC at the live price, and that price is kept with it. Returns the
    /// bill number.
    pub fn bill(
        e: &Env,
        shop: Address,
        supplier: Address,
        order: u32,
        kobo: i128,
        due: u64,
        memo: String,
    ) -> u32 {
        supplier.require_auth();
        let cfg = config(e);
        let q = live_quote(e, &cfg, kobo);
        let id = InvoiceCreditClient::new(e, &cfg.invoice_credit)
            .record_invoice(&shop, &supplier, &order, &q.usdc, &due, &memo);
        let k = Key::Bill(shop.clone(), id);
        e.storage().persistent().set(&k, &q);
        e.storage().persistent().extend_ttl(&k, TTL_THRESHOLD, TTL_EXTEND_TO);
        NairaBill {
            shop,
            supplier,
            id,
            kobo,
            usdc: q.usdc,
            price: q.price,
            priced_at: q.priced_at,
        }
        .publish(e);
        id
    }

    /// The stock app counts goods in, in naira. The value is turned into USDC
    /// at the bill's own price. The shop's stock app signs it, and
    /// `invoice-credit` checks that signature too. Returns the USDC value counted in.
    pub fn count_in(e: &Env, shop: Address, id: u32, receipt: BytesN<32>, kobo: i128) -> i128 {
        let cfg = config(e);
        let q: Quote = match e.storage().persistent().get(&Key::Bill(shop.clone(), id)) {
            Some(q) => q,
            None => panic_with_error!(e, NairaError::NotANairaBill),
        };
        let usdc = to_usdc(e, kobo, q.price, q.decimals);
        let ic = InvoiceCreditClient::new(e, &cfg.invoice_credit);
        // The shop's stock app signs the count; invoice-credit checks it too.
        if let Some(c) = ic.get_config(&shop).receipt_confirmer {
            c.require_auth();
        }
        ic.confirm_by_receipt(&shop, &id, &receipt, &usdc);
        usdc
    }

    /// The naira amount and price a bill was recorded with.
    pub fn get_bill(e: &Env, shop: Address, id: u32) -> Option<Quote> {
        e.storage().persistent().get(&Key::Bill(shop, id))
    }

    pub fn get_config(e: &Env) -> Config {
        config(e)
    }
}

#[cfg(test)]
mod test;
