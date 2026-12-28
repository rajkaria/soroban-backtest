/** "Your contract": live under `backtest serve`, a command to copy elsewhere. */
import { el } from "./dom";
import type { Report } from "./types";

const POLL_MS = 700;
const MAX_WASM_BYTES = 256 * 1024;

function commands(): HTMLElement {
  const text = "./backtest check <CONTRACT_ID>\n./backtest run <CONTRACT_ID> --new <file.wasm>";
  const copied = el("span", { role: "status", class: "quiet" });
  const copy = el("button", {
    type: "button",
    class: "secondary",
    click: async () => {
      try {
        await navigator.clipboard.writeText(text);
        copied.textContent = "Copied.";
      } catch {
        copied.textContent = "The browser blocked copying. Select the text instead.";
      }
    },
  }, "Copy the commands");
  return el(
    "div",
    {},
    el(
      "p",
      {},
      "From a clone of the repository. It reads public ledgers, so there is no wallet, key or account to set up.",
    ),
    el("pre", { tabindex: "0" }, el("code", {}, text)),
    el("div", { class: "actions" }, copy, copied),
    el("p", { class: "quiet" }, "To use this page with your own contract, run ./backtest serve."),
  );
}

async function base64(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let text = "";
  for (const byte of bytes) text += String.fromCharCode(byte);
  return btoa(text);
}

/** The API answers with JSON; anything else means the server went away. */
async function request(url: string, init?: RequestInit): Promise<any> {
  const reply = await fetch(url, init);
  const body = await reply.json().catch(() => ({ error: `the server answered ${reply.status}` }));
  if (!reply.ok) throw new Error(body.error);
  return body;
}

function form(show: (report: Report) => void): HTMLElement {
  const status = el("p", { role: "status", class: "status" });
  const submit = el("button", { type: "submit", class: "primary" }, "Replay its transactions");
  const contract = el("input", {
    id: "contract",
    name: "contract",
    required: true,
    pattern: "\\s*C[A-Z2-7]{55}\\s*",
    title: "A contract ID: C followed by 55 letters and digits",
    autocomplete: "off",
    spellcheck: "false",
  });
  const file = el("input", { id: "wasm", name: "wasm", type: "file", accept: ".wasm" });
  const hash = el("input", { id: "hash", name: "hash", autocomplete: "off", spellcheck: "false" });

  async function start(): Promise<void> {
    const wasm = file.files?.[0];
    if (wasm && wasm.size > MAX_WASM_BYTES) throw new Error("the WASM file is larger than 256 KB");
    const body = {
      contract: contract.value.trim(),
      wasm: wasm ? await base64(wasm) : undefined,
      new_hash: hash.value.trim() || undefined,
    };
    const { id } = await request("api/run", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    for (;;) {
      const job = await request(`api/run/${id}`);
      if (job.status === "failed") throw new Error(job.error);
      if (job.status !== "running") {
        status.textContent = `Done: ${job.counts.total} transactions replayed.`;
        show(job);
        return;
      }
      status.textContent = job.total ? `Replayed ${job.done} of ${job.total}` : "Finding its transactions…";
      await new Promise((resolve) => setTimeout(resolve, POLL_MS));
    }
  }

  return el(
    "form",
    {
      submit: (event) => {
        event.preventDefault();
        submit.disabled = true;
        status.textContent = "Starting…";
        start()
          .catch((error: Error) => (status.textContent = `Could not replay it: ${error.message}`))
          .finally(() => (submit.disabled = false));
      },
    },
    el("div", { class: "field" }, el("label", { for: "contract" }, "Contract ID"), contract),
    el("div", { class: "field" }, el("label", { for: "wasm" }, "New code, as a WASM file"), file),
    el("div", { class: "field" }, el("label", { for: "hash" }, "or the hash of code already on the network"), hash),
    el("p", { class: "quiet" }, "With no new code, only the original code is replayed, which shows how well the replay matches."),
    el("div", { class: "actions" }, submit, status),
  );
}

export async function renderOwn(host: HTMLElement, show: (report: Report) => void): Promise<void> {
  const live = await fetch("api/info")
    .then((r) => (r.ok ? r.json() : null))
    .then((info) => info?.backtest !== undefined)
    .catch(() => false);
  host.replaceChildren(el("h2", {}, "Your contract"), live ? form(show) : commands());
}
