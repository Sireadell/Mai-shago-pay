extern crate std;

use soroban_sdk::{
    auth::{Context, ContractContext},
    symbol_short,
    testutils::{Address as _, Events as _, MuxedAddress as _},
    vec, Address, Env, IntoVal, MuxedAddress, String, Symbol, Vec,
};
use stellar_accounts::smart_account::{ContextRule, ContextRuleType, Signer};

use crate::{AllowlistError, AllowlistParams, SupplierAllowlist, SupplierAllowlistClient};

struct Setup<'a> {
    e: Env,
    client: SupplierAllowlistClient<'a>,
    account: Address,
    token: Address,
    rule: ContextRule,
    supplier: Address,
    signers: Vec<Signer>,
}

fn rule(e: &Env, token: &Address) -> ContextRule {
    ContextRule {
        id: 7,
        context_type: ContextRuleType::CallContract(token.clone()),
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
    let id = e.register(SupplierAllowlist, ());
    let client = SupplierAllowlistClient::new(&e, &id);
    let account = Address::generate(&e);
    let token = Address::generate(&e);
    let supplier = Address::generate(&e);
    let rule = rule(&e, &token);
    let signers = vec![&e, Signer::Delegated(Address::generate(&e))];
    client.install(&AllowlistParams { suppliers: vec![&e, supplier.clone()] }, &rule, &account);
    Setup { e, client, account, token, rule, supplier, signers }
}

fn call(_e: &Env, contract: &Address, fn_name: Symbol, args: Vec<soroban_sdk::Val>) -> Context {
    Context::Contract(ContractContext { contract: contract.clone(), fn_name, args })
}

fn transfer(e: &Env, token: &Address, from: &Address, to: &Address, amount: i128) -> Context {
    call(
        e,
        token,
        symbol_short!("transfer"),
        vec![e, from.into_val(e), to.into_val(e), amount.into_val(e)],
    )
}

fn err(code: AllowlistError) -> Result<(), Result<soroban_sdk::Error, soroban_sdk::InvokeError>> {
    Err(Ok(soroban_sdk::Error::from_contract_error(code as u32)))
}

#[test]
fn pays_approved_supplier_and_emits_event() {
    let s = setup();
    let ctx = transfer(&s.e, &s.token, &s.account, &s.supplier, 2_500_0000000);
    s.client.enforce(&ctx, &s.signers, &s.rule, &s.account);
    // Events of the last call only: exactly one TransferApproved.
    assert_eq!(s.e.events().all().events().len(), 1);
}

#[test]
fn refuses_zero_amount() {
    let s = setup();
    let ctx = transfer(&s.e, &s.token, &s.account, &s.supplier, 0);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::AmountNotPositive));
}

#[test]
fn refuses_transfer_from_another_payer() {
    let s = setup();
    let someone_else = Address::generate(&s.e);
    let ctx = transfer(&s.e, &s.token, &someone_else, &s.supplier, 10);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::PayerNotAccount));
}

#[test]
fn refuses_unknown_supplier() {
    let s = setup();
    let stranger = Address::generate(&s.e);
    let ctx = transfer(&s.e, &s.token, &s.account, &stranger, 10);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::SupplierNotApproved));
}

#[test]
fn refuses_other_token() {
    let s = setup();
    let other = Address::generate(&s.e);
    let ctx = transfer(&s.e, &other, &s.account, &s.supplier, 10);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::WrongContract));
}

#[test]
fn refuses_approve_and_other_functions() {
    let s = setup();
    for f in [symbol_short!("approve"), symbol_short!("burn"), Symbol::new(&s.e, "transfer_from")] {
        let ctx = call(
            &s.e,
            &s.token,
            f,
            vec![&s.e, s.account.into_val(&s.e), s.supplier.into_val(&s.e), 10i128.into_val(&s.e)],
        );
        let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
        assert_eq!(r.map(|_| ()), err(AllowlistError::FunctionNotAllowed));
    }
}

#[test]
fn refuses_malformed_transfer() {
    let s = setup();
    let ctx = call(&s.e, &s.token, symbol_short!("transfer"), vec![&s.e, s.account.into_val(&s.e)]);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::MalformedTransfer));
}

