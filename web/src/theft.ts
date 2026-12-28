/** The opening: the theft as it happened, then replayed on the fixed code. */
import { el } from "./dom";
import { amount, assetName, day, short, verdictText } from "./format";
import type { Report, TxVerdict } from "./types";

const ATTACKER = "GCENJ4XBLXCPENO7HOIKD2DBAOBUOFZWS2DRHMCCDKC3PQYNSSGHWYHC";
/** The set-up call of the same account came 23 ledgers earlier and took nothing. */
const FIRST_THEFT_LEDGER = 64_112_340;
/** Time between two rows settling, so the eye can follow them. */
const STEP_MS = 45;

const BEFORE = "Swaps, claims and auctions on the same code. The last one is the attacker setting up.";

interface Payout {
  original: bigint;
  new: bigint;
}

/** What the pool paid out in `asset`, net, over some rows. */
function paidOut(report: Report, rows: TxVerdict[], asset: string): Payout {
  const total = { original: 0n, new: 0n };
  for (const account of rows.flatMap((r) => r.accounts)) {
    if (account.address === report.target && account.asset === asset) {
      total.original -= BigInt(account.original);
      total.new -= BigInt(account.new);
    }
  }
  return total;
}

function outcome(row: TxVerdict, replayed: boolean): string {
  // The original run did not match the chain, so what it did says nothing about that day.
  if (row.verdict.kind === "unknown") return verdictText(row).toLowerCase();
  if (!replayed) return row.original.succeeded ? "succeeded" : "failed";
  if (row.verdict.kind === "newly_failing") return "rejected";
  return verdictText(row).toLowerCase();
}

export function renderTheft(host: HTMLElement, report: Report, open: (hash: string) => void): void {
  const isTheft = (r: TxVerdict) => r.source === ATTACKER && r.tx.ledger >= FIRST_THEFT_LEDGER;
  const thefts = report.transactions.filter(isTheft);
  const earlier = report.transactions.filter((r) => !isTheft(r));
  const first = thefts[0];
  const usdc = Object.keys(report.assets).find((a) => a.startsWith("USDC:"));
  if (!first || !usdc) throw new Error("the report does not hold the theft");
  const decimals = report.assets[usdc]?.decimals ?? null;
  const symbol = assetName(report, usdc);
  const taken = paidOut(report, thefts, usdc);
  const rejected = thefts.filter((r) => r.verdict.kind === "newly_failing").length;

  const cell = (row: TxVerdict) =>
    el(
      "button",
      {
        type: "button",
        class: "cell",
        "data-kind": "original",
        "aria-label": `${row.function}, ledger ${row.tx.ledger}, ${outcome(row, false)}`,
        title: `${row.function} at ledger ${row.tx.ledger}`,
        click: () => open(row.tx.hash),
      },
      el("span", { class: "cell-ledger" }, String(row.tx.ledger)),
      el("span", { class: "cell-outcome" }, outcome(row, false)),
    );
  const theftCells = thefts.map(cell);
  const earlierCells = earlier.map(cell);

  const figure = el("output", { class: "figure", id: "taken" }, amount(taken.original, decimals, 2));
  const caption = el("p", { class: "figure-caption" }, `${symbol} taken, code as it ran that day`);
  const note = el("p", { class: "earlier-note" }, BEFORE);
  const button = el("button", { type: "button", class: "primary", id: "replay" }, "Replay on the fixed code");

  function settle(row: TxVerdict, node: HTMLElement): void {
    node.dataset.kind = row.verdict.kind;
    node.dataset.magnitude = row.magnitude ?? "";
    node.setAttribute("aria-label", `${row.function}, ledger ${row.tx.ledger}, ${outcome(row, true)}`);
    const label = node.querySelector(".cell-outcome");
    if (label) label.textContent = outcome(row, true);
  }

  function finish(): void {
    figure.textContent = amount(taken.new, decimals, 2);
    figure.classList.add("done");
    caption.textContent = `${symbol} taken on v1.1.0. ${rejected} of ${thefts.length} thefts rejected.`;
    const count = (test: (r: TxVerdict) => boolean) => earlier.filter(test).length;
    const parts = [
      [count((r) => r.verdict.kind === "matched"), "give the same result"],
      [count((r) => r.magnitude === "rounding"), "differ by rounding"],
      [count((r) => r.verdict.kind === "changed" && r.verdict.detail === "events_only"), "differ only in the events they emit"],
      [count((r) => r.verdict.kind === "changed" && r.verdict.detail !== "events_only" && r.magnitude !== "rounding"), "change in another way"],
      [count((r) => r.verdict.kind === "newly_failing"), "now fail"],
      [count((r) => r.verdict.kind === "unknown"), "could not be judged"],
    ] as const;
    note.textContent = `On the fixed code, ${parts
      .filter(([n]) => n > 0)
      .map(([n, text]) => `${n} ${text}`)
      .join(", ")}. Open one for the details.`;
    button.textContent = "Show the original again";
    button.disabled = false;
  }

  function reset(): void {
    [...theftCells, ...earlierCells].forEach((node, i) => {
      const row = [...thefts, ...earlier][i];
      node.dataset.kind = "original";
      const label = node.querySelector(".cell-outcome");
      if (row && label) label.textContent = outcome(row, false);
    });
    figure.textContent = amount(taken.original, decimals, 2);
    figure.classList.remove("done");
    caption.textContent = `${symbol} taken, code as it ran that day`;
    note.textContent = BEFORE;
    button.textContent = "Replay on the fixed code";
  }

  let replayed = false;
  button.addEventListener("click", () => {
    if (replayed) {
      replayed = false;
      reset();
      return;
    }
    replayed = true;
    earlier.forEach((row, i) => settle(row, earlierCells[i]!));
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
      thefts.forEach((row, i) => settle(row, theftCells[i]!));
      finish();
      return;
    }
    button.disabled = true;
    let left = taken.original;
    thefts.forEach((row, i) => {
      setTimeout(() => {
        settle(row, theftCells[i]!);
        const own = paidOut(report, [row], usdc);
        left -= own.original - own.new;
        figure.textContent = amount(left, decimals, 2);
        if (i === thefts.length - 1) finish();
      }, i * STEP_MS);
    });
  });

  host.replaceChildren(
    el(
      "div",
      { class: "claim" },
      el(
        "h1",
        {},
        `On ${day(first.close_time)}, ${thefts.length} transactions took ${amount(taken.original, decimals, 2)} ${symbol} from the Comet BLND/USDC pool.`,
      ),
      el(
        "p",
        { class: "lede" },
        "Before you upgrade a Stellar contract, run the new code against the real transactions the old code handled, and see whose outcome changes. Here is that pool, replayed on its fixed release.",
      ),
      button,
    ),
    el("div", { class: "tally" }, figure, caption),
    el(
      "div",
      { class: "board" },
      el("h2", {}, `The theft, ledger by ledger`),
      el("div", { class: "cells", id: "theft-cells" }, ...theftCells),
      el("h2", {}, `The ${earlier.length} successful calls before it`),
      note,
      el("div", { class: "cells", id: "earlier-cells" }, ...earlierCells),
      el(
        "p",
        { class: "aside" },
        `This shows what the fix would have done to each transaction on its own. Attacker account ${short(ATTACKER)}.`,
      ),
    ),
  );
}
