//! # Test price feed (testnet only)
//!
//! Reflector's fiat oracle lists the naira (NGN) on Stellar mainnet but not on
//! testnet. This contract answers the same SEP-40 calls `naira-price` makes
//! (`lastprice`, `decimals`) with one NGN price that its admin copies in from
//! Reflector's live mainnet feed, with Reflector's own timestamp. On mainnet,
//! `naira-price` points at Reflector itself and this contract isn't used.
#![no_std]

use soroban_sdk::{contract, contractimpl, contracttype, symbol_short, Address, Env, Symbol};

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

#[contracttype]
#[derive(Clone)]
enum Key {
    Admin,
    Decimals,
    Ngn,
}

#[contract]
pub struct TestPriceFeed;

#[contractimpl]
impl TestPriceFeed {
    pub fn __constructor(e: &Env, admin: Address, decimals: u32) {
        e.storage().instance().set(&Key::Admin, &admin);
        e.storage().instance().set(&Key::Decimals, &decimals);
    }

    /// The admin copies in Reflector's mainnet NGN price and its timestamp.
    pub fn set_ngn(e: &Env, price: i128, timestamp: u64) {
        let admin: Address = e.storage().instance().get(&Key::Admin).unwrap();
        admin.require_auth();
        e.storage().instance().set(&Key::Ngn, &PriceData { price, timestamp });
    }

    pub fn lastprice(e: &Env, asset: Asset) -> Option<PriceData> {
        match asset {
            Asset::Other(s) if s == symbol_short!("NGN") => e.storage().instance().get(&Key::Ngn),
            _ => None,
        }
    }

    pub fn decimals(e: &Env) -> u32 {
        e.storage().instance().get(&Key::Decimals).unwrap()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::testutils::Address as _;

    #[test]
    fn only_the_admin_sets_the_price_and_only_ngn_is_answered() {
        let e = Env::default();
        let admin = Address::generate(&e);
        let id = e.register(TestPriceFeed, (admin.clone(), 14u32));
        let c = TestPriceFeedClient::new(&e, &id);
        assert!(c.try_set_ngn(&1, &1).is_err());
        e.mock_all_auths();
        c.set_ngn(&71_517_981_801, &1_798_061_100);
        assert_eq!(c.lastprice(&Asset::Other(symbol_short!("NGN"))).unwrap().price, 71_517_981_801);
        assert_eq!(c.lastprice(&Asset::Other(symbol_short!("EUR"))), None);
        assert_eq!(c.decimals(), 14);
    }
}
