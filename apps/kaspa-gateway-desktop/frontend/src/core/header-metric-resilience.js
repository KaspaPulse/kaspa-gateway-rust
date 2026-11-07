/* OP223 — Windows frontend-only resilience around canonical Rust/WASM DOM updates.
 * Do not modify generated WASM; its canonical byte owner is Linux.
 * A stale metric remains visibly marked as stale, never silently "LIVE".
 */
const MAX_STALE_MS = 10 * 60_000;
const kinds = ["Price", "Hashrate", "Difficulty"];
const cached = new Map();
function q(kind) {
  return {
    box: document.getElementById(`kgwHeader${kind}Box`),
    value: document.getElementById(`kgwHeader${kind}`),
  };
}
function recent(record) {
  const age = Date.now() - (record?.seenAt ?? 0);
  return age >= 0 && age <= MAX_STALE_MS;
}
function currentCurrency() {
  return String(document.querySelector("#shellCurrencySelect")?.value || "USD").toUpperCase();
}
function usable(value) {
  return Boolean(value && value.trim() && !/^(?:Error|Loading|N\/A|—)$/i.test(value.trim()));
}
function renderStalePrice(text, previous) {
  const currency = currentCurrency();
  if (currency === "USD") return text;
  // Canonical WASM's stale response is USD-valued; never relabel USD as
  // a different selected currency. Prefer a known-good selected-currency
  // formatted amount from this session, otherwise use the cached FX map.
  if (previous && previous.currency === currency && usable(previous.value)) {
    return previous.value;
  }
  const prices = globalThis.kgwHeaderLastKaspaPricesR81C || {};
  const amount = Number(prices[currency.toLowerCase()] ?? prices[currency]);
  if (Number.isFinite(amount) && amount > 0) {
    try {
      return new Intl.NumberFormat(undefined, {
        style: "currency", currency,
        maximumFractionDigits: amount >= 1 ? 4 : 8,
      }).format(amount);
    } catch {}
  }
  return "—";
}
function inspect(kind) {
  const {box, value} = q(kind);
  if (!box || !value) return;
  let status = String(box.dataset.liveStatus || value.dataset.liveStatus || "").toLowerCase();
  let displayed = String(value.textContent || "").trim();
  const old = cached.get(kind);
  if (status === "ok") {
    if (usable(displayed)) {
      cached.set(kind, {value: displayed, currency: currentCurrency(), seenAt: Date.now()});
    }
    return;
  }
  if (status === "error" && /Tauri invoke/i.test(box.title) && old && recent(old) && usable(old.value)) {
    // The invoke bridge can fail independently of the backend; preserve only
    // a session-confirmed, recent value and visibly mark it as last known.
    if (box.dataset.liveStatus !== "stale") box.dataset.liveStatus = "stale";
    if (value.dataset.liveStatus !== "stale") value.dataset.liveStatus = "stale";
    status = "stale";
    if (!usable(displayed)) {
      const fallback = kind === "Price" ? renderStalePrice(displayed, old) : old.value;
      if (value.textContent !== fallback) value.textContent = fallback;
      displayed = fallback;
    }
  }
  if (status !== "stale") return;
  if (kind === "Price") {
    const normalized = renderStalePrice(displayed, old);
    if (displayed !== normalized) {
      value.textContent = normalized;
      displayed = normalized;
    }
  }
  if (box.dataset.liveStatus !== "stale") box.dataset.liveStatus = "stale";
  const original = String(box.title || "");
  const staleTitle = original.startsWith("STALE • ")
    ? original
    : `STALE • Last confirmed value; check timestamp and source.\n${original}`;
  if (box.title !== staleTitle) box.title = staleTitle;
}
function mount() {
  for (const kind of kinds) {
    const {box} = q(kind);
    if (!box) continue;
    const observer = new MutationObserver(() => inspect(kind));
    observer.observe(box, {
      subtree: true, childList: true, characterData: true,
      attributes: true, attributeFilter: ["data-live-status", "title", "data-kgw-selected-currency"],
    });
    inspect(kind);
  }
  const currency = document.querySelector("#shellCurrencySelect");
  currency?.addEventListener("change", () => {
    // Let canonical WASM first apply its own selected-currency logic.
    queueMicrotask(() => kinds.forEach(inspect));
  });
}
if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", mount, {once: true});
} else {
  mount();
}
