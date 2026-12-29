//! End-to-end on the host: a real smart account, a real Stellar asset
//! contract, both Mai Shago Pay policies, and the agent's payment authorized
//! through real auth entries (no mocked auth on the payment itself).
extern crate std;

use invoice_credit::{InstallParams, InvoiceCredit, InvoiceCreditClient, InvoiceStatus};
use soroban_sdk::{
    auth::{Context, CustomAccountInterface},
    contract, contractimpl,
    crypto::Hash,
    map,
    testutils::{Address as _, Ledger as _},
    token::{StellarAssetClient, TokenClient},
    vec,
    xdr::{
        Hash as XdrHash, HashIdPreimage, HashIdPreimageSorobanAuthorization, InvokeContractArgs,
        Limits, ScVal, SorobanAddressCredentials, SorobanAuthorizationEntry,
        SorobanAuthorizedFunction, SorobanAuthorizedInvocation, SorobanCredentials, VecM, WriteXdr,
    },
    Address, Bytes, BytesN, Env, IntoVal, Map, String, TryFromVal, Val, Vec,
};
use stellar_accounts::smart_account::{
    AuthDigestPreimage, AuthPayload, ContextRuleType, Signer, SmartAccountError,
};
use supplier_allowlist::{AllowlistParams, SupplierAllowlist};

use crate::{ShopAccount, ShopAccountClient};

const NOW: u64 = 1_765_800_000;
const DAY: u64 = 86_400;
const EXPIRATION_LEDGER: u32 = 100;

/// Lets the agent pay bills long before they are due.
const ANY_DAY: u64 = u64::MAX;

/// Stands in for the agent's key: approves whatever it is asked to.
/// The policies, not this signer, decide what the agent may pay.
#[contract]
struct AgentKey;

#[contractimpl]
impl CustomAccountInterface for AgentKey {
    type Error = SmartAccountError;
    type Signature = Val;
    fn __check_auth(_e: Env, _p: Hash<32>, _s: Val, _c: Vec<Context>) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn to_scval<T: IntoVal<Env, Val>>(e: &Env, v: T) -> ScVal {
    ScVal::try_from_val(e, &v.into_val(e)).unwrap()
}

fn contract_fn(contract: &Address, name: &str, args: std::vec::Vec<ScVal>) -> SorobanAuthorizedInvocation {
    SorobanAuthorizedInvocation {
        function: SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
            contract_address: contract.into(),
            function_name: name.try_into().unwrap(),
            args: args.try_into().unwrap(),
        }),
        sub_invocations: VecM::default(),
    }
}

fn signature_payload(e: &Env, nonce: i64, inv: &SorobanAuthorizedInvocation) -> BytesN<32> {
    let pre = HashIdPreimage::SorobanAuthorization(HashIdPreimageSorobanAuthorization {
        network_id: XdrHash(e.ledger().get().network_id),
        nonce,
        signature_expiration_ledger: EXPIRATION_LEDGER,
        invocation: inv.clone(),
    });
    let xdr = pre.to_xdr(Limits::none()).unwrap();
    e.crypto().sha256(&Bytes::from_slice(e, &xdr)).to_bytes()
}

fn entry(addr: &Address, nonce: i64, sig: ScVal, inv: SorobanAuthorizedInvocation) -> SorobanAuthorizationEntry {
    SorobanAuthorizationEntry {
        credentials: SorobanCredentials::Address(SorobanAddressCredentials {
            address: addr.into(),
            nonce,
            signature_expiration_ledger: EXPIRATION_LEDGER,
            signature: sig,
        }),
        root_invocation: inv,
    }
}

struct Shop {
    e: Env,
    account: Address,
    agent: Address,
    token: Address,
    rule_id: u32,
    supplier: Address,
    ic: InvoiceCreditClient<'static>,
    nonce: core::cell::Cell<i64>,
}

