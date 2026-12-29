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

function settingsDashboard() {
  const view = dashboard();
  const { ui, nodes, state } = view;
  for (const { 1: id } of html.matchAll(/id="((?:desktop|loginGuard|saveDesktop|saveLoginGuard)\w+)"/g)) {
    nodes[id] = { value: "", checked: false, classList: { toggle() {} } };
  }
  state.view = "settings";
  state.loginGuardDirty = false;
  const desktop = { auto_login: true, nightly_restart: true, stop_time: "04:00", start_time: "04:05", delay_seconds: 3 };
  const calls = [];
  ui.fetchJson = async (url, options = {}) => {
    const body = options.body && JSON.parse(options.body);
    calls.push([url, body]);
    if (url === "/api/clawbot/status") return { clawbot: {} };
    if (url === "/api/config") return { ok: true, config: { login_guard: { enabled: body.login_guard.enabled } } };
    if (url !== "/api/desktop-settings") throw new Error("unexpected call to " + url);
    const settings = body || desktop;
    return { ok: true, running: settings.nightly_restart, timezone: "Asia/Shanghai", settings };
  };
  return { ...view, calls, desktop };
}

test("settings keep the controller probe on services and never poll desktop or Clawbot in a hidden tab", async () => {
  assert.match(html, /data-view="settings">设置/);
  const services = html.split('data-page="services"')[1].split('data-page=')[0];
  const settings = html.split('data-page="settings"')[1].split('data-page=')[0];
  assert.match(services, /controllerCheckBtn/);
  assert.match(services, /data-view-jump="settings"/);
  assert.doesNotMatch(services, /loginGuardEnabled|clawbotLoginBtn/);
  assert.match(settings, /loginGuardEnabled/);
  assert.match(settings, /clawbotLoginBtn/);
  const { ui, nodes, calls } = settingsDashboard();
  ui.document.hidden = true;
  await ui.loadSettings();
  await ui.refreshClawbotStatus();
  assert.deepEqual(calls, []);
  ui.document.hidden = false;
  await Promise.all([ui.loadSettings(), ui.loadSettings()]);
  assert.deepEqual(calls.map(([url]) => url).sort(), ["/api/clawbot/status", "/api/desktop-settings"]);
  assert.equal(nodes.desktopTimezone.textContent, "Asia/Shanghai");
  assert.equal(nodes.desktopRunning.textContent, "夜间计划运行中");
  assert.equal(nodes.desktopAutoLogin.checked, true);
  assert.match(nodes.desktopHint.textContent, /5 分钟/);
  assert.equal(nodes.loginGuardEnabled.disabled, true);
  assert.equal(nodes.loginGuardRunBtn.disabled, true);
});

test("switching login mechanisms requires saving the previous one as disabled; credentials stay isolated", async () => {
  const { ui, state, nodes, calls, desktop } = settingsDashboard();
  await ui.loadSettings();
  calls.length = 0;
  nodes.loginGuardNotifyToken.value = "test-token";
  nodes.loginGuardEnabled.checked = true;
  ui.markLoginGuardDirty();
  nodes.desktopAutoLogin.checked = false;
  nodes.desktopNightlyRestart.checked = false;
  state.desktopDirty = true;
  await ui.saveSettings("guard");
  await ui.runLoginGuardOnce();
  assert.deepEqual(calls, []);
  assert.equal(state.config.login_guard.enabled, false);
  assert.match(nodes.loginGuardSaveHint.textContent, /先关闭/);
  await ui.saveSettings("desktop");
  assert.deepEqual(calls[0], ["/api/desktop-settings", { ...desktop, auto_login: false, nightly_restart: false }]);
  assert.equal(nodes.desktopRunning.textContent, "夜间计划已关闭");
  assert.equal(nodes.loginGuardNotifyToken.value, "test-token");
  assert.equal(state.loginGuardDirty, true);
  await ui.saveSettings("guard");
  const [url, body] = calls[1];
  assert.equal(url, "/api/config");
  assert.deepEqual(Object.keys(body).sort(), ["_save_source", "login_guard"]);
  assert.equal(body.login_guard.notify_token, "test-token");
  assert.equal(nodes.loginGuardNotifyToken.value, "");
  assert.equal(state.config.login_guard.enabled, true);
  assert.equal(nodes.desktopAutoLogin.disabled, true);
  assert.equal(nodes.desktopNightlyRestart.disabled, true);
  nodes.loginGuardEnabled.checked = false;
  ui.markLoginGuardDirty();
  nodes.desktopAutoLogin.checked = true;
  await ui.saveSettings("desktop");
  assert.equal(calls.length, 2);
  assert.match(nodes.desktopHint.textContent, /先关闭/);
  await ui.saveSettings("guard");
  await ui.saveSettings("desktop");
  assert.equal(calls[3][1].auto_login, true);
  assert.equal(nodes.loginGuardEnabled.disabled, true);
});

