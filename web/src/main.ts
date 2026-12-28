import "@fontsource-variable/schibsted-grotesk/wght.css";
import "@fontsource-variable/spline-sans-mono/wght.css";
import "./style.css";
import { byId, el } from "./dom";
import { renderOwn } from "./own";
import { reportView, type ReportView } from "./report";
import { renderTheft } from "./theft";
import type { Report } from "./types";

const SCHEMA = 1;

const LIMITS = [
  "Each transaction is replayed alone, from its own recorded state. Effects do not carry over to later transactions.",
  "A default search misses failed and silent calls in ledgers it did not read.",
  "Only ledgers of Protocols 27 and 30 can be replayed.",
  "Migration calls are not run.",
  "“Not judged” is not a pass.",
  "A clean report is not proof of safety.",
];

async function load(name: string): Promise<Report> {
  const reply = await fetch(`reports/${name}.json`);
  if (!reply.ok) throw new Error(`the server answered ${reply.status}`);
  const report: Report = await reply.json();
  if (report.schema !== SCHEMA) throw new Error(`report format ${report.schema} is not known to this page`);
  return report;
}

/** Tabs over the loaded reports. */
class Reports {
  private readonly tabs = el("div", { class: "tabs", role: "tablist", "aria-label": "Reports" });
  private readonly panel = el("div", { role: "tabpanel", id: "report-panel", tabindex: "-1" });
  private readonly entries = new Map<string, { tab: HTMLButtonElement; view: ReportView }>();

  constructor(host: HTMLElement) {
    host.replaceChildren(el("h2", {}, "Reports"), this.tabs, this.panel);
    this.tabs.addEventListener("keydown", (event) => this.arrowKeys(event));
  }

  add(id: string, title: string, report: Report): void {
    const old = this.entries.get(id);
    const tab = el(
      "button",
      { type: "button", role: "tab", id: `tab-${id}`, "aria-controls": "report-panel", click: () => this.select(id) },
      title,
    );
    if (old) old.tab.replaceWith(tab);
    else this.tabs.append(tab);
    this.entries.set(id, { tab, view: reportView(report) });
    if (this.entries.size === 1) this.select(id);
    else tab.setAttribute("aria-selected", "false");
  }

  select(id: string): ReportView | undefined {
    for (const [name, { tab, view }] of this.entries) {
      const chosen = name === id;
      tab.setAttribute("aria-selected", String(chosen));
      tab.tabIndex = chosen ? 0 : -1;
      if (chosen) {
        this.panel.replaceChildren(view.element);
        this.panel.setAttribute("aria-labelledby", tab.id);
      }
    }
    return this.entries.get(id)?.view;
  }

  private arrowKeys(event: KeyboardEvent): void {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    if (!step) return;
    const ids = [...this.entries.keys()];
    const now = ids.findIndex((id) => this.entries.get(id)?.tab.ariaSelected === "true");
    const next = ids[(now + step + ids.length) % ids.length];
    if (next) {
      this.select(next);
      this.entries.get(next)?.tab.focus();
    }
  }
}

function failed(what: string): (error: Error) => HTMLElement {
  return (error) => el("p", { class: "why" }, `${what} could not be loaded: ${error.message}. Reload the page to try again.`);
}

const reports = new Reports(byId("reports"));

byId("limits").replaceChildren(
  el("h2", {}, "What this does not tell you"),
  el("ul", {}, ...LIMITS.map((text) => el("li", {}, text))),
);

await load("comet-theft")
  .then((report) => {
    reports.add("theft", "The theft", report);
    renderTheft(byId("theft"), report, (hash) => reports.select("theft")?.open(hash));
  })
  .catch((error) => byId("theft").replaceChildren(failed("The theft report")(error)));

await load("comet-live")
  .then((report) => reports.add("live", "Live pool, last 7 days", report))
  .catch((error) => byId("reports").append(failed("The live report")(error)));

await renderOwn(byId("own"), (report) => {
  reports.add("own", "Your contract", report);
  reports.select("own");
  byId("reports").scrollIntoView();
});
