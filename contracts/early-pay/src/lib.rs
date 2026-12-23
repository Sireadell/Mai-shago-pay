//! # Early pay
//!
//! Lets a supplier be paid early for goods the shop's stock app has already
//! counted, with USDC borrowed from a Blend pool.
//!
//! 1. A financier puts up collateral (XLM). This contract supplies it to a
//!    Blend v2 pool as collateral, so it can borrow USDC against it.
//! 2. A supplier with an invoice that the `invoice-credit` policy shows as
//!    confirmed by a stock receipt, unpaid and not yet due calls `advance`.
//!    The supplier sells the invoice to this contract (`assign_invoice`), and
//!    this contract borrows the invoice's unpaid amount, less a discount, from
//!    Blend and pays it to the supplier at once.
//! 3. When the shop's agent pays the invoice, the shop's own policy sends the
//!    money here, never to the supplier. `repay` pays it back to Blend. What is
//!    left after Blend's interest is the financier's margin.
//!
//! Only stock-checked invoices can be advanced, and only once, because
//! `invoice-credit` refuses to sell any other. The agent still pays only for
//! goods that arrived. If the shop never pays, the debt stays on Blend and the
//! financier's collateral covers it: the financier carries that risk.
#![no_std]

use soroban_sdk::{
    auth::{ContractContext, InvokerContractAuthEntry, SubContractInvocation},
    contract, contractclient, contracterror, contractevent, contractimpl, contracttype,
    panic_with_error, symbol_short, token::TokenClient, vec, Address, BytesN, Env, IntoVal, Map,
    String, Vec,
};

const DAY_IN_LEDGERS: u32 = 17_280;
const TTL_THRESHOLD: u32 = 30 * DAY_IN_LEDGERS;
const TTL_EXTEND_TO: u32 = 120 * DAY_IN_LEDGERS;
/// Highest discount a financier may set: 20%.
pub const MAX_DISCOUNT_BPS: u32 = 2_000;

// Blend v2 pool request types.
const SUPPLY_COLLATERAL: u32 = 2;
const WITHDRAW_COLLATERAL: u32 = 3;
const BORROW: u32 = 4;
const REPAY: u32 = 5;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum EarlyPayError {
    /// The amount is zero or negative.
    AmountNotPositive = 3400,
    /// The discount is above the most allowed.
    DiscountTooHigh = 3401,
    /// This invoice was already advanced.
    AlreadyAdvanced = 3402,
    /// Nothing to advance after the discount.
    NothingToAdvance = 3403,
    /// The financier can't take the margin while the pool is still owed.
    StillOwed = 3404,
}

// ---------- the parts of other contracts this one reads ----------

/// The Blend v2 pool request.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    pub request_type: u32,
    pub address: Address,
    pub amount: i128,
}

/// A Blend v2 user's positions, by reserve index.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Positions {
    pub liabilities: Map<u32, i128>,
    pub collateral: Map<u32, i128>,
    pub supply: Map<u32, i128>,
}

#[contractclient(name = "PoolClient")]
pub trait Pool {
    fn submit(
        e: Env,
        from: Address,
        spender: Address,
        to: Address,
        requests: Vec<Request>,
    ) -> Positions;
    fn get_positions(e: Env, address: Address) -> Positions;
}

