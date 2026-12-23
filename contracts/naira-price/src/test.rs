extern crate std;

use soroban_sdk::{
    contract, contractimpl, contracttype,
    testutils::{Address as _, Ledger as _},
    Address, BytesN, Env, String, Vec,
};
use stellar_accounts::smart_account::{ContextRule, ContextRuleType};

use crate::{Asset, NairaError, NairaPrice, NairaPriceClient, PriceData};
use invoice_credit::{InstallParams, InvoiceCredit as Ic, InvoiceCreditClient as IcClient, InvoiceStatus};

const NOW: u64 = 1_765_800_000;
const DAY: u64 = 86_400;
// Reflector's mainnet NGN price on 23 Dec 2026: 0.00071517981801 USD per naira.
const PRICE: i128 = 71_517_981_801;

#[contracttype]
#[derive(Clone)]
enum OKey {
    Price,
}

/// A stand-in for Reflector's fiat oracle: SEP-40, 14 decimals, one NGN price.
#[contract]
pub struct MockOracle;

#[contractimpl]
impl MockOracle {
    pub fn set(e: &Env, price: i128, timestamp: u64) {
        e.storage().instance().set(&OKey::Price, &PriceData { price, timestamp });
    }
    pub fn lastprice(e: &Env, asset: Asset) -> Option<PriceData> {
        match asset {
            Asset::Other(s) if s == soroban_sdk::symbol_short!("NGN") => e.storage().instance().get(&OKey::Price),
            _ => None,
        }
    }
    pub fn decimals(_e: &Env) -> u32 {
        14
    }
}

struct T<'a> {
    e: Env,
    ic: IcClient<'a>,
    np: NairaPriceClient<'a>,
    oracle: MockOracleClient<'a>,
    shop: Address,
    supplier: Address,
}

fn setup<'a>() -> T<'a> {
    let e = Env::default();
    e.mock_all_auths();
    e.ledger().set_timestamp(NOW);
    let oracle = MockOracleClient::new(&e, &e.register(MockOracle, ()));
    oracle.set(&PRICE, &(NOW - 60));
    let ic_id = e.register(Ic, ());
    let ic = IcClient::new(&e, &ic_id);
    let np = NairaPriceClient::new(&e, &e.register(NairaPrice, (oracle.address.clone(), ic_id, 900u64)));
    let shop = Address::generate(&e);
    let token = Address::generate(&e);
    ic.install(
        &InstallParams {
            receipt_confirmer: Some(Address::generate(&e)),
        },
        &ContextRule {
            id: 7,
            context_type: ContextRuleType::CallContract(token),
            name: String::from_str(&e, "agent pays suppliers"),
            signers: Vec::new(&e),
            signer_ids: Vec::new(&e),
            policies: Vec::new(&e),
            policy_ids: Vec::new(&e),
            valid_until: None,
        },
        &shop,
    );
    T {
        supplier: Address::generate(&e),
        e,
        ic,
        np,
        oracle,
        shop,
    }
}

fn naira(n: i128) -> i128 {
    n * 100
}

#[test]
fn quote_turns_naira_into_usdc_at_the_live_price() {
    let t = setup();
    // ₦1,400 at 0.000715... USD each is 1.0012517 USDC.
    let q = t.np.quote(&naira(1_400));
    assert_eq!(q.usdc, 10_012_517);
    assert_eq!((q.price, q.decimals, q.priced_at), (PRICE, 14, NOW - 60));
}