#[test]
fn refuses_negative_amount() {
    let s = setup();
    let ctx = transfer(&s.e, &s.token, &s.account, &s.supplier, -1);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::AmountNotPositive));
}

#[test]
fn refuses_without_signers() {
    let s = setup();
    let ctx = transfer(&s.e, &s.token, &s.account, &s.supplier, 10);
    let r = s.client.try_enforce(&ctx, &Vec::new(&s.e), &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::NoSigners));
}

#[test]
fn muxed_address_of_approved_supplier_passes() {
    let s = setup();
    // A muxed account address (one supplier, many invoice ids). SDK 28 test
    // utils can only mux account addresses, so approve the account base.
    let muxed = MuxedAddress::generate(&s.e);
    s.client.add_supplier(&s.account, &s.rule.id, &muxed.address());
    let ctx = call(
        &s.e,
        &s.token,
        symbol_short!("transfer"),
        vec![&s.e, s.account.into_val(&s.e), muxed.into_val(&s.e), 10i128.into_val(&s.e)],
    );
    s.client.enforce(&ctx, &s.signers, &s.rule, &s.account);
}

#[test]
fn owner_adds_and_removes_supplier() {
    let s = setup();
    let new_supplier = Address::generate(&s.e);
    assert!(!s.client.is_approved(&s.account, &s.rule.id, &new_supplier));
    s.client.add_supplier(&s.account, &s.rule.id, &new_supplier);
    assert!(s.client.is_approved(&s.account, &s.rule.id, &new_supplier));
    let ctx = transfer(&s.e, &s.token, &s.account, &new_supplier, 10);
    s.client.enforce(&ctx, &s.signers, &s.rule, &s.account);

    s.client.remove_supplier(&s.account, &s.rule.id, &new_supplier);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &s.account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::SupplierNotApproved));
}

#[test]
fn add_supplier_needs_smart_account_auth() {
    let s = setup();
    let new_supplier = Address::generate(&s.e);
    s.client.add_supplier(&s.account, &s.rule.id, &new_supplier);
    let auths = s.e.auths();
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].0, s.account);
}

#[test]
fn rules_are_separate_per_account() {
    let s = setup();
    let other_account = Address::generate(&s.e);
    assert!(!s.client.is_approved(&other_account, &s.rule.id, &s.supplier));
    let ctx = transfer(&s.e, &s.token, &other_account, &s.supplier, 10);
    let r = s.client.try_enforce(&ctx, &s.signers, &s.rule, &other_account);
    assert_eq!(r.map(|_| ()), err(AllowlistError::NotInstalled));
}

#[test]
fn install_needs_call_contract_rule() {
    let s = setup();
    let mut r = s.rule.clone();
    r.id = 8;
    r.context_type = ContextRuleType::Default;
    let res = s.client.try_install(&AllowlistParams { suppliers: Vec::new(&s.e) }, &r, &s.account);
    assert_eq!(res.map(|_| ()), err(AllowlistError::OnlyCallContractAllowed));
}

#[test]
fn install_twice_fails_and_duplicates_refused() {
    let s = setup();
    let res = s.client.try_install(&AllowlistParams { suppliers: Vec::new(&s.e) }, &s.rule, &s.account);
    assert_eq!(res.map(|_| ()), err(AllowlistError::AlreadyInstalled));
    let res = s.client.try_add_supplier(&s.account, &s.rule.id, &s.supplier);
    assert_eq!(res.map(|_| ()), err(AllowlistError::SupplierExists));
}

#[test]
fn supplier_cap_is_enforced() {
    let s = setup();
    for _ in 1..crate::MAX_SUPPLIERS {
        s.client.add_supplier(&s.account, &s.rule.id, &Address::generate(&s.e));
    }
    let res = s.client.try_add_supplier(&s.account, &s.rule.id, &Address::generate(&s.e));
    assert_eq!(res.map(|_| ()), err(AllowlistError::TooManySuppliers));
}

#[test]
fn uninstall_clears_rule() {
    let s = setup();
    s.client.uninstall(&s.rule, &s.account);
    assert!(!s.client.is_approved(&s.account, &s.rule.id, &s.supplier));
    let res = s.client.try_uninstall(&s.rule, &s.account);
    assert_eq!(res.map(|_| ()), err(AllowlistError::NotInstalled));
}
