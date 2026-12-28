use registry::{Registry, RegistryClient, Report};
use soroban_sdk::testutils::Address as _;
use soroban_sdk::{Address, Bytes, BytesN, Env, String};

use crate::{fee, Error, GatedExample, GatedExampleClient};

/// The smallest valid contract code: an empty module with the metadata the host needs.
const EMPTY_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
    0x00, 0x1e, 0x11, b'c', b'o', b'n', b't', b'r', b'a', b'c', b't', b'e', b'n', b'v', b'm', b'e',
    b't', b'a', b'v', b'0', // custom section `contractenvmetav0`
    0, 0, 0, 0, 0, 0, 0, 25, 0, 0, 0, 0, // interface version: protocol 25
];

struct Setup<'a> {
    env: Env,
    vault: GatedExampleClient<'a>,
    registry: RegistryClient<'a>,
    new_wasm: BytesN<32>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let registry = env.register(Registry, (Address::generate(&env),));
    let vault = env.register(GatedExample, (Address::generate(&env), &registry));
    let wasm = Bytes::from_slice(&env, EMPTY_WASM);
    Setup {
        new_wasm: env.deployer().upload_contract_wasm(wasm),
        vault: GatedExampleClient::new(&env, &vault),
        registry: RegistryClient::new(&env, &registry),
        env,
    }
}

fn report(env: &Env) -> Report {
    Report {
        id: BytesN::from_array(env, &[9; 32]),
        old_wasm: BytesN::from_array(env, &[1; 32]),
        matched: 10,
        changed: 0,
        newly_failing: 0,
        unknown: 0,
        uri: String::from_str(env, "report.json"),
    }
}

#[test]
fn upgrade_without_a_report_is_refused() {
    let s = setup();
    assert_eq!(s.vault.try_upgrade(&s.new_wasm), Err(Ok(Error::NoReport)));
}

#[test]
fn a_report_for_other_code_does_not_count() {
    let s = setup();
    let other = BytesN::from_array(&s.env, &[5; 32]);
    s.registry
        .publish(&s.vault.address, &other, &report(&s.env));
    assert_eq!(s.vault.try_upgrade(&s.new_wasm), Err(Ok(Error::NoReport)));
}

#[test]
fn a_report_for_another_contract_does_not_count() {
    let s = setup();
    let other = Address::generate(&s.env);
    s.registry.publish(&other, &s.new_wasm, &report(&s.env));
    assert_eq!(s.vault.try_upgrade(&s.new_wasm), Err(Ok(Error::NoReport)));
}

#[test]
fn the_right_report_allows_the_upgrade() {
    let s = setup();
    s.registry
        .publish(&s.vault.address, &s.new_wasm, &report(&s.env));
    assert_eq!(s.vault.try_upgrade(&s.new_wasm), Ok(Ok(())));
}

#[test]
fn upgrade_needs_the_admin() {
    let s = setup();
    s.registry
        .publish(&s.vault.address, &s.new_wasm, &report(&s.env));
    s.env.set_auths(&[]);
    assert!(s.vault.try_upgrade(&s.new_wasm).is_err());
}

#[test]
fn deposits_and_withdrawals_keep_a_balance() {
    let s = setup();
    let user = Address::generate(&s.env);
    assert_eq!(s.vault.deposit(&user, &1000), 1000);
    assert_eq!(s.vault.withdraw(&user, &400), 400 - fee(400));
    assert_eq!(s.vault.balance(&user), 600);
    assert_eq!(
        s.vault.try_withdraw(&user, &601),
        Err(Ok(Error::InsufficientBalance))
    );
    assert_eq!(
        s.vault.try_deposit(&user, &0),
        Err(Ok(Error::InvalidAmount))
    );
}

#[test]
fn versions_round_the_fee_differently() {
    let expected = if cfg!(feature = "v2") { 2 } else { 1 };
    assert_eq!(fee(400), expected);
    assert_eq!(fee(10_000), 30);
}