#[test]
fn naira_order_bill_and_count_reach_the_invoice_policy_in_usdc() {
    let t = setup();
    let order = t.np.order(&t.shop, &t.supplier, &naira(21_450), &String::from_str(&t.e, "3 carton YUGO"));
    assert_eq!(t.ic.get_order(&t.shop, &order).amount, 153_406_070);
    let id = t.np.bill(&t.shop, &t.supplier, &order, &naira(21_450), &(NOW + 30 * DAY), &String::from_str(&t.e, "3 carton YUGO"));
    let inv = t.ic.get_invoice(&t.shop, &id);
    assert_eq!(inv.amount, 153_406_070);
    assert_eq!(t.np.get_bill(&t.shop, &id).unwrap().kobo, naira(21_450));
    // Only 2 of 3 cartons arrive: ₦14,300 counted in, at the bill's own price.
    let usdc = t.np.count_in(&t.shop, &id, &BytesN::from_array(&t.e, &[1; 32]), &naira(14_300));
    assert_eq!(usdc, 102_270_713);
    let inv = t.ic.get_invoice(&t.shop, &id);
    assert_eq!((inv.status, inv.received, inv.payable), (InvoiceStatus::Confirmed, 102_270_713, 102_270_713));
}

#[test]
fn a_price_change_after_billing_does_not_change_what_arrived() {
    let t = setup();
    let order = t.np.order(&t.shop, &t.supplier, &naira(10_000), &String::from_str(&t.e, "rice"));
    let id = t.np.bill(&t.shop, &t.supplier, &order, &naira(10_000), &(NOW + 30 * DAY), &String::from_str(&t.e, "rice"));
    let billed = t.ic.get_invoice(&t.shop, &id).amount;
    // The naira doubles in value before the stock is counted in.
    t.oracle.set(&(PRICE * 2), &NOW);
    let usdc = t.np.count_in(&t.shop, &id, &BytesN::from_array(&t.e, &[2; 32]), &naira(10_000));
    assert_eq!(usdc, billed);
    assert_eq!(t.ic.get_invoice(&t.shop, &id).payable, billed);
}

#[test]
fn a_stale_or_missing_price_stops_new_bills() {
    let t = setup();
    let order = t.np.order(&t.shop, &t.supplier, &naira(10_000), &String::from_str(&t.e, "rice"));
    t.oracle.set(&PRICE, &(NOW - 901));
    let r = t.np.try_bill(&t.shop, &t.supplier, &order, &naira(1_000), &(NOW + DAY), &String::from_str(&t.e, "rice"));
    assert_eq!(r.map(|_| ()), Err(Ok(soroban_sdk::Error::from_contract_error(NairaError::StalePrice as u32))));
    t.oracle.set(&0, &NOW);
    assert!(t.np.try_quote(&naira(1_000)).is_err());
}

#[test]
fn counting_in_needs_a_naira_bill() {
    let t = setup();
    let order = t.ic.raise_order(&t.shop, &t.supplier, &1_000_000_000, &String::from_str(&t.e, "usdc order"));
    let id = t.ic.record_invoice(&t.shop, &t.supplier, &order, &10_000_000, &(NOW + DAY), &String::from_str(&t.e, "usdc bill"));
    let r = t.np.try_count_in(&t.shop, &id, &BytesN::from_array(&t.e, &[3; 32]), &naira(1_000));
    assert_eq!(r.map(|_| ()), Err(Ok(soroban_sdk::Error::from_contract_error(NairaError::NotANairaBill as u32))));
}

#[test]
fn bills_need_the_supplier_and_orders_need_the_shop() {
    let t = setup();
    t.e.set_auths(&[]);
    assert!(t.np.try_order(&t.shop, &t.supplier, &naira(1_000), &String::from_str(&t.e, "x")).is_err());
    assert!(t.np.try_bill(&t.shop, &t.supplier, &1, &naira(1_000), &(NOW + DAY), &String::from_str(&t.e, "x")).is_err());
}

#[test]
fn zero_or_dust_amounts_are_refused() {
    let t = setup();
    assert!(t.np.try_quote(&0).is_err());
    // At a tiny price, 1 kobo is worth less than one stroop of USDC.
    t.oracle.set(&1, &NOW);
    assert_eq!(
        t.np.try_quote(&1).map(|_| ()),
        Err(Ok(soroban_sdk::Error::from_contract_error(NairaError::AmountNotPositive as u32)))
    );
}
