//! A public record of Backtest reports.
//!
//! An entry proves that the named reporter published a report with this ID for
//! this contract and this code. It does not prove that the report is right:
//! anyone can run Backtest again and compare the ID.
#![no_std]

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, Address, BytesN, Env,
    String,
};

/// About 30 and 120 days of ledgers.
const EXTEND_BELOW: u32 = 518_400;
const EXTEND_TO: u32 = 2_073_600;

#[contracterror]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    AlreadyPublished = 1,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// sha256 of the report file.
    pub id: BytesN<32>,
    pub old_wasm: BytesN<32>,
    pub matched: u32,
    pub changed: u32,
    pub newly_failing: u32,
    pub unknown: u32,
    /// Where the report file can be read.
    pub uri: String,
}

#[contracttype]
enum Key {
    Reporter,
    Report(Address, BytesN<32>),
}

#[contractevent(topics = ["published"])]
pub struct Published {
    #[topic]
    pub target: Address,
    #[topic]
    pub new_wasm: BytesN<32>,
    pub id: BytesN<32>,
}

#[contract]
pub struct Registry;

#[contractimpl]
impl Registry {
    pub fn __constructor(env: Env, reporter: Address) {
        env.storage().instance().set(&Key::Reporter, &reporter);
    }

    /// Stores the report for `target` moving to `new_wasm`. Final: it cannot be replaced.
    pub fn publish(
        env: Env,
        target: Address,
        new_wasm: BytesN<32>,
        report: Report,
    ) -> Result<(), Error> {
        Self::reporter(env.clone()).require_auth();
        let key = Key::Report(target.clone(), new_wasm.clone());
        let storage = env.storage().persistent();
        if storage.has(&key) {
            return Err(Error::AlreadyPublished);
        }
        storage.set(&key, &report);
        storage.extend_ttl(&key, EXTEND_BELOW, EXTEND_TO);
        env.storage().instance().extend_ttl(EXTEND_BELOW, EXTEND_TO);
        Published {
            target,
            new_wasm,
            id: report.id,
        }
        .publish(&env);
        Ok(())
    }

    pub fn get(env: Env, target: Address, new_wasm: BytesN<32>) -> Option<Report> {
        let key = Key::Report(target, new_wasm);
        env.storage().persistent().get(&key)
    }

    pub fn reporter(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&Key::Reporter)
            .expect("set by the constructor")
    }
}

#[cfg(test)]
mod test;
