//! # Invoice credit policy ("bashi book")
//!
//! Supplier trade credit for small shops, enforced by the shop's own
//! OpenZeppelin Stellar smart account (`stellar-accounts`).
//!
//! Three-way match: purchase order, stock receipt, invoice.
//!
//! 1. The shop owner raises a purchase order with the smart account (their
//!    passkey): which supplier, and the most the shop will pay.
//! 2. The supplier delivers on credit and records an invoice against that
//!    order (amount, due date, what was delivered). Only the supplier can do
//!    this, and all invoices on one order together can't exceed the order.
//! 3. When the stock arrives, a receipt confirmer the owner chose at install
//!    (for example Price Keeper) confirms the invoice with the value actually
//!    received, or the owner confirms it with the passkey. What can be paid is
//!    the lowest of order, receipt and invoice.
//! 4. Attached to the agent's `CallContract(USDC)` rule, this policy lets the
//!    agent `transfer` to a supplier only up to what is still payable on that
//!    supplier's confirmed invoices. Paying more, paying twice, paying an
//!    invoice nobody confirmed, or paying someone with no open invoice all
//!    fail on-chain.
//! 5. Payments go to the oldest due invoice first. A muxed recipient whose id
//!    is an invoice number pays that invoice only. A bill that is not due yet
//!    can't be paid, unless the owner allowed early payment at install
//!    (`pay_early_secs`), so a bill message can't make the agent pay sooner.
//! 6. When an invoice is fully paid, the supplier's credit record counts it as
//!    on time or late. That record is readable by anyone.
//! 7. Early pay: once an invoice is confirmed by a stock receipt, the supplier
//!    may sell it to a lender (for example the `early-pay` contract, which
//!    advances the money from a Blend pool). The invoice is then paid to the
//!    lender, never to the supplier, and the supplier can't write it off.
//!    The agent can still pay only what arrived.
//!
//! The policy trusts the smart account that calls it, like every
//! `stellar-accounts` policy: `enforce` needs the smart account's
//! authorization. The payment book should still be built from the USDC
//! contract's own `transfer` events, which are the proof that money moved.
#![no_std]

use soroban_sdk::{
    auth::{Context, ContractContext},
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error,
    symbol_short, Address, BytesN, Env, MuxedAddress, String, TryFromVal, Val, Vec,
};
use stellar_accounts::{
    policies::Policy,
    smart_account::{ContextRule, ContextRuleType, Signer},
};

/// Most open (confirmed, unpaid) invoices per supplier. Keeps `enforce` cheap.
pub const MAX_OPEN_PER_SUPPLIER: u32 = 20;
/// Longest note on an invoice, in bytes.
pub const MAX_MEMO_LEN: u32 = 64;

