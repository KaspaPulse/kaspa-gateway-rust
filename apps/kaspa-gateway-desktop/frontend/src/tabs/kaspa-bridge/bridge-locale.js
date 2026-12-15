// Copy that belongs to the bridge uses the application's current language.
const labels = {
  testnet14: ["Testnet 14", "شبكة الاختبار 14"],
  tn14Prompt: ["Enable experimental Testnet 14?", "هل تريد تفعيل شبكة الاختبار 14 التجريبية؟"],
  tn14Policy: ["PQ test network. Add a trusted TN14 peer in Node settings. Mining is unavailable.", "شبكة PQ تجريبية. أضف نظيرًا موثوقًا لشبكة TN14 في إعدادات العقدة. التعدين غير متاح."],
  tn14Miner: ["Mining is disabled until the engine passes TN14 tests.", "التعدين معطّل حتى يجتاز المحرك اختبارات TN14."],
  tn14Log: ["No mining session on TN14.", "لا توجد جلسة تعدين على TN14."],
  tn14Monitor: ["View the RPC log in Live Bridge Monitor.", "يمكنك متابعة سجل اتصال RPC في مراقبة الجسر."],
  networks: ['Bridge networks', 'شبكات الجسر'],
  settingsLevel: ['Settings level', 'مستوى الإعدادات'],
  generalSettings: ['General settings', 'الإعدادات العامة'],
  advancedSettings: ['Advanced settings', 'الإعدادات المتقدمة'],
  cpuSettings: ['CPU settings and logs', 'إعدادات المعالج وسجلاته'],
  gpuSettings: ['GPU settings and logs', 'إعدادات البطاقة وسجلاتها'],
  connection: ['Bridge connection', 'اتصال الجسر'],
  mode: ['Bridge mode', 'وضع الجسر'],
  native: ['Local bridge', 'جسر محلي'],
  scoped: ['Authenticated bridge', 'جسر موثّق'],
  mainnet: ['Mainnet', 'الشبكة الرئيسية'],
  testnet10: ['Testnet 10', 'شبكة الاختبار 10'],
  testnet13: ['Testnet 13', 'شبكة الاختبار 13'],
  monitor: ['Live Bridge Monitor', 'مراقبة الجسر'],
  settings: ['Settings', 'الإعدادات'],
  retry: ['Retry', 'إعادة المحاولة'],
  unknownOwner: ['Bridge status unavailable', 'تعذّر التحقق من حالة الجسر'],
  diagnostics: ['RPC diagnostics', 'فحص اتصال RPC'],
  rpcHelp: ['Checks the loopback address in bridge settings. Remote connections require mutual TLS.', 'يفحص عنوان الجهاز المحلي في إعدادات الجسر. تتطلب الاتصالات البعيدة توثيقًا متبادلًا عبر TLS.'],
  connectRpc: ['Connect RPC', 'اتصال RPC'],
  disconnectRpc: ['Disconnect RPC', 'قطع اتصال RPC'],
  refresh: ['Refresh', 'تحديث'],
  profile: ['Connection profile', 'ملف الاتصال'],
  choose: ['Select profile', 'اختر ملف اتصال'],
  noProfiles: ['No approved profiles', 'لا توجد ملفات اتصال معتمدة'],
  connect: ['Connect', 'اتصال'],
  disconnect: ['Disconnect', 'قطع الاتصال'],
  disconnectStop: ['Disconnect and stop bridge', 'قطع الاتصال وإيقاف الجسر'],
  purpose: ['Bridge operation', 'مهمة الجسر'],
  mine: ['Manual mining · engines start separately', 'تعدين يدوي · كل محرك يعمل بأمر مستقل'],
  cpu: ['CPU mining', 'تعدين المعالج'],
  gpu: ['GPU mining', 'تعدين البطاقة'],
  rawLog: ['Live raw log', 'السجل الخام المباشر'],
  cpuCount: ["CPU threads", "عدد خيوط المعالج"],
  cpuRange: ["Range", "النطاق"],
  cpuInvalid: ["Enter a whole number within the range.", "أدخل عددًا صحيحًا ضمن النطاق."],
  cpuSave: ["Save CPU settings", "حفظ إعدادات المعالج"],
  cpuConnection: ["Connection settings", "إعدادات الاتصال"],
  cpuSaved: ["Thread count saved on this device.", "حُفظ عدد الخيوط على هذا الجهاز."],
  cpuUnsaved: ["Unsaved. Start CPU uses the value shown.", "التعديل غير محفوظ. يستخدم زر تشغيل المعالج العدد الظاهر."],
  cpuSaveFailed: ["Could not save on this device. You can still start manually.", "تعذّر الحفظ على الجهاز. ما زال التشغيل اليدوي متاحًا."],
  cpuNext: ["The thread count applies at the next manual CPU start. The bridge checks the device limit. Saving never starts or stops an engine.", "يُطبّق عدد الخيوط عند تشغيل المعالج يدويًا في المرة القادمة. يتحقق الجسر من حد الجهاز. الحفظ لا يشغّل التعدين ولا يوقفه."],
  manualHint: ['Set the reward address and enable manual controls in Connection before starting the bridge.', 'اضبط عنوان المكافأة وفعّل التحكم اليدوي في إعدادات الاتصال قبل تشغيل الجسر.'],
  missingDevice: ['No current device report. Check the authenticated connection and manual mining session.', 'لم تصل قراءة حديثة من الجهاز. تحقّق من الاتصال الموثّق وجلسة التعدين اليدوي.'],
  tn13Cpu: ['Testnet 13 supports the built-in CPU miner only. Its settings take effect at the next manual bridge start. Independent engine control is unavailable.', 'تدعم شبكة الاختبار 13 معدّن المعالج المدمج فقط. تُطبّق إعداداته عند تشغيل الجسر يدويًا ولا يتوفر التحكم المستقل.'],
  tn13Gpu: ['GPU mining is unavailable on Testnet 13.', 'التعدين بالبطاقة غير متاح على شبكة الاختبار 13.'],
  tn13Log: ['Separate raw logs are unavailable on Testnet 13. See Live Bridge Monitor for the shared bridge log.', 'لا تتوفر سجلات منفصلة على شبكة الاختبار 13. تجد سجل الجسر المشترك في مراقبة الجسر.'],
  observe: ['Monitor only', 'مراقبة فقط'],
  startBridge: ['Start bridge', 'تشغيل الجسر'],
  stopBridge: ['Stop bridge', 'إيقاف الجسر'],
  status: ['Bridge status', 'حالة الجسر'],
  node: ['Node connection', 'اتصال العقدة'],
  bridge: ['Bridge', 'الجسر'],
  heartbeats: ['Heartbeats', 'نبضات الاتصال'],
  reconnects: ['Reconnects', 'مرات إعادة الاتصال'],
  details: ['Technical details', 'تفاصيل فنية'],
  stopped: ['Stopped', 'متوقف'],
  connecting: ['Connecting', 'جارٍ الاتصال'],
  attached: ['Verified attachment', 'اتصال موثّق'],
  reconnecting: ['Reconnecting', 'جارٍ إعادة الاتصال'],
  identity_mismatch: ['Network mismatch', 'الشبكة غير مطابقة'],
  cleanup_failed: ['Disconnect failed', 'تعذّر إنهاء الاتصال'],
  running: ['Running', 'يعمل'],
  stopping: ['Stopping', 'جارٍ الإيقاف'],
  faulted: ['Faulted', 'متعطّل'],
  unverified: ['Unverified', 'غير موثّق'],
  unknown: ['Unknown', 'غير معروف'],
  chooseHint: ['Select an approved profile to connect.', 'اختر ملف اتصال معتمدًا للاتصال بالعقدة.'],
  noEnroll: ['No approved connection profile on this device.', 'لا يوجد ملف اتصال معتمد على هذا الجهاز.'],
  checking: ['Checking connection…', 'جارٍ التحقق من الاتصال…'],
  restart: ['The bridge stopped. Start the bridge to resume.', 'توقّف الجسر. شغّل الجسر لاستئناف العمل.'],
  unavailable: ['Status unavailable', 'الحالة غير متاحة'],
  external: ['Select an external node in bridge settings.', 'اختر عقدة خارجية في إعدادات الجسر.'],
  rpcOff: ['RPC disconnected', 'اتصال RPC متوقف'],
  address: ['Use a numeric loopback address and port, such as 127.0.0.1 or [::1] with a port.', 'أدخل عنوانًا محليًا رقميًا مثل 127.0.0.1 أو [::1] مع رقم المنفذ.'],
  port: ['Enter a port from 1 to 65535.', 'أدخل منفذًا بين 1 و65535.'],
  mtls: ['Remote RPC requires mutual TLS. Use a supported authenticated profile or a local loopback address.', 'يتطلب اتصال RPC البعيد توثيقًا متبادلًا عبر TLS. استخدم ملف اتصال موثّقًا مدعومًا أو عنوانًا محليًا على هذا الجهاز.'],
  reviewReward: ['Review the saved reward address and try again.', 'راجع عنوان المكافأة المحفوظ ثم أعد المحاولة.'],
  admitted: ['Request accepted. Waiting for the engine.', 'قُبل الطلب. جارٍ انتظار استجابة المحرك.'],
  refused: ['Request declined', 'رُفض الطلب'],
  failed: ['Request failed', 'تعذّر تنفيذ الطلب'],
  logs: ['Mining logs', 'سجلات التعدين'],
  noLogs: ['Logs are available when a mining session is open.', 'تظهر السجلات عند فتح جلسة تعدين.']
};
export const arabic = () => document.documentElement.lang.toLowerCase().split('-')[0] === 'ar';
export function word(key) {
  const pair = labels[key] || labels.unknown;
  const fallback = pair[arabic() ? 1 : 0];
  return window.kgwT?.('bridgeControl.' + key, fallback) ?? fallback;
}

