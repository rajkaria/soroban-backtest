//! A small vault that upgrades itself only when a Backtest report exists for
//! exactly the code it is about to run.
#![no_std]

use soroban_sdk::{
    contract, contractclient, contracterror, contractimpl, contracttype, Address, BytesN,
    ContractExecutable, Env, String,
};

/// Withdrawal fee in basis points.
const FEE_BPS: i128 = 30;
const BPS: i128 = 10_000;

#[contracterror]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    /// The registry holds no report for this contract and this code.
    NoReport = 1,
    InvalidAmount = 2,
    InsufficientBalance = 3,
}

/// The registry's `Report`, as this contract reads it.
#[contracttype]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub id: BytesN<32>,
    pub old_wasm: BytesN<32>,
    pub matched: u32,
    pub changed: u32,
    pub newly_failing: u32,
    pub unknown: u32,
    pub uri: String,
}

#[contractclient(name = "RegistryClient")]
pub trait RegistryInterface {
    fn get(env: Env, target: Address, new_wasm: BytesN<32>) -> Option<Report>;
}

#[contracttype]
enum Key {
    Admin,
    Registry,
    Balance(Address),
}

#[contract]
pub struct GatedExample;

/// Fee on a withdrawal. Version 1 rounds down, so small withdrawals are free.
fn fee(amount: i128) -> i128 {
    let scaled = amount * FEE_BPS;
    if cfg!(feature = "v2") {
        (scaled + BPS - 1) / BPS
    } else {
        scaled / BPS
    }
}

#[contractimpl]
impl GatedExample {
    pub fn __constructor(env: Env, admin: Address, registry: Address) {
        env.storage().instance().set(&Key::Admin, &admin);
        env.storage().instance().set(&Key::Registry, &registry);
    }

    pub fn version() -> u32 {
        if cfg!(feature = "v2") {
            2
        } else {
            1
        }
    }

    /// Adds to the caller's balance. An accounting example: no token moves.
    pub fn deposit(env: Env, from: Address, amount: i128) -> Result<i128, Error> {
        from.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let balance = Self::balance(env.clone(), from.clone())
            .checked_add(amount)
            .ok_or(Error::InvalidAmount)?;
        env.storage()
            .persistent()
            .set(&Key::Balance(from), &balance);
        Ok(balance)
    }

    /// Takes `amount` from the caller's balance and returns what is left after the fee.
    pub fn withdraw(env: Env, from: Address, amount: i128) -> Result<i128, Error> {
        from.require_auth();
        if amount <= 0 || amount > i128::MAX / BPS {
            return Err(Error::InvalidAmount);
        }
        let balance = Self::balance(env.clone(), from.clone());
        if amount > balance {
            return Err(Error::InsufficientBalance);
        }
        let key = Key::Balance(from);
        env.storage().persistent().set(&key, &(balance - amount));
        Ok(amount - fee(amount))
    }

    pub fn balance(env: Env, of: Address) -> i128 {
        let key = Key::Balance(of);
        env.storage().persistent().get(&key).unwrap_or(0)
    }

    /// Moves to `new_wasm`. Needs the admin's signature and a published report
    /// for this contract and that code.
    pub fn upgrade(env: Env, new_wasm: BytesN<32>) -> Result<(), Error> {
        let instance = env.storage().instance();
        let admin: Address = instance.get(&Key::Admin).expect("set by the constructor");
        admin.require_auth();
        let registry: Address = instance
            .get(&Key::Registry)
            .expect("set by the constructor");
        let this = env.current_contract_address();
        if RegistryClient::new(&env, &registry)
            .get(&this, &new_wasm)
            .is_none()
        {
            return Err(Error::NoReport);
        }
        env.deployer()
            .update_current_contract(ContractExecutable::Wasm(new_wasm));
        Ok(())
    }
}

#[cfg(test)]
mod test;
