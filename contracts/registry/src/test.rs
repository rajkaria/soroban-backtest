use soroban_sdk::testutils::{Address as _, MockAuth, MockAuthInvoke};
use soroban_sdk::{Address, BytesN, Env, IntoVal, String};

use crate::{Error, Registry, RegistryClient, Report};

fn report(env: &Env, id: u8) -> Report {
    Report {
        id: BytesN::from_array(env, &[id; 32]),
        old_wasm: BytesN::from_array(env, &[1; 32]),
        matched: 10,
        changed: 2,
        newly_failing: 1,
        unknown: 0,
        uri: String::from_str(env, "https://example.com/report.json"),
    }
}

fn setup(env: &Env) -> (RegistryClient<'_>, Address) {
    let reporter = Address::generate(env);
    let id = env.register(Registry, (&reporter,));
    (RegistryClient::new(env, &id), reporter)
}

/// Signs `publish` as `signer` and calls it.
fn publish_as(
    env: &Env,
    client: &RegistryClient<'_>,
    signer: &Address,
    target: &Address,
    wasm: &BytesN<32>,
    report: &Report,
) -> bool {
    let invoke = MockAuthInvoke {
        contract: &client.address,
        fn_name: "publish",
        args: (target, wasm, report).into_val(env),
        sub_invokes: &[],
    };
    let auth = MockAuth {
        address: signer,
        invoke: &invoke,
    };
    client
        .mock_auths(&[auth])
        .try_publish(target, wasm, report)
        .is_ok()
}

#[test]
fn reporter_publishes_and_anyone_reads() {
    let env = Env::default();
    let (client, reporter) = setup(&env);
    let target = Address::generate(&env);
    let wasm = BytesN::from_array(&env, &[2; 32]);
    assert_eq!(client.get(&target, &wasm), None);
    let report = report(&env, 3);
    assert!(publish_as(
        &env, &client, &reporter, &target, &wasm, &report
    ));
    assert_eq!(client.get(&target, &wasm), Some(report));
}

#[test]
fn only_the_reporter_can_publish() {
    let env = Env::default();
    let (client, _) = setup(&env);
    let stranger = Address::generate(&env);
    let target = Address::generate(&env);
    let wasm = BytesN::from_array(&env, &[2; 32]);
    let report = report(&env, 3);
    assert!(!publish_as(
        &env, &client, &stranger, &target, &wasm, &report
    ));
    assert_eq!(client.get(&target, &wasm), None);
}

#[test]
fn a_report_cannot_be_overwritten() {
    let env = Env::default();
    let (client, _) = setup(&env);
    env.mock_all_auths();
    let target = Address::generate(&env);
    let wasm = BytesN::from_array(&env, &[2; 32]);
    client.publish(&target, &wasm, &report(&env, 3));
    let second = client.try_publish(&target, &wasm, &report(&env, 4));
    assert_eq!(second, Err(Ok(Error::AlreadyPublished)));
    assert_eq!(client.get(&target, &wasm), Some(report(&env, 3)));
}
