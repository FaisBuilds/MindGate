const MAX_PATH_RULES = 1000;

async function syncRules() {
  const { blockedPaths = [] } = await chrome.storage.managed.get({
    blockedPaths: [],
  });
  const paths = [...new Set(blockedPaths)];
  if (paths.length > MAX_PATH_RULES) {
    throw new Error(`MindGate supports at most ${MAX_PATH_RULES} page rules.`);
  }
  const rules = paths.map((path, index) => {
    const [host, ...segments] = path.split("/");
    const rulePath = segments.join("/");
    if (!host || !rulePath) {
      throw new Error(`Invalid managed MindGate path rule: ${path}`);
    }
    return {
      id: index + 1,
      priority: 1,
      action: { type: "block" },
      condition: {
        urlFilter: `||${host}/${rulePath}^`,
        isUrlFilterCaseSensitive: false,
        resourceTypes: ["main_frame", "sub_frame"],
      },
    };
  });
  const existing = await chrome.declarativeNetRequest.getSessionRules();
  await chrome.declarativeNetRequest.updateSessionRules({
    removeRuleIds: existing.map(({ id }) => id),
    addRules: rules,
  });
}

chrome.runtime.onInstalled.addListener(() => {
  syncRules().catch((error) => console.error("MindGate path rules failed:", error));
});

chrome.runtime.onStartup.addListener(() => {
  syncRules().catch((error) => console.error("MindGate path rules failed:", error));
});

chrome.storage.onChanged.addListener((changes, area) => {
  if (
    area === "managed" &&
    Object.prototype.hasOwnProperty.call(changes, "blockedPaths")
  ) {
    syncRules().catch((error) => console.error("MindGate path rules failed:", error));
  }
});

syncRules().catch((error) => console.error("MindGate path rules failed:", error));
