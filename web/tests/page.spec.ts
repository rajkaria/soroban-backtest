import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import type { Report } from "../src/types";

const ATTACKER = "GCENJ4XBLXCPENO7HOIKD2DBAOBUOFZWS2DRHMCCDKC3PQYNSSGHWYHC";

const isTheft = (r: Report["transactions"][number]) => r.source === ATTACKER && r.tx.ledger >= 64_112_340;

function read(name: string): Report {
  return JSON.parse(readFileSync(new URL(`../dist/reports/${name}.json`, import.meta.url), "utf8"));
}

/** Adds up a report's own rows, independently of the page's code. */
function stolen(report: Report, side: "original" | "new"): string {
  let stroops = 0n;
  for (const row of report.transactions.filter(isTheft)) {
    for (const a of row.accounts) {
      if (a.address === report.target && a.asset?.startsWith("USDC:")) stroops -= BigInt(a[side]);
    }
  }
  if (stroops === 0n) return "0";
  const cents = stroops / 100_000n;
  return `${(cents / 100n).toLocaleString("en")}.${String(cents % 100n).padStart(2, "0")}`;
}

/** Fails the test on any script error or failed request, except the API probe. */
function watch(page: Page): string[] {
  const problems: string[] = [];
  page.on("pageerror", (error) => problems.push(error.message));
  page.on("response", (reply) => {
    if (reply.status() >= 400 && !reply.url().endsWith("/api/info")) problems.push(`${reply.status()} ${reply.url()}`);
  });
  return problems;
}

const theft = read("comet-theft");
const live = read("comet-live");
const thefts = theft.transactions.filter(isTheft);

test("the theft is replayed on the fixed code, with totals from the report", async ({ page }) => {
  const problems = watch(page);
  await page.goto("./");
  await expect(page.getByRole("heading", { level: 1 })).toContainText(`${thefts.length} transactions took`);
  await expect(page.locator("#taken")).toHaveText(stolen(theft, "original"));
  const cells = page.locator("#theft-cells .cell");
  await expect(cells).toHaveCount(thefts.length);
  await expect(cells.getByText("succeeded")).toHaveCount(thefts.length);
  // A call that could not be judged never shows the result of its unmatched replay.
  const earlier = page.locator("#earlier-cells .cell");
  const expectNoFailure = async () => {
    await expect(earlier.getByText("not judged")).toHaveCount(theft.counts.unknown);
    await expect(earlier.getByText("failed")).toHaveCount(0);
  };
  await expectNoFailure();

  await page.getByRole("button", { name: "Replay on the fixed code" }).click();
  await expect(cells.getByText("rejected")).toHaveCount(thefts.length);
  await expect(page.locator("#taken")).toHaveText(stolen(theft, "new"));
  await expect(page.locator("#earlier-cells .cell")).toHaveCount(theft.counts.total - thefts.length);

  await page.getByRole("button", { name: "Show the original again" }).click();
  await expect(cells.getByText("succeeded")).toHaveCount(thefts.length);
  await expect(page.locator("#taken")).toHaveText(stolen(theft, "original"));
  await expectNoFailure();
  expect(problems).toEqual([]);
});

test("a cell opens its transaction with ledger, link, both results and balances", async ({ page }) => {
  await page.goto("./");
  const first = thefts[0]!;
  await page.locator("#theft-cells .cell").first().click();
  const row = page.locator(`#tx-${first.tx.hash}`);
  await expect(row).toHaveAttribute("open", "");
  await expect(row.getByRole("link", { name: new RegExp(first.tx.hash) })).toHaveAttribute(
    "href",
    new RegExp(`tx/${first.tx.hash}$`),
  );
  await expect(row).toContainText(`Ledger ${first.tx.ledger}`);
  await expect(row).toContainText("Succeeded");
  await expect(row).toContainText(first.new!.failure!.message);
  await expect(row.locator("tbody tr")).toHaveCount(first.accounts.length);
});

for (const [id, tab, report] of [
  ["theft", "The theft", theft],
  ["live", "Live pool, last 7 days", live],
] as const) {
  test(`the ${id} report's totals and filters equal its file`, async ({ page }) => {
    await page.goto("./");
    await page.getByRole("tab", { name: tab }).click();
    const panel = page.getByRole("tabpanel");
    await expect(panel.locator(".filter").first()).toHaveText(`${report.counts.total} All`);
    for (const kind of ["matched", "changed", "newly_failing", "newly_passing", "unknown"] as const) {
      const rows = report.transactions.filter((r) => r.verdict.kind === kind).length;
      expect(report.counts[kind]).toBe(rows);
      const filter = panel.locator(`.filter[data-kind="${kind}"]`);
      if (rows === 0) {
        await expect(filter).toHaveCount(0);
        continue;
      }
      await expect(filter.locator(".filter-count")).toHaveText(String(rows));
      await filter.click();
      await expect(panel.locator(".tx:visible")).toHaveCount(rows);
    }
  });
}