impl Shop {
    fn new() -> Shop {
        let e = Env::default();
        e.mock_all_auths();
        e.ledger().set_timestamp(NOW);
        let owner = Address::generate(&e);
        let agent = e.register(AgentKey, ());
        let account = e.register(ShopAccount, (Signer::Delegated(owner.clone()),));
        let issuer = Address::generate(&e);
        let token = e.register_stellar_asset_contract_v2(issuer).address();
        StellarAssetClient::new(&e, &token).mint(&account, &1_000);
        let supplier = Address::generate(&e);

        let ic_id = e.register(InvoiceCredit, ());
        let al_id = e.register(SupplierAllowlist, ());
        let mut policies: Map<Address, Val> = Map::new(&e);
        policies.set(ic_id.clone(), InstallParams { receipt_confirmer: None, pay_early_secs: ANY_DAY }.into_val(&e));
        policies.set(
            al_id.clone(),
            AllowlistParams { suppliers: vec![&e, supplier.clone()] }.into_val(&e),
        );
        let rule = ShopAccountClient::new(&e, &account).add_context_rule(
            &ContextRuleType::CallContract(token.clone()),
            &String::from_str(&e, "agent pays suppliers"),
            &None,
            &vec![&e, Signer::Delegated(agent.clone())],
            &policies,
        );
        let ic = InvoiceCreditClient::new(&e, &ic_id);
        Shop { e, account, agent, token, rule_id: rule.id, supplier, ic, nonce: core::cell::Cell::new(10) }
    }

    /// Owner raises a PO, supplier invoices, owner confirms what arrived.
    fn delivery(&self, ordered: i128, invoiced: i128, received: i128) -> u32 {
        self.e.mock_all_auths();
        let m = String::from_str(&self.e, "rice");
        let po = self.ic.raise_order(&self.account, &self.supplier, &ordered, &m);
        let id = self.ic.record_invoice(&self.account, &self.supplier, &po, &invoiced, &(NOW + 7 * DAY), &m);
        self.ic.confirm_invoice(&self.account, &id, &received);
        id
    }

    /// The agent asks the smart account to pay `to`, with real auth entries.
    fn agent_pays(&self, to: &Address, amount: i128) -> bool {
        let e = &self.e;
        let n = self.nonce.get();
        self.nonce.set(n + 2);
        let inv = contract_fn(
            &self.token,
            "transfer",
            std::vec![to_scval(e, self.account.clone()), to_scval(e, to.clone()), to_scval(e, amount)],
        );
        let preimage = AuthDigestPreimage {
            account: self.account.clone(),
            signature_payload: signature_payload(e, n, &inv),
            context_rule_ids: vec![e, self.rule_id],
        };
        let payload = AuthPayload {
            signers: map![e, (Signer::Delegated(self.agent.clone()), Bytes::new(e))],
            context_rule_ids: vec![e, self.rule_id],
        };
        e.set_auths(&[
            entry(&self.account, n, to_scval(e, payload), inv),
            entry(
                &self.agent,
                n + 1,
                ScVal::Void,
                contract_fn(&self.account, "__check_auth", std::vec![to_scval(e, preimage)]),
            ),
        ]);
        TokenClient::new(e, &self.token).try_transfer(&self.account, to, &amount).is_ok()
    }

    fn balance(&self, who: &Address) -> i128 {
        TokenClient::new(&self.e, &self.token).balance(who)
    }
}

#[test]
fn agent_pays_only_what_arrived() {
    let s = Shop::new();
    // Ordered 100, billed 100, only 70 worth arrived.
    let id = s.delivery(100, 100, 70);
    assert!(!s.agent_pays(&s.supplier, 71), "paid more than arrived");
    assert!(s.agent_pays(&s.supplier, 70), "valid payment refused");
    assert_eq!(s.balance(&s.supplier), 70);
    assert_eq!(s.balance(&s.account), 930);
    s.e.mock_all_auths();
    assert_eq!(s.ic.get_invoice(&s.account, &id).status, InvoiceStatus::Settled);
    assert!(!s.agent_pays(&s.supplier, 1), "paid twice");
}

#[test]
fn tricked_agent_cannot_pay_a_stranger() {
    let s = Shop::new();
    s.delivery(100, 100, 100);
    let attacker = Address::generate(&s.e);
    assert!(!s.agent_pays(&attacker, 10), "paid an unapproved address");
    assert_eq!(s.balance(&attacker), 0);
    assert_eq!(s.balance(&s.account), 1_000);
}

#[test]
fn agent_cannot_pay_before_stock_is_confirmed() {
    let s = Shop::new();
    s.e.mock_all_auths();
    let m = String::from_str(&s.e, "rice");
    let po = s.ic.raise_order(&s.account, &s.supplier, &100, &m);
    s.ic.record_invoice(&s.account, &s.supplier, &po, &100, &(NOW + 7 * DAY), &m);
    assert!(!s.agent_pays(&s.supplier, 1), "paid a pending invoice");
    assert_eq!(s.balance(&s.supplier), 0);
}
