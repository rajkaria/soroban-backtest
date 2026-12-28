/** One report: counts, filters, and a row per transaction that opens in place. */
import { el, outside } from "./dom";
import {
  assetAmount,
  assetName,
  coverageText,
  explorer,
  short,
  unknownText,
  utc,
  VERDICT_NAMES,
  verdictText,
} from "./format";
import type { Report, Summary, TxVerdict, VerdictKind } from "./types";

const ORDER: VerdictKind[] = ["newly_failing", "changed", "newly_passing", "unknown", "matched"];

function run(title: string, summary: Summary | null, notRun: string): HTMLElement {
  if (!summary) return el("div", { class: "run" }, el("h4", {}, title), el("p", {}, notRun));
  const result = summary.succeeded
    ? "Succeeded"
    : `Failed: ${summary.failure?.message ?? "no error recorded"}`;
  const signature = summary.failure?.kind === "auth" && " Needs a new signature; the user might have signed it.";
  return el(
    "div",
    { class: "run", "data-ok": String(summary.succeeded) },
    el("h4", {}, title),
    el("p", {}, result, signature),
    el(
      "p",
      { class: "quiet" },
      `${summary.events} events, ${summary.writes} entries written, ${summary.instructions.toLocaleString("en")} instructions`,
    ),
  );
}

function accounts(report: Report, row: TxVerdict): HTMLElement {
  if (row.accounts.length === 0) return el("p", { class: "quiet" }, "No balance moved.");
  return el(
    "div",
    { class: "scroll", tabindex: "0", role: "region", "aria-label": "Balance changes" },
    el(
      "table",
      { class: "accounts" },
      el("caption", {}, "Balance change per account", row.accounts_from_events && ", read from events"),
      el(
        "thead",
        {},
        el(
          "tr",
          {},
          ...["Account", "Asset", "Original code", "New code"].map((t) => el("th", { scope: "col" }, t)),
        ),
      ),
      el(
        "tbody",
        {},
        ...row.accounts.map((a) =>
          el(
            "tr",
            { "data-differs": String(a.original !== a.new) },
            el(
              "td",
              {},
              outside(explorer(report, a.address.startsWith("C") ? "contract" : "account", a.address), short(a.address)),
              a.address === report.target && " (this contract)",
              a.address === row.source && " (caller)",
            ),
            el("td", {}, assetName(report, a.asset)),
            el("td", { class: "number" }, assetAmount(report, a.asset, a.original)),
            el("td", { class: "number" }, row.new ? assetAmount(report, a.asset, a.new) : "not run"),
          ),
        ),
      ),
    ),
  );
}

function detail(report: Report, row: TxVerdict): HTMLElement {
  const notes = [
    row.over_declared_budget &&
      "The new code needs more instructions than this transaction declared. A wallet would simulate it again.",
    row.uses_randomness && "Uses randomness: results may differ for that reason alone.",
    row.assumptions.length > 0 && `${row.assumptions.length} stored values are inferred: absent, or unchanged until they were restored. The original replay used them too.`,
  ].filter((n): n is string => typeof n === "string");
  return el(
    "div",
    { class: "detail" },
    el(
      "p",
      { class: "hash" },
      `Ledger ${row.tx.ledger}. ${utc(row.close_time)}. `,
      outside(explorer(report, "tx", row.tx.hash), row.tx.hash),
    ),
    row.verdict.kind === "unknown" && el("p", { class: "why" }, unknownText(row.verdict.detail)),
    row.verdict.kind === "unknown" && row.original.instructions === 0
      ? null
      : el(
          "div",
          { class: "runs" },
          run("Original code", row.original, ""),
          run("New code", row.new, "Not run."),
        ),
    accounts(report, row),
    ...notes.map((n) => el("p", { class: "quiet" }, n)),
  );
}

