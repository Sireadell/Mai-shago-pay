//! # Supplier allowlist policy
//!
//! A policy for OpenZeppelin Stellar smart accounts (`stellar-accounts`).
//! Attach it to the context rule that lets the shop's agent call the USDC
//! token contract. The agent can then only `transfer` to suppliers the owner
//! has approved; every other call or recipient is refused on-chain.
//!
//! Adding or removing a supplier needs the smart account's own authorization.
//! Because the agent's rule only covers calls to the token contract, the agent
//! cannot approve a supplier for itself: that goes through the owner's rule
//! (their passkey).
#![no_std]

use soroban_sdk::{
    auth::{Context, ContractContext},
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error,
    symbol_short, Address, Env, MuxedAddress, TryFromVal, Val, Vec,
};
use stellar_accounts::{
    policies::Policy,
    smart_account::{ContextRule, ContextRuleType, Signer},
};

/// Most suppliers one rule can hold. Keeps `enforce` cheap.
pub const MAX_SUPPLIERS: u32 = 50;

const DAY_IN_LEDGERS: u32 = 17_280;
const TTL_THRESHOLD: u32 = 30 * DAY_IN_LEDGERS;
const TTL_EXTEND_TO: u32 = 60 * DAY_IN_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum AllowlistError {
    /// The policy is not installed for this smart account and rule.
    NotInstalled = 3200,
    /// The policy is already installed for this smart account and rule.
    AlreadyInstalled = 3201,
    /// The rule must be a `CallContract` rule for one token contract.
    OnlyCallContractAllowed = 3202,
    /// The call is not to the token contract the rule covers.
    WrongContract = 3203,
    /// Only `transfer` is allowed through this rule.
    FunctionNotAllowed = 3204,
    /// The recipient is not an approved supplier.
    SupplierNotApproved = 3205,
    /// The transfer arguments could not be read.
    MalformedTransfer = 3206,
    /// No signer was authenticated.
    NoSigners = 3207,
    /// The supplier list is full.
    TooManySuppliers = 3208,
    /// The supplier is already on the list.
    SupplierExists = 3209,
    /// The supplier is not on the list.
    SupplierMissing = 3210,
    /// The amount is zero or negative.
    AmountNotPositive = 3211,
    /// The transfer is not from the smart account that owns the rule.
    PayerNotAccount = 3212,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowlistParams {
    /// Suppliers approved at install time.
    pub suppliers: Vec<Address>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowlistData {
    /// The token contract this rule covers (from the rule's `CallContract`).
    pub token: Address,
    /// Approved recipients.
    pub suppliers: Vec<Address>,
}

#[contracttype]
#[derive(Clone)]
pub enum StorageKey {
    AccountRule(Address, u32),
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct AllowlistInstalled {
    #[topic]
    pub smart_account: Address,
    pub context_rule_id: u32,
    pub token: Address,
    pub suppliers: Vec<Address>,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct AllowlistUninstalled {
    #[topic]
    pub smart_account: Address,
    pub context_rule_id: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct SupplierAdded {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub context_rule_id: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct SupplierRemoved {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub context_rule_id: u32,
}

/// Published when the policy approves a transfer to a supplier. This is not
/// proof that the money moved: the payment book is built from the token's own
/// `transfer` events. This event records which rule allowed it.
#[contractevent]
#[derive(Clone, Debug)]
pub struct TransferApproved {
    #[topic]
    pub smart_account: Address,
    #[topic]
    pub supplier: Address,
    pub context_rule_id: u32,
    pub token: Address,
    pub amount: i128,
}

fn key(smart_account: &Address, rule_id: u32) -> StorageKey {
    StorageKey::AccountRule(smart_account.clone(), rule_id)
}

fn load(e: &Env, smart_account: &Address, rule_id: u32) -> AllowlistData {
    let k = key(smart_account, rule_id);
    match e.storage().persistent().get::<_, AllowlistData>(&k) {
        Some(data) => {
            e.storage().persistent().extend_ttl(&k, TTL_THRESHOLD, TTL_EXTEND_TO);
            data
        }
        None => panic_with_error!(e, AllowlistError::NotInstalled),
    }
}

fn save(e: &Env, smart_account: &Address, rule_id: u32, data: &AllowlistData) {
    let k = key(smart_account, rule_id);
    e.storage().persistent().set(&k, data);
    e.storage().persistent().extend_ttl(&k, TTL_THRESHOLD, TTL_EXTEND_TO);
}

/// Reads a transfer recipient. Accepts a plain address or a muxed one
/// (CAP-84 W... or M... addresses); a muxed recipient is checked by its base
/// address, so a per-invoice muxed address of an approved supplier passes.
fn recipient(e: &Env, val: &Val) -> Address {
    if let Ok(addr) = Address::try_from_val(e, val) {
        return addr;
    }
    if let Ok(muxed) = MuxedAddress::try_from_val(e, val) {
        return muxed.address();
    }
    panic_with_error!(e, AllowlistError::MalformedTransfer)
}

/// Checks one authorization context. Pure validation, no state change, so it
/// can be fuzzed and unit-tested on its own.
///
/// A muxed recipient (M... or W... address) is matched by its base address on
/// purpose: it lets each invoice get its own payment address that still belongs
/// to an approved supplier.
pub fn check_transfer(
    e: &Env,
    data: &AllowlistData,
    context: &Context,
    smart_account: &Address,
) -> (Address, i128) {
    match context {
        Context::Contract(ContractContext { contract, fn_name, args }) => {
            if contract != &data.token {
                panic_with_error!(e, AllowlistError::WrongContract)
            }
            if fn_name != &symbol_short!("transfer") {
                panic_with_error!(e, AllowlistError::FunctionNotAllowed)
            }
            if args.len() != 3 {
                panic_with_error!(e, AllowlistError::MalformedTransfer)
            }
            let from = match Address::try_from_val(e, &args.get_unchecked(0)) {
                Ok(a) => a,
                Err(_) => panic_with_error!(e, AllowlistError::MalformedTransfer),
            };
            if &from != smart_account {
                panic_with_error!(e, AllowlistError::PayerNotAccount)
            }
            let to = recipient(e, &args.get_unchecked(1));
            let amount = match i128::try_from_val(e, &args.get_unchecked(2)) {
                Ok(a) => a,
                Err(_) => panic_with_error!(e, AllowlistError::MalformedTransfer),
            };
            if amount <= 0 {
                panic_with_error!(e, AllowlistError::AmountNotPositive)
            }
            if !data.suppliers.contains(&to) {
                panic_with_error!(e, AllowlistError::SupplierNotApproved)
            }
            (to, amount)
        }
        _ => panic_with_error!(e, AllowlistError::FunctionNotAllowed),
    }
}

#[contract]
pub struct SupplierAllowlist;

#[contractimpl]
impl Policy for SupplierAllowlist {
    type AccountParams = AllowlistParams;

    fn enforce(
        e: &Env,
        context: Context,
        authenticated_signers: Vec<Signer>,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        smart_account.require_auth();
        if authenticated_signers.is_empty() {
            panic_with_error!(e, AllowlistError::NoSigners)
        }
        let data = load(e, &smart_account, context_rule.id);
        let (supplier, amount) = check_transfer(e, &data, &context, &smart_account);
        TransferApproved {
            smart_account,
            supplier,
            context_rule_id: context_rule.id,
            token: data.token,
            amount,
        }
        .publish(e);
    }

    fn install(
        e: &Env,
        install_params: AllowlistParams,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        smart_account.require_auth();
        let token = match context_rule.context_type {
            ContextRuleType::CallContract(token) => token,
            _ => panic_with_error!(e, AllowlistError::OnlyCallContractAllowed),
        };
        if e.storage().persistent().has(&key(&smart_account, context_rule.id)) {
            panic_with_error!(e, AllowlistError::AlreadyInstalled)
        }
        if install_params.suppliers.len() > MAX_SUPPLIERS {
            panic_with_error!(e, AllowlistError::TooManySuppliers)
        }
        let mut suppliers = Vec::new(e);
        for s in install_params.suppliers.iter() {
            if suppliers.contains(&s) {
                panic_with_error!(e, AllowlistError::SupplierExists)
            }
            suppliers.push_back(s);
        }
        let data = AllowlistData { token: token.clone(), suppliers: suppliers.clone() };
        save(e, &smart_account, context_rule.id, &data);
        AllowlistInstalled { smart_account, context_rule_id: context_rule.id, token, suppliers }
            .publish(e);
    }

    fn uninstall(e: &Env, context_rule: ContextRule, smart_account: Address) {
        smart_account.require_auth();
        let k = key(&smart_account, context_rule.id);
        if !e.storage().persistent().has(&k) {
            panic_with_error!(e, AllowlistError::NotInstalled)
        }
        e.storage().persistent().remove(&k);
        AllowlistUninstalled { smart_account, context_rule_id: context_rule.id }.publish(e);
    }
}

#[contractimpl]
impl SupplierAllowlist {
    /// Approve a supplier. Needs the smart account's authorization (the owner).
    pub fn add_supplier(e: &Env, smart_account: Address, context_rule_id: u32, supplier: Address) {
        smart_account.require_auth();
        let mut data = load(e, &smart_account, context_rule_id);
        if data.suppliers.contains(&supplier) {
            panic_with_error!(e, AllowlistError::SupplierExists)
        }
        if data.suppliers.len() >= MAX_SUPPLIERS {
            panic_with_error!(e, AllowlistError::TooManySuppliers)
        }
        data.suppliers.push_back(supplier.clone());
        save(e, &smart_account, context_rule_id, &data);
        SupplierAdded { smart_account, supplier, context_rule_id }.publish(e);
    }

    /// Remove a supplier. Needs the smart account's authorization (the owner).
    pub fn remove_supplier(
        e: &Env,
        smart_account: Address,
        context_rule_id: u32,
        supplier: Address,
    ) {
        smart_account.require_auth();
        let mut data = load(e, &smart_account, context_rule_id);
        match data.suppliers.first_index_of(&supplier) {
            Some(i) => {
                data.suppliers.remove(i);
            }
            None => panic_with_error!(e, AllowlistError::SupplierMissing),
        }
        save(e, &smart_account, context_rule_id, &data);
        SupplierRemoved { smart_account, supplier, context_rule_id }.publish(e);
    }

    /// The token and approved suppliers for a smart account's rule.
    pub fn get_allowlist(e: &Env, smart_account: Address, context_rule_id: u32) -> AllowlistData {
        load(e, &smart_account, context_rule_id)
    }

    /// Whether a supplier is approved for a smart account's rule.
    pub fn is_approved(
        e: &Env,
        smart_account: Address,
        context_rule_id: u32,
        supplier: Address,
    ) -> bool {
        e.storage()
            .persistent()
            .get::<_, AllowlistData>(&key(&smart_account, context_rule_id))
            .map(|d| d.suppliers.contains(&supplier))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod test;
