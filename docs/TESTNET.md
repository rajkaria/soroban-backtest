# The upgrade gate on testnet

Written by `scripts/testnet.sh` on 2026-12-28. Run it again for your own copy.

`gated-example` upgrades itself only when `registry` holds a report for this
contract and exactly the code it is about to run.

| What | Value |
|---|---|
| Registry | [`CB7O67XS624XZDDLA63SYQYPVZMH4SJANFBGNSCLTWJ52YCG5HBKU3GH`](https://stellar.expert/explorer/testnet/contract/CB7O67XS624XZDDLA63SYQYPVZMH4SJANFBGNSCLTWJ52YCG5HBKU3GH) |
| Gated example | [`CC4HM3JDB3CODOS2G3AO6DPKQKGMA5WWJPN6IPHVE7F62AC7FJBB6FPX`](https://stellar.expert/explorer/testnet/contract/CC4HM3JDB3CODOS2G3AO6DPKQKGMA5WWJPN6IPHVE7F62AC7FJBB6FPX) |
| Reporter | `GCLLYJF3XDGUNPRTPZEAE5R3QSZIFZOIDWEUCJR63FMLPV2KLW5GXZZM` |
| Version 1 code | `9770ff0cd0ceefa890a88dfaebd009a7778592427bb57e75a63c714f45c9abcc` |
| Version 2 code | `fa39e3162e167a78975b2b0674e5ef2f12ca691717f8e4f2f18f0dc43874cfd4` |
| Report | [`testnet-report.json`](testnet-report.json) |
| Report ID (sha256 of the file) | `e3dd9da46b7448415e75fc1bd3e2256a21e197efa4b1c21ddecb25cc8ba4ef8f` |
| Transaction that published it | [`889472121cea4d9e452db2a5d62f5138e5516045e1fa9ecf537633daad51c78e`](https://stellar.expert/explorer/testnet/tx/889472121cea4d9e452db2a5d62f5138e5516045e1fa9ecf537633daad51c78e) |
| Transaction that upgraded | [`886fe2a4367fd2b6246bf7fc0b908dd596dcd2b9c8cfa611889cc7fae0d34537`](https://stellar.expert/explorer/testnet/tx/886fe2a4367fd2b6246bf7fc0b908dd596dcd2b9c8cfa611889cc7fae0d34537) |

What happened, in order:

1. Version 1 was deployed and called ten times: five deposits, five withdrawals.
2. `upgrade` to version 2 was refused with `Error(Contract, #1)`, which is `NoReport`.
3. `backtest run` replayed 11 transactions on version 2: 6 the same, 4 changed,
   0 newly failing, 1 not judged. Version 2 rounds the withdrawal fee up.
   A transaction not judged here is the deployment itself, which is not a call.
4. The reporter published the report ID, and the same `upgrade` call went through.

## What the registry proves

It proves that the named reporter published a report with this ID for this
contract and this code. It does not prove that the report is right, and it does
not require a clean one: the gate makes the evidence public, people judge it.
Anyone can check it:

```bash
shasum -a 256 docs/testnet-report.json
```

Testnet is reset from time to time. After a reset these addresses are gone.
