//! The two networks Backtest can read.

use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Mainnet,
    Testnet,
}

impl Network {
    pub fn passphrase(self) -> &'static str {
        match self {
            Network::Mainnet => "Public Global Stellar Network ; September 2015",
            Network::Testnet => "Test SDF Network ; September 2015",
        }
    }

    /// Keyless public RPC servers, in order of preference.
    pub fn rpc_urls(self) -> &'static [&'static str] {
        match self {
            Network::Mainnet => &[
                "https://mainnet.sorobanrpc.com",
                "https://rpc.lightsail.network",
                "https://soroban-rpc.mainnet.stellar.gateway.fm",
                "https://rpc.ankr.com/stellar_soroban",
            ],
            Network::Testnet => &["https://soroban-testnet.stellar.org"],
        }
    }
}

impl FromStr for Network {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "mainnet" | "pubnet" => Ok(Network::Mainnet),
            "testnet" => Ok(Network::Testnet),
            other => Err(format!(
                "unknown network `{other}`; use mainnet or testnet"
            )),
        }
    }
}
