
;(() => {
  if (window.top !== window || !['http://tauri.localhost','https://tauri.localhost','tauri://localhost'].includes(location.origin)) return;
  const connect = () => {
    const observer = new MutationObserver(check);
    let claimed = false;
    function check() {
      const field = document.querySelector('#explorer[data-kgw-initialized="true"] #explorerAddress');
      const invoke = window.__TAURI__?.core?.invoke;
      if (claimed || !field || !invoke) return;
      claimed = true;
      observer.disconnect();
      invoke('kgw_explorer_first_input_v1').then(draft => {
        if (typeof draft !== 'string') return;
        if (draft) {
          field.value = draft;
          field.dispatchEvent(new Event('input', { bubbles: true }));
        }
        field.focus({ preventScroll: true });
        if (draft) field.setSelectionRange(draft.length, draft.length);
      }).finally(() => invoke('kgw_explorer_show_v1')).catch(() => {});
    }
    observer.observe(document, {subtree: true, childList: true, attributes: true, attributeFilter: ['data-kgw-initialized']});
    check();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', connect, { once: true });
  else connect();
})();
