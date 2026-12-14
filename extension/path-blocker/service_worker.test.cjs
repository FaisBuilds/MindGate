const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(path.join(__dirname, "service_worker.js"), "utf8");

function loadWorker(initialPaths) {
  let managedPaths = initialPaths;
  let sessionRules = [];
  let changedListener;
  const chrome = {
    storage: {
      managed: {
        get: async () => ({ blockedPaths: managedPaths }),
      },
      onChanged: {
        addListener(listener) {
          changedListener = listener;
        },
      },
    },
    declarativeNetRequest: {
      getSessionRules: async () => sessionRules,
      updateSessionRules: async ({ removeRuleIds, addRules }) => {
        sessionRules = sessionRules.filter(({ id }) => !removeRuleIds.includes(id));
        sessionRules.push(...addRules);
      },
    },
    runtime: {
      onInstalled: { addListener() {} },
      onStartup: { addListener() {} },
    },
  };
  vm.runInNewContext(source, { chrome, console });
  return {
    async settle() {
      await new Promise(setImmediate);
    },
    async setPaths(paths) {
      const oldValue = managedPaths;
      managedPaths = paths;
      changedListener({ blockedPaths: { oldValue, newValue: paths } }, "managed");
      await new Promise(setImmediate);
    },
    getRules() {
      return JSON.parse(JSON.stringify(sessionRules));
    },
  };
}

test("path rules use case-insensitive URL filters", async () => {
  const worker = loadWorker(["reddit.com/r/askreddit"]);
  await worker.settle();

  assert.deepEqual(worker.getRules(), [
    {
      id: 1,
      priority: 1,
      action: { type: "block" },
      condition: {
        urlFilter: "||reddit.com/r/askreddit^",
        isUrlFilterCaseSensitive: false,
        resourceTypes: ["main_frame", "sub_frame"],
      },
    },
  ]);
});

test("removing managed path policy clears session rules", async () => {
  const worker = loadWorker(["reddit.com/r/askreddit"]);
  await worker.settle();
  await worker.setPaths([]);

  assert.deepEqual(worker.getRules(), []);
});
