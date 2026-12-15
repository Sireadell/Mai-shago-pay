extern crate std;

use soroban_sdk::{
    auth::{Context, ContractContext},
    symbol_short,
    testutils::{Address as _, Ledger as _},
    vec, Address, Env, IntoVal, String, Vec,
};
use stellar_accounts::{
    policies::spending_limit::SpendingLimitAccountParams,
    smart_account::{ContextRule, ContextRuleType, Signer},
};

use crate::{SpendingCap, SpendingCapClient};

const DAY: u32 = 17_280;

struct S<'a> {
    e: Env,
    c: SpendingCapClient<'a>,
    account: Address,
    token: Address,
    supplier: Address,
    rule: ContextRule,
    signers: Vec<Signer>,
}

fn setup<'a>(limit: i128) -> S<'a> {
    let e = Env::default();
    e.mock_all_auths();
    e.ledger().set_sequence_number(1_000);
    let c = SpendingCapClient::new(&e, &e.register(SpendingCap, ()));
    let account = Address::generate(&e);
    let token = Address::generate(&e);
    let supplier = Address::generate(&e);
    let rule = ContextRule {
        id: 1,
        context_type: ContextRuleType::CallContract(token.clone()),
        name: String::from_str(&e, "agent pays suppliers"),
        signers: Vec::new(&e),
        signer_ids: Vec::new(&e),
        policies: Vec::new(&e),
        policy_ids: Vec::new(&e),
        valid_until: None,
    };
    let signers = vec![&e, Signer::Delegated(Address::generate(&e))];
    c.install(&SpendingLimitAccountParams { spending_limit: limit, period_ledgers: DAY }, &rule, &account);
    S { e, c, account, token, supplier, rule, signers }
}

impl<'a> S<'a> {
    fn pay(&self, amount: i128) -> bool {
        let ctx = Context::Contract(ContractContext {
            contract: self.token.clone(),
            fn_name: symbol_short!("transfer"),
            args: vec![&self.e, self.account.into_val(&self.e), self.supplier.into_val(&self.e), amount.into_val(&self.e)],
        });
        self.c.try_enforce(&ctx, &self.signers, &self.rule, &self.account).is_ok()
    }
    fn spent(&self) -> i128 {
        self.c.get_spending_limit(&self.rule.id, &self.account).cached_total_spent
    }
}

#[test]
fn agent_can_spend_up_to_the_cap_per_day() {
    let s = setup(100);
    assert!(s.pay(60));
    assert!(s.pay(40));
    assert_eq!(s.spent(), 100);
    assert!(!s.pay(1));
    assert_eq!(s.spent(), 100);
}

#[test]
fn one_payment_over_the_cap_is_refused() {
    let s = setup(100);
    assert!(!s.pay(101));
    assert_eq!(s.spent(), 0);
}

#[test]
fn the_window_rolls_after_a_day() {
    let s = setup(100);
    assert!(s.pay(100));
    s.e.ledger().set_sequence_number(1_000 + DAY - 1);
    assert!(!s.pay(1));
    s.e.ledger().set_sequence_number(1_000 + DAY);
    assert!(s.pay(100));
}

#[test]
fn only_the_account_changes_the_cap() {
    let s = setup(100);
    s.c.set_spending_limit(&250, &s.rule, &s.account);
    assert_eq!(s.e.auths()[0].0, s.account);
    assert_eq!(s.c.get_spending_limit(&s.rule.id, &s.account).spending_limit, 250);
    assert!(s.pay(250));
    assert!(!s.c.try_set_spending_limit(&0, &s.rule, &s.account).is_ok());
}

#[test]
fn refuses_without_signers_and_bad_installs() {
    let s = setup(100);
    let ctx = Context::Contract(ContractContext {
        contract: s.token.clone(),
        fn_name: symbol_short!("transfer"),
        args: vec![&s.e, s.account.into_val(&s.e), s.supplier.into_val(&s.e), 10i128.into_val(&s.e)],
    });
    assert!(s.c.try_enforce(&ctx, &Vec::new(&s.e), &s.rule, &s.account).is_err());
    // Installing twice, or with a zero cap, fails.
    let p = SpendingLimitAccountParams { spending_limit: 100, period_ledgers: DAY };
    assert!(s.c.try_install(&p, &s.rule, &s.account).is_err());
    let other = Address::generate(&s.e);
    let zero = SpendingLimitAccountParams { spending_limit: 0, period_ledgers: DAY };
    assert!(s.c.try_install(&zero, &s.rule, &other).is_err());
}