// Presentation only: derive ARIA state from the Rust-owned selection.
// Arrow keys move focus; Enter/Space use the existing native button click.
const outerTabSelector = '[data-bridge-network-tab], [data-bridge-section-tab]';
const a11yBound = new WeakSet();
const knownNets = new Set(['mainnet', 'testnet10', 'testnet13', 'testnet14']);
const knownLevels = new Set(['general', 'advanced']);
const attr = (el, name, value) => {
  if (el.getAttribute(name) !== value) el.setAttribute(name, value);
};
export function outerTabNext(index, count, key, rtl) {
  if (!Number.isInteger(index) || index < 0 || index >= count || count < 1) return -1;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  if (key !== 'ArrowLeft' && key !== 'ArrowRight') return -1;
  const forward = (key === 'ArrowRight') !== rtl;
  return (index + (forward ? 1 : count - 1)) % count;
}
export function syncBridgeTabAccessibility(section) {
  if (!section) return;
  for (const tab of section.querySelectorAll(outerTabSelector)) {
    const net = tab.dataset.bridgeNetworkTab || tab.dataset.net;
    const level = tab.dataset.bridgeSectionTab;
    if (!knownNets.has(net) || (level && !knownLevels.has(level))) continue;
    const networkPanel = section.querySelector('[data-bridge-network-panel="' + net + '"]');
    const panel = level
      ? networkPanel?.querySelector('[data-bridge-section-panel="' + level + '"]')
      : networkPanel;
    if (!panel) continue;
    const stem = 'kgw-a11y-bridge-' + net + (level ? '-' + level : '-network');
    if (!tab.id) tab.id = stem + '-tab';
    if (!panel.id) panel.id = stem + '-panel';
    attr(tab, 'role', 'tab');
    attr(tab, 'aria-controls', panel.id);
    attr(tab, 'tabindex', tab.getAttribute('aria-selected') === 'true' ? '0' : '-1');
    attr(panel, 'role', 'tabpanel');
    attr(panel, 'aria-labelledby', tab.id);
  }
  if (!a11yBound.has(section)) {
    section.addEventListener('keydown', event => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      const tab = event.target.closest?.(outerTabSelector);
      const group = tab?.closest('[role="tablist"]');
      if (!group || !section.contains(tab) || tab.closest('[hidden]')) return;
      const tabs = Array.from(group.querySelectorAll(':scope > ' + outerTabSelector.replace(', ', ', :scope > ')))
        .filter(t => !t.disabled && t.getAttribute('aria-disabled') !== 'true' && !t.hidden);
      const next = outerTabNext(tabs.indexOf(tab), tabs.length, event.key, getComputedStyle(group).direction === 'rtl');
      if (next < 0) return;
      event.preventDefault();
      tabs[next].focus();
    });
    a11yBound.add(section);
  }
}
export function localizeBridge(section) {
  if (!section) return;
  section.dir = arabic() ? 'rtl' : 'ltr';
  syncBridgeTabAccessibility(section);
  for (const group of section.querySelectorAll('.bridge-v7-section-tabs[role="tablist"]')) {
    attr(group, 'aria-label', word('settingsLevel'));
  }
  for (const group of section.querySelectorAll('.kgw-settings-subtabs[role="tablist"]')) {
    const engine = group.closest('[data-bridge-engine]')?.dataset.bridgeEngine;
    const level = group.closest('[data-bridge-section-panel]')?.dataset.bridgeSectionPanel;
    const key = engine === 'cpu' ? 'cpuSettings' : engine === 'gpu' ? 'gpuSettings'
      : level === 'general' ? 'generalSettings' : level === 'advanced' ? 'advancedSettings' : null;
    if (key) attr(group, 'aria-label', word(key));
  }
  for (const tab of section.querySelectorAll('[data-settings-tab="cpu"], [data-settings-tab="gpu"]')) {
    tab.dataset.bridgeLabel = tab.dataset.settingsTab;
  }
  for (const el of section.querySelectorAll('[data-bridge-label]')) {
    const value = word(el.dataset.bridgeLabel);
    if (el.textContent !== value) el.textContent = value;
  }
  for (const el of section.querySelectorAll('[data-bridge-aria]')) {
    el.setAttribute('aria-label', word(el.dataset.bridgeAria));
  }
}
