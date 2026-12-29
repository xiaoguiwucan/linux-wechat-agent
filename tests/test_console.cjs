// Run with node --test tests/test_console.cjs. No network or browser needed.
const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");

const source = readFileSync(join(__dirname, "../agent_console/static/app.js"), "utf8");
const html = readFileSync(join(__dirname, "../agent_console/static/index.html"), "utf8");
const tick = () => new Promise((resolve) => setImmediate(resolve));

function dashboard() {
  const nodes = {};
  for (const { 1: id } of html.matchAll(/id="(controller\w+)"/g)) {
    nodes[id] = { classList: { add() {}, remove() {} } };
  }
  const timers = {};
  const events = {};
  const ui = vm.createContext({
    URLSearchParams,
    document: {
      hidden: false,
      getElementById: (id) => nodes[id],
      addEventListener(name, fn) { events[name] = fn; },
    },
    setInterval(fn, ms) { timers[ms] = fn; },
  });
  // Exercise real handlers without booting the full dashboard or its form events.
  const app = source.slice(0, source.lastIndexOf("\nbindEvents();"));
  const state = vm.runInContext(app + "\nstate", ui);
  state.config = { login_guard: { enabled: false } };
  state.loginGuardDirty = true;
  return { ui, nodes, state, timers, events };
}

test("manual probe is read-only and single-flight, and distinguishes the login window", async () => {
  const { ui, nodes, state } = dashboard();
  const requests = [];
  ui.fetchJson = async (url, opts) => {
    requests.push([url, opts.method || "GET"]);
    return { ok: true, backend: "pelorus", latency_ms: 7, controller: {
      available: true, login_window: true, window: { width: 280, height: 380 },
    } };
  };
  await Promise.all([ui.checkControllerStatus(), ui.checkControllerStatus()]);
  assert.deepEqual(requests, [["/api/controller/status", "GET"]]);
  assert.match(nodes.controllerTitle.textContent, /Pelorus.*登录窗口/);
  assert.match(nodes.controllerDetail.textContent, /7 ms.*280 × 380/);
  assert.equal(state.loginGuardDirty, true);
  assert.equal(state.config.login_guard.enabled, false);
  ui.fetchJson = async () => ({ ok: true, backend: "x11", controller: {
    available: true, fallback_reason: "服务不可用",
  } });
  await ui.checkControllerStatus();
  assert.match(nodes.controllerTitle.textContent, /X11/);
  assert.match(nodes.controllerDetail.textContent, /服务不可用/);
  ui.fetchJson = async () => ({ ok: false, error: "认证失败" });
  await ui.checkControllerStatus();
  assert.equal(nodes.controllerDetail.textContent, "认证失败");
  assert.equal(nodes.controllerCheckBtn.disabled, false);
});

test("hidden tabs pause polling; resume uses lightweight status and one log request", async () => {
  const { ui, state, timers, events } = dashboard();
  const requests = [];
  ui.fetchJson = async (url) => {
    requests.push(url);
    return { config: { login_guard: { enabled: true } }, auto_reply: { active: false } };
  };
  for (const name of ["updateTop", "renderProfiles", "renderSemanticRuns", "renderMemoryChatSelects"]) {
    ui[name] = () => {};
  }
  state.view = "logs";
  state.autoReply = { active: true };
  ui.startPolling();
  ui.document.hidden = true;
  Object.values(timers).forEach((fn) => fn());
  assert.deepEqual(requests, []);
  ui.document.hidden = false;
  events.visibilitychange();
  await tick();
  assert.deepEqual(requests, ["/api/status-lite", "/api/system-logs?limit=80"]);
  assert.equal(state.config.login_guard.enabled, false);
  state.view = "overview";
  timers[1500]();
  timers[2000]();
  assert.equal(requests.length, 2);
  state.autoReply = { active: true };
  timers[1500]();
  timers[1500]();
  assert.equal(requests.length, 3);
  assert.equal(requests[2], "/api/reply/auto-state");
});

test("slow log filters cannot replace newer results; failures release pending requests", async () => {
  const { ui, state } = dashboard();
  const pending = [];
  ui.fetchJson = () => new Promise((resolve) => pending.push(resolve));
  const old = ui.loadSystemLogs();
  state.systemLogFilter = { query: "微信" };
  const fresh = ui.loadSystemLogs();
  const duplicate = ui.loadSystemLogs();
  assert.equal(pending.length, 2);
  pending[1]({ total: 1 });
  await Promise.all([fresh, duplicate]);
  pending[0]({ total: 12 });
  await old;
  assert.equal(state.systemLogs.total, 1);
  ui.fetchJson = async () => { throw new Error("timeout"); };
  await assert.rejects(ui.loadSystemLogs(), /timeout/);
  ui.fetchJson = async () => ({ total: 3 });
  await ui.loadSystemLogs();
  assert.equal(state.systemLogs.total, 3);
});

test("chat reordering keeps unsaved reply settings and avoids redundant member loads", async () => {
  const { ui, state, nodes } = dashboard();
  nodes.chatSummary = {};
  nodes.replyExcludedChat = { disabled: false };
  state.view = "chat";
  state.chats = [{ username: "a@chatroom" }, { username: "b@chatroom" }];
  state.selectedChat = state.chats[0];
  let edits = 0, lookups = 0, messages = 0;
  for (const name of ["renderTypeFilter", "renderChatStats", "renderChatList", "renderMemoryChatSelects",
    "renderReplyAllowedChats", "renderReplyExcludedChatOptions"]) ui[name] = () => {};
  ui.loadExcludedMembersForSelectedChat = async () => { lookups++; };
  ui.fillChatReplyForm = () => { edits++; };
  ui.loadCurrentMessages = async () => { messages++; };
  let chats = [...state.chats].reverse();
  ui.fetchJson = async () => ({ chats });
  await ui.loadChats(true);
  assert.deepEqual([edits, lookups, messages], [0, 0, 1]);
  chats = [...chats, { username: "c@chatroom" }];
  await ui.loadChats(true);
  assert.deepEqual([edits, lookups, messages], [1, 1, 2]);
});