test("callers of the removed function are listed as newly failing", async ({ page }) => {
  await page.goto("./");
  await page.getByRole("tab", { name: "Live pool, last 7 days" }).click();
  const failing = live.transactions.filter((r) => r.verdict.kind === "newly_failing");
  const row = page.getByRole("tabpanel").locator(`#tx-${failing[0]!.tx.hash}`);
  await row.locator("summary").click();
  await expect(row).toContainText(failing[0]!.new!.failure!.message);
});

test("everything works from the keyboard", async ({ page }) => {
  await page.goto("./");
  await expect(page.locator("#theft-cells .cell")).toHaveCount(thefts.length);
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Skip to the replay" })).toBeFocused();
  await page.getByRole("button", { name: "Replay on the fixed code" }).focus();
  await page.keyboard.press("Enter");
  await expect(page.locator("#taken")).toHaveText(stolen(theft, "new"));
  await page.getByRole("tab", { name: "The theft" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "Live pool, last 7 days" })).toBeFocused();
  await expect(page.getByRole("tab", { name: "Live pool, last 7 days" })).toHaveAttribute("aria-selected", "true");
  const summary = page.locator(".tx summary").first();
  await summary.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".tx").first()).toHaveAttribute("open", "");
});

test("the page never scrolls sideways, even with a row open", async ({ page }) => {
  await page.goto("./");
  await page.locator("#theft-cells .cell").first().click();
  await expect(page.locator(".detail")).toBeVisible();
  const extra = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(extra).toBe(0);
});

/** WCAG contrast of an element's text on the nearest solid background. */
function contrast(page: Page, selector: string): Promise<number> {
  return page.locator(selector).first().evaluate((node) => {
    const canvas = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const rgb = (color: string) => {
      canvas.clearRect(0, 0, 1, 1);
      canvas.fillStyle = color;
      canvas.fillRect(0, 0, 1, 1);
      return [...canvas.getImageData(0, 0, 1, 1).data];
    };
    const light = (color: number[]) => {
      const [r, g, b] = color.slice(0, 3).map((v) => {
        const c = v / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    let at: Element | null = node;
    while (at && rgb(getComputedStyle(at).backgroundColor)[3]! < 255) at = at.parentElement;
    const back = light(at ? rgb(getComputedStyle(at).backgroundColor) : [255, 255, 255]);
    const text = light(rgb(getComputedStyle(node).color));
    return (Math.max(back, text) + 0.05) / (Math.min(back, text) + 0.05);
  });
}

for (const colorScheme of ["light", "dark"] as const) {
  test(`text is readable in the ${colorScheme} theme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await page.goto("./");
    for (const replayed of [false, true]) {
      if (replayed) await page.locator("#replay").click();
      for (const selector of ["h1", ".lede", "#replay", "#taken", ".figure-caption", ".cell-ledger", ".cell-outcome", ".tx-verdict", ".quiet"]) {
        expect(await contrast(page, selector), `${selector}, replayed: ${replayed}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });
}

test("a hosted page shows commands, a served page shows the form", async ({ page }) => {
  await page.goto("./");
  await expect(page.locator("#own pre")).toContainText("./backtest check <CONTRACT_ID>");

  await page.route("**/api/info", (route) => route.fulfill({ json: { backtest: "0.1.0" } }));
  await page.route("**/api/run", (route) => route.fulfill({ status: 202, json: { id: 0 } }));
  let polls = 0;
  await page.route("**/api/run/0", (route) =>
    route.fulfill({ json: polls++ ? live : { status: "running", done: 3, total: 9 } }),
  );
  await page.reload();
  await page.getByLabel("Contract ID").fill(live.target);
  await page.getByRole("button", { name: "Replay its transactions" }).click();
  await expect(page.getByText("Replayed 3 of 9")).toBeVisible();
  await expect(page.getByText(`Done: ${live.counts.total} transactions replayed.`)).toBeVisible();
  await expect(page.getByRole("tab", { name: "Your contract" })).toHaveAttribute("aria-selected", "true");
});

test("a failed replay says why", async ({ page }) => {
  await page.route("**/api/info", (route) => route.fulfill({ json: { backtest: "0.1.0" } }));
  await page.route("**/api/run", (route) => route.fulfill({ status: 409, json: { error: "another replay is still running" } }));
  await page.goto("./");
  await page.getByLabel("Contract ID").fill(live.target);
  await page.getByRole("button", { name: "Replay its transactions" }).click();
  await expect(page.getByText("Could not replay it: another replay is still running")).toBeVisible();
});

test("a report that cannot be loaded leaves a message, not a blank page", async ({ page }) => {
  await page.route("**/reports/comet-theft.json", (route) => route.fulfill({ status: 500 }));
  await page.goto("./");
  await expect(page.locator("#theft")).toContainText("could not be loaded");
});