function transaction(report: Report, row: TxVerdict): HTMLDetailsElement {
  const node = el(
    "details",
    { class: "tx", id: `tx-${row.tx.hash}`, "data-kind": row.verdict.kind, "data-magnitude": row.magnitude ?? "" },
    el(
      "summary",
      {},
      el("span", { class: "mark", "aria-hidden": "true" }),
      el("span", { class: "tx-verdict" }, verdictText(row)),
      el("span", { class: "tx-call" }, row.function || "unknown call"),
      el("span", { class: "tx-ledger" }, String(row.tx.ledger)),
      el("span", { class: "tx-source" }, row.source ? short(row.source) : ""),
    ),
  );
  // Details are built when first opened: a report can hold hundreds of rows.
  node.addEventListener("toggle", () => {
    if (node.open && !node.querySelector(".detail")) node.append(detail(report, row));
  });
  return node;
}

export interface ReportView {
  element: HTMLElement;
  /** Opens one transaction and moves focus to it. */
  open(hash: string): boolean;
}

export function reportView(report: Report): ReportView {
  const rows = [...report.transactions].sort(
    (a, b) => ORDER.indexOf(a.verdict.kind) - ORDER.indexOf(b.verdict.kind) || b.tx.ledger - a.tx.ledger,
  );
  const nodes = rows.map((row) => ({ row, node: transaction(report, row) }));
  const list = el("div", { class: "txs" }, ...nodes.map((n) => n.node));
  const filters: { kind: VerdictKind | "all"; button: HTMLButtonElement }[] = [];

  function show(kind: VerdictKind | "all"): void {
    for (const { row, node } of nodes) node.hidden = kind !== "all" && row.verdict.kind !== kind;
    for (const f of filters) f.button.setAttribute("aria-pressed", String(f.kind === kind));
  }
  function addFilter(kind: VerdictKind | "all", name: string, count: number): void {
    const button = el(
      "button",
      { type: "button", class: "filter", "data-kind": kind, "aria-pressed": "false", click: () => show(kind) },
      el("span", { class: "filter-count" }, String(count)),
      ` ${name}`,
    );
    filters.push({ kind, button });
  }
  addFilter("all", "All", report.counts.total);
  for (const kind of ORDER) {
    if (report.counts[kind] > 0) addFilter(kind, VERDICT_NAMES[kind], report.counts[kind]);
  }
  show("all");

  const judged = report.counts.total - report.counts.unknown;
  const { rounding, material } = report.counts;
  const element = el(
    "div",
    { class: "report" },
    el(
      "dl",
      { class: "facts" },
      el("div", {}, el("dt", {}, "Contract"), el("dd", {}, outside(explorer(report, "contract", report.target), report.target))),
      el("div", {}, el("dt", {}, "Original code"), el("dd", {}, report.old_code ?? "unknown")),
      report.new_code !== null && el("div", {}, el("dt", {}, "New code"), el("dd", {}, report.new_code)),
      el("div", {}, el("dt", {}, "Coverage"), el("dd", { class: "prose" }, coverageText(report))),
      el(
        "div",
        {},
        el("dt", {}, "Replay check"),
        el(
          "dd",
          { class: "prose" },
          `The original code reproduced the chain exactly for ${judged} of ${report.counts.total} transactions.`,
        ),
      ),
    ),
    el("div", { class: "filters", role: "group", "aria-label": "Show" }, ...filters.map((f) => f.button)),
    rounding + material > 0 &&
      el("p", { class: "quiet" }, `Balance changes: ${rounding} by rounding (at most 0.01%), ${material} larger.`),
    rows.length === 0 ? el("p", {}, "No transactions were found in this range.") : list,
  );
  return {
    element,
    open(hash) {
      const found = nodes.find((n) => n.row.tx.hash === hash);
      if (!found) return false;
      show("all");
      found.node.open = true;
      found.node.scrollIntoView({ block: "center" });
      found.node.querySelector("summary")?.focus({ preventScroll: true });
      return true;
    },
  };
}
