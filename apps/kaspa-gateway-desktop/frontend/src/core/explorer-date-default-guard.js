/* KGW OP201: restore explicitly requested full Kaspa date range on Reset Filter.
 * Existing Rust/WASM explorerDefaultDates owns initial launch-date -> local today.
 * This small shell listener only owns the explicitly triggered date reset.
 * It does not override a manually selected date during ordinary navigation.
 */
const KASPA_MAINNET_LAUNCH = "2021-11-07";
function localIsoToday() {
  const d = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}
function updateDate(section, id, value) {
  const input = section.querySelector("#" + id);
  const native = section.querySelector("#" + id + "Native");
  if (!input) return;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
  if (native) native.value = value;
}
document.addEventListener("click", (event) => {
  const control = event.target instanceof Element
    ? event.target.closest("#explorerResetFilter") : null;
  if (!control || control.disabled) return;
  const section = control.closest("#explorer");
  if (!section) return;
  // The Rust/WASM reset handler remains the owner of direction/type/search
  // and table clearing. Update calendar fields after its synchronous click.
  queueMicrotask(() => {
    updateDate(section, "explorerFromDate", KASPA_MAINNET_LAUNCH);
    updateDate(section, "explorerToDate", localIsoToday());
  });
});
