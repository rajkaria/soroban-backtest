import type { Report, TxVerdict, UnknownInfo, VerdictKind } from "./types";

/** Exact decimal text for a token amount. `places` trims the fraction, never rounds up. */
export function amount(raw: string | bigint, decimals: number | null, places?: number): string {
  const value = BigInt(raw);
  const digits = (value < 0n ? -value : value).toString().padStart((decimals ?? 0) + 1, "0");
  const split = digits.length - (decimals ?? 0);
  const whole = digits.slice(0, split).replace(/\B(?=(\d{3})+$)/g, ",");
  const fraction = digits.slice(split, places === undefined ? undefined : split + places);
  const sign = value < 0n ? "−" : "";
  return value === 0n || fraction === "" ? sign + whole : `${sign}${whole}.${fraction}`;
}

export function short(id: string): string {
  return id.length > 12 ? `${id.slice(0, 4)}…${id.slice(-4)}` : id;
}

export function assetName(report: Report, asset: string): string {
  return report.assets[asset]?.symbol ?? short(asset);
}

export function assetAmount(report: Report, asset: string, raw: string): string {
  return amount(raw, report.assets[asset]?.decimals ?? null);
}

export function utc(seconds: number): string {
  if (seconds === 0) return "";
  return new Date(seconds * 1000).toISOString().slice(0, 19).replace("T", " ") + " UTC";
}

export function day(seconds: number): string {
  return new Date(seconds * 1000).toLocaleDateString("en-GB", {
    day: "numeric",
    month: "long",
    year: "numeric",
    timeZone: "UTC",
  });
}

export function explorer(report: Report, kind: "tx" | "contract" | "account", id: string): string {
  const network = report.network.startsWith("Test") ? "testnet" : "public";
  return `https://stellar.expert/explorer/${network}/${kind}/${id}`;
}

export const VERDICT_NAMES: Record<VerdictKind, string> = {
  matched: "Same result",
  changed: "Changed",
  newly_failing: "Newly failing",
  newly_passing: "Newly passing",
  unknown: "Not judged",
};

export function verdictText(row: TxVerdict): string {
  if (row.verdict.kind !== "changed") return VERDICT_NAMES[row.verdict.kind];
  const names = {
    balances: row.magnitude === "rounding" ? "Balances, by rounding" : "Balances",
    storage: "Stored data",
    return_value: "Return value",
    events_only: "Events only",
  };
  return names[row.verdict.detail];
}

export function unknownText({ reason, info }: UnknownInfo): string {
  switch (reason) {
    case "original_mismatch":
      return `The original code did not reproduce the chain: ${info}. The new code was not judged.`;
    case "state_missing":
      return `State at that ledger could not be rebuilt: ${info}.`;
    case "unsupported_protocol":
      return `Protocol ${info} is not supported. Backtest runs Protocols 27 and 30.`;
    case "self_upgrade":
      return "This transaction upgraded the contract itself.";
    case "before_host":
      return `The network rejected it before the contract ran: ${info}.`;
    case "resource_limit":
      return "It failed on a resource limit it declared, which the replay did not reproduce.";
    case "not_a_call":
      return "This is not a contract call.";
    default:
      return `The data could not be read: ${info ?? reason}.`;
  }
}

export function coverageText(report: Report): string {
  const c = report.coverage;
  const range = `Ledgers ${c.from_ledger} to ${c.to_ledger}.`;
  if (c.chosen) return `${range} A fixed list of transactions, not a search.`;
  const left = c.left_out > 0 ? ` ${c.left_out} older transactions were left out by the limit.` : "";
  if (c.complete) return `${range} Every ledger in the range was read.${left}`;
  return `${range} ${c.found_by_events} found by events, ${c.found_in_same_ledgers} more in the same ledgers. Failed or silent calls elsewhere are not included.${left}`;
}
