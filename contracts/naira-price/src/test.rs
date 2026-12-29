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

/// Lets the agent pay bills long before they are due.
const ANY_DAY: u64 = u64::MAX;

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
            receipt_confirmer: Some(Address::generate(&e)), pay_early_secs: ANY_DAY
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

// ---------- property check: random runs against a simple model ----------
// Reflector's price moves and sometimes stalls; time passes; the owner orders
// in naira, suppliers bill in naira, and the stock app counts goods in, often
// short. After every step the contracts must agree with arithmetic done here:
// each bill is worth exactly its naira at the price it was billed with, a bill
// never takes an order past its USDC cap, a stale price prices nothing, and a
// stock count uses the bill's own price however far the live price has moved.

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

/// kobo at `price` (14 decimals) in USDC stroops, rounded down, as plain arithmetic.
fn usdc_of(kobo: i128, price: i128) -> i128 {
    kobo * price * 10_000_000 / (100 * 100_000_000_000_000)
}

struct ModelOrder {
    id: u32,
    supplier: usize,
    cap: i128,
    invoiced: i128,
}

struct ModelBill {
    id: u32,
    supplier: usize,
    usdc: i128,
    price: i128,
    counted: bool,
}

/// Counts of what a run did, so the long run can show it covered the cases.
#[derive(Default)]
struct Seen {
    billed: u32,
    stale_refused: u32,
    over_cap_refused: u32,
    counted: u32,
    counted_short: u32,
}