/// `invoice-credit`'s invoice, as it stores it.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvoiceStatus {
    Pending,
    Confirmed,
    Settled,
    Rejected,
    WrittenOff,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Confirmation {
    None,
    Owner,
    Receipt,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invoice {
    pub id: u32,
    pub order: u32,
    pub supplier: Address,
    pub amount: i128,
    pub received: i128,
    pub payable: i128,
    pub paid: i128,
    pub due: u64,
    pub created: u64,
    pub settled: u64,
    pub memo: String,
    pub status: InvoiceStatus,
    pub confirmation: Confirmation,
    pub receipt: Option<BytesN<32>>,
}

#[contractclient(name = "InvoiceCreditClient")]
pub trait InvoiceCredit {
    fn get_invoice(e: Env, smart_account: Address, id: u32) -> Invoice;
    fn assign_invoice(e: Env, smart_account: Address, id: u32, to: Address) -> i128;
}

// ---------- this contract ----------

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    /// Puts up the collateral and takes the margin.
    pub financier: Address,
    /// The Blend v2 pool USDC is borrowed from.
    pub pool: Address,
    pub usdc: Address,
    /// The token put up as collateral (XLM's Stellar Asset Contract).
    pub collateral: Address,
    pub invoice_credit: Address,
    /// Kept back from each advance, in basis points (100 = 1%).
    pub discount_bps: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Advance {
    pub supplier: Address,
    /// What the shop still owed on the invoice when it was sold.
    pub face: i128,
    /// What the supplier was paid, borrowed from Blend.
    pub advanced: i128,
    /// Unix seconds.
    pub at: u64,
}

#[contracttype]
#[derive(Clone)]
pub enum Key {
    Config,
    Advance(Address, u32),
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct Advanced {
    #[topic]
    pub shop: Address,
    #[topic]
    pub supplier: Address,
    pub invoice: u32,
    pub face: i128,
    pub advanced: i128,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct Repaid {
    pub amount: i128,
}

fn config(e: &Env) -> Config {
    e.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    e.storage().instance().get(&Key::Config).unwrap()
}

/// Lets the pool take `amount` of `token` from this contract inside the
/// `submit` call this contract is about to make.
fn allow_pool_to_take(e: &Env, pool: &Address, token: &Address, amount: i128) {
    let me = e.current_contract_address();
    e.authorize_as_current_contract(vec![
        e,
        InvokerContractAuthEntry::Contract(SubContractInvocation {
            context: ContractContext {
                contract: token.clone(),
                fn_name: symbol_short!("transfer"),
                args: (me, pool.clone(), amount).into_val(e),
            },
            sub_invocations: Vec::new(e),
        }),
    ]);
}

fn submit(e: &Env, cfg: &Config, request_type: u32, asset: &Address, amount: i128) -> Positions {
    let me = e.current_contract_address();
    PoolClient::new(e, &cfg.pool).submit(
        &me,
        &me,
        &me,
        &vec![
            e,
            Request {
                request_type,
                address: asset.clone(),
                amount,
            },
        ],
    )
}

#[contract]
pub struct EarlyPay;

#[contractimpl]
impl EarlyPay {
    pub fn __constructor(
        e: &Env,
        financier: Address,
        pool: Address,
        usdc: Address,
        collateral: Address,
        invoice_credit: Address,
        discount_bps: u32,
    ) {
        if discount_bps > MAX_DISCOUNT_BPS {
            panic_with_error!(e, EarlyPayError::DiscountTooHigh)
        }
        e.storage().instance().set(
            &Key::Config,
            &Config {
                financier,
                pool,
                usdc,
                collateral,
                invoice_credit,
                discount_bps,
            },
        );
        e.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }

    /// The financier puts up collateral, which goes straight into the Blend
    /// pool as collateral for this contract's borrowing.
    pub fn deposit_collateral(e: &Env, amount: i128) -> Positions {
        let cfg = config(e);
        cfg.financier.require_auth();
        if amount <= 0 {
            panic_with_error!(e, EarlyPayError::AmountNotPositive)
        }
        let me = e.current_contract_address();
        TokenClient::new(e, &cfg.collateral).transfer(&cfg.financier, &me, &amount);
        allow_pool_to_take(e, &cfg.pool, &cfg.collateral, amount);
        submit(e, &cfg, SUPPLY_COLLATERAL, &cfg.collateral, amount)
    }

    /// The supplier sells a stock-checked invoice to this contract and is paid
    /// its unpaid amount less the discount, borrowed from Blend. Returns what
    /// the supplier was paid.
    pub fn advance(e: &Env, shop: Address, invoice: u32) -> i128 {
        let cfg = config(e);
        let k = Key::Advance(shop.clone(), invoice);
        if e.storage().persistent().has(&k) {
            panic_with_error!(e, EarlyPayError::AlreadyAdvanced)
        }
        let ic = InvoiceCreditClient::new(e, &cfg.invoice_credit);
        let supplier = ic.get_invoice(&shop, &invoice).supplier;
        supplier.require_auth();
        let me = e.current_contract_address();
        // invoice-credit refuses unless a stock receipt confirmed it, it is
        // unpaid and not yet due, and it was never sold before.
        let face = ic.assign_invoice(&shop, &invoice, &me);
        let advanced = face * (10_000 - cfg.discount_bps as i128) / 10_000;
        if advanced <= 0 {
            panic_with_error!(e, EarlyPayError::NothingToAdvance)
        }
        submit(e, &cfg, BORROW, &cfg.usdc, advanced);
        TokenClient::new(e, &cfg.usdc).transfer(&me, &supplier, &advanced);
        e.storage().persistent().set(
            &k,
            &Advance {
                supplier: supplier.clone(),
                face,
                advanced,
                at: e.ledger().timestamp(),
            },
        );
        e.storage().persistent().extend_ttl(&k, TTL_THRESHOLD, TTL_EXTEND_TO);
        Advanced {
            shop,
            supplier,
            invoice,
            face,
            advanced,
        }
        .publish(e);
        advanced
    }

    /// Pays everything the shops have paid in back to Blend. Anyone may call
    /// it. Blend hands back whatever is more than the debt, which stays here
    /// as the financier's margin. Returns what Blend kept.
    pub fn repay(e: &Env) -> i128 {
        let cfg = config(e);
        let me = e.current_contract_address();
        let usdc = TokenClient::new(e, &cfg.usdc);
        let before = usdc.balance(&me);
        if before <= 0 {
            return 0;
        }
        allow_pool_to_take(e, &cfg.pool, &cfg.usdc, before);
        submit(e, &cfg, REPAY, &cfg.usdc, before);
        let kept = before - usdc.balance(&me);
        Repaid { amount: kept }.publish(e);
        kept
    }

    /// The financier takes back collateral. Blend refuses if the rest would
    /// not cover what is still borrowed.
    pub fn withdraw_collateral(e: &Env, amount: i128) -> Positions {
        let cfg = config(e);
        cfg.financier.require_auth();
        if amount <= 0 {
            panic_with_error!(e, EarlyPayError::AmountNotPositive)
        }
        let p = submit(e, &cfg, WITHDRAW_COLLATERAL, &cfg.collateral, amount);
        TokenClient::new(e, &cfg.collateral).transfer(
            &e.current_contract_address(),
            &cfg.financier,
            &amount,
        );
        p
    }

    /// Once nothing is owed to Blend, the financier takes the margin.
    pub fn take_margin(e: &Env) -> i128 {
        let cfg = config(e);
        cfg.financier.require_auth();
        let me = e.current_contract_address();
        let p = PoolClient::new(e, &cfg.pool).get_positions(&me);
        if p.liabilities.values().iter().any(|d| d > 0) {
            panic_with_error!(e, EarlyPayError::StillOwed)
        }
        let usdc = TokenClient::new(e, &cfg.usdc);
        let margin = usdc.balance(&me);
        if margin > 0 {
            usdc.transfer(&me, &cfg.financier, &margin);
        }
        margin
    }

    pub fn get_advance(e: &Env, shop: Address, invoice: u32) -> Option<Advance> {
        e.storage().persistent().get(&Key::Advance(shop, invoice))
    }

    pub fn get_config(e: &Env) -> Config {
        config(e)
    }

    /// This contract's position in the Blend pool.
    pub fn positions(e: &Env) -> Positions {
        let cfg = config(e);
        PoolClient::new(e, &cfg.pool).get_positions(&e.current_contract_address())
    }
}

#[cfg(test)]
mod test;