test("nightly schedule handles midnight, enforces bounds and keeps drafts across refresh or errors", async () => {
  const { ui, nodes, state, calls, desktop } = settingsDashboard();
  await ui.loadSettings();
  calls.length = 0;
  nodes.desktopStop.value = "23:59";
  state.desktopDirty = true;
  for (const [start, delay] of [["00:00", 1], ["12:00", 60], ["", 3], ["23:59", 3],
    ["00:01", 0], ["00:01", 1.5], ["00:01", 61]]) {
    nodes.desktopStart.value = start;
    nodes.desktopDelay.value = delay;
    await ui.saveSettings("desktop");
  }
  assert.deepEqual(calls, []);
  nodes.desktopStart.value = "00:01";
  nodes.desktopDelay.value = 1;
  await ui.loadSettings();
  assert.equal(nodes.desktopStop.value, "23:59");
  assert.match(nodes.desktopHint.textContent, /2 分钟/);
  await ui.saveSettings("desktop");
  assert.deepEqual(calls.at(-1), ["/api/desktop-settings", { ...desktop, stop_time: "23:59", start_time: "00:01", delay_seconds: 1 }]);
  assert.equal(state.desktopDirty, false);
  nodes.desktopStart.value = "11:59";
  nodes.desktopDelay.value = 60;
  state.desktopDirty = true;
  ui.fetchJson = async () => ({ ok: false, error: "写入失败" });
  await ui.saveSettings("desktop");
  assert.match(nodes.desktopHint.textContent, /写入失败/);
  assert.equal(state.desktopDirty, true);
  assert.equal(nodes.saveDesktopBtn.disabled, false);
  assert.equal(state.desktopSettings.start_time, "00:01");
  await ui.loadSettings();
  assert.equal(nodes.desktopFields.disabled, true);
  assert.equal(nodes.loginGuardEnabled.disabled, true);
  assert.equal(nodes.loginGuardRunBtn.disabled, true);
});

test("guard checks use saved values only; saving other pages omits even draft guard credentials", async () => {
  const { ui, nodes, state, desktop } = settingsDashboard();
  state.config.login_guard.enabled = true;
  desktop.auto_login = desktop.nightly_restart = false;
  await ui.loadSettings();
  assert.equal(nodes.loginGuardRunBtn.disabled, false);
  const requests = [];
  ui.fetchJson = async (url, options) => {
    requests.push([url, JSON.parse(options.body)]);
    return { state: { enabled: true, phase: "online" } };
  };
  await Promise.all([ui.runLoginGuardOnce(), ui.runLoginGuardOnce()]);
  assert.deepEqual(requests, [["/api/login-guard/run-once", { force_notify: false, force_action: false }]]);
  assert.match(nodes.loginGuardSaveHint.textContent, /在线/);
  nodes.loginGuardNotifyToken.value = "unsaved";
  ui.markLoginGuardDirty();
  await ui.runLoginGuardOnce();
  assert.equal(requests.length, 1);
  for (const name of ["syncProfileFromForm", "syncAgentFromForm", "syncTalkFromForm", "syncReplySenderFromForm", "syncLayersFromForm"]) {
    ui[name] = () => {};
  }
  assert.equal("login_guard" in ui.collectConfig("models"), false);
  assert.equal(state.config.login_guard.notify_token, undefined);
});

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
