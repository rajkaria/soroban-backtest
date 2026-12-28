/** The report file written by `backtest`. Token amounts are decimal strings. */

export type UnknownInfo = { reason: string; info?: string | number };

export type Verdict =
  | { kind: "matched" }
  | { kind: "changed"; detail: "balances" | "storage" | "return_value" | "events_only" }
  | { kind: "newly_failing" }
  | { kind: "newly_passing" }
  | { kind: "unknown"; detail: UnknownInfo };

export type VerdictKind = Verdict["kind"];

export interface AccountDelta {
  address: string;
  asset: string;
  original: string;
  new: string;
}

export interface Summary {
  succeeded: boolean;
  return_value: string | null;
  failure: { kind: string; message: string } | null;
  events: number;
  writes: number;
  instructions: number;
  memory: number;
}

export interface TxVerdict {
  tx: { ledger: number; apply_index: number; hash: string };
  close_time: number;
  function: string;
  source: string;
  verdict: Verdict;
  magnitude: "rounding" | "material" | null;
  accounts: AccountDelta[];
  accounts_from_events: boolean;
  over_declared_budget: boolean;
  uses_randomness: boolean;
  assumptions: string[];
  original: Summary;
  new: Summary | null;
}

export interface AssetLabel {
  symbol: string | null;
  decimals: number | null;
}

export interface Report {
  schema: number;
  tool_version: string;
  network: string;
  target: string;
  old_code: string | null;
  new_code: string | null;
  coverage: {
    from_ledger: number;
    to_ledger: number;
    complete: boolean;
    chosen: boolean;
    found_by_events: number;
    found_in_same_ledgers: number;
    left_out: number;
  };
  counts: {
    total: number;
    matched: number;
    changed: number;
    rounding: number;
    material: number;
    newly_failing: number;
    newly_passing: number;
    unknown: number;
  };
  totals: (AssetLabel & { asset: string; original_outflow: string; new_outflow: string })[];
  assets: Record<string, AssetLabel>;
  transactions: TxVerdict[];
}