fn run_naira_property(seed: u64, steps: usize, seen: &mut Seen) {
    let t = setup();
    let suppliers: std::vec::Vec<Address> = (0..5).map(|_| Address::generate(&t.e)).collect();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut price, mut priced_at) = (PRICE, NOW - 60);
    let mut orders: std::vec::Vec<ModelOrder> = std::vec::Vec::new();
    let mut bills: std::vec::Vec<ModelBill> = std::vec::Vec::new();
    let mut open = [0u32; 5];
    let mut receipts = 0u32;
    let fresh = |now: u64, at: u64| at + 900 >= now;

    for step in 0..steps {
        let at = |what: &str| std::format!("seed {seed} step {step}: {what}");
        let now = t.e.ledger().timestamp();
        match rng.below(10) {
            // Reflector publishes a new price, up or down by up to 5%, sometimes late
            0 | 1 => {
                let move_bps = rng.below(1_001) as i128 - 500;
                price = (price * (10_000 + move_bps) / 10_000).max(1);
                let late = if rng.below(5) == 0 { 3_600 } else { 300 };
                priced_at = now - rng.below(late);
                t.oracle.set(&price, &priced_at);
            }
            // the owner orders in naira
            2 | 3 => {
                let s = rng.below(5) as usize;
                let kobo = 100 * (1 + rng.below(200_000) as i128);
                let r = t.np.try_order(&t.shop, &suppliers[s], &kobo, &String::from_str(&t.e, "restock"));
                let cap = usdc_of(kobo, price);
                assert_eq!(r.is_ok(), fresh(now, priced_at) && cap > 0, "{}", at("order"));
                if let Ok(Ok(id)) = r {
                    assert_eq!(t.ic.get_order(&t.shop, &id).amount, cap, "{}", at("order cap"));
                    orders.push(ModelOrder { id, supplier: s, cap, invoiced: 0 });
                } else {
                    seen.stale_refused += 1;
                }
            }
            // a supplier bills in naira against an order, sometimes for more than it
            4 | 5 | 6 => {
                if orders.is_empty() {
                    continue;
                }
                let k = rng.below(orders.len() as u64) as usize;
                let (oid, osup, ocap, oinv) = (orders[k].id, orders[k].supplier, orders[k].cap, orders[k].invoiced);
                let kobo = 100 * (1 + rng.below(120_000) as i128);
                let usdc = usdc_of(kobo, price);
                let r = t.np.try_bill(&t.shop, &suppliers[osup], &oid, &kobo, &(now + 30 * DAY), &String::from_str(&t.e, "bill"));
                let stale = !fresh(now, priced_at);
                let over = oinv + usdc > ocap;
                assert_eq!(r.is_ok(), !stale && usdc > 0 && !over, "{}", at("bill"));
                match r {
                    Ok(Ok(id)) => {
                        seen.billed += 1;
                        let inv = t.ic.get_invoice(&t.shop, &id);
                        assert_eq!(inv.amount, usdc, "{}", at("bill in USDC"));
                        let q = t.np.get_bill(&t.shop, &id).unwrap();
                        assert_eq!((q.kobo, q.price, q.priced_at), (kobo, price, priced_at), "{}", at("bill keeps its price"));
                        orders[k].invoiced += usdc;
                        bills.push(ModelBill { id, supplier: osup, usdc, price, counted: false });
                    }
                    _ if stale => {
                        assert_eq!(r, Err(Ok(soroban_sdk::Error::from_contract_error(NairaError::StalePrice as u32))), "{}", at("stale bill error"));
                        seen.stale_refused += 1;
                    }
                    _ => seen.over_cap_refused += 1,
                }
            }
            // the stock app counts a delivery in, in naira, at whatever the live price is now
            7 | 8 => {
                let todo: std::vec::Vec<usize> = (0..bills.len()).filter(|&i| !bills[i].counted).collect();
                if todo.is_empty() {
                    continue;
                }
                let i = todo[rng.below(todo.len() as u64) as usize];
                let (bid, bsup, busdc, bprice) = (bills[i].id, bills[i].supplier, bills[i].usdc, bills[i].price);
                let billed_kobo = t.np.get_bill(&t.shop, &bid).unwrap().kobo;
                // usually short or exact, sometimes more than was billed
                let kobo = match rng.below(4) {
                    0 => billed_kobo,
                    1 => billed_kobo + 100 * rng.below(500) as i128,
                    _ => 100 * (1 + rng.below((billed_kobo / 100) as u64) as i128),
                };
                let usdc = usdc_of(kobo, bprice);
                receipts += 1;
                let mut h = [0u8; 32];
                h[..4].copy_from_slice(&receipts.to_be_bytes());
                let r = t.np.try_count_in(&t.shop, &bid, &BytesN::from_array(&t.e, &h), &kobo);
                let should = usdc > 0 && open[bsup] < 20;
                assert_eq!(r.is_ok(), should, "{}", at("count in"));
                if should {
                    assert_eq!(r.unwrap().unwrap(), usdc, "{}", at("count uses the bill's price"));
                    let inv = t.ic.get_invoice(&t.shop, &bid);
                    assert_eq!(inv.payable, usdc.min(busdc), "{}", at("payable is what arrived, at most the bill"));
                    if usdc < busdc {
                        seen.counted_short += 1;
                    }
                    seen.counted += 1;
                    open[bsup] += 1;
                    bills[i].counted = true;
                    // A second count of the same bill is refused.
                    assert!(t.np.try_count_in(&t.shop, &bid, &BytesN::from_array(&t.e, &[0xEE; 32]), &kobo).is_err(), "{}", at("second count"));
                }
            }
            // time passes
            _ => {
                t.e.ledger().set_timestamp(now + rng.below(1_200));
            }
        }
        // Standing checks: no order past its cap, every bill still at its own price.
        for o in &orders {
            let po = t.ic.get_order(&t.shop, &o.id);
            assert_eq!(po.invoiced, o.invoiced, "seed {seed} step {step}: order {} invoiced", o.id);
            assert!(po.invoiced <= po.amount, "seed {seed} step {step}: order {} past its cap", o.id);
        }
        for b in &bills {
            assert_eq!(t.np.get_bill(&t.shop, &b.id).unwrap().price, b.price, "seed {seed} step {step}: bill {} price moved", b.id);
            assert_eq!(t.ic.get_invoice(&t.shop, &b.id).amount, b.usdc, "seed {seed} step {step}: bill {} amount moved", b.id);
        }
    }
}

#[test]
fn property_random_runs_keep_naira_bills_at_their_own_price() {
    // FUZZ_SEEDS / FUZZ_STEPS make this the long run in CI (see fuzz.yml).
    let env = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (seeds, steps) = (env("FUZZ_SEEDS", 40), env("FUZZ_STEPS", 60) as usize);
    let first = env("FUZZ_FIRST_SEED", 1);
    let mut seen = Seen::default();
    for seed in first..first + seeds {
        run_naira_property(seed, steps, &mut seen);
    }
    std::eprintln!(
        "naira: {seeds} runs x {steps} steps: {} bills, {} refused for a stale price, {} refused past the order cap; {} counted in, {} short",
        seen.billed, seen.stale_refused, seen.over_cap_refused, seen.counted, seen.counted_short
    );
    assert!(seen.billed > 0 && seen.stale_refused > 0 && seen.over_cap_refused > 0 && seen.counted_short > 0);
}
