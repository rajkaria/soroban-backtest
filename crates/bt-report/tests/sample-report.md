# Backtest report

Contract `CAS3FL6TLZKDGGSISDBWGGPXT3NRR4DYTZD7YOD3HMYO6LTJUVGRVEAM`

- Original code: `cba06b5736faf67e54b07b561eae94395e774c517a7d910a54369e1263ccfbd4`
- New code: `11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437`
- Coverage: Ledgers 1000 to 1017. 16 found by events, 2 more in the same ledgers. Failed or silent calls elsewhere are not included; use `--scan`. 4 older transactions were left out by the limit.
- Report ID: `becb9c2e24cf075fb66dce787ce57e91b994059813043a10c09add966165e95d`

| Outcome | Transactions |
|---|---|
| Same result | 2 |
| Changed | 5 |
| Newly failing | 2 |
| Newly passing | 1 |
| Not judged | 8 |
| Total | 18 |

Balance changes: 1 rounding (at most 0.01%), 1 material.

## Paid out by the contract, net

| Asset | Original code | New code |
|---|---|---|
| CAAA…D2KM | 20,000,000,000 | 15,000,000,000 |
| USDC | 900,017.3456789 | 17.3456788 |

## Newly failing (2)

| Ledger | Transaction | Call | Caller | Error on the new code |
|---|---|---|---|---|
| 1006 | `d0692d03bd9c5da5ec4afb3dd181539d89bddf0c4032659e924af1820d5ab3cc` | `swap` | GAAA…AWHF | contract error 39 |
| 1007 | `cd56a17b9afb09511e15a7a36ba8f3b1a49fafb27e6da6f0b4321d2f3c191117` | `transfer` | GAAA…AWHF | needs a new signature: authorization missing or invalid |

## Changed (5)

| Ledger | Transaction | Call | Caller | Difference |
|---|---|---|---|---|
| 1001 | `642fe51e78f53e031ad6929a942a6fe9fcd4c26d8252660f0bc1aa1f3b206788` | `swap` | GAAA…AWHF | balances, rounding<br>CAS3…VEAM: -12.3456789 -> -12.3456788 USDC<br>GAAA…AWHF: 12.3456789 -> 12.3456788 USDC |
| 1002 | `76c7b7040df1797a11fafb682d006c930f1b5ebd7e13af04a631b3ff32071426` | `withdraw` | GAAA…AWHF | balances, material<br>CAS3…VEAM: -20,000,000,000 -> -15,000,000,000 CAAA…D2KM<br>GAAA…AWHF: 20,000,000,000 -> 15,000,000,000 CAAA…D2KM |
| 1003 | `6802b34d37d5120a7faae69e7f45a6ed2fa776d26b3deb684bfe9a50abc5d9f5` | `set_fee` | GAAA…AWHF | stored data |
| 1004 | `4726bdf3a179fb98e285adc6b943749945ebdf45829d175747241cbdcd88e7aa` | `get_price` | GAAA…AWHF | return value |
| 1005 | `21adfd5d80a9a39e72a53ebc50c67575a2e3dc2e21e55ab87a3ad542fb3daddd` | `join` | GAAA…AWHF | events only |

## Newly passing (1)

| Ledger | Transaction | Call | Caller | Original error |
|---|---|---|---|---|
| 1008 | `89b35500765dc0e381863e795b5527e8ee4499a6f85173171596704876937e66` | `exit` | GAAA…AWHF | the code trapped |

## Not judged (8)

| Ledger | Transaction | Call | Caller | Why |
|---|---|---|---|---|
| 1009 | `1f7696631ceaf78136c3dba4891688a2ff3f3945d8a41e4174572b97c186ed2d` | `swap` | GAAA…AWHF | the original code did not reproduce the chain: event 1 differs |
| 1010 | `68f920c5e04c5a28d8653c245b0aa1b7b47aa32892b0e9ac8ae7a999a2dfa35d` | `swap` | GAAA…AWHF | state could not be rebuilt: entry changed too often |
| 1011 | `d80ab621535165e3ef626aba57a1e848ef9f32742a8b36d2c0dc1554f42231d7` | `swap` | GAAA…AWHF | Protocol 28 is not supported (only 27 and 30) |
| 1012 | `0e6fc86bff4c227c0682c7fdc782b0404679758f68d2c5affad048f75d528276` | `upgrade` | GAAA…AWHF | the transaction upgraded the contract itself |
| 1013 | `383acbefd5b05003c85527bd60c230c9260fd12d541bbd0edeb41d45828642a8` | `swap` | GAAA…AWHF | failed before the contract ran: INSUFFICIENT_REFUNDABLE_FEE |
| 1014 | `3359e9da452b3dcf1ac671dadc60c8d123b869bbd2466be9fb2b24bf82326298` | `swap` | GAAA…AWHF | failed on a declared resource limit the replay did not reproduce |
| 1015 | `436adaf52422bd457639650a86e12aea044a8ebcbd796325063c71d987bd2224` | `` | GAAA…AWHF | not a contract call |
| 1016 | `90ecf038b59b5dd62f71cea9cb648b8a5919e91d08c511b71e88cbbcbf9cef54` | `` | GAAA…AWHF | data could not be read: ledger 1016 is not in the archive |

Each transaction is replayed alone, from its own recorded state. Effects do not carry over to later transactions, migrations are not run, and a clean report is not proof of safety.