const DAY_IN_LEDGERS: u32 = 17_280;
const TTL_THRESHOLD: u32 = 30 * DAY_IN_LEDGERS;
const TTL_EXTEND_TO: u32 = 120 * DAY_IN_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum InvoiceError {
    /// The policy is not installed for this smart account.
    NotInstalled = 3300,
    /// The policy is already installed for this smart account.
    AlreadyInstalled = 3301,
    /// The rule must be a `CallContract` rule for one token contract.
    OnlyCallContractAllowed = 3302,
    /// The rule calling `enforce` is not the one the policy was installed on.
    WrongRule = 3303,
    /// The call is not to the token contract the rule covers.
    WrongContract = 3304,
    /// Only `transfer` is allowed through this rule.
    FunctionNotAllowed = 3305,
    /// The transfer arguments could not be read.
    MalformedTransfer = 3306,
    /// The transfer is not from the smart account.
    PayerNotAccount = 3307,
    /// The amount is zero or negative.
    AmountNotPositive = 3308,
    /// The payment is more than the shop owes this supplier on confirmed invoices.
    MoreThanOwed = 3309,
    /// No invoice with that number.
    InvoiceNotFound = 3310,
    /// The invoice is not waiting for confirmation.
    NotPending = 3311,
    /// The invoice is not open for payment.
    NotPayable = 3312,
    /// The invoice belongs to another supplier.
    WrongSupplier = 3313,
    /// The due date is not in the future.
    DueDateInPast = 3314,
    /// The note is too long.
    MemoTooLong = 3315,
    /// The supplier already has the most open invoices allowed.
    TooManyOpenInvoices = 3316,
    /// No receipt confirmer was set at install.
    NoReceiptConfirmer = 3317,
    /// No signer was authenticated.
    NoSigners = 3318,
    /// The supplier cannot be the smart account itself.
    SupplierIsAccount = 3319,
    /// No purchase order with that number.
    OrderNotFound = 3320,
    /// The purchase order is closed to new invoices.
    OrderClosed = 3321,
    /// Invoices on this order would add up to more than the order.
    MoreThanOrdered = 3322,
    /// This delivery receipt already confirmed another invoice.
    ReceiptAlreadyUsed = 3323,
    /// The invoice was already sold to a lender.
    AlreadyAssigned = 3324,
    /// Only an unpaid, not yet due invoice confirmed by a stock receipt can be sold.
    NotFinanceable = 3325,
    /// The invoice was sold to a lender, so the supplier can't write it off.
    InvoiceAssigned = 3326,
    /// An invoice can't be sold to the shop or back to its own supplier.
    BadAssignee = 3327,
    /// The money is owed, but the bill is not due yet and the owner did not
    /// allow paying it this early.
    NotDueYet = 3328,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvoiceStatus {
    /// Recorded by the supplier, not yet confirmed by the shop.
    Pending,
    /// Confirmed by the shop: the agent may pay it.
    Confirmed,
    /// Paid in full.
    Settled,
    /// Refused by the shop.
    Rejected,
    /// Cancelled by the supplier; nothing more is owed.
    WrittenOff,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Confirmation {
    None,
    /// Confirmed by the smart account (the owner).
    Owner,
    /// Confirmed by the receipt confirmer, with a receipt hash.
    Receipt,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invoice {
    pub id: u32,
    /// The purchase order this invoice bills against.
    pub order: u32,
    pub supplier: Address,
    /// What the supplier invoiced.
    pub amount: i128,
    /// Value of stock actually received, set at confirmation (0 before).
    pub received: i128,
    /// Lowest of invoice and receipt; the order cap applies at recording.
    /// 0 until confirmed. The agent can never pay more than this.
    pub payable: i128,
    pub paid: i128,
    /// Unix seconds.
    pub due: u64,
    pub created: u64,
    /// Unix seconds when fully paid, 0 until then.
    pub settled: u64,
    pub memo: String,
    pub status: InvoiceStatus,
    pub confirmation: Confirmation,
    /// Hash of the stock receipt, when confirmed by receipt.
    pub receipt: Option<BytesN<32>>,
}

/// A purchase order the owner raised, signed with the smart account.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchaseOrder {
    pub id: u32,
    pub supplier: Address,
    /// The most the shop will pay on this order.
    pub amount: i128,
    /// Sum of live invoices recorded against it.
    pub invoiced: i128,
    pub created: u64,
    pub memo: String,
    /// Closed orders take no new invoices; invoices already on it stay payable.
    pub open: bool,
}

/// What the shop's history with one supplier looks like.
#[contracttype]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CreditRecord {
    pub settled: u32,
    pub on_time: u32,
    pub late: u32,
    /// Total paid on settled and open invoices.
    pub paid_total: i128,
    /// Still owed on confirmed invoices.
    pub owed: i128,
}

/// What a lender or supplier-finance pool can fund today for one supplier.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Financeable {
    /// Confirmed by a stock receipt (not just the owner's word), unpaid,
    /// and not yet due, oldest due first.
    pub invoices: Vec<Invoice>,
    /// Sum of what is still unpaid on those invoices.
    pub unpaid_total: i128,
    /// The shop's repayment history with this supplier.
    pub record: CreditRecord,
    /// Ledger time the answer was read at (Unix seconds).
    pub as_of: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallParams {
    /// Who besides the owner may confirm an invoice with a stock receipt
    /// (for example Price Keeper's signing key). `None` means owner only.
    pub receipt_confirmer: Option<Address>,
    /// How many seconds before a bill's due date the agent may pay it.
    /// 0 means only once it is due.
    pub pay_early_secs: u64,
}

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

#[contracttype]
#[derive(Clone)]
pub enum StorageKey {
    Config(Address),
    Invoice(Address, u32),
    /// Confirmed, unpaid invoice ids for (account, supplier), oldest due first.
    Open(Address, Address),
    Credit(Address, Address),
    Order(Address, u32),
    /// Which invoice a delivery receipt confirmed, so one receipt can't
    /// confirm two invoices.
    Receipt(Address, BytesN<32>),
    /// Who an invoice is paid to after the supplier sold it to a lender.
    Assignee(Address, u32),
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InvoiceRecorded {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub order: u32,
    pub amount: i128,
    pub due: u64,
    pub memo: String,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InvoiceConfirmed {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub by_receipt: bool,
    pub received: i128,
    pub payable: i128,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct OrderRaised {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub amount: i128,
    pub memo: String,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct OrderClosed {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InvoiceClosed {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub status: InvoiceStatus,
}

/// The policy approved part of a payment against an invoice.
#[contractevent]
#[derive(Clone, Debug)]
pub struct InvoicePaid {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub amount: i128,
    pub remaining: i128,
}

/// The supplier sold a stock-checked invoice to a lender; it is now paid to `to`.
#[contractevent]
#[derive(Clone, Debug)]
pub struct InvoiceAssigned {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub to: Address,
    pub unpaid: i128,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InvoiceSettled {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub id: u32,
    pub on_time: bool,
}

// ---------- storage helpers ----------

fn bump(e: &Env, k: &StorageKey) {
    e.storage()
        .persistent()
        .extend_ttl(k, TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn config(e: &Env, account: &Address) -> AccountConfig {
    let k = StorageKey::Config(account.clone());
    match e.storage().persistent().get::<_, AccountConfig>(&k) {
        Some(c) => {
            bump(e, &k);
            c
        }
        None => panic_with_error!(e, InvoiceError::NotInstalled),
    }
}

fn set_config(e: &Env, account: &Address, c: &AccountConfig) {
    let k = StorageKey::Config(account.clone());
    e.storage().persistent().set(&k, c);
    bump(e, &k);
}

fn invoice(e: &Env, account: &Address, id: u32) -> Invoice {
    let k = StorageKey::Invoice(account.clone(), id);
    match e.storage().persistent().get::<_, Invoice>(&k) {
        Some(i) => {
            bump(e, &k);
            i
        }
        None => panic_with_error!(e, InvoiceError::InvoiceNotFound),
    }
}

fn set_invoice(e: &Env, account: &Address, inv: &Invoice) {
    let k = StorageKey::Invoice(account.clone(), inv.id);
    e.storage().persistent().set(&k, inv);
    bump(e, &k);
}

fn order(e: &Env, account: &Address, id: u32) -> PurchaseOrder {
    let k = StorageKey::Order(account.clone(), id);
    match e.storage().persistent().get::<_, PurchaseOrder>(&k) {
        Some(o) => {
            bump(e, &k);
            o
        }
        None => panic_with_error!(e, InvoiceError::OrderNotFound),
    }
}

fn set_order(e: &Env, account: &Address, o: &PurchaseOrder) {
    let k = StorageKey::Order(account.clone(), o.id);
    e.storage().persistent().set(&k, o);
    bump(e, &k);
}

/// Gives an invoice's amount back to its order, so a refused or cancelled
/// invoice doesn't use up the order.
fn release_order(e: &Env, account: &Address, inv: &Invoice) {
    let mut o = order(e, account, inv.order);
    o.invoiced -= inv.amount;
    set_order(e, account, &o);
}

fn open_ids(e: &Env, account: &Address, supplier: &Address) -> Vec<u32> {
    let k = StorageKey::Open(account.clone(), supplier.clone());
    e.storage()
        .persistent()
        .get(&k)
        .unwrap_or_else(|| Vec::new(e))
}

fn set_open_ids(e: &Env, account: &Address, supplier: &Address, ids: &Vec<u32>) {
    let k = StorageKey::Open(account.clone(), supplier.clone());
    if ids.is_empty() {
        e.storage().persistent().remove(&k);
    } else {
        e.storage().persistent().set(&k, ids);
        bump(e, &k);
    }
}

fn credit(e: &Env, account: &Address, supplier: &Address) -> CreditRecord {
    let k = StorageKey::Credit(account.clone(), supplier.clone());
    e.storage().persistent().get(&k).unwrap_or_default()
}

fn set_credit(e: &Env, account: &Address, supplier: &Address, c: &CreditRecord) {
    let k = StorageKey::Credit(account.clone(), supplier.clone());
    e.storage().persistent().set(&k, c);
    bump(e, &k);
}

/// Who an invoice is paid to: its supplier, or the lender it was sold to.
fn payee(e: &Env, account: &Address, inv: &Invoice) -> Address {
    let k = StorageKey::Assignee(account.clone(), inv.id);
    match e.storage().persistent().get::<_, Address>(&k) {
        Some(a) => {
            bump(e, &k);
            a
        }
        None => inv.supplier.clone(),
    }
}

/// Puts an invoice into `to`'s open list, sorted by due date (then by id).
fn insert_open(e: &Env, account: &Address, to: &Address, inv: &Invoice) {
    let mut ids = open_ids(e, account, to);
    if ids.len() >= MAX_OPEN_PER_SUPPLIER {
        panic_with_error!(e, InvoiceError::TooManyOpenInvoices)
    }
    let mut at = ids.len();
    for (i, id) in ids.iter().enumerate() {
        let other = invoice(e, account, id);
        if (inv.due, inv.id) < (other.due, other.id) {
            at = i as u32;
            break;
        }
    }
    ids.insert(at, inv.id);
    set_open_ids(e, account, to, &ids);
}

/// What is still unpaid on the invoices paid to `to`.
fn unpaid_to(e: &Env, account: &Address, to: &Address) -> i128 {
    let mut total: i128 = 0;
    for id in open_ids(e, account, to).iter() {
        let inv = invoice(e, account, id);
        total += inv.payable - inv.paid;
    }
    total
}

/// The part of `unpaid_to` on bills due no later than `until`.
fn unpaid_due_by(e: &Env, account: &Address, to: &Address, until: u64) -> i128 {
    let mut total: i128 = 0;
    for id in open_ids(e, account, to).iter() {
        let inv = invoice(e, account, id);
        // The list is sorted by due date.
        if inv.due > until {
            break;
        }
        total += inv.payable - inv.paid;
    }
    total
}

/// Adds a confirmed invoice to the open list, keeping it sorted by due date
/// (then by id), so payments always go to the oldest debt first.
fn open_invoice(e: &Env, account: &Address, inv: &Invoice) {
    insert_open(e, account, &inv.supplier, inv);
    let mut c = credit(e, account, &inv.supplier);
    c.owed += inv.payable - inv.paid;
    set_credit(e, account, &inv.supplier, &c);
}

fn close_open_invoice(e: &Env, account: &Address, inv: &Invoice) {
    let to = payee(e, account, inv);
    let mut ids = open_ids(e, account, &to);
    if let Some(i) = ids.first_index_of(inv.id) {
        ids.remove(i);
    }
    set_open_ids(e, account, &to, &ids);
}

fn confirm(
    e: &Env,
    account: &Address,
    id: u32,
    by: Confirmation,
    receipt: Option<BytesN<32>>,
    received: i128,
) {
    let mut inv = invoice(e, account, id);
    if inv.status != InvoiceStatus::Pending {
        panic_with_error!(e, InvoiceError::NotPending)
    }
    if received <= 0 {
        panic_with_error!(e, InvoiceError::AmountNotPositive)
    }
    if let Some(r) = &receipt {
        let k = StorageKey::Receipt(account.clone(), r.clone());
        if e.storage().persistent().has(&k) {
            panic_with_error!(e, InvoiceError::ReceiptAlreadyUsed)
        }
        e.storage().persistent().set(&k, &id);
        bump(e, &k);
    }
    inv.received = received;
    inv.payable = if received < inv.amount {
        received
    } else {
        inv.amount
    };
    inv.status = InvoiceStatus::Confirmed;
    inv.confirmation = by;
    inv.receipt = receipt;
    set_invoice(e, account, &inv);
    open_invoice(e, account, &inv);
    InvoiceConfirmed {
        smart_account: account.clone(),
        supplier: inv.supplier,
        id,
        by_receipt: by == Confirmation::Receipt,
        received,
        payable: inv.payable,
    }
    .publish(e);
}

// ---------- transfer checks ----------

pub struct Payment {
    pub supplier: Address,
    /// Invoice number from a muxed recipient, if any.
    pub invoice_id: Option<u32>,
    pub amount: i128,
}

/// Reads and checks one authorization context. No state change.
pub fn read_transfer(e: &Env, token: &Address, context: &Context, account: &Address) -> Payment {
    let (contract, fn_name, args) = match context {
        Context::Contract(ContractContext {
            contract,
            fn_name,
            args,
        }) => (contract, fn_name, args),
        _ => panic_with_error!(e, InvoiceError::FunctionNotAllowed),
    };
    if contract != token {
        panic_with_error!(e, InvoiceError::WrongContract)
    }
    if fn_name != &symbol_short!("transfer") {
        panic_with_error!(e, InvoiceError::FunctionNotAllowed)
    }
    if args.len() != 3 {
        panic_with_error!(e, InvoiceError::MalformedTransfer)
    }
    let from = match Address::try_from_val(e, &args.get_unchecked(0)) {
        Ok(a) => a,
        Err(_) => panic_with_error!(e, InvoiceError::MalformedTransfer),
    };
    if &from != account {
        panic_with_error!(e, InvoiceError::PayerNotAccount)
    }
    let (supplier, invoice_id) = recipient(e, &args.get_unchecked(1));
    let amount = match i128::try_from_val(e, &args.get_unchecked(2)) {
        Ok(a) => a,
        Err(_) => panic_with_error!(e, InvoiceError::MalformedTransfer),
    };
    if amount <= 0 {
        panic_with_error!(e, InvoiceError::AmountNotPositive)
    }
    Payment {
        supplier,
        invoice_id,
        amount,
    }
}

fn recipient(e: &Env, val: &Val) -> (Address, Option<u32>) {
    if let Ok(addr) = Address::try_from_val(e, val) {
        return (addr, None);
    }
    if let Ok(muxed) = MuxedAddress::try_from_val(e, val) {
        let id = match muxed.id() {
            None => None,
            Some(n) => match u32::try_from(n) {
                Ok(n) => Some(n),
                // An id that can't be an invoice number pays nothing.
                Err(_) => panic_with_error!(e, InvoiceError::InvoiceNotFound),
            },
        };
        return (muxed.address(), id);
    }
    panic_with_error!(e, InvoiceError::MalformedTransfer)
}

/// Applies `amount` to one invoice. Returns the part applied.
fn pay_invoice(e: &Env, account: &Address, inv: &mut Invoice, amount: i128) -> i128 {
    let remaining = inv.payable - inv.paid;
    let part = if amount < remaining {
        amount
    } else {
        remaining
    };
    inv.paid += part;
    let left = inv.payable - inv.paid;
    let mut c = credit(e, account, &inv.supplier);
    c.owed -= part;
    c.paid_total += part;
    InvoicePaid {
        smart_account: account.clone(),
        supplier: inv.supplier.clone(),
        id: inv.id,
        amount: part,
        remaining: left,
    }
    .publish(e);
    if left == 0 {
        let now = e.ledger().timestamp();
        let on_time = now <= inv.due;
        inv.status = InvoiceStatus::Settled;
        inv.settled = now;
        c.settled += 1;
        if on_time {
            c.on_time += 1;
        } else {
            c.late += 1;
        }
        close_open_invoice(e, account, inv);
        InvoiceSettled {
            smart_account: account.clone(),
            supplier: inv.supplier.clone(),
            id: inv.id,
            on_time,
        }
        .publish(e);
    }
    set_credit(e, account, &inv.supplier, &c);
    set_invoice(e, account, inv);
    part
}

#[contract]
pub struct InvoiceCredit;

#[contractimpl]
impl Policy for InvoiceCredit {
    type AccountParams = InstallParams;

    fn enforce(
        e: &Env,
        context: Context,
        authenticated_signers: Vec<Signer>,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        smart_account.require_auth();
        if authenticated_signers.is_empty() {
            panic_with_error!(e, InvoiceError::NoSigners)
        }
        let cfg = config(e, &smart_account);
        if context_rule.id != cfg.context_rule_id {
            panic_with_error!(e, InvoiceError::WrongRule)
        }
        let p = read_transfer(e, &cfg.token, &context, &smart_account);
        // Bills due after this moment can't be paid yet.
        let payable_until = e.ledger().timestamp().saturating_add(cfg.pay_early_secs);

        match p.invoice_id {
            Some(id) => {
                // A muxed payment address pays exactly that invoice.
                let mut inv = invoice(e, &smart_account, id);
                if payee(e, &smart_account, &inv) != p.supplier {
                    panic_with_error!(e, InvoiceError::WrongSupplier)
                }
                if inv.status != InvoiceStatus::Confirmed {
                    panic_with_error!(e, InvoiceError::NotPayable)
                }
                if p.amount > inv.payable - inv.paid {
                    panic_with_error!(e, InvoiceError::MoreThanOwed)
                }
                if inv.due > payable_until {
                    panic_with_error!(e, InvoiceError::NotDueYet)
                }
                pay_invoice(e, &smart_account, &mut inv, p.amount);
            }
            None => {
                // A plain payment goes to the oldest due invoice first. The
                // recipient is a supplier or a lender an invoice was sold to.
                if p.amount > unpaid_to(e, &smart_account, &p.supplier) {
                    panic_with_error!(e, InvoiceError::MoreThanOwed)
                }
                if p.amount > unpaid_due_by(e, &smart_account, &p.supplier, payable_until) {
                    panic_with_error!(e, InvoiceError::NotDueYet)
                }
                let mut left = p.amount;
                for id in open_ids(e, &smart_account, &p.supplier).iter() {
                    if left == 0 {
                        break;
                    }
                    let mut inv = invoice(e, &smart_account, id);
                    left -= pay_invoice(e, &smart_account, &mut inv, left);
                }
                if left != 0 {
                    // Owed total and open list disagree; refuse rather than guess.
                    panic_with_error!(e, InvoiceError::MoreThanOwed)
                }
            }
        }
    }

    fn install(
        e: &Env,
        install_params: InstallParams,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        smart_account.require_auth();
        let token = match context_rule.context_type {
            ContextRuleType::CallContract(token) => token,
            _ => panic_with_error!(e, InvoiceError::OnlyCallContractAllowed),
        };
        let k = StorageKey::Config(smart_account.clone());
        if let Some(old) = e.storage().persistent().get::<_, AccountConfig>(&k) {
            if old.context_rule_id != u32::MAX {
                panic_with_error!(e, InvoiceError::AlreadyInstalled)
            }
            // Reinstall after uninstall: keep invoice numbering.
            set_config(
                e,
                &smart_account,
                &AccountConfig {
                    token,
                    context_rule_id: context_rule.id,
                    receipt_confirmer: install_params.receipt_confirmer,
                    pay_early_secs: install_params.pay_early_secs,
                    next_id: old.next_id,
                    next_order_id: old.next_order_id,
                },
            );
            return;
        }
        set_config(
            e,
            &smart_account,
            &AccountConfig {
                token,
                context_rule_id: context_rule.id,
                receipt_confirmer: install_params.receipt_confirmer,
                pay_early_secs: install_params.pay_early_secs,
                next_id: 1,
                next_order_id: 1,
            },
        );
    }

    /// Detaches the policy from the rule. Invoices and credit records stay:
    /// they are a record between the shop and its suppliers, not policy state.
    fn uninstall(e: &Env, context_rule: ContextRule, smart_account: Address) {
        smart_account.require_auth();
        let mut cfg = config(e, &smart_account);
        if cfg.context_rule_id != context_rule.id {
            panic_with_error!(e, InvoiceError::WrongRule)
        }
        cfg.context_rule_id = u32::MAX;
        set_config(e, &smart_account, &cfg);
    }
}

#[contractimpl]
impl InvoiceCredit {
    /// A supplier records goods delivered to the shop on credit.
    /// Returns the invoice number.
    /// The shop owner raises a purchase order (through the smart account, so
    /// with their passkey). Returns the order number.
    pub fn raise_order(
        e: &Env,
        smart_account: Address,
        supplier: Address,
        amount: i128,
        memo: String,
    ) -> u32 {
        smart_account.require_auth();
        if supplier == smart_account {
            panic_with_error!(e, InvoiceError::SupplierIsAccount)
        }
        let mut cfg = config(e, &smart_account);
        if amount <= 0 {
            panic_with_error!(e, InvoiceError::AmountNotPositive)
        }
        if memo.len() > MAX_MEMO_LEN {
            panic_with_error!(e, InvoiceError::MemoTooLong)
        }
        let id = cfg.next_order_id;
        cfg.next_order_id += 1;
        set_config(e, &smart_account, &cfg);
        let o = PurchaseOrder {
            id,
            supplier: supplier.clone(),
            amount,
            invoiced: 0,
            created: e.ledger().timestamp(),
            memo: memo.clone(),
            open: true,
        };
        set_order(e, &smart_account, &o);
        OrderRaised {
            smart_account,
            supplier,
            id,
            amount,
            memo,
        }
        .publish(e);
        id
    }

    /// The owner closes an order to new invoices. Invoices already on it
    /// stay payable.
    pub fn close_order(e: &Env, smart_account: Address, id: u32) {
        smart_account.require_auth();
        let mut o = order(e, &smart_account, id);
        if !o.open {
            panic_with_error!(e, InvoiceError::OrderClosed)
        }
        o.open = false;
        set_order(e, &smart_account, &o);
        OrderClosed {
            smart_account,
            supplier: o.supplier,
            id,
        }
        .publish(e);
    }

    pub fn get_order(e: &Env, smart_account: Address, id: u32) -> PurchaseOrder {
        order(e, &smart_account, id)
    }

    /// A supplier records goods delivered on credit against a purchase order.
    /// Returns the invoice number.
    pub fn record_invoice(
        e: &Env,
        smart_account: Address,
        supplier: Address,
        order_id: u32,
        amount: i128,
        due: u64,
        memo: String,
    ) -> u32 {
        supplier.require_auth();
        if supplier == smart_account {
            panic_with_error!(e, InvoiceError::SupplierIsAccount)
        }
        let mut cfg = config(e, &smart_account);
        if amount <= 0 {
            panic_with_error!(e, InvoiceError::AmountNotPositive)
        }
        let now = e.ledger().timestamp();
        if due <= now {
            panic_with_error!(e, InvoiceError::DueDateInPast)
        }
        if memo.len() > MAX_MEMO_LEN {
            panic_with_error!(e, InvoiceError::MemoTooLong)
        }
        let mut o = order(e, &smart_account, order_id);
        if o.supplier != supplier {
            panic_with_error!(e, InvoiceError::WrongSupplier)
        }
        if !o.open {
            panic_with_error!(e, InvoiceError::OrderClosed)
        }
        if amount > o.amount - o.invoiced {
            panic_with_error!(e, InvoiceError::MoreThanOrdered)
        }
        o.invoiced += amount;
        set_order(e, &smart_account, &o);
        let id = cfg.next_id;
        cfg.next_id += 1;
        set_config(e, &smart_account, &cfg);
        let inv = Invoice {
            id,
            order: order_id,
            supplier: supplier.clone(),
            amount,
            received: 0,
            payable: 0,
            paid: 0,
            due,
            created: now,
            settled: 0,
            memo: memo.clone(),
            status: InvoiceStatus::Pending,
            confirmation: Confirmation::None,
            receipt: None,
        };
        set_invoice(e, &smart_account, &inv);
        InvoiceRecorded {
            smart_account,
            supplier,
            id,
            order: order_id,
            amount,
            due,
            memo,
        }
        .publish(e);
        id
    }

    /// The shop owner confirms an invoice (through the smart account, so with
    /// their passkey), with the value of stock actually received. Once
    /// confirmed, the agent may pay up to the lower of invoice and receipt.
    pub fn confirm_invoice(e: &Env, smart_account: Address, id: u32, received: i128) {
        smart_account.require_auth();
        confirm(e, &smart_account, id, Confirmation::Owner, None, received);
    }

    /// The receipt confirmer chosen at install (for example Price Keeper,
    /// when the stock arrives) confirms an invoice and records the receipt hash.
    pub fn confirm_by_receipt(
        e: &Env,
        smart_account: Address,
        id: u32,
        receipt: BytesN<32>,
        received: i128,
    ) {
        let cfg = config(e, &smart_account);
        match cfg.receipt_confirmer {
            Some(c) => c.require_auth(),
            None => panic_with_error!(e, InvoiceError::NoReceiptConfirmer),
        }
        confirm(
            e,
            &smart_account,
            id,
            Confirmation::Receipt,
            Some(receipt),
            received,
        );
    }

    /// Which invoice a delivery receipt confirmed, if any.
    pub fn receipt_invoice(e: &Env, smart_account: Address, receipt: BytesN<32>) -> Option<u32> {
        e.storage()
            .persistent()
            .get(&StorageKey::Receipt(smart_account, receipt))
    }

    /// The shop owner refuses an invoice that hasn't been confirmed.
    pub fn reject_invoice(e: &Env, smart_account: Address, id: u32) {
        smart_account.require_auth();
        let mut inv = invoice(e, &smart_account, id);
        if inv.status != InvoiceStatus::Pending {
            panic_with_error!(e, InvoiceError::NotPending)
        }
        inv.status = InvoiceStatus::Rejected;
        set_invoice(e, &smart_account, &inv);
        release_order(e, &smart_account, &inv);
        InvoiceClosed {
            smart_account,
            supplier: inv.supplier,
            id,
            status: InvoiceStatus::Rejected,
        }
        .publish(e);
    }

    /// The supplier cancels what is left of an invoice. Only the supplier can
    /// forgive a debt; the shop can never do it for them.
    pub fn write_off(e: &Env, smart_account: Address, id: u32) {
        let mut inv = invoice(e, &smart_account, id);
        inv.supplier.require_auth();
        if e
            .storage()
            .persistent()
            .has(&StorageKey::Assignee(smart_account.clone(), id))
        {
            panic_with_error!(e, InvoiceError::InvoiceAssigned)
        }
        match inv.status {
            InvoiceStatus::Pending => release_order(e, &smart_account, &inv),
            InvoiceStatus::Confirmed => {
                close_open_invoice(e, &smart_account, &inv);
                let mut c = credit(e, &smart_account, &inv.supplier);
                c.owed -= inv.payable - inv.paid;
                set_credit(e, &smart_account, &inv.supplier, &c);
            }
            _ => panic_with_error!(e, InvoiceError::NotPayable),
        }
        inv.status = InvoiceStatus::WrittenOff;
        set_invoice(e, &smart_account, &inv);
        InvoiceClosed {
            smart_account,
            supplier: inv.supplier,
            id,
            status: InvoiceStatus::WrittenOff,
        }
        .publish(e);
    }

    pub fn get_invoice(e: &Env, smart_account: Address, id: u32) -> Invoice {
        invoice(e, &smart_account, id)
    }

    /// The supplier sells an invoice to a lender, which pays the supplier
    /// early. Only an invoice a stock receipt confirmed, with money still
    /// unpaid and not yet due, can be sold, and only once. From then on the
    /// agent's payments for it go to `to`. Returns what is still unpaid.
    pub fn assign_invoice(e: &Env, smart_account: Address, id: u32, to: Address) -> i128 {
        let inv = invoice(e, &smart_account, id);
        inv.supplier.require_auth();
        if to == smart_account || to == inv.supplier {
            panic_with_error!(e, InvoiceError::BadAssignee)
        }
        let k = StorageKey::Assignee(smart_account.clone(), id);
        if e.storage().persistent().has(&k) {
            panic_with_error!(e, InvoiceError::AlreadyAssigned)
        }
        let unpaid = inv.payable - inv.paid;
        if inv.status != InvoiceStatus::Confirmed
            || inv.confirmation != Confirmation::Receipt
            || unpaid <= 0
            || inv.due < e.ledger().timestamp()
        {
            panic_with_error!(e, InvoiceError::NotFinanceable)
        }
        // Move it from the supplier's open list to the lender's.
        close_open_invoice(e, &smart_account, &inv);
        e.storage().persistent().set(&k, &to);
        bump(e, &k);
        insert_open(e, &smart_account, &to, &inv);
        InvoiceAssigned {
            smart_account,
            supplier: inv.supplier,
            id,
            to,
            unpaid,
        }
        .publish(e);
        unpaid
    }

    /// Who an invoice is paid to, if the supplier sold it to a lender.
    pub fn assignee(e: &Env, smart_account: Address, id: u32) -> Option<Address> {
        e.storage()
            .persistent()
            .get(&StorageKey::Assignee(smart_account, id))
    }

    /// Confirmed, unpaid invoice numbers for a supplier, oldest due first.
    pub fn open_invoices(e: &Env, smart_account: Address, supplier: Address) -> Vec<u32> {
        open_ids(e, &smart_account, &supplier)
    }

    /// Confirmed, unpaid invoices for a supplier, oldest due first, in full.
    /// Each one is backed by an order and a stock receipt, so a lender or
    /// supplier-finance pool can read exactly what it would be funding.
    pub fn verified_unpaid(e: &Env, smart_account: Address, supplier: Address) -> Vec<Invoice> {
        let mut out = Vec::new(e);
        for id in open_ids(e, &smart_account, &supplier).iter() {
            out.push_back(invoice(e, &smart_account, id));
        }
        out
    }

    /// Invoices a lender could fund today: confirmed by a stock receipt from
    /// the shop's independent counter (Price Keeper), unpaid, and not yet due.
    /// Owner-only confirmations and overdue bills are left out, so a funder
    /// only sees debt that a second party has checked against stock.
    pub fn financeable_invoices(e: &Env, smart_account: Address, supplier: Address) -> Financeable {
        let now = e.ledger().timestamp();
        let mut invoices = Vec::new(e);
        let mut unpaid_total: i128 = 0;
        for id in open_ids(e, &smart_account, &supplier).iter() {
            let inv = invoice(e, &smart_account, id);
            let left = inv.payable - inv.paid;
            if inv.status == InvoiceStatus::Confirmed
                && inv.confirmation == Confirmation::Receipt
                && left > 0
                && inv.due >= now
            {
                unpaid_total += left;
                invoices.push_back(inv);
            }
        }
        Financeable {
            invoices,
            unpaid_total,
            record: credit(e, &smart_account, &supplier),
            as_of: now,
        }
    }

    /// What the shop still owes a supplier on confirmed invoices.
    pub fn owed(e: &Env, smart_account: Address, supplier: Address) -> i128 {
        credit(e, &smart_account, &supplier).owed
    }

    /// The shop's repayment history with a supplier.
    pub fn credit_record(e: &Env, smart_account: Address, supplier: Address) -> CreditRecord {
        credit(e, &smart_account, &supplier)
    }

    pub fn get_config(e: &Env, smart_account: Address) -> AccountConfig {
        config(e, &smart_account)
    }
}

#[cfg(test)]
mod test;
