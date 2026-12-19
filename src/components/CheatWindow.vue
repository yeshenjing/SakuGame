<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText } from "../api";
import type {
  CheatConfig,
  LiveCheatActor,
  LiveCheatSnapshot,
  TranslationConfig,
  TranslationEntryView,
  TranslationJobSnapshot,
  TranslationStatus,
} from "../types";

type TabKey =
  | "home"
  | "items"
  | "armors"
  | "weapons"
  | "switches"
  | "variables"
  | "actors"
  | "maps"
  | "commonEvents"
  | "translation"
  | "locks"
  | "debug";

const TABS: Array<{ key: TabKey; label: string }> = [
  { key: "home", label: "主页" },
  { key: "items", label: "物品" },
  { key: "armors", label: "防具" },
  { key: "weapons", label: "武器" },
  { key: "switches", label: "开关" },
  { key: "variables", label: "变量" },
  { key: "actors", label: "角色" },
  { key: "maps", label: "地图" },
  { key: "commonEvents", label: "公共事件" },
  { key: "translation", label: "翻译" },
  { key: "locks", label: "数据锁定" },
  { key: "debug", label: "调试" },
];

const PARAM_NAMES = ["最大HP", "最大MP", "攻击力", "防御力", "魔法攻击", "魔法防御", "敏捷度", "幸运"];
const SCENE_BUTTONS: Array<{ key: string; label: string }> = [
  { key: "Status", label: "状态" },
  { key: "Equip", label: "装备" },
  { key: "Skill", label: "技能" },
  { key: "Item", label: "物品" },
  { key: "Menu", label: "菜单" },
  { key: "Load", label: "读取" },
  { key: "Save", label: "保存" },
  { key: "Options", label: "设置" },
  { key: "Debug", label: "调试" },
  { key: "Pop", label: "弹出场景" },
];
const FIX_BUTTONS: Array<{ cmd: string; label: string }> = [
  { cmd: "clearPictures", label: "清除所有图片" },
  { cmd: "clearCurrentEvent", label: "清除当前事件" },
  { cmd: "clearMoveRoute", label: "清除移动路径" },
  { cmd: "closeAllWindows", label: "关闭所有窗口" },
  { cmd: "gotoTitle", label: "转至标题" },
  { cmd: "gotoMap", label: "转至地图" },
  { cmd: "fadeInScreen", label: "淡入屏幕" },
  { cmd: "fixErrorFreeze", label: "修复报错后卡死" },
];
const BATTLE_BUTTONS: Array<{ cmd: string; label: string }> = [
  { cmd: "winBattle", label: "胜利" },
  { cmd: "escapeBattle", label: "逃跑" },
  { cmd: "enemiesHp1", label: "敌人Hp: 1" },
  { cmd: "enemiesHpMax", label: "敌人Hp: Max" },
  { cmd: "healAll", label: "恢复队伍" },
  { cmd: "partyHp1", label: "队伍Hp: 1" },
  { cmd: "loseBattle", label: "失败" },
  { cmd: "partyHp0", label: "队伍Hp: 0" },
];

const appWin = getCurrentWindow();

const theme = ref<"teal" | "dark">(
  localStorage.getItem("saku_cheat_theme") === "dark" ? "dark" : "teal",
);
const pinned = ref(false);
const compact = ref(window.innerHeight < 120);
const activeTab = ref<TabKey>("home");
const snapshot = ref<LiveCheatSnapshot | null>(null);
const toast = ref("");
let toastTimer: number | null = null;
let lastToastSeq = 0;

// Home inline numeric inputs (only sync when unfocused)
const goldInput = ref("0");
const goldFocused = ref(false);
const hpLockValInput = ref("9999");
const mpLockValInput = ref("9999");
const tpLockValInput = ref("100");
const speedRateInput = ref("3");
const moveSpeedInput = ref("0");
const expRateInput = ref("1");
const fontOffsetInput = ref("0");

// Items / Armors / Weapons tab state
const itemSearch = ref("");
const itemOwnedOnly = ref(false);
const itemRows = ref<Array<{ id: number; name: string; count: number; price: number; desc: string }>>([]);
const itemTotal = ref(0);
const itemDraft = ref<Record<number, string>>({});

// Switches / Variables tab state
const flagSearch = ref("");
const flagNonZeroOnly = ref(false);
const flagRows = ref<Array<{ id: number; name: string; value: unknown; locked: boolean }>>([]);
const flagTotal = ref(0);
const varDraft = ref<Record<number, string>>({});

// Actors tab state
const selectedActorId = ref<number>(1);
const levelInput = ref("1");
const expInput = ref("0");
const paramDraft = ref<Record<number, string>>({});

// Maps & Minimap (地图Ex) + Event Interpreter tab state
interface MinimapEvent {
  id: number;
  name: string;
  note: string;
  x: number;
  y: number;
  erased: boolean;
  has_page: boolean;
  trigger: number;
  has_transfer: boolean;
  self_switches: { A: boolean; B: boolean; C: boolean; D: boolean };
}
interface MinimapData {
  map_id: number;
  map_name: string;
  width: number;
  height: number;
  grid: string;
  events: MinimapEvent[];
}
interface EventConditionInfo {
  kind: "switch" | "variable" | "selfSwitch" | "item" | "actor";
  label: string;
  id?: number;
  key?: "A" | "B" | "C" | "D";
  name?: string;
  want?: number;
  current?: unknown;
}
interface EventCommandRow {
  index: number;
  indent: number;
  code: number;
  title: string;
  detail: string;
  tp?: { map_id: number; x: number; y: number } | null;
}
interface EventPageDetail {
  page_index: number;
  active: boolean;
  trigger: number;
  list_len: number;
  conditions: EventConditionInfo[];
  commands: EventCommandRow[];
}
interface EventDetailData {
  map_id: number;
  id: number;
  name: string;
  note: string;
  x: number;
  y: number;
  self_switches: { A: boolean; B: boolean; C: boolean; D: boolean };
  pages: EventPageDetail[];
}

const mapSubView = ref<"minimap" | "interpreter" | "list">("minimap");
const mapSearch = ref("");
const mapRows = ref<Array<{ id: number; name: string; parent_id: number }>>([]);
const mapTotal = ref(0);
const mapEvents = ref<Array<{ id: number; name: string; x: number; y: number }>>([]);
const tpMapId = ref("1");
const tpX = ref("1");
const tpY = ref("1");

const minimapData = ref<MinimapData | null>(null);
const minimapCanvas = ref<HTMLCanvasElement | null>(null);
const minimapTilePx = ref<number>(16);
const hoverTile = ref<{ x: number; y: number } | null>(null);
const drawerMode = ref<"none" | "tile" | "transfers">("none");
const selectedTilePos = ref<{ x: number; y: number } | null>(null);
const selectedEventId = ref<number | null>(null);
const eventDetail = ref<EventDetailData | null>(null);
const eventDetailLoading = ref(false);
const interpPageIndex = ref<number>(0);
let lastMinimapMapId = 0;

// Common Events tab state
const ceSearch = ref("");
const ceRows = ref<Array<{ id: number; name: string; trigger: number; switch_id: number }>>([]);
const ceTotal = ref(0);

// Debug tab state
const eventInfo = ref<Record<string, unknown> | null>(null);
const jsCode = ref("$gameParty.gold()");
const jsOutput = ref("");
const jsOk = ref(true);

// Live Translation tab state (migrated into CheatWindow with automatic live hot-reload)
const trConfig = ref<TranslationConfig>({
  provider: "free",
  free_engine: "auto",
  target_lang: "zh-CN",
  source_lang: "auto",
  batch_size: 50,
  free_concurrency: 6,
  online_concurrency: 4,
  use_tm: true,
  custom_prompt: "",
  local_base_url: "http://127.0.0.1:11434",
  local_model: "qwen2.5:7b",
  local_api_key: "",
  online_base_url: "https://api.deepseek.com/v1",
  online_model: "deepseek-chat",
  online_api_key: "",
});
const trStatus = ref<TranslationStatus | null>(null);
const trJob = ref<TranslationJobSnapshot | null>(null);
const trBusy = ref(false);
const trOverwriteMtool = ref(true);
const trLocalModels = ref<string[]>([]);
const trTestMsg = ref("");
const trSubTab = ref<"entries" | "config">("entries");
const trEntryQuery = ref("");
const trEntryUntranslatedOnly = ref(false);
const trEntrySyncSame = ref(true);
const trEntryRows = ref<TranslationEntryView[]>([]);
const trEntryTotal = ref(0);
const trEntryDraft = ref<Record<number, string>>({});
const trEntryLoading = ref(false);

const cheatCfg = ref<CheatConfig>({
  auto_open_on_launch: true,
  ctrl_speedup: true,
  speed_rate: 3,
  start_collapsed: false,
  auto_minimize_main: true,
  auto_close_cheat_on_exit: false,
});
let trJobTimer: number | null = null;
let trLastHotLoadedCount = 0;
let trWasRunning = false;
let trLoadedForGameId: number | null = null;

const ONLINE_PRESETS = [
  { label: "DeepSeek", url: "https://api.deepseek.com/v1", model: "deepseek-chat" },
  { label: "硅基流动", url: "https://api.siliconflow.cn/v1", model: "Qwen/Qwen2.5-7B-Instruct" },
  { label: "OpenRouter", url: "https://openrouter.ai/api/v1", model: "deepseek/deepseek-chat" },
  { label: "OpenAI", url: "https://api.openai.com/v1", model: "gpt-4o-mini" },
];

let reqSeq = 1;
let lastProcessedReqId = 0;
let pollTimer: number | null = null;

function showToast(msg: string) {
  toast.value = msg;
  if (toastTimer !== null) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    toast.value = "";
    toastTimer = null;
  }, 2400);
}

const activeTabLabel = computed(() => TABS.find((t) => t.key === activeTab.value)?.label ?? "主页");
const connected = computed(() => !!snapshot.value?.connected);
const ready = computed(() => !!snapshot.value?.ready);
const activeSpeed = computed(() => snapshot.value?.active_speed ?? 1);
const gameTitle = computed(() => snapshot.value?.game_title || "等待 RPG Maker MV/MZ 游戏接入");
const toggles = computed(() => snapshot.value?.toggles ?? null);
const actors = computed<LiveCheatActor[]>(() => snapshot.value?.actors ?? []);
const locks = computed(
  () => snapshot.value?.locks ?? { gold: null, switches: [], variables: [] },
);
const totalLockCount = computed(() => {
  let n = 0;
  if (toggles.value?.hpLock) n++;
  if (toggles.value?.mpLock) n++;
  if (toggles.value?.tpLock) n++;
  if (locks.value.gold !== null && locks.value.gold !== undefined) n++;
  n += (locks.value.switches?.length ?? 0) + (locks.value.variables?.length ?? 0);
  return n;
});

const selectedActor = computed<LiveCheatActor | null>(() => {
  if (!actors.value.length) return null;
  return actors.value.find((a) => a.id === selectedActorId.value) ?? actors.value[0];
});

let lastActorSnap: { id: number; level: number; exp: number; params: number[] } | null = null;

watch(selectedActor, (a) => {
  if (!a) return;
  selectedActorId.value = a.id;
  const curExp = a.exp ?? 0;
  const curParams = a.params || [];
  const prev = lastActorSnap;
  if (!prev || prev.id !== a.id) {
    levelInput.value = String(a.level);
    expInput.value = String(curExp);
    const pd: Record<number, string> = {};
    curParams.forEach((v, idx) => {
      pd[idx] = String(v);
    });
    paramDraft.value = pd;
  } else {
    if (prev.level !== a.level) {
      levelInput.value = String(a.level);
    }
    if (prev.exp !== curExp) {
      expInput.value = String(curExp);
    }
    curParams.forEach((v, idx) => {
      if (prev.params[idx] !== v) {
        paramDraft.value[idx] = String(v);
      }
    });
  }
  lastActorSnap = {
    id: a.id,
    level: a.level,
    exp: curExp,
    params: [...curParams],
  };
});

async function sendCmd(cmd: Record<string, unknown>) {
  try {
    await api.cheatSendCommand(cmd);
  } catch (err) {
    showToast(errorText(err));
  }
}

function setToggle(key: string, value: unknown) {
  void sendCmd({ type: "setToggle", key, value });
}

function requestItems(subTab: "items" | "armors" | "weapons") {
  const rid = ++reqSeq;
  void sendCmd({
    type: "queryItems",
    reqId: rid,
    subTab,
    query: itemSearch.value,
    ownedOnly: itemOwnedOnly.value,
  });
}

function requestFlags(subTab: "switches" | "variables") {
  const rid = ++reqSeq;
  void sendCmd({
    type: "queryFlags",
    reqId: rid,
    subTab,
    query: flagSearch.value,
    nonZeroOnly: flagNonZeroOnly.value,
  });
}

function requestMaps() {
  const rid = ++reqSeq;
  void sendCmd({ type: "queryMaps", reqId: rid, query: mapSearch.value });
}

function requestMinimap() {
  const rid = ++reqSeq;
  void sendCmd({ type: "queryMinimap", reqId: rid });
}

function requestEventDetail(eventId: number) {
  eventDetailLoading.value = true;
  const rid = ++reqSeq;
  void sendCmd({ type: "queryEventDetail", reqId: rid, eventId });
}

const transferEvents = computed<MinimapEvent[]>(() => {
  const evs = minimapData.value?.events ?? [];
  return evs.filter((e) => e.has_transfer && !e.erased);
});

const selectedMinimapEvent = computed<MinimapEvent | null>(() => {
  const evs = minimapData.value?.events ?? [];
  if (!evs.length || selectedEventId.value === null) return null;
  return evs.find((e) => e.id === selectedEventId.value) ?? null;
});

const interpActivePage = computed<EventPageDetail | null>(() => {
  const d = eventDetail.value;
  if (!d || !d.pages.length) return null;
  return d.pages.find((p) => p.page_index === interpPageIndex.value) ?? d.pages[0];
});

function drawMinimap() {
  const canvas = minimapCanvas.value;
  const data = minimapData.value;
  if (!canvas || !data || data.width <= 0 || data.height <= 0) return;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;

  const w = data.width;
  const h = data.height;
  const ts = Math.max(8, Math.min(32, minimapTilePx.value || 16));
  if (canvas.width !== w * ts) canvas.width = w * ts;
  if (canvas.height !== h * ts) canvas.height = h * ts;

  const isDark = theme.value === "dark";
  const wallColor = isDark ? "#0d131d" : "#0b253d";
  const floorColor = isDark ? "#233952" : "#16809a";
  const gridColor = isDark ? "rgba(148,163,184,0.14)" : "rgba(255,255,255,0.14)";
  const edgeColor = isDark ? "#05080f" : "#061726";

  ctx.fillStyle = wallColor;
  ctx.fillRect(0, 0, canvas.width, canvas.height);

  const grid = data.grid || "";
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const idx = y * w + x;
      const mask = parseInt(grid[idx] || "0", 16) || 0;
      const px = x * ts;
      const py = y * ts;
      if (mask > 0) {
        ctx.fillStyle = floorColor;
        ctx.fillRect(px, py, ts, ts);
      }
      ctx.strokeStyle = gridColor;
      ctx.lineWidth = 1;
      ctx.strokeRect(px + 0.5, py + 0.5, ts - 1, ts - 1);

      if (mask > 0 && mask < 15) {
        ctx.strokeStyle = edgeColor;
        ctx.lineWidth = 2;
        ctx.beginPath();
        if ((mask & 8) === 0) {
          ctx.moveTo(px, py + 1);
          ctx.lineTo(px + ts, py + 1);
        }
        if ((mask & 1) === 0) {
          ctx.moveTo(px, py + ts - 1);
          ctx.lineTo(px + ts, py + ts - 1);
        }
        if ((mask & 2) === 0) {
          ctx.moveTo(px + 1, py);
          ctx.lineTo(px + 1, py + ts);
        }
        if ((mask & 4) === 0) {
          ctx.moveTo(px + ts - 1, py);
          ctx.lineTo(px + ts - 1, py + ts);
        }
        ctx.stroke();
      }
    }
  }

  // Draw live player square (MTool green square style)
  if (snapshot.value && snapshot.value.ready && snapshot.value.map_id === data.map_id) {
    const ppx = snapshot.value.player_x * ts;
    const ppy = snapshot.value.player_y * ts;
    ctx.fillStyle = "rgba(34, 197, 94, 0.35)";
    ctx.fillRect(ppx + 1, ppy + 1, ts - 2, ts - 2);
    ctx.strokeStyle = "#22c55e";
    ctx.lineWidth = 2;
    ctx.strokeRect(ppx + 1, ppy + 1, ts - 2, ts - 2);
    ctx.fillStyle = "#22c55e";
    const pad = Math.max(3, Math.floor(ts * 0.25));
    ctx.fillRect(ppx + pad, ppy + pad, Math.max(3, ts - pad * 2), Math.max(3, ts - pad * 2));
  }

  // Draw map events as numbered circles (MTool 地图Ex exact style)
  const r = Math.max(4.5, Math.min(ts * 0.45, 13));
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.font = `700 ${Math.max(8, Math.min(11, Math.floor(ts * 0.56)))}px Consolas, sans-serif`;

  for (const ev of data.events) {
    if (ev.erased && ev.id !== selectedEventId.value) continue;
    const cx = ev.x * ts + ts / 2;
    const cy = ev.y * ts + ts / 2;
    const isSel = drawerMode.value === "tile" && ev.id === selectedEventId.value;
    ctx.beginPath();
    ctx.arc(cx, cy, isSel ? r + 1.2 : r, 0, Math.PI * 2);
    ctx.fillStyle = isSel ? "#fef08a" : ev.has_page ? "#f1f5f9" : "rgba(226,232,240,0.55)";
    ctx.fill();
    if (isSel) {
      ctx.lineWidth = 2.2;
      ctx.strokeStyle = "#f59e0b";
    } else if (ev.has_transfer) {
      ctx.lineWidth = 2.2;
      ctx.strokeStyle = "#a855f7";
    } else {
      ctx.lineWidth = 1;
      ctx.strokeStyle = "#0f172a";
    }
    ctx.stroke();

    if (ts >= 11) {
      ctx.fillStyle = "#0f172a";
      ctx.fillText(String(ev.id), cx, cy + 0.5);
    }
  }

  // Highlight selected empty tile
  if (drawerMode.value === "tile" && selectedTilePos.value && selectedEventId.value === null) {
    const sx = selectedTilePos.value.x * ts;
    const sy = selectedTilePos.value.y * ts;
    ctx.strokeStyle = "#facc15";
    ctx.lineWidth = 2;
    ctx.strokeRect(sx + 1, sy + 1, ts - 2, ts - 2);
  }
}

function tileFromMouseEvent(e: MouseEvent): { tx: number; ty: number } | null {
  const canvas = minimapCanvas.value;
  const data = minimapData.value;
  if (!canvas || !data || data.width <= 0 || data.height <= 0) return null;
  const rect = canvas.getBoundingClientRect();
  const scaleX = canvas.width / rect.width;
  const scaleY = canvas.height / rect.height;
  const ts = Math.max(8, Math.min(32, minimapTilePx.value || 16));
  const tx = Math.floor(((e.clientX - rect.left) * scaleX) / ts);
  const ty = Math.floor(((e.clientY - rect.top) * scaleY) / ts);
  if (tx < 0 || ty < 0 || tx >= data.width || ty >= data.height) return null;
  return { tx, ty };
}

function onMinimapMove(e: MouseEvent) {
  const pos = tileFromMouseEvent(e);
  hoverTile.value = pos ? { x: pos.tx, y: pos.ty } : null;
}

function selectEventOnMap(ev: MinimapEvent) {
  selectedTilePos.value = { x: ev.x, y: ev.y };
  selectedEventId.value = ev.id;
  drawerMode.value = "tile";
  eventDetail.value = null;
  requestEventDetail(ev.id);
  void nextTick(drawMinimap);
}

function onMinimapClick(e: MouseEvent) {
  const pos = tileFromMouseEvent(e);
  const data = minimapData.value;
  if (!pos || !data) return;
  const ev = data.events.find((x) => !x.erased && x.x === pos.tx && x.y === pos.ty);
  if (ev) {
    selectEventOnMap(ev);
  } else {
    selectedTilePos.value = { x: pos.tx, y: pos.ty };
    selectedEventId.value = null;
    eventDetail.value = null;
    drawerMode.value = "tile";
    void nextTick(drawMinimap);
  }
}

function onMinimapDblClick(e: MouseEvent) {
  const pos = tileFromMouseEvent(e);
  const data = minimapData.value;
  if (!pos || !data) return;
  teleportTo(data.map_id, pos.tx, pos.ty);
}

function closeMapDrawer() {
  drawerMode.value = "none";
  void nextTick(drawMinimap);
}

function teleportToDrawerTarget() {
  const mapId = minimapData.value?.map_id || snapshot.value?.map_id || 1;
  if (eventDetail.value) {
    teleportTo(mapId, eventDetail.value.x, eventDetail.value.y);
  } else if (selectedTilePos.value) {
    teleportTo(mapId, selectedTilePos.value.x, selectedTilePos.value.y);
  }
}

function openEventInterpreter(pageIdx: number) {
  interpPageIndex.value = pageIdx;
  mapSubView.value = "interpreter";
}

function runEventPageFrom(pageIdx: number, cmdIdx: number) {
  const d = eventDetail.value;
  if (!d) return;
  void sendCmd({
    type: "runEventFromIndex",
    eventId: d.id,
    pageIndex: pageIdx,
    cmdIndex: cmdIdx,
  });
}

function toggleConditionSwitch(cond: EventConditionInfo) {
  const d = eventDetail.value;
  if (!d) return;
  if (cond.kind === "switch" && cond.id) {
    const nextVal = !cond.current;
    cond.current = nextVal;
    void sendCmd({ type: "setSwitch", id: cond.id, value: nextVal });
    window.setTimeout(() => requestEventDetail(d.id), 320);
  } else if (cond.kind === "selfSwitch" && cond.key) {
    const nextVal = !cond.current;
    cond.current = nextVal;
    d.self_switches[cond.key] = nextVal;
    void sendCmd({ type: "setSelfSwitch", mapId: d.map_id, eventId: d.id, key: cond.key, value: nextVal });
    window.setTimeout(() => requestEventDetail(d.id), 320);
  }
}

function toggleDetailSelfSwitch(key: "A" | "B" | "C" | "D") {
  const d = eventDetail.value;
  if (!d) return;
  const nextVal = !d.self_switches[key];
  d.self_switches[key] = nextVal;
  void sendCmd({ type: "setSelfSwitch", mapId: d.map_id, eventId: d.id, key, value: nextVal });
  window.setTimeout(() => requestEventDetail(d.id), 320);
}

function pad3(n: number): string {
  return String(n).padStart(3, "0");
}

function teleportToCmdTp(tp?: { map_id: number; x: number; y: number } | null) {
  if (!tp) return;
  teleportTo(tp.map_id, tp.x, tp.y);
}

function mapEventTriggerLabel(t: number): string {
  if (t === 0) return "按键触发";
  if (t === 1) return "玩家接触";
  if (t === 2) return "事件接触";
  if (t === 3) return "自动执行";
  if (t === 4) return "并行处理";
  return "无激活页";
}

function requestCommonEvents() {
  const rid = ++reqSeq;
  void sendCmd({ type: "queryCommonEvents", reqId: rid, query: ceSearch.value });
}

function inspectEvent(jumpToDebug = false) {
  const rid = ++reqSeq;
  void sendCmd({ type: "inspectCurrentEvent", reqId: rid });
  if (jumpToDebug) activeTab.value = "debug";
}

function runJsEval() {
  if (!jsCode.value.trim()) return;
  const rid = ++reqSeq;
  void sendCmd({ type: "evalJs", reqId: rid, code: jsCode.value });
}

watch(activeTab, (tab) => {
  if (tab === "items" || tab === "armors" || tab === "weapons") {
    itemSearch.value = "";
    requestItems(tab);
  } else if (tab === "switches" || tab === "variables") {
    flagSearch.value = "";
    requestFlags(tab);
  } else if (tab === "maps") {
    if (mapSubView.value === "minimap") requestMinimap();
    else requestMaps();
  } else if (tab === "commonEvents") {
    requestCommonEvents();
  } else if (tab === "translation") {
    void loadTranslationState();
  } else if (tab === "debug") {
    inspectEvent(false);
  }
});

let firstSyncDone = false;
let lastServerGold: number | null = null;
async function pollLive() {
  try {
    const snap = await api.cheatLiveState();
    snapshot.value = snap;

    const nextGold = snap.gold ?? 0;
    if (lastServerGold === null || (!goldFocused.value && nextGold !== lastServerGold)) {
      goldInput.value = String(nextGold);
    }
    lastServerGold = nextGold;
    if (!firstSyncDone && snap.toggles) {
      firstSyncDone = true;
      hpLockValInput.value = String(snap.toggles.hpLockVal ?? 9999);
      mpLockValInput.value = String(snap.toggles.mpLockVal ?? 9999);
      tpLockValInput.value = String(snap.toggles.tpLockVal ?? 100);
      speedRateInput.value = String(snap.toggles.speedRate ?? 3);
      moveSpeedInput.value = String(snap.toggles.moveSpeedAdd ?? 0);
      expRateInput.value = String(snap.toggles.expRate ?? 1);
      fontOffsetInput.value = String(snap.toggles.fontSizeOffset ?? 0);
    }

    if (snap.toast_seq > lastToastSeq && snap.last_toast) {
      lastToastSeq = snap.toast_seq;
      showToast(snap.last_toast);
    }

    if (activeTab.value === "maps" && mapSubView.value === "minimap" && snap.ready) {
      if (snap.map_id > 0 && snap.map_id !== lastMinimapMapId) {
        lastMinimapMapId = snap.map_id;
        requestMinimap();
      } else if (minimapData.value && minimapData.value.map_id === snap.map_id) {
        drawMinimap();
      }
    }

    if (snap.query_result && snap.query_result.req_id > lastProcessedReqId) {
      lastProcessedReqId = snap.query_result.req_id;
      const qr = snap.query_result;
      if (qr.kind === "items") {
        itemTotal.value = qr.total;
        itemRows.value = qr.rows.map((r) => ({
          id: Number(r.id ?? 0),
          name: String(r.name ?? ""),
          count: Number(r.count ?? 0),
          price: Number(r.price ?? 0),
          desc: String(r.desc ?? ""),
        }));
        const d: Record<number, string> = {};
        for (const r of itemRows.value) d[r.id] = String(r.count);
        itemDraft.value = d;
      } else if (qr.kind === "flags") {
        flagTotal.value = qr.total;
        flagRows.value = qr.rows.map((r) => ({
          id: Number(r.id ?? 0),
          name: String(r.name ?? ""),
          value: r.value,
          locked: !!r.locked,
        }));
        const vd: Record<number, string> = {};
        for (const r of flagRows.value) vd[r.id] = String(r.value ?? 0);
        varDraft.value = vd;
      } else if (qr.kind === "minimap") {
        const raw = qr.rows[0] as Record<string, unknown> | undefined;
        if (raw) {
          const evs = Array.isArray(raw.events) ? (raw.events as MinimapEvent[]) : [];
          minimapData.value = {
            map_id: Number(raw.map_id ?? 0),
            map_name: String(raw.map_name ?? ""),
            width: Number(raw.width ?? 0),
            height: Number(raw.height ?? 0),
            grid: String(raw.grid ?? ""),
            events: evs,
          };
          if (lastMinimapMapId !== minimapData.value.map_id) {
            drawerMode.value = "none";
            selectedEventId.value = null;
            selectedTilePos.value = null;
            eventDetail.value = null;
            if (mapSubView.value === "interpreter") mapSubView.value = "minimap";
          }
          lastMinimapMapId = minimapData.value.map_id;
          if (snap.map_id > 0) {
            tpMapId.value = String(snap.map_id);
            tpX.value = String(snap.player_x);
            tpY.value = String(snap.player_y);
          }
          void nextTick(drawMinimap);
        }
      } else if (qr.kind === "eventDetail") {
        eventDetailLoading.value = false;
        const raw = qr.rows[0] as unknown as EventDetailData | undefined;
        eventDetail.value = raw ?? null;
      } else if (qr.kind === "maps") {
        mapTotal.value = qr.total;
        mapRows.value = qr.rows.map((r) => ({
          id: Number(r.id ?? 0),
          name: String(r.name ?? ""),
          parent_id: Number(r.parent_id ?? 0),
        }));
        mapEvents.value = qr.map_events ?? [];
        if (snap.map_id > 0) {
          tpMapId.value = String(snap.map_id);
          tpX.value = String(snap.player_x);
          tpY.value = String(snap.player_y);
        }
      } else if (qr.kind === "commonEvents") {
        ceTotal.value = qr.total;
        ceRows.value = qr.rows.map((r) => ({
          id: Number(r.id ?? 0),
          name: String(r.name ?? ""),
          trigger: Number(r.trigger ?? 0),
          switch_id: Number(r.switch_id ?? 0),
        }));
      } else if (qr.kind === "eventInfo") {
        eventInfo.value = qr.rows[0] ?? null;
      } else if (qr.kind === "evalResult") {
        const row = qr.rows[0] ?? {};
        jsOk.value = !!row.ok;
        jsOutput.value = String(row.output ?? "");
      }
    }
  } catch {
    // Ignore transient poll errors while closing
  }
}

// --- Window controls ---
function toggleTheme() {
  theme.value = theme.value === "teal" ? "dark" : "teal";
  localStorage.setItem("saku_cheat_theme", theme.value);
  void nextTick(drawMinimap);
}

async function togglePin() {
  pinned.value = !pinned.value;
  try {
    await appWin.setAlwaysOnTop(pinned.value);
    showToast(pinned.value ? "已开启窗口置顶" : "已取消窗口置顶");
  } catch (err) {
    showToast(errorText(err));
  }
}

async function toggleCompact() {
  const next = !compact.value;
  compact.value = next;
  try {
    await api.cheatSetWindowCompact(next);
  } catch (err) {
    showToast(errorText(err));
  }
}

async function minimizeWindow() {
  try {
    await appWin.minimize();
  } catch {
    // ignore
  }
}

async function closeWindow() {
  try {
    await appWin.close();
  } catch {
    window.close();
  }
}

// --- Home & Backup actions ---
function applyGold() {
  const n = parseInt(goldInput.value, 10);
  if (!Number.isFinite(n)) return;
  void sendCmd({ type: "setGold", value: n });
}

function toggleGoldLock() {
  const locked = locks.value.gold !== null && locks.value.gold !== undefined;
  const val = parseInt(goldInput.value, 10);
  void sendCmd({
    type: "setLock",
    kind: "gold",
    enabled: !locked,
    value: Number.isFinite(val) ? val : snapshot.value?.gold ?? 0,
  });
}

async function backupSavesNow() {
  try {
    const res = await api.cheatBackupSaves();
    showToast(`已备份 ${res.file_count} 个存档文件`);
  } catch (err) {
    showToast(errorText(err));
  }
}

async function openSaveDir(backups: boolean) {
  try {
    await api.cheatOpenSaveDir(backups);
  } catch (err) {
    showToast(errorText(err));
  }
}

function applySpeedRate(rate?: number) {
  const val = rate ?? parseInt(speedRateInput.value, 10);
  if (!Number.isFinite(val)) return;
  const clamped = Math.max(1, Math.min(20, val));
  speedRateInput.value = String(clamped);
  setToggle("speedRate", clamped);
}

// --- Item / Flag / Actor / Map helpers ---
function currentItemSubTab(): "items" | "armors" | "weapons" {
  if (activeTab.value === "armors" || activeTab.value === "weapons") return activeTab.value;
  return "items";
}

function currentFlagSubTab(): "switches" | "variables" {
  return activeTab.value === "variables" ? "variables" : "switches";
}

function clearItemCount(id: number) {
  const sub = currentItemSubTab();
  void sendCmd({ type: "setItemCount", subTab: sub, id, count: 0 });
  window.setTimeout(() => requestItems(sub), 300);
}

function gainItem(id: number, delta: number) {
  const sub = currentItemSubTab();
  void sendCmd({ type: "gainItem", subTab: sub, id, delta });
  window.setTimeout(() => requestItems(sub), 300);
}

function setItemCount(id: number) {
  const sub = currentItemSubTab();
  const count = parseInt(itemDraft.value[id] ?? "0", 10);
  if (!Number.isFinite(count) || count < 0) return;
  void sendCmd({ type: "setItemCount", subTab: sub, id, count });
  window.setTimeout(() => requestItems(sub), 300);
}

function gainAllFilteredItems(delta: number) {
  const sub = currentItemSubTab();
  void sendCmd({ type: "gainAllFilteredItems", subTab: sub, query: itemSearch.value, delta });
  window.setTimeout(() => requestItems(sub), 360);
}

function toggleSwitchVal(id: number, currentVal: unknown) {
  void sendCmd({ type: "setSwitch", id, value: !currentVal });
  window.setTimeout(() => requestFlags("switches"), 300);
}

function toggleSwitchLock(id: number, currentVal: unknown, currentlyLocked: boolean) {
  void sendCmd({ type: "setLock", kind: "switch", id, enabled: !currentlyLocked, value: !!currentVal });
  window.setTimeout(() => requestFlags("switches"), 300);
}

function applyVariableVal(id: number) {
  void sendCmd({ type: "setVariable", id, value: varDraft.value[id] ?? "0" });
  window.setTimeout(() => requestFlags("variables"), 300);
}

function toggleVariableLock(id: number, currentlyLocked: boolean) {
  void sendCmd({
    type: "setLock",
    kind: "variable",
    id,
    enabled: !currentlyLocked,
    value: varDraft.value[id] ?? "0",
  });
  window.setTimeout(() => requestFlags("variables"), 300);
}

function setActorLevel() {
  if (!selectedActor.value) return;
  const lv = parseInt(levelInput.value, 10);
  if (!Number.isFinite(lv) || lv < 1) return;
  void sendCmd({ type: "setActorLevel", actorId: selectedActor.value.id, level: lv });
}

function setActorExp() {
  if (!selectedActor.value) return;
  const ex = parseInt(expInput.value, 10);
  if (!Number.isFinite(ex) || ex < 0) return;
  void sendCmd({ type: "setActorExp", actorId: selectedActor.value.id, exp: ex });
}

function setActorParam(idx: number) {
  if (!selectedActor.value) return;
  const val = parseInt(paramDraft.value[idx] ?? "0", 10);
  if (!Number.isFinite(val)) return;
  void sendCmd({ type: "setActorParam", actorId: selectedActor.value.id, paramIndex: idx, value: val });
}

function teleportTo(mapId: number, x: number, y: number) {
  void sendCmd({ type: "teleportMap", mapId, x, y });
}

function teleportCustom() {
  teleportTo(
    parseInt(tpMapId.value, 10) || snapshot.value?.map_id || 1,
    parseInt(tpX.value, 10) || 1,
    parseInt(tpY.value, 10) || 1,
  );
}

function triggerLabel(t: number): string {
  if (t === 1) return "自动执行";
  if (t === 2) return "并行处理";
  return "手动调用";
}

// --- Live Translation Tab Helpers (Play + Translate + Auto Hot-Load) ---
const activeGameId = computed<number | null>(() => snapshot.value?.game_id ?? null);
const trRunning = computed<boolean>(() => !!trJob.value?.running);
const trTotal = computed<number>(() => trJob.value?.total || trStatus.value?.total || 0);
const trTranslated = computed<number>(() =>
  trJob.value && trJob.value.total > 0 ? trJob.value.translated : trStatus.value?.translated || 0,
);
const trPending = computed<number>(() =>
  trJob.value && trJob.value.total > 0 ? trJob.value.pending : trStatus.value?.pending || 0,
);
const trPercent = computed<number>(() =>
  trTotal.value > 0 ? Math.min(100, Math.round((trTranslated.value / trTotal.value) * 100)) : 0,
);

function reloadGameTranslations(silent = false) {
  void sendCmd({ type: "reloadTranslation", silent });
}

function stopTrJobPolling() {
  if (trJobTimer !== null) {
    window.clearInterval(trJobTimer);
    trJobTimer = null;
  }
}

async function pollTrJobOnce() {
  const gid = activeGameId.value;
  if (!gid) return;
  try {
    const snap = await api.translationJobStatus(gid);
    trJob.value = snap;

    // Auto hot-load into running game periodically while translating
    if (snap.running && snap.translated - trLastHotLoadedCount >= 500) {
      trLastHotLoadedCount = snap.translated;
      reloadGameTranslations(true);
    }

    if (!snap.running) {
      stopTrJobPolling();
      trStatus.value = await api.translationStatus(gid);
      if (trWasRunning) {
        trWasRunning = false;
        if (snap.error) {
          showToast(`翻译中断：${snap.error}`);
        } else {
          trLastHotLoadedCount = snap.translated;
          reloadGameTranslations(false);
          if (snap.cancelled) {
            showToast(`已停止翻译并热载入已译 ${snap.translated} 条`);
          } else {
            showToast(`翻译完成（${snap.translated}/${snap.total}），已自动热载入游戏`);
          }
        }
      }
    }
  } catch {
    // ignore transient poll error
  }
}

function ensureTrJobPolling() {
  if (trJobTimer !== null) return;
  trJobTimer = window.setInterval(() => {
    void pollTrJobOnce();
  }, 600);
}

async function loadTranslationState() {
  try {
    const cfg = await api.translationGetConfig();
    trConfig.value = cfg;
  } catch (err) {
    showToast(errorText(err));
  }
  const gid = activeGameId.value;
  if (!gid) return;
  trLoadedForGameId = gid;
  try {
    const [st, job] = await Promise.all([
      api.translationStatus(gid),
      api.translationJobStatus(gid),
    ]);
    trStatus.value = st;
    trJob.value = job;
    trLastHotLoadedCount = st.translated;
    if (st.total > 0) {
      void searchTrEntries();
    }
    if (job.running) {
      trWasRunning = true;
      ensureTrJobPolling();
    }
  } catch (err) {
    showToast(errorText(err));
  }
}

watch(activeGameId, (gid) => {
  if (gid && gid !== trLoadedForGameId && activeTab.value === "translation") {
    void loadTranslationState();
  }
});

async function saveTrConfig() {
  trBusy.value = true;
  try {
    trConfig.value = await api.translationSetConfig(trConfig.value);
    const gid = activeGameId.value;
    if (gid) trStatus.value = await api.translationStatus(gid);
    showToast("翻译配置已保存");
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function testTrChannel() {
  trBusy.value = true;
  trTestMsg.value = "测试中...";
  try {
    const saved = await api.translationSetConfig(trConfig.value);
    trConfig.value = saved;
    const msg = await api.translationTest(saved);
    trTestMsg.value = msg;
    showToast("翻译通道测试成功");
  } catch (err) {
    trTestMsg.value = errorText(err);
    showToast(trTestMsg.value);
  } finally {
    trBusy.value = false;
  }
}

async function detectLocalModels() {
  trBusy.value = true;
  try {
    const list = await api.translationListLocalModels(trConfig.value.local_base_url);
    trLocalModels.value = list;
    showToast(list.length ? `检测到 ${list.length} 个本地模型` : "未检测到本地模型");
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function startOneClickLiveTranslate() {
  const gid = activeGameId.value;
  if (!gid) {
    showToast("请先从 SakuGame 启动一款 RPG Maker MV/MZ 游戏");
    return;
  }
  trBusy.value = true;
  try {
    trConfig.value = await api.translationSetConfig(trConfig.value);
    let st = await api.translationStatus(gid);
    trStatus.value = st;
    if (!st.supported) {
      showToast("当前游戏暂不支持 MV/MZ 文本翻译");
      return;
    }
    if (st.total === 0) {
      showToast("正在扫描游戏文本...");
      st = await api.translationExtract(gid);
      trStatus.value = st;
    }
    if (st.pending === 0 && st.translated > 0) {
      reloadGameTranslations(false);
      showToast(`全部 ${st.translated} 条已译完，已热载入游戏`);
      return;
    }
    trLastHotLoadedCount = st.translated;
    trWasRunning = true;
    const job = await api.translationStartJob(gid);
    trJob.value = job;
    ensureTrJobPolling();
    showToast("后台极速翻译已启动，可继续正常游玩，译完将自动热载入");
  } catch (err) {
    trWasRunning = false;
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function rescanTrText() {
  const gid = activeGameId.value;
  if (!gid) return;
  trBusy.value = true;
  try {
    const st = await api.translationExtract(gid);
    trStatus.value = st;
    showToast(`扫描完成：共 ${st.total} 条（已译 ${st.translated} / 待译 ${st.pending}）`);
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function stopTrJob() {
  try {
    await api.translationStopJob();
    showToast("正在停止并保存已译内容...");
  } catch (err) {
    showToast(errorText(err));
  }
}

async function importMtoolLive() {
  const gid = activeGameId.value;
  if (!gid) {
    showToast("请先启动一款 MV/MZ 游戏");
    return;
  }
  const picked = await openDialog({
    title: "选择 MTool 翻译文件 (ManualTransFile.json / Tradata.json)",
    filters: [{ name: "JSON", extensions: ["json"] }],
  });
  if (!picked || Array.isArray(picked)) return;
  trBusy.value = true;
  try {
    if (!trStatus.value || trStatus.value.total === 0) {
      trStatus.value = await api.translationExtract(gid);
    }
    const res = await api.translationImportMtool(gid, picked, trOverwriteMtool.value);
    trStatus.value = res.status;
    reloadGameTranslations(false);
    showToast(`导入成功：命中 ${res.matched} 条（更新 ${res.updated}），已热载入游戏`);
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function exportMtoolLive() {
  const gid = activeGameId.value;
  if (!gid) return;
  const picked = await saveDialog({
    title: "导出 MTool 翻译文件",
    defaultPath: "ManualTransFile.json",
    filters: [{ name: "JSON", extensions: ["json"] }],
  });
  if (!picked) return;
  trBusy.value = true;
  try {
    const res = await api.translationExportMtool(gid, picked);
    showToast(`已导出 ${res.exported} 条译文到 ${res.file}`);
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function applyTrToDisk() {
  const gid = activeGameId.value;
  if (!gid) return;
  trBusy.value = true;
  try {
    trStatus.value = await api.translationApply(gid);
    showToast("已永久写入游戏数据文件（原始文件已备份）");
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

async function restoreTrDisk() {
  const gid = activeGameId.value;
  if (!gid) return;
  trBusy.value = true;
  try {
    trStatus.value = await api.translationRestore(gid);
    showToast("已还原游戏原始数据文件");
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trBusy.value = false;
  }
}

function applyOnlinePreset(url: string, model: string) {
  trConfig.value.online_base_url = url;
  trConfig.value.online_model = model;
}

async function loadCheatConfig() {
  try {
    cheatCfg.value = await api.cheatGetConfig();
  } catch {
    // keep defaults
  }
}

async function updateLifecycleFlag(
  key: "auto_open_on_launch" | "auto_minimize_main" | "auto_close_cheat_on_exit",
  val: boolean,
) {
  cheatCfg.value = { ...cheatCfg.value, [key]: val };
  try {
    cheatCfg.value = await api.cheatSaveConfig(cheatCfg.value);
    showToast("窗口与启动选项已保存");
  } catch (err) {
    showToast(errorText(err));
  }
}

async function searchTrEntries() {
  const gid = activeGameId.value;
  if (!gid) {
    trEntryRows.value = [];
    trEntryTotal.value = 0;
    return;
  }
  trEntryLoading.value = true;
  try {
    const res = await api.translationSearchEntries(
      gid,
      trEntryQuery.value,
      trEntryUntranslatedOnly.value,
      80,
    );
    trEntryTotal.value = res.total;
    trEntryRows.value = res.rows;
    const d: Record<number, string> = {};
    for (const r of res.rows) d[r.index] = r.target;
    trEntryDraft.value = d;
  } catch (err) {
    showToast(errorText(err));
  } finally {
    trEntryLoading.value = false;
  }
}

async function saveTrEntry(row: TranslationEntryView) {
  const gid = activeGameId.value;
  if (!gid) return;
  const nextTarget = trEntryDraft.value[row.index] ?? "";
  try {
    const st = await api.translationUpdateEntry(
      gid,
      row.index,
      nextTarget,
      trEntrySyncSame.value,
    );
    trStatus.value = st;
    row.target = nextTarget;
    if (trEntrySyncSame.value) {
      for (const r of trEntryRows.value) {
        if (r.source === row.source) {
          r.target = nextTarget;
          trEntryDraft.value[r.index] = nextTarget;
        }
      }
    }
    reloadGameTranslations(true);
    showToast("译文已保存至记忆库并热载入游戏");
  } catch (err) {
    showToast(errorText(err));
  }
}

onMounted(() => {
  void loadCheatConfig();
  void pollLive();
  pollTimer = window.setInterval(pollLive, 400);
});

onBeforeUnmount(() => {
  if (pollTimer !== null) window.clearInterval(pollTimer);
  if (toastTimer !== null) window.clearTimeout(toastTimer);
  stopTrJobPolling();
});
</script>

<template>
  <!-- 化小悬浮胶囊形态（全桌面自由拖动，位于游戏窗口外） -->
  <div v-if="compact" class="pill-shell" :class="`theme-${theme}`" data-tauri-drag-region>
    <span class="pill-dot" :class="{ online: connected }"></span>
    <span class="pill-name" data-tauri-drag-region>Saku 修改器</span>
    <span v-if="activeSpeed > 1" class="pill-speed">⚡{{ activeSpeed }}x</span>
    <button
      type="button"
      class="pill-btn"
      data-tauri-drag-region="false"
      title="展开 MTool 风格修改器"
      @click="toggleCompact"
    >
      展开
    </button>
  </div>

  <!-- 展开形态：MTool 风格宽屏多标签独立修改器窗口 -->
  <div v-else class="mt-window" :class="`theme-${theme}`">
    <!-- 顶部经典标题栏 -->
    <header class="mt-titlebar" data-tauri-drag-region>
      <div class="mt-title-left" data-tauri-drag-region>
        <span class="mt-brand-icon" data-tauri-drag-region>⚙</span>
        <span class="mt-title-text" data-tauri-drag-region>
          Saku 修改器 - {{ activeTabLabel }} - {{ gameTitle }}
        </span>
        <span v-if="snapshot?.engine" class="mt-conn-chip" data-tauri-drag-region>
          {{ snapshot.engine === "vxace" ? "VX ACE" : snapshot.engine.toUpperCase() }}
        </span>
        <span class="mt-conn-chip" :class="{ online: connected, ready }">
          {{ ready ? "已就绪" : connected ? "标题页" : "未连接" }}
        </span>
        <span v-if="activeSpeed > 1" class="mt-speed-chip">⚡{{ activeSpeed }}x</span>
      </div>
      <div class="mt-title-actions" data-tauri-drag-region="false">
        <button
          type="button"
          class="tb-btn"
          :title="theme === 'teal' ? '切换深色主题' : '切换经典海蓝主题'"
          @click="toggleTheme"
        >
          {{ theme === "teal" ? "暗夜" : "海蓝" }}
        </button>
        <button
          type="button"
          class="tb-btn"
          :class="{ active: pinned }"
          title="切换窗口置顶"
          @click="togglePin"
        >
          {{ pinned ? "已置顶" : "置顶" }}
        </button>
        <button type="button" class="tb-btn" title="缩成悬浮胶囊" @click="toggleCompact">
          化小
        </button>
        <button type="button" class="tb-icon-btn" title="最小化到任务栏" @click="minimizeWindow">
          —
        </button>
        <button type="button" class="tb-icon-btn close" title="关闭修改器窗口" @click="closeWindow">
          ✕
        </button>
      </div>
    </header>

    <!-- 顶部单排扁平标签栏（MTool 样式） -->
    <nav class="mt-tabs">
      <button
        v-for="tab in TABS"
        :key="tab.key"
        type="button"
        class="mt-tab"
        :class="{ active: activeTab === tab.key }"
        @click="activeTab = tab.key"
      >
        {{ tab.label }}
        <span v-if="tab.key === 'locks' && totalLockCount > 0" class="tab-badge">
          {{ totalLockCount }}
        </span>
      </button>
    </nav>

    <!-- 主内容区域 -->
    <main class="mt-body">
      <!-- ==================== Tab 1: 主页（一屏直出，对照 MTool 布局） ==================== -->
      <div v-if="activeTab === 'home'" class="home-layout">
        <!-- Row 1: 金币 + 查看当前事件 + 存档备份 -->
        <div class="mt-row">
          <span class="row-label strong">G</span>
          <input
            v-model="goldInput"
            type="number"
            class="mt-input w-gold"
            @focus="goldFocused = true"
            @blur="goldFocused = false"
            @keydown.enter="applyGold"
          />
          <button type="button" class="mt-btn" @click="applyGold">修改</button>
          <button
            type="button"
            class="mt-btn"
            :class="{ 'btn-locked': locks.gold !== null && locks.gold !== undefined }"
            @click="toggleGoldLock"
          >
            {{ locks.gold !== null && locks.gold !== undefined ? "已锁G" : "锁G" }}
          </button>
          <button type="button" class="mt-btn" @click="inspectEvent(true)">查看当前事件</button>
          <span class="row-sep"></span>
          <span class="row-label">存档备份:</span>
          <button type="button" class="mt-btn" @click="backupSavesNow">立即备份存档</button>
          <button type="button" class="mt-btn" @click="openSaveDir(true)">打开存档备份库</button>
          <button type="button" class="mt-btn" @click="openSaveDir(false)">打开存档目录</button>
        </div>

        <!-- Row 2: 启用勾选行 -->
        <div class="mt-row mt-row-wrap">
          <span class="row-label">启用:</span>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.noClip ?? false"
              @change="setToggle('noClip', ($event.target as HTMLInputElement).checked)"
            />
            穿墙
          </label>
          <label class="mt-chk" title="开启后在地图上左键点击任意位置直接瞬移">
            <input
              type="checkbox"
              :checked="toggles?.clickTeleport ?? false"
              @change="setToggle('clickTeleport', ($event.target as HTMLInputElement).checked)"
            />
            点击传送
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.encounterEnabled ?? true"
              @change="setToggle('encounterEnabled', ($event.target as HTMLInputElement).checked)"
            />
            遇敌
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.menuEnabled ?? true"
              @change="setToggle('menuEnabled', ($event.target as HTMLInputElement).checked)"
            />
            菜单
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.saveEnabled ?? true"
              @change="setToggle('saveEnabled', ($event.target as HTMLInputElement).checked)"
            />
            保存
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.formationEnabled ?? true"
              @change="setToggle('formationEnabled', ($event.target as HTMLInputElement).checked)"
            />
            整队
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.showFollowers ?? true"
              @change="setToggle('showFollowers', ($event.target as HTMLInputElement).checked)"
            />
            显示跟随者
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.alwaysDash ?? false"
              @change="setToggle('alwaysDash', ($event.target as HTMLInputElement).checked)"
            />
            总是冲刺
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.unlockEquip ?? false"
              @change="setToggle('unlockEquip', ($event.target as HTMLInputElement).checked)"
            />
            解锁装备槽
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.unlockChoices ?? false"
              @change="setToggle('unlockChoices', ($event.target as HTMLInputElement).checked)"
            />
            解锁选项
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.touchMove ?? true"
              @change="setToggle('touchMove', ($event.target as HTMLInputElement).checked)"
            />
            点击移动
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.oneHitKill ?? false"
              @change="setToggle('oneHitKill', ($event.target as HTMLInputElement).checked)"
            />
            一击必杀
          </label>
        </div>

        <!-- Row 3: 场景管理器.push -->
        <div class="mt-row mt-row-wrap">
          <span class="row-label">场景管理器.push:</span>
          <button
            v-for="sc in SCENE_BUTTONS"
            :key="sc.key"
            type="button"
            class="mt-btn"
            @click="sendCmd({ type: 'pushScene', scene: sc.key })"
          >
            {{ sc.label }}
          </button>
        </div>

        <!-- Row 4: 修复错误 -->
        <div class="mt-row mt-row-wrap">
          <span class="row-label">修复错误:</span>
          <button
            v-for="fb in FIX_BUTTONS"
            :key="fb.cmd"
            type="button"
            class="mt-btn"
            @click="sendCmd({ type: fb.cmd })"
          >
            {{ fb.label }}
          </button>
        </div>

        <!-- Row 5: 上帝模式设置（HP / MP / TP 独立锁定表） -->
        <div class="god-box">
          <div class="god-title">上帝模式设置</div>
          <div class="god-grid">
            <div class="god-row">
              <span class="god-stat">HP / HP</span>
              <label class="mt-chk">
                <input
                  type="checkbox"
                  :checked="toggles?.hpLock ?? false"
                  @change="setToggle('hpLock', ($event.target as HTMLInputElement).checked)"
                />
                锁定
              </label>
              <span class="god-val-label">锁定值:</span>
              <input
                v-model="hpLockValInput"
                type="number"
                class="mt-input w-lock"
                @change="setToggle('hpLockVal', parseInt(hpLockValInput, 10) || 9999)"
              />
              <label class="mt-chk">
                <input
                  type="checkbox"
                  :checked="toggles?.hpLockMax ?? true"
                  @change="setToggle('hpLockMax', ($event.target as HTMLInputElement).checked)"
                />
                最大
              </label>
            </div>

            <div class="god-row">
              <span class="god-stat">MP / MP</span>
              <label class="mt-chk">
                <input
                  type="checkbox"
                  :checked="toggles?.mpLock ?? false"
                  @change="setToggle('mpLock', ($event.target as HTMLInputElement).checked)"
                />
                锁定
              </label>
              <span class="god-val-label">锁定值:</span>
              <input
                v-model="mpLockValInput"
                type="number"
                class="mt-input w-lock"
                @change="setToggle('mpLockVal', parseInt(mpLockValInput, 10) || 9999)"
              />
              <label class="mt-chk">
                <input
                  type="checkbox"
                  :checked="toggles?.mpLockMax ?? true"
                  @change="setToggle('mpLockMax', ($event.target as HTMLInputElement).checked)"
                />
                最大
              </label>
            </div>

            <div class="god-row">
              <span class="god-stat">TP / TP</span>
              <label class="mt-chk">
                <input
                  type="checkbox"
                  :checked="toggles?.tpLock ?? false"
                  @change="setToggle('tpLock', ($event.target as HTMLInputElement).checked)"
                />
                锁定
              </label>
              <span class="god-val-label">锁定值:</span>
              <input
                v-model="tpLockValInput"
                type="number"
                class="mt-input w-lock"
                @change="setToggle('tpLockVal', parseInt(tpLockValInput, 10) || 100)"
              />
              <label class="mt-chk">
                <input
                  type="checkbox"
                  :checked="toggles?.tpLockMax ?? true"
                  @change="setToggle('tpLockMax', ($event.target as HTMLInputElement).checked)"
                />
                最大
              </label>
            </div>
          </div>
        </div>

        <!-- Row 6: 战斗快捷 -->
        <div class="mt-row mt-row-wrap">
          <span class="row-label">战斗快捷:</span>
          <button
            v-for="bb in BATTLE_BUTTONS"
            :key="bb.cmd"
            type="button"
            class="mt-btn"
            @click="sendCmd({ type: bb.cmd })"
          >
            {{ bb.label }}
          </button>
        </div>

        <!-- Row 7: 加速倍率 + 左 Ctrl 加速 + 移速 + 经验倍率 -->
        <div class="mt-row mt-row-wrap">
          <span class="row-label">加速倍率:</span>
          <input
            v-model="speedRateInput"
            type="number"
            min="1"
            max="20"
            class="mt-input w-tiny"
            @change="applySpeedRate()"
          />
          <button
            v-for="r in [2, 3, 5, 10]"
            :key="r"
            type="button"
            class="mt-btn mini"
            :class="{ 'btn-active': (toggles?.speedRate ?? 3) === r }"
            @click="applySpeedRate(r)"
          >
            {{ r }}x
          </button>
          <label class="mt-chk" title="按住键盘左下角 Ctrl 键即时加速，松开恢复原速">
            <input
              type="checkbox"
              :checked="toggles?.ctrlSpeedup ?? true"
              @change="setToggle('ctrlSpeedup', ($event.target as HTMLInputElement).checked)"
            />
            左 Ctrl 按住加速
          </label>
          <label class="mt-chk">
            <input
              type="checkbox"
              :checked="toggles?.alwaysSpeed ?? false"
              @change="setToggle('alwaysSpeed', ($event.target as HTMLInputElement).checked)"
            />
            总是加速
          </label>
          <span class="row-label">移动速度增加:</span>
          <input
            v-model="moveSpeedInput"
            type="number"
            step="0.5"
            min="-2"
            max="5"
            class="mt-input w-tiny"
            @change="setToggle('moveSpeedAdd', parseFloat(moveSpeedInput) || 0)"
          />
          <span class="row-label">经验倍率:</span>
          <input
            v-model="expRateInput"
            type="number"
            step="0.5"
            min="0"
            max="100"
            class="mt-input w-tiny"
            @change="setToggle('expRate', parseFloat(expRateInput) || 1)"
          />
        </div>

        <!-- Row 7.5: 窗口与启动生命周期选项 -->
        <div class="mt-row mt-row-wrap">
          <span class="row-label">窗口选项:</span>
          <label class="mt-chk" title="从 SakuGame 启动 RPG Maker MV/MZ 游戏时自动弹出修改器">
            <input
              type="checkbox"
              :checked="cheatCfg.auto_open_on_launch"
              @change="
                updateLifecycleFlag(
                  'auto_open_on_launch',
                  ($event.target as HTMLInputElement).checked,
                )
              "
            />
            开游自动弹出修改器
          </label>
          <label class="mt-chk" title="游戏启动运行后自动最小化 SakuGame 主窗，关游后自动恢复">
            <input
              type="checkbox"
              :checked="cheatCfg.auto_minimize_main"
              @change="
                updateLifecycleFlag(
                  'auto_minimize_main',
                  ($event.target as HTMLInputElement).checked,
                )
              "
            />
            开游自动最小化主窗(关游恢复)
          </label>
          <label class="mt-chk" title="所有游戏退出后自动关闭独立修改器窗口">
            <input
              type="checkbox"
              :checked="cheatCfg.auto_close_cheat_on_exit"
              @change="
                updateLifecycleFlag(
                  'auto_close_cheat_on_exit',
                  ($event.target as HTMLInputElement).checked,
                )
              "
            />
            关游自动关闭修改器
          </label>
        </div>

        <!-- Row 8: 字体 & 调试快捷 & 实时坐标 -->
        <div class="mt-row mt-row-wrap mt-row-footer">
          <span class="row-label">字体大小调整:</span>
          <input
            v-model="fontOffsetInput"
            type="number"
            min="-10"
            max="12"
            class="mt-input w-tiny"
            @change="setToggle('fontSizeOffset', parseInt(fontOffsetInput, 10) || 0)"
          />
          <button type="button" class="mt-btn" @click="sendCmd({ type: 'openDevTools' })">
            开发者控制台
          </button>
          <button type="button" class="mt-btn" @click="sendCmd({ type: 'resetBgm' })">
            初始化BGM播放器
          </button>
          <span class="loc-readout">
            <template v-if="ready">
              地图 #{{ snapshot?.map_id }} {{ snapshot?.map_name || "—" }} ({{ snapshot?.player_x }},
              {{ snapshot?.player_y }}) · {{ snapshot?.scene_name || "Scene" }}
            </template>
            <template v-else-if="connected">
              已连接游戏（{{ snapshot?.scene_name || "标题页" }}），进入存档后全部功能生效
            </template>
            <template v-else>
              等待游戏接入（桥接端口 {{ snapshot?.bridge_port || "—" }}），从 SakuGame 启动 MV/MZ 游戏将自动连入
            </template>
          </span>
        </div>
      </div>

      <!-- ==================== Tabs 2/3/4: 物品 / 防具 / 武器 ==================== -->
      <div
        v-else-if="activeTab === 'items' || activeTab === 'armors' || activeTab === 'weapons'"
        class="table-page"
      >
        <div class="toolbar">
          <input
            v-model="itemSearch"
            type="text"
            class="mt-input flex-1"
            :placeholder="`搜索${activeTabLabel}名称、描述或 ID...`"
            @input="requestItems(currentItemSubTab())"
          />
          <label class="mt-chk">
            <input
              v-model="itemOwnedOnly"
              type="checkbox"
              @change="requestItems(currentItemSubTab())"
            />
            仅已拥有
          </label>
          <button type="button" class="mt-btn" @click="requestItems(currentItemSubTab())">
            刷新
          </button>
          <button type="button" class="mt-btn" @click="gainAllFilteredItems(99)">
            当前列表全 +99
          </button>
          <span class="count-hint">共 {{ itemTotal }} 项</span>
        </div>
        <div class="data-scroll">
          <table class="mt-table">
            <thead>
              <tr>
                <th style="width: 58px">ID</th>
                <th style="width: 210px">名称</th>
                <th>说明</th>
                <th style="width: 118px">数量</th>
                <th style="width: 175px">快捷操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in itemRows" :key="row.id">
                <td class="mono">#{{ row.id }}</td>
                <td class="cell-name">{{ row.name }}</td>
                <td class="cell-desc">{{ row.desc }}</td>
                <td>
                  <div class="inline-edit">
                    <input
                      v-model="itemDraft[row.id]"
                      type="number"
                      min="0"
                      class="mt-input w-cell"
                      @keydown.enter="setItemCount(row.id)"
                    />
                    <button type="button" class="mt-btn mini" @click="setItemCount(row.id)">
                      设
                    </button>
                  </div>
                </td>
                <td>
                  <div class="btn-group">
                    <button type="button" class="mt-btn mini" @click="gainItem(row.id, 1)">+1</button>
                    <button type="button" class="mt-btn mini" @click="gainItem(row.id, 10)">+10</button>
                    <button type="button" class="mt-btn mini" @click="gainItem(row.id, 99)">+99</button>
                    <button
                      type="button"
                      class="mt-btn mini"
                      @click="clearItemCount(row.id)"
                    >
                      0
                    </button>
                  </div>
                </td>
              </tr>
              <tr v-if="!itemRows.length">
                <td colspan="5" class="empty-cell">
                  {{ ready ? "未匹配到符合条件的条目" : "请先进入游戏存档后点击刷新" }}
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      <!-- ==================== Tabs 5/6: 开关 / 变量 ==================== -->
      <div v-else-if="activeTab === 'switches' || activeTab === 'variables'" class="table-page">
        <div class="toolbar">
          <input
            v-model="flagSearch"
            type="text"
            class="mt-input flex-1"
            :placeholder="`搜索${activeTab === 'switches' ? '开关' : '变量'}名称或 ID...`"
            @input="requestFlags(currentFlagSubTab())"
          />
          <label class="mt-chk">
            <input
              v-model="flagNonZeroOnly"
              type="checkbox"
              @change="requestFlags(currentFlagSubTab())"
            />
            仅非零 / ON
          </label>
          <button type="button" class="mt-btn" @click="requestFlags(currentFlagSubTab())">刷新</button>
          <span class="count-hint">共 {{ flagTotal }} 项（最多显示 300）</span>
        </div>
        <div class="data-scroll">
          <table class="mt-table">
            <thead>
              <tr>
                <th style="width: 68px">ID</th>
                <th>名称</th>
                <th style="width: 240px">当前值 / 修改</th>
                <th style="width: 82px">锁定</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in flagRows" :key="row.id">
                <td class="mono">#{{ row.id }}</td>
                <td class="cell-name">{{ row.name || "(未命名)" }}</td>
                <td>
                  <template v-if="activeTab === 'switches'">
                    <button
                      type="button"
                      class="mt-btn mini"
                      :class="{ 'btn-active': !!row.value }"
                      @click="toggleSwitchVal(row.id, row.value)"
                    >
                      {{ row.value ? "ON (开)" : "OFF (关)" }}
                    </button>
                  </template>
                  <template v-else>
                    <div class="inline-edit">
                      <input
                        v-model="varDraft[row.id]"
                        type="text"
                        class="mt-input w-var"
                        @keydown.enter="applyVariableVal(row.id)"
                      />
                      <button type="button" class="mt-btn mini" @click="applyVariableVal(row.id)">
                        修改
                      </button>
                    </div>
                  </template>
                </td>
                <td>
                  <button
                    type="button"
                    class="mt-btn mini"
                    :class="{ 'btn-locked': row.locked }"
                    @click="
                      activeTab === 'switches'
                        ? toggleSwitchLock(row.id, row.value, row.locked)
                        : toggleVariableLock(row.id, row.locked)
                    "
                  >
                    {{ row.locked ? "已锁" : "锁定" }}
                  </button>
                </td>
              </tr>
              <tr v-if="!flagRows.length">
                <td colspan="4" class="empty-cell">
                  {{ ready ? "未匹配到数据" : "请先进入游戏存档后点击刷新" }}
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      <!-- ==================== Tab 7: 角色 ==================== -->
      <div v-else-if="activeTab === 'actors'" class="split-page">
        <aside class="side-list">
          <div class="side-title">角色列表 ({{ actors.length }})</div>
          <div class="side-scroll">
            <button
              v-for="a in actors"
              :key="a.id"
              type="button"
              class="side-item"
              :class="{ active: selectedActor?.id === a.id }"
              @click="selectedActorId = a.id"
            >
              <span class="mono">#{{ a.id }}</span>
              <span class="side-name">{{ a.name }}</span>
              <span v-if="a.in_party" class="party-tag">队内</span>
            </button>
            <div v-if="!actors.length" class="empty-cell">等待进入存档...</div>
          </div>
        </aside>

        <section v-if="selectedActor" class="actor-panel">
          <div class="mt-row mt-row-wrap">
            <span class="actor-header">
              #{{ selectedActor.id }} {{ selectedActor.name }}
              <small v-if="selectedActor.class_name">({{ selectedActor.class_name }})</small>
            </span>
            <span class="actor-vitals">
              HP {{ selectedActor.hp }}/{{ selectedActor.mhp }} · MP {{ selectedActor.mp }}/{{
                selectedActor.mmp
              }}
              · TP {{ selectedActor.tp ?? 0 }}
            </span>
            <button
              type="button"
              class="mt-btn"
              @click="sendCmd({ type: 'healActor', actorId: selectedActor.id })"
            >
              回满状态
            </button>
            <button
              type="button"
              class="mt-btn"
              @click="sendCmd({ type: 'clearActorStates', actorId: selectedActor.id })"
            >
              清除异常
            </button>
            <button
              type="button"
              class="mt-btn"
              @click="sendCmd({ type: 'maxActorLevel', actorId: selectedActor.id })"
            >
              满级 ({{ selectedActor.max_level }})
            </button>
            <button
              type="button"
              class="mt-btn"
              @click="sendCmd({ type: 'learnAllSkills', actorId: selectedActor.id })"
            >
              习得全部技能
            </button>
            <button
              type="button"
              class="mt-btn"
              @click="
                sendCmd({
                  type: 'togglePartyMember',
                  actorId: selectedActor.id,
                  inParty: !selectedActor.in_party,
                })
              "
            >
              {{ selectedActor.in_party ? "移出队伍" : "加入队伍" }}
            </button>
          </div>

          <div class="mt-row mt-row-wrap">
            <span class="row-label">等级:</span>
            <input
              v-model="levelInput"
              type="number"
              min="1"
              class="mt-input w-tiny"
              @keydown.enter="setActorLevel"
            />
            <button type="button" class="mt-btn" @click="setActorLevel">设置等级</button>
            <span class="row-sep"></span>
            <span class="row-label">当前经验:</span>
            <input
              v-model="expInput"
              type="number"
              min="0"
              class="mt-input w-gold"
              @keydown.enter="setActorExp"
            />
            <button type="button" class="mt-btn" @click="setActorExp">设置经验</button>
          </div>

          <div class="params-grid">
            <div v-for="(label, idx) in PARAM_NAMES" :key="label" class="param-card">
              <div class="param-head">
                <span>{{ label }}</span>
                <strong class="mono">{{ selectedActor.params[idx] ?? 0 }}</strong>
              </div>
              <div class="param-ctrl">
                <input
                  v-model="paramDraft[idx]"
                  type="number"
                  class="mt-input w-cell"
                  @keydown.enter="setActorParam(idx)"
                />
                <button type="button" class="mt-btn mini" @click="setActorParam(idx)">设</button>
                <button
                  type="button"
                  class="mt-btn mini"
                  @click="
                    sendCmd({
                      type: 'addActorParam',
                      actorId: selectedActor.id,
                      paramIndex: idx,
                      delta: 100,
                    })
                  "
                >
                  +100
                </button>
                <button
                  type="button"
                  class="mt-btn mini"
                  @click="
                    sendCmd({
                      type: 'addActorParam',
                      actorId: selectedActor.id,
                      paramIndex: idx,
                      delta: 999,
                    })
                  "
                >
                  +999
                </button>
              </div>
            </div>
          </div>
        </section>
      </div>

      <!-- ==================== Tab 8: 地图（MTool 地图Ex + 右侧事件抽屉 + 事件解释器 + 全图传送） ==================== -->
      <div v-else-if="activeTab === 'maps'" class="table-page">
        <div class="toolbar">
          <button
            type="button"
            class="mt-btn"
            :class="{ 'btn-active': mapSubView === 'minimap' }"
            @click="
              mapSubView = 'minimap';
              requestMinimap();
            "
          >
            地图Ex
          </button>
          <button
            v-if="eventDetail"
            type="button"
            class="mt-btn"
            :class="{ 'btn-active': mapSubView === 'interpreter' }"
            @click="mapSubView = 'interpreter'"
          >
            事件解释器 (#{{ eventDetail.id }} P{{ interpPageIndex }})
          </button>
          <button
            type="button"
            class="mt-btn"
            :class="{ 'btn-active': mapSubView === 'list' }"
            @click="
              mapSubView = 'list';
              requestMaps();
            "
          >
            全部地图传送
          </button>
          <span class="row-sep"></span>
          <template v-if="mapSubView === 'minimap'">
            <span class="row-label strong">
              ▶ {{ String(minimapData?.map_id || snapshot?.map_id || 0).padStart(4, "0") }}:
              {{ minimapData?.map_name || snapshot?.map_name || "—" }}
              <small v-if="minimapData">({{ minimapData.width }}×{{ minimapData.height }})</small>
            </span>
            <button type="button" class="mt-btn mini" @click="requestMinimap">刷新</button>
            <button
              type="button"
              class="mt-btn mini"
              :class="{ 'btn-active': toggles?.noClip }"
              @click="setToggle('noClip', !(toggles?.noClip ?? false))"
            >
              穿墙
            </button>
          </template>
          <template v-else-if="mapSubView === 'interpreter' && eventDetail">
            <button type="button" class="mt-btn mini" @click="mapSubView = 'minimap'">
              ← 返回地图Ex
            </button>
            <span class="row-label strong">
              #{{ eventDetail.id }} {{ eventDetail.name }} · Page {{ interpPageIndex }}
              (共 {{ interpActivePage?.list_len ?? 0 }} 条)
            </span>
            <button
              type="button"
              class="mt-btn mini btn-active"
              @click="runEventPageFrom(interpPageIndex, 0)"
            >
              从头执行
            </button>
          </template>
          <template v-else>
            <span class="row-label">目标地图ID:</span>
            <input v-model="tpMapId" type="number" min="1" class="mt-input w-tiny" />
            <span class="row-label">X:</span>
            <input v-model="tpX" type="number" min="0" class="mt-input w-tiny" />
            <span class="row-label">Y:</span>
            <input v-model="tpY" type="number" min="0" class="mt-input w-tiny" />
            <button type="button" class="mt-btn btn-active" @click="teleportCustom">立即传送</button>
            <input
              v-model="mapSearch"
              type="text"
              class="mt-input flex-1"
              placeholder="搜索地图名称或 ID..."
              @input="requestMaps"
            />
            <button type="button" class="mt-btn" @click="requestMaps">刷新</button>
          </template>
        </div>

        <!-- 子视图 1: MTool 地图Ex 全幅瓦片迷你地图 + 点击右侧展开事件抽屉 -->
        <div v-if="mapSubView === 'minimap'" class="mapex-shell">
          <div class="mapex-stage">
            <div class="mapex-canvas-scroll">
              <canvas
                v-if="minimapData && minimapData.width > 0"
                ref="minimapCanvas"
                class="minimap-canvas"
                @mousemove="onMinimapMove"
                @mouseleave="hoverTile = null"
                @click="onMinimapClick"
                @dblclick="onMinimapDblClick"
              ></canvas>
              <div v-else class="empty-cell">
                {{ ready ? "正在读取当前地图瓦片，或点击「刷新」..." : "请先进入游戏存档以显示实时迷你地图" }}
              </div>
            </div>

            <!-- 右侧滑出抽屉（MTool 同款：点击事件或格子展开信息，再点事件解释器看指令） -->
            <aside v-if="drawerMode !== 'none'" class="mapex-drawer">
              <template v-if="drawerMode === 'transfers'">
                <div class="drawer-head">
                  <span class="row-label strong">本图传送点列表 ({{ transferEvents.length }})</span>
                  <button type="button" class="mt-btn mini" @click="closeMapDrawer">✕</button>
                </div>
                <div class="drawer-scroll">
                  <div
                    v-for="tev in transferEvents"
                    :key="tev.id"
                    class="transfer-row"
                  >
                    <span class="mono">#{{ tev.id }}</span>
                    <span class="side-name">{{ tev.name }}</span>
                    <span class="ev-coord mono">({{ tev.x }},{{ tev.y }})</span>
                    <button type="button" class="mt-btn mini" @click="selectEventOnMap(tev)">
                      详情
                    </button>
                    <button
                      type="button"
                      class="mt-btn mini btn-active"
                      @click="teleportTo(minimapData?.map_id || snapshot?.map_id || 1, tev.x, tev.y)"
                    >
                      传送
                    </button>
                  </div>
                  <div v-if="!transferEvents.length" class="empty-cell">当前地图未检测到传送点事件</div>
                </div>
              </template>

              <template v-else>
                <div class="drawer-top">
                  <div class="drawer-meta">
                    <div class="drawer-line">
                      Pos: {{ selectedTilePos?.x ?? 0 }},{{ selectedTilePos?.y ?? 0 }}
                    </div>
                    <div class="drawer-line">
                      名称:
                      <strong>{{
                        eventDetail?.name || selectedMinimapEvent?.name || "None"
                      }}</strong>
                    </div>
                    <div class="drawer-line muted">
                      描述: {{ eventDetail?.note || selectedMinimapEvent?.note || "" }}
                    </div>
                  </div>
                  <div class="drawer-actions">
                    <button type="button" class="mt-btn mini" @click="teleportToDrawerTarget">
                      {{ selectedEventId !== null ? "传送至事件" : "传送至此" }}
                    </button>
                    <button
                      type="button"
                      class="mt-btn mini"
                      :class="{ 'btn-active': toggles?.noClip }"
                      @click="setToggle('noClip', !(toggles?.noClip ?? false))"
                    >
                      穿墙
                    </button>
                    <button type="button" class="mt-btn mini" title="收起右侧面板" @click="closeMapDrawer">
                      ✕
                    </button>
                  </div>
                </div>

                <div class="drawer-scroll">
                  <div v-if="selectedEventId === null" class="muted-note">
                    当前坐标无事件（双击地图格子或点击上方「传送至此」可直接瞬移）。
                  </div>
                  <div v-else-if="eventDetailLoading && !eventDetail" class="muted-note">
                    正在读取事件页面与条件...
                  </div>
                  <template v-else-if="eventDetail">
                    <div class="drawer-selfsw">
                      <span class="row-label">独立开关:</span>
                      <button
                        v-for="k in (['A', 'B', 'C', 'D'] as const)"
                        :key="k"
                        type="button"
                        class="mt-btn mini"
                        :class="{ 'btn-active': eventDetail.self_switches[k] }"
                        @click="toggleDetailSelfSwitch(k)"
                      >
                        {{ k }}:{{ eventDetail.self_switches[k] ? "ON" : "OFF" }}
                      </button>
                    </div>

                    <div
                      v-for="pg in eventDetail.pages"
                      :key="pg.page_index"
                      class="page-card"
                    >
                      <div class="page-head">
                        <span class="page-title">
                          Page {{ pg.page_index }}: 事件长度: {{ pg.list_len }}
                        </span>
                        <span v-if="pg.active" class="active-page-badge">当前页</span>
                        <span class="page-trigger">{{ mapEventTriggerLabel(pg.trigger) }}</span>
                        <button
                          type="button"
                          class="mt-btn mini"
                          @click="openEventInterpreter(pg.page_index)"
                        >
                          事件解释器
                        </button>
                        <button
                          type="button"
                          class="mt-btn mini"
                          @click="runEventPageFrom(pg.page_index, 0)"
                        >
                          执行
                        </button>
                      </div>
                      <div class="page-conds">
                        <template v-if="pg.conditions.length">
                          <button
                            v-for="(cond, ci) in pg.conditions"
                            :key="ci"
                            type="button"
                            class="cond-chip"
                            :class="{
                              clickable: cond.kind === 'switch' || cond.kind === 'selfSwitch',
                              on: cond.current === true,
                            }"
                            :title="
                              cond.kind === 'switch' || cond.kind === 'selfSwitch'
                                ? '点击直接切换该开关状态'
                                : ''
                            "
                            @click="toggleConditionSwitch(cond)"
                          >
                            <template v-if="cond.kind === 'switch'">
                              {{ cond.label }}: {{ cond.id }}: {{ cond.name || "(未命名)" }} :
                              {{ cond.current ? "ON" : "OFF" }}
                            </template>
                            <template v-else-if="cond.kind === 'selfSwitch'">
                              {{ cond.label }}: {{ cond.key }} : {{ cond.current ? "ON" : "OFF" }}
                            </template>
                            <template v-else-if="cond.kind === 'variable'">
                              {{ cond.label }}: {{ cond.id }}: {{ cond.name || "(未命名)" }} ≥
                              {{ cond.want }} (当前: {{ cond.current }})
                            </template>
                            <template v-else>
                              {{ cond.label }}: #{{ cond.id }} {{ cond.name || "" }}
                            </template>
                          </button>
                        </template>
                        <span v-else class="muted-note">无触发条件</span>
                      </div>
                    </div>
                  </template>
                </div>
              </template>
            </aside>
          </div>

          <!-- 底部 MTool 经典图例与瓦片大小滑块 -->
          <footer class="mapex-footer">
            <span class="pos-readout mono">
              Pos: {{ hoverTile ? `${hoverTile.x},${hoverTile.y}` : `${snapshot?.player_x ?? 0},${snapshot?.player_y ?? 0}` }}
            </span>
            <button
              type="button"
              class="mt-btn mini"
              :class="{ 'btn-active': drawerMode === 'transfers' }"
              @click="drawerMode = drawerMode === 'transfers' ? 'none' : 'transfers'"
            >
              传送点列表 ({{ transferEvents.length }})
            </button>
            <div class="mapex-legend-right">
              <span class="lg-item"><i class="lg-sq wall"></i>无法通行</span>
              <span class="lg-item"><i class="lg-sq player"></i>你</span>
              <span class="lg-item"><i class="lg-dot normal"></i>事件</span>
              <span class="lg-item"><i class="lg-dot tp-ring"></i>传送点</span>
              <span class="size-ctrl">
                大小:
                <input
                  v-model.number="minimapTilePx"
                  type="range"
                  min="10"
                  max="30"
                  step="1"
                  class="size-slider"
                  @input="drawMinimap"
                />
                <span class="mono">{{ minimapTilePx }}px</span>
              </span>
            </div>
          </footer>
        </div>

        <!-- 子视图 2: MTool 同款「事件解释器」完整指令列表 + 每行 GoTo -->
        <div v-else-if="mapSubView === 'interpreter'" class="interp-list data-scroll">
          <div
            v-for="c in interpActivePage?.commands ?? []"
            :key="c.index"
            class="interp-row"
            :style="{ paddingLeft: `${10 + Math.min(c.indent, 6) * 14}px` }"
          >
            <div class="interp-main">
              <div class="interp-title mono">
                {{ pad3(c.code) }}: {{ c.title }}
              </div>
              <div v-if="c.detail" class="interp-detail mono">{{ c.detail }}</div>
            </div>
            <div class="interp-ops">
              <button
                v-if="c.tp"
                type="button"
                class="mt-btn mini btn-active"
                @click="teleportToCmdTp(c.tp)"
              >
                传送
              </button>
              <button
                type="button"
                class="mt-btn mini"
                @click="runEventPageFrom(interpPageIndex, c.index)"
              >
                GoTo
              </button>
            </div>
          </div>
          <div v-if="!interpActivePage?.commands?.length" class="empty-cell">
            该事件页暂无可执行指令
          </div>
        </div>

        <!-- 子视图 3: 全部地图列表传送 -->
        <div v-else class="maps-split">
          <div class="data-scroll">
            <table class="mt-table">
              <thead>
                <tr>
                  <th style="width: 58px">ID</th>
                  <th>地图名称 (共 {{ mapTotal }})</th>
                  <th style="width: 72px">操作</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="m in mapRows"
                  :key="m.id"
                  :class="{ 'row-highlight': m.id === snapshot?.map_id }"
                >
                  <td class="mono">#{{ m.id }}</td>
                  <td class="cell-name">{{ m.name }}</td>
                  <td>
                    <button
                      type="button"
                      class="mt-btn mini"
                      @click="teleportTo(m.id, parseInt(tpX, 10) || 1, parseInt(tpY, 10) || 1)"
                    >
                      传送
                    </button>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>

          <div class="data-scroll">
            <table class="mt-table">
              <thead>
                <tr>
                  <th style="width: 52px">事件</th>
                  <th>当前地图事件 ({{ mapEvents.length }})</th>
                  <th style="width: 66px">坐标</th>
                  <th style="width: 60px">瞬移</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="ev in mapEvents" :key="ev.id">
                  <td class="mono">#{{ ev.id }}</td>
                  <td class="cell-name">{{ ev.name }}</td>
                  <td class="mono">{{ ev.x }},{{ ev.y }}</td>
                  <td>
                    <button
                      type="button"
                      class="mt-btn mini"
                      @click="teleportTo(snapshot?.map_id || 1, ev.x, ev.y)"
                    >
                      前往
                    </button>
                  </td>
                </tr>
                <tr v-if="!mapEvents.length">
                  <td colspan="4" class="empty-cell">当前地图暂无可见事件</td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <!-- ==================== Tab 9: 公共事件 ==================== -->
      <div v-else-if="activeTab === 'commonEvents'" class="table-page">
        <div class="toolbar">
          <input
            v-model="ceSearch"
            type="text"
            class="mt-input flex-1"
            placeholder="搜索公共事件名称或 ID..."
            @input="requestCommonEvents"
          />
          <button type="button" class="mt-btn" @click="requestCommonEvents">刷新</button>
          <span class="count-hint">共 {{ ceTotal }} 项</span>
        </div>
        <div class="data-scroll">
          <table class="mt-table">
            <thead>
              <tr>
                <th style="width: 68px">ID</th>
                <th>公共事件名称</th>
                <th style="width: 110px">触发方式</th>
                <th style="width: 96px">执行</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="ce in ceRows" :key="ce.id">
                <td class="mono">#{{ ce.id }}</td>
                <td class="cell-name">{{ ce.name }}</td>
                <td>{{ triggerLabel(ce.trigger) }}</td>
                <td>
                  <button
                    type="button"
                    class="mt-btn mini"
                    @click="sendCmd({ type: 'runCommonEvent', id: ce.id })"
                  >
                    立即执行
                  </button>
                </td>
              </tr>
              <tr v-if="!ceRows.length">
                <td colspan="4" class="empty-cell">
                  {{ ready ? "未找到公共事件" : "请先进入游戏存档后点击刷新" }}
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      <!-- ==================== Tab 10: 实时翻译（边玩边译 + 自动热载入） ==================== -->
      <div v-else-if="activeTab === 'translation'" class="tr-page">
        <div class="tr-card">
          <div class="mt-row mt-row-wrap">
            <span class="row-label strong">游戏内实时热载入</span>
            <label class="mt-chk" title="无需重启游戏，实时翻译对话/选项/菜单/技能/物品，随时可切回原文">
              <input
                type="checkbox"
                :checked="snapshot?.trans_enabled ?? true"
                @change="setToggle('transEnabled', ($event.target as HTMLInputElement).checked)"
              />
              启用实时翻译（免重启）
            </label>
            <span class="tr-live-badge" :class="{ active: (snapshot?.trans_count ?? 0) > 0 }">
              游戏内已热载入 {{ snapshot?.trans_count ?? 0 }} 条
            </span>
            <button type="button" class="mt-btn mini" @click="reloadGameTranslations(false)">
              立即热载入
            </button>
            <span class="count-hint">
              记忆库缓存 {{ trJob?.tm_total || trStatus?.tm_total || 0 }} 条
            </span>
          </div>

          <div class="mt-row mt-row-wrap">
            <button
              v-if="!trRunning"
              type="button"
              class="mt-btn btn-active"
              :disabled="trBusy || !activeGameId"
              @click="startOneClickLiveTranslate"
            >
              ⚡ 一键扫描并后台翻译（翻完自动热载入）
            </button>
            <button v-else type="button" class="mt-btn btn-locked" @click="stopTrJob">
              ⏹ 停止翻译（保留并载入已译）
            </button>
            <button
              type="button"
              class="mt-btn"
              :disabled="trBusy || trRunning || !activeGameId"
              @click="rescanTrText"
            >
              重新扫描文本
            </button>
            <button
              type="button"
              class="mt-btn"
              :disabled="trBusy || trRunning || !activeGameId"
              @click="importMtoolLive"
            >
              导入 MTool
            </button>
            <button
              type="button"
              class="mt-btn"
              :disabled="trBusy || !activeGameId || trTranslated === 0"
              @click="exportMtoolLive"
            >
              导出 MTool
            </button>
            <span class="row-sep"></span>
            <button
              type="button"
              class="mt-btn"
              :disabled="trBusy || trRunning || !activeGameId || trTranslated === 0"
              title="将译文永久写入游戏 data/*.json（自动备份原文件）"
              @click="applyTrToDisk"
            >
              写入游戏文件
            </button>
            <button
              v-if="trStatus?.applied"
              type="button"
              class="mt-btn"
              :disabled="trBusy || trRunning"
              @click="restoreTrDisk"
            >
              还原原文件
            </button>
          </div>

          <div class="tr-progress-wrap">
            <div class="tr-bar">
              <div class="tr-bar-fill" :style="{ width: `${trPercent}%` }"></div>
            </div>
            <div class="tr-stats mono">
              <span>进度：{{ trTranslated }} / {{ trTotal }} ({{ trPercent }}%) · 待译 {{ trPending }}</span>
              <span v-if="trRunning && trJob">
                速度：{{ Math.round(trJob.speed_per_sec) }} 条/秒 · 记忆库命中 {{ trJob.tm_hits }} ·
                通道 {{ trJob.active_engine || trConfig.provider }}
              </span>
              <span v-else-if="!activeGameId">请先从 SakuGame 启动一款 RPG Maker MV/MZ 游戏</span>
            </div>
          </div>
        </div>

        <div class="tr-card flex-1 tr-sub-card">
          <div class="mt-row mt-row-wrap">
            <button
              type="button"
              class="mt-btn"
              :class="{ 'btn-active': trSubTab === 'entries' }"
              @click="
                trSubTab = 'entries';
                searchTrEntries();
              "
            >
              词条搜索与手动修译文
            </button>
            <button
              type="button"
              class="mt-btn"
              :class="{ 'btn-active': trSubTab === 'config' }"
              @click="trSubTab = 'config'"
            >
              翻译渠道与模型设置
            </button>
            <span class="row-sep"></span>
            <template v-if="trSubTab === 'entries'">
              <input
                v-model="trEntryQuery"
                type="text"
                class="mt-input flex-1"
                placeholder="搜原文 / 译文 / 文件名，回车检索..."
                @keydown.enter="searchTrEntries"
              />
              <label class="mt-chk">
                <input
                  v-model="trEntryUntranslatedOnly"
                  type="checkbox"
                  @change="searchTrEntries"
                />
                仅未译
              </label>
              <label class="mt-chk" title="修改某条译文时同步修正全游戏里相同原文的所有条目">
                <input v-model="trEntrySyncSame" type="checkbox" />
                同原文同步
              </label>
              <button
                type="button"
                class="mt-btn mini"
                :disabled="trEntryLoading || !activeGameId"
                @click="searchTrEntries"
              >
                搜索
              </button>
              <span class="count-hint">命中 {{ trEntryTotal }}</span>
            </template>
            <template v-else>
              <button
                type="button"
                class="mt-btn mini"
                :class="{ 'btn-active': trConfig.provider === 'free' }"
                @click="trConfig.provider = 'free'"
              >
                免费必应直连
              </button>
              <button
                type="button"
                class="mt-btn mini"
                :class="{ 'btn-active': trConfig.provider === 'online' }"
                @click="trConfig.provider = 'online'"
              >
                在线 API
              </button>
              <button
                type="button"
                class="mt-btn mini"
                :class="{ 'btn-active': trConfig.provider === 'local' }"
                @click="trConfig.provider = 'local'"
              >
                本地 Ollama
              </button>
              <label class="mt-chk">
                <input v-model="trConfig.use_tm" type="checkbox" />
                跨游戏记忆库
              </label>
              <button type="button" class="mt-btn mini" :disabled="trBusy" @click="saveTrConfig">
                保存配置
              </button>
              <button type="button" class="mt-btn mini" :disabled="trBusy" @click="testTrChannel">
                测试通道
              </button>
            </template>
          </div>

          <!-- 词条检索与单条修正表 -->
          <div v-if="trSubTab === 'entries'" class="data-scroll tr-entry-scroll">
            <table class="mt-table">
              <thead>
                <tr>
                  <th style="width: 112px">来源</th>
                  <th style="width: 36%">原文</th>
                  <th>译文（改完回车立即热载入）</th>
                  <th style="width: 66px">保存</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in trEntryRows" :key="row.index">
                  <td class="mono tr-file-cell" :title="row.file">{{ row.file }}</td>
                  <td class="tr-src-cell">{{ row.source }}</td>
                  <td>
                    <input
                      v-model="trEntryDraft[row.index]"
                      type="text"
                      class="mt-input tr-edit-input"
                      placeholder="输入修正后的译文..."
                      @keydown.enter="saveTrEntry(row)"
                    />
                  </td>
                  <td>
                    <button type="button" class="mt-btn mini btn-active" @click="saveTrEntry(row)">
                      保存
                    </button>
                  </td>
                </tr>
                <tr v-if="!trEntryRows.length">
                  <td colspan="4" class="empty-cell">
                    {{
                      !activeGameId
                        ? "请先从 SakuGame 启动一款 MV/MZ 游戏"
                        : trTotal === 0
                          ? "请先点击上方「一键扫描并后台翻译」或「重新扫描文本」"
                          : "未匹配到词条，试试换个关键词"
                    }}
                  </td>
                </tr>
              </tbody>
            </table>
          </div>

          <!-- 翻译渠道与模型配置 -->
          <template v-else>
            <div class="mt-row mt-row-wrap">
              <span class="row-label">源语言:</span>
              <select v-model="trConfig.source_lang" class="mt-select w-sel">
                <option value="auto">自动检测（日/英/韩/俄）</option>
                <option value="ja">日语 (ja)</option>
                <option value="en">英语 (en)</option>
                <option value="ko">韩语 (ko)</option>
                <option value="ru">俄语 (ru)</option>
              </select>
            </div>
            <!-- 免费渠道配置 -->
            <div v-if="trConfig.provider === 'free'" class="tr-cfg-body">
              <div class="mt-row mt-row-wrap">
                <span class="row-label">免费引擎:</span>
                <select v-model="trConfig.free_engine" class="mt-select w-sel">
                  <option value="auto">自动（国内必应直连优先 + 谷歌热备）</option>
                  <option value="bing">仅必应免费（国内免翻墙满速）</option>
                  <option value="google">仅谷歌免费（需网络可达）</option>
                </select>
                <span class="row-label">并发路数:</span>
                <input
                  v-model.number="trConfig.free_concurrency"
                  type="number"
                  min="1"
                  max="12"
                  class="mt-input w-tiny"
                />
                <span class="row-label">每批条数:</span>
                <input
                  v-model.number="trConfig.batch_size"
                  type="number"
                  min="10"
                  max="100"
                  class="mt-input w-tiny"
                />
              </div>
              <div class="muted-note">
                国内网络实测 6 路并发必应直连约 2,500~3,000 条/秒，几秒即可翻完整部游戏并在翻译中/完成后自动热载入到运行中的游戏里。
              </div>
            </div>

            <!-- 在线 API 配置 -->
            <div v-else-if="trConfig.provider === 'online'" class="tr-cfg-body">
              <div class="mt-row mt-row-wrap">
                <span class="row-label">一键预设:</span>
                <button
                  v-for="p in ONLINE_PRESETS"
                  :key="p.label"
                  type="button"
                  class="mt-btn mini"
                  @click="applyOnlinePreset(p.url, p.model)"
                >
                  {{ p.label }}
                </button>
                <span class="row-label">并发:</span>
                <input
                  v-model.number="trConfig.online_concurrency"
                  type="number"
                  min="1"
                  max="10"
                  class="mt-input w-tiny"
                />
                <span class="row-label">批大小:</span>
                <input
                  v-model.number="trConfig.batch_size"
                  type="number"
                  min="5"
                  max="100"
                  class="mt-input w-tiny"
                />
              </div>
              <div class="mt-row mt-row-wrap">
                <span class="row-label">接口地址:</span>
                <input v-model="trConfig.online_base_url" type="text" class="mt-input flex-1" />
                <span class="row-label">模型:</span>
                <input v-model="trConfig.online_model" type="text" class="mt-input w-lock" />
              </div>
              <div class="mt-row mt-row-wrap">
                <span class="row-label">API Key:</span>
                <input
                  v-model="trConfig.online_api_key"
                  type="password"
                  class="mt-input flex-1"
                  placeholder="sk-..."
                />
                <span class="row-label">术语提示:</span>
                <input
                  v-model="trConfig.custom_prompt"
                  type="text"
                  class="mt-input flex-1"
                  placeholder="可选：角色名/专有名词对照..."
                />
              </div>
            </div>

            <!-- 本地模型配置 -->
            <div v-else class="tr-cfg-body">
              <div class="mt-row mt-row-wrap">
                <span class="row-label">服务地址:</span>
                <input v-model="trConfig.local_base_url" type="text" class="mt-input flex-1" />
                <button type="button" class="mt-btn mini" :disabled="trBusy" @click="detectLocalModels">
                  检测模型
                </button>
                <span class="row-label">批大小:</span>
                <input
                  v-model.number="trConfig.batch_size"
                  type="number"
                  min="5"
                  max="60"
                  class="mt-input w-tiny"
                />
              </div>
              <div class="mt-row mt-row-wrap">
                <span class="row-label">模型名:</span>
                <input v-model="trConfig.local_model" type="text" class="mt-input w-lock" />
                <button
                  v-for="m in trLocalModels"
                  :key="m"
                  type="button"
                  class="mt-btn mini"
                  :class="{ 'btn-active': trConfig.local_model === m }"
                  @click="trConfig.local_model = m"
                >
                  {{ m }}
                </button>
              </div>
              <div class="muted-note">
                推荐使用纯文本日译中模型（如 qwen2.5:7b / Sakura-7B），避免使用带 -vl 的视觉模型。
              </div>
            </div>

            <div v-if="trTestMsg" class="tr-test-out mono">{{ trTestMsg }}</div>
          </template>
        </div>
      </div>

      <!-- ==================== Tab 11: 数据锁定 ==================== -->
      <div v-else-if="activeTab === 'locks'" class="table-page">
        <div class="toolbar">
          <span class="row-label">当前已启用 {{ totalLockCount }} 项实时锁定</span>
          <button
            type="button"
            class="mt-btn"
            @click="sendCmd({ type: 'clearAllLocks' })"
          >
            一键解除全部锁定
          </button>
        </div>
        <div class="data-scroll locks-list">
          <div class="lock-section">
            <div class="lock-sec-title">基础属性与金钱锁定</div>
            <div class="mt-row mt-row-wrap">
              <span v-if="toggles?.hpLock" class="lock-chip">
                HP 锁定 ({{ toggles.hpLockMax ? "最大" : toggles.hpLockVal }})
                <button type="button" @click="setToggle('hpLock', false)">✕</button>
              </span>
              <span v-if="toggles?.mpLock" class="lock-chip">
                MP 锁定 ({{ toggles.mpLockMax ? "最大" : toggles.mpLockVal }})
                <button type="button" @click="setToggle('mpLock', false)">✕</button>
              </span>
              <span v-if="toggles?.tpLock" class="lock-chip">
                TP 锁定 ({{ toggles.tpLockMax ? "最大" : toggles.tpLockVal }})
                <button type="button" @click="setToggle('tpLock', false)">✕</button>
              </span>
              <span
                v-if="locks.gold !== null && locks.gold !== undefined"
                class="lock-chip"
              >
                金钱 G = {{ locks.gold }}
                <button
                  type="button"
                  @click="sendCmd({ type: 'setLock', kind: 'gold', enabled: false })"
                >
                  ✕
                </button>
              </span>
              <span
                v-if="
                  !toggles?.hpLock &&
                  !toggles?.mpLock &&
                  !toggles?.tpLock &&
                  (locks.gold === null || locks.gold === undefined)
                "
                class="muted-note"
              >
                暂无（可在「主页」勾选 HP/MP/TP 锁定或点击「锁G」）
              </span>
            </div>
          </div>

          <div class="lock-section">
            <div class="lock-sec-title">已锁定开关 ({{ locks.switches?.length ?? 0 }})</div>
            <table v-if="locks.switches?.length" class="mt-table">
              <tbody>
                <tr v-for="sw in locks.switches" :key="sw.id">
                  <td class="mono" style="width: 68px">#{{ sw.id }}</td>
                  <td>{{ sw.name || "(未命名)" }}</td>
                  <td style="width: 90px">{{ sw.value ? "ON" : "OFF" }}</td>
                  <td style="width: 80px">
                    <button
                      type="button"
                      class="mt-btn mini"
                      @click="sendCmd({ type: 'setLock', kind: 'switch', id: sw.id, enabled: false })"
                    >
                      解锁
                    </button>
                  </td>
                </tr>
              </tbody>
            </table>
            <div v-else class="muted-note">暂无锁定开关（可在「开关」标签页点击「锁定」）</div>
          </div>

          <div class="lock-section">
            <div class="lock-sec-title">已锁定变量 ({{ locks.variables?.length ?? 0 }})</div>
            <table v-if="locks.variables?.length" class="mt-table">
              <tbody>
                <tr v-for="vr in locks.variables" :key="vr.id">
                  <td class="mono" style="width: 68px">#{{ vr.id }}</td>
                  <td>{{ vr.name || "(未命名)" }}</td>
                  <td class="mono" style="width: 140px">{{ vr.value }}</td>
                  <td style="width: 80px">
                    <button
                      type="button"
                      class="mt-btn mini"
                      @click="
                        sendCmd({ type: 'setLock', kind: 'variable', id: vr.id, enabled: false })
                      "
                    >
                      解锁
                    </button>
                  </td>
                </tr>
              </tbody>
            </table>
            <div v-else class="muted-note">暂无锁定变量（可在「变量」标签页点击「锁定」）</div>
          </div>
        </div>
      </div>

      <!-- ==================== Tab 11: 调试 / 当前事件 / JS 控制台 ==================== -->
      <div v-else-if="activeTab === 'debug'" class="debug-page">
        <div class="debug-box">
          <div class="mt-row mt-row-wrap">
            <span class="row-label strong">当前事件检查器</span>
            <button type="button" class="mt-btn" @click="inspectEvent(false)">刷新事件状态</button>
            <button type="button" class="mt-btn" @click="sendCmd({ type: 'clearCurrentEvent' })">
              清除当前事件
            </button>
            <button type="button" class="mt-btn" @click="sendCmd({ type: 'fixErrorFreeze' })">
              修复报错卡死
            </button>
            <button type="button" class="mt-btn" @click="sendCmd({ type: 'openDevTools' })">
              打开 DevTools
            </button>
          </div>
          <div v-if="eventInfo" class="event-grid mono">
            <div>场景：{{ eventInfo.scene }}</div>
            <div>地图：#{{ eventInfo.map_id }} {{ eventInfo.map_name }}</div>
            <div>坐标：({{ eventInfo.player_x }}, {{ eventInfo.player_y }})</div>
            <div>运行中：{{ eventInfo.running ? "是" : "否" }}</div>
            <div>事件 ID：{{ eventInfo.event_id }}</div>
            <div>指令进度：{{ eventInfo.index }} / {{ eventInfo.list_len }} (code {{ eventInfo.current_code }})</div>
            <div class="event-params">参数：{{ eventInfo.current_params || "—" }}</div>
          </div>
          <div v-else class="muted-note">点击「刷新事件状态」读取当前地图与事件解释器状态。</div>
        </div>

        <div class="debug-box flex-1">
          <div class="mt-row mt-row-wrap">
            <span class="row-label strong">
              {{ snapshot?.engine === "vxace" ? "Ruby 控制台 (eval)" : "游戏内 JS 控制台 (eval)" }}
            </span>
            <button type="button" class="mt-btn btn-active" @click="runJsEval">执行脚本</button>
            <button
              type="button"
              class="mt-btn mini"
              @click="jsCode = '$gameParty.gainGold(100000); $gameParty.gold()'"
            >
              +10万G
            </button>
            <button
              type="button"
              class="mt-btn mini"
              @click="jsCode = '$gameParty.members().map(a => ({ id: a.actorId(), name: a.name(), lv: a.level }))'"
            >
              查队伍
            </button>
            <button
              type="button"
              class="mt-btn mini"
              @click="jsCode = 'SceneManager.push(Scene_Debug)'"
            >
              开官方调试
            </button>
          </div>
          <textarea
            v-model="jsCode"
            class="js-input mono"
            rows="4"
            :placeholder="
              snapshot?.engine === 'vxace'
                ? '输入在游戏上下文中执行的 Ruby 代码，例如 $game_party.gold'
                : '输入在游戏上下文中执行的 JS 代码...'
            "
            @keydown.ctrl.enter="runJsEval"
          ></textarea>
          <pre class="js-output mono" :class="{ err: !jsOk }">{{
            jsOutput || "按 Ctrl+Enter 或点击「执行脚本」查看返回值..."
          }}</pre>
        </div>
      </div>
    </main>

    <!-- 底部浮层 Toast -->
    <div v-if="toast" class="mt-toast">{{ toast }}</div>
  </div>
</template>

<style scoped>
/* ==================== Theme Tokens ==================== */
.theme-teal {
  --win-bg: linear-gradient(180deg, #0d6e84 0%, #0a576a 100%);
  --title-bg: #cdd8df;
  --title-fg: #14242f;
  --title-border: #8aa3b0;
  --tab-bar-bg: #0b5d70;
  --tab-bg: transparent;
  --tab-fg: #e4f4f8;
  --tab-border: rgba(255, 255, 255, 0.38);
  --tab-active-bg: #e2edf1;
  --tab-active-fg: #102a36;
  --fg: #eef8fb;
  --fg-muted: #bce0ea;
  --btn-bg: #d9e5e9;
  --btn-hover: #eef6f9;
  --btn-fg: #122530;
  --btn-border: #89a5b2;
  --btn-active-bg: #2563eb;
  --btn-active-fg: #ffffff;
  --btn-lock-bg: #f59e0b;
  --btn-lock-fg: #141c24;
  --input-bg: rgba(7, 50, 62, 0.72);
  --input-focus-bg: rgba(5, 38, 48, 0.9);
  --input-fg: #eef8fb;
  --input-border: rgba(154, 224, 240, 0.42);
  --input-placeholder: rgba(188, 224, 234, 0.65);
  --panel-bg: rgba(7, 52, 65, 0.45);
  --panel-border: rgba(255, 255, 255, 0.22);
  --table-head-bg: rgba(6, 44, 56, 0.78);
  --table-row-alt: rgba(255, 255, 255, 0.05);
  --table-row-hover: rgba(255, 255, 255, 0.13);
  --accent: #38bdf8;
}

.theme-dark {
  --win-bg: linear-gradient(180deg, #161d27 0%, #10161e 100%);
  --title-bg: #1e2736;
  --title-fg: #e5edf7;
  --title-border: #2f3c52;
  --tab-bar-bg: #18202c;
  --tab-bg: transparent;
  --tab-fg: #c2d1e5;
  --tab-border: #334259;
  --tab-active-bg: #3b82f6;
  --tab-active-fg: #ffffff;
  --fg: #e7eef8;
  --fg-muted: #93a7c2;
  --btn-bg: #273447;
  --btn-hover: #33435c;
  --btn-fg: #e7eef8;
  --btn-border: #3d4f6a;
  --btn-active-bg: #2563eb;
  --btn-active-fg: #ffffff;
  --btn-lock-bg: #d97706;
  --btn-lock-fg: #ffffff;
  --input-bg: #1d2736;
  --input-focus-bg: #233043;
  --input-fg: #eef4fc;
  --input-border: #3a4d68;
  --input-placeholder: #7f95b3;
  --panel-bg: rgba(255, 255, 255, 0.04);
  --panel-border: rgba(255, 255, 255, 0.12);
  --table-head-bg: #1a2330;
  --table-row-alt: rgba(255, 255, 255, 0.025);
  --table-row-hover: rgba(59, 130, 246, 0.14);
  --accent: #60a5fa;
}

/* ==================== Compact Floating Pill ==================== */
.pill-shell {
  width: 100vw;
  height: 100vh;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 8px;
  box-sizing: border-box;
  background: var(--win-bg);
  border: 1px solid var(--tab-border);
  border-radius: 10px;
  color: var(--fg);
  font-size: 12px;
  user-select: none;
  overflow: hidden;
}

.pill-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: #94a3b8;
  flex-shrink: 0;
}

.pill-dot.online {
  background: #22c55e;
  box-shadow: 0 0 6px #22c55e;
}

.pill-name {
  font-weight: 700;
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.pill-speed {
  background: #f59e0b;
  color: #111827;
  font-weight: 800;
  font-size: 11px;
  padding: 1px 5px;
  border-radius: 4px;
}

.pill-btn {
  background: var(--btn-bg);
  color: var(--btn-fg);
  border: 1px solid var(--btn-border);
  border-radius: 4px;
  padding: 2px 8px;
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
}

/* ==================== Expanded MTool Workbench ==================== */
.mt-window {
  width: 100vw;
  height: 100vh;
  display: flex;
  flex-direction: column;
  background: var(--win-bg);
  color: var(--fg);
  font-family: "Microsoft YaHei UI", "Segoe UI", system-ui, sans-serif;
  font-size: 12.5px;
  overflow: hidden;
  user-select: none;
  position: relative;
  border: 1px solid var(--title-border);
  box-sizing: border-box;
}

/* Titlebar */
.mt-titlebar {
  height: 30px;
  flex-shrink: 0;
  background: var(--title-bg);
  color: var(--title-fg);
  border-bottom: 1px solid var(--title-border);
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 6px 0 8px;
  gap: 8px;
}

.mt-title-left {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 1;
}

.mt-brand-icon {
  font-size: 14px;
  font-weight: 700;
}

.mt-title-text {
  font-size: 12.5px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.mt-conn-chip {
  font-size: 11px;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 3px;
  background: rgba(100, 116, 139, 0.25);
  color: inherit;
  flex-shrink: 0;
}

.mt-conn-chip.online {
  background: #f59e0b;
  color: #111827;
}

.mt-conn-chip.ready {
  background: #16a34a;
  color: #ffffff;
}

.mt-speed-chip {
  font-size: 11px;
  font-weight: 800;
  padding: 1px 6px;
  border-radius: 3px;
  background: #f59e0b;
  color: #111827;
  flex-shrink: 0;
}

.mt-title-actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.tb-btn {
  height: 21px;
  padding: 0 7px;
  font-size: 11px;
  border-radius: 3px;
  border: 1px solid rgba(100, 116, 139, 0.45);
  background: rgba(255, 255, 255, 0.22);
  color: var(--title-fg);
  cursor: pointer;
}

.tb-btn:hover {
  background: rgba(255, 255, 255, 0.42);
}

.tb-btn.active {
  background: #2563eb;
  border-color: #1d4ed8;
  color: #ffffff;
}

.tb-icon-btn {
  width: 24px;
  height: 22px;
  border: none;
  background: transparent;
  color: var(--title-fg);
  font-size: 12px;
  cursor: pointer;
  border-radius: 3px;
}

.tb-icon-btn:hover {
  background: rgba(0, 0, 0, 0.14);
}

.tb-icon-btn.close:hover {
  background: #dc2626;
  color: #ffffff;
}

/* Single-Row Flat Tabs */
.mt-tabs {
  display: flex;
  align-items: stretch;
  gap: 2px;
  padding: 4px 8px 3px;
  background: var(--tab-bar-bg);
  border-bottom: 1px solid var(--panel-border);
  flex-shrink: 0;
  overflow-x: auto;
}

.mt-tab {
  padding: 3px 8px;
  font-size: 12px;
  font-weight: 500;
  background: var(--tab-bg);
  color: var(--tab-fg);
  border: 1px solid var(--tab-border);
  border-radius: 2px;
  cursor: pointer;
  white-space: nowrap;
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.mt-tab:hover {
  background: rgba(255, 255, 255, 0.14);
}

.mt-tab.active {
  background: var(--tab-active-bg);
  color: var(--tab-active-fg);
  border-color: var(--tab-active-bg);
  font-weight: 700;
}

.tab-badge {
  background: #f59e0b;
  color: #111827;
  font-size: 10px;
  font-weight: 800;
  padding: 0 4px;
  border-radius: 8px;
}

/* Main Body */
.mt-body {
  flex: 1;
  min-height: 0;
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

/* ==================== Home Tab ==================== */
.home-layout {
  display: flex;
  flex-direction: column;
  gap: 9px;
  height: 100%;
  overflow-y: auto;
}

.mt-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 26px;
}

.mt-row-wrap {
  flex-wrap: wrap;
}

.mt-row-footer {
  margin-top: auto;
  padding-top: 6px;
  border-top: 1px solid var(--panel-border);
}

.row-label {
  font-size: 12.5px;
  color: var(--fg);
  white-space: nowrap;
}

.row-label.strong {
  font-weight: 700;
}

.row-sep {
  width: 1px;
  height: 16px;
  background: var(--panel-border);
  margin: 0 2px;
}

/* Flat MTool Controls */
.mt-btn {
  height: 24px;
  padding: 0 9px;
  font-size: 12px;
  background: var(--btn-bg);
  color: var(--btn-fg);
  border: 1px solid var(--btn-border);
  border-radius: 3px;
  cursor: pointer;
  white-space: nowrap;
}

.mt-btn:hover {
  background: var(--btn-hover);
}

.mt-btn:active {
  transform: translateY(1px);
}

.mt-btn.mini {
  height: 21px;
  padding: 0 6px;
  font-size: 11.5px;
}

.mt-btn.btn-active {
  background: var(--btn-active-bg);
  color: var(--btn-active-fg);
  border-color: var(--btn-active-bg);
}

.mt-btn.btn-locked {
  background: var(--btn-lock-bg);
  color: var(--btn-lock-fg);
  border-color: var(--btn-lock-bg);
  font-weight: 700;
}

.mt-window input.mt-input {
  height: 24px;
  padding: 0 7px;
  font-size: 12px;
  background: var(--input-bg);
  color: var(--input-fg);
  border: 1px solid var(--input-border);
  border-radius: 4px;
  box-sizing: border-box;
  outline: none;
  transition: background-color 0.12s, border-color 0.12s;
}

.mt-window input.mt-input::placeholder {
  color: var(--input-placeholder);
}

.mt-window input.mt-input:focus {
  background: var(--input-focus-bg);
  border-color: var(--accent);
}

.mt-window input.mt-input[type="number"]::-webkit-inner-spin-button,
.mt-window input.mt-input[type="number"]::-webkit-outer-spin-button {
  -webkit-appearance: none;
  margin: 0;
}

.w-gold {
  width: 108px;
}

.w-lock {
  width: 140px;
}

.w-tiny {
  width: 56px;
  text-align: center;
}

.w-cell {
  width: 76px;
  height: 21px;
}

.w-var {
  width: 148px;
  height: 21px;
}

.flex-1 {
  flex: 1;
  min-width: 120px;
}

.mt-chk {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  cursor: pointer;
  font-size: 12.5px;
  white-space: nowrap;
  padding-right: 4px;
}

.mt-chk input[type="checkbox"] {
  width: 14px;
  height: 14px;
  accent-color: #2563eb;
  cursor: pointer;
  margin: 0;
}

/* God Mode Matrix */
.god-box {
  display: flex;
  align-items: center;
  gap: 24px;
  padding: 9px 12px;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
}

.god-title {
  font-size: 13px;
  font-weight: 700;
  white-space: nowrap;
  min-width: 84px;
}

.god-grid {
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex: 1;
}

.god-row {
  display: flex;
  align-items: center;
  gap: 14px;
}

.god-stat {
  width: 72px;
  font-weight: 700;
  font-family: Consolas, monospace;
}

.god-val-label {
  font-size: 12px;
  color: var(--fg-muted);
}

.loc-readout {
  margin-left: auto;
  font-size: 11.5px;
  color: var(--fg-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* ==================== Tables & Lists ==================== */
.table-page {
  display: flex;
  flex-direction: column;
  gap: 6px;
  height: 100%;
  min-height: 0;
}

.toolbar {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  flex-wrap: wrap;
}

.count-hint {
  font-size: 11.5px;
  color: var(--fg-muted);
  margin-left: auto;
}

.data-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
}

.mt-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}

.mt-table th {
  position: sticky;
  top: 0;
  background: var(--table-head-bg);
  color: var(--fg);
  text-align: left;
  padding: 5px 8px;
  font-weight: 600;
  border-bottom: 1px solid var(--panel-border);
  z-index: 1;
}

.mt-table td {
  padding: 4px 8px;
  border-bottom: 1px solid rgba(255, 255, 255, 0.07);
  vertical-align: middle;
}

.mt-table tbody tr:nth-child(even) {
  background: var(--table-row-alt);
}

.mt-table tbody tr:hover {
  background: var(--table-row-hover);
}

.row-highlight {
  background: rgba(56, 189, 248, 0.2) !important;
}

.cell-name {
  font-weight: 500;
}

.cell-desc {
  color: var(--fg-muted);
  max-width: 280px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.mono {
  font-family: Consolas, "Cascadia Mono", monospace;
}

.inline-edit,
.btn-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.empty-cell {
  text-align: center;
  padding: 24px 8px !important;
  color: var(--fg-muted);
}

/* ==================== Actors Split Page ==================== */
.split-page {
  display: flex;
  gap: 8px;
  height: 100%;
  min-height: 0;
}

.side-list {
  width: 188px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  overflow: hidden;
}

.side-title {
  padding: 6px 8px;
  font-weight: 700;
  background: var(--table-head-bg);
  border-bottom: 1px solid var(--panel-border);
}

.side-scroll {
  flex: 1;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
}

.side-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 8px;
  background: transparent;
  color: var(--fg);
  border: none;
  border-bottom: 1px solid rgba(255, 255, 255, 0.06);
  cursor: pointer;
  text-align: left;
  font-size: 12px;
}

.side-item:hover {
  background: var(--table-row-hover);
}

.side-item.active {
  background: var(--btn-active-bg);
  color: #ffffff;
}

.side-name {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.party-tag {
  font-size: 10px;
  padding: 1px 4px;
  border-radius: 3px;
  background: #16a34a;
  color: #ffffff;
}

.actor-panel {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 10px;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  overflow-y: auto;
}

.actor-header {
  font-size: 14px;
  font-weight: 700;
}

.actor-vitals {
  font-size: 12px;
  color: var(--fg-muted);
  margin-right: auto;
}

.params-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}

.param-card {
  padding: 7px 9px;
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  background: rgba(0, 0, 0, 0.14);
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.param-head {
  display: flex;
  justify-content: space-between;
  font-size: 12px;
}

.param-ctrl {
  display: flex;
  align-items: center;
  gap: 4px;
}

/* ==================== Maps & Minimap (MTool 地图Ex + 右侧抽屉 + 事件解释器) ==================== */
.maps-split {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 1.25fr 1fr;
  gap: 8px;
}

.mapex-shell {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.mapex-stage {
  flex: 1;
  min-height: 0;
  position: relative;
  display: flex;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  overflow: hidden;
}

.mapex-canvas-scroll {
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow: auto;
  padding: 6px;
}

.minimap-canvas {
  display: block;
  cursor: pointer;
  border: 1px solid rgba(255, 255, 255, 0.16);
  image-rendering: pixelated;
}

/* MTool Right-Side Slide Drawer */
.mapex-drawer {
  width: 48%;
  min-width: 340px;
  max-width: 460px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  background: var(--win-bg);
  border-left: 2px solid var(--panel-border);
  box-shadow: -6px 0 18px rgba(0, 0, 0, 0.28);
  padding: 10px 12px;
  gap: 8px;
  overflow: hidden;
}

.drawer-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--panel-border);
}

.drawer-top {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 8px;
  padding-bottom: 8px;
  border-bottom: 1px solid var(--panel-border);
}

.drawer-meta {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
  flex: 1;
}

.drawer-line {
  font-size: 13px;
  word-break: break-all;
}

.drawer-line.muted {
  font-size: 12px;
  color: var(--fg-muted);
}

.drawer-actions {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 5px;
  flex-shrink: 0;
}

.drawer-selfsw {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--panel-border);
}

.drawer-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.page-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-bottom: 9px;
  border-bottom: 1px solid var(--panel-border);
}

.page-head {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.page-title {
  font-size: 12.5px;
  font-weight: 700;
}

.active-page-badge {
  font-size: 10.5px;
  padding: 1px 5px;
  border-radius: 3px;
  background: #16a34a;
  color: #ffffff;
  font-weight: 700;
}

.page-trigger {
  font-size: 11px;
  color: var(--fg-muted);
  margin-right: auto;
}

.page-conds {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}

.cond-chip {
  padding: 2px 7px;
  font-size: 11.5px;
  border-radius: 3px;
  background: var(--btn-bg);
  color: var(--btn-fg);
  border: 1px solid var(--btn-border);
  text-align: left;
}

.cond-chip.clickable {
  cursor: pointer;
}

.cond-chip.clickable:hover {
  background: var(--btn-hover);
}

.cond-chip.on {
  background: #2563eb;
  color: #ffffff;
  border-color: #1d4ed8;
}

.transfer-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 6px;
  border-bottom: 1px solid rgba(255, 255, 255, 0.08);
  font-size: 12px;
}

.ev-coord {
  font-size: 11px;
  color: var(--fg-muted);
  flex-shrink: 0;
}

/* MTool Bottom Legend + Size Slider Bar */
.mapex-footer {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 8px;
  background: var(--table-head-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  font-size: 12px;
  flex-shrink: 0;
  flex-wrap: wrap;
}

.pos-readout {
  min-width: 82px;
  font-weight: 600;
}

.mapex-legend-right {
  margin-left: auto;
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}

.lg-item {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
}

.lg-sq {
  display: inline-block;
  width: 11px;
  height: 11px;
  border-radius: 1px;
  border: 1px solid rgba(255, 255, 255, 0.35);
}

.lg-sq.wall {
  background: #0b253d;
}

.lg-sq.player {
  background: #22c55e;
  border-color: #86efac;
}

.lg-dot {
  display: inline-block;
  width: 10px;
  height: 10px;
  border-radius: 50%;
}

.lg-dot.normal {
  background: #f1f5f9;
  border: 1px solid #0f172a;
}

.lg-dot.tp-ring {
  background: #f1f5f9;
  border: 2px solid #a855f7;
  box-sizing: border-box;
}

.size-ctrl {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11.5px;
}

.mt-window input.size-slider {
  width: 78px;
  height: 14px;
  padding: 0;
  border: none;
  background: transparent;
  accent-color: #38bdf8;
  cursor: pointer;
}

/* MTool Event Interpreter Full View */
.interp-list {
  display: flex;
  flex-direction: column;
}

.interp-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 10px;
  border-bottom: 1.5px solid rgba(0, 0, 0, 0.42);
}

.interp-row:hover {
  background: var(--table-row-hover);
}

.interp-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}

.interp-title {
  font-size: 12.5px;
  font-weight: 600;
}

.interp-detail {
  font-size: 12px;
  color: var(--fg-muted);
  word-break: break-all;
}

.interp-ops {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
}

/* ==================== Locks Page ==================== */
.locks-list {
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.lock-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.lock-sec-title {
  font-weight: 700;
  font-size: 12.5px;
  border-bottom: 1px solid var(--panel-border);
  padding-bottom: 3px;
}

.lock-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 3px 8px;
  border-radius: 4px;
  background: var(--btn-lock-bg);
  color: var(--btn-lock-fg);
  font-weight: 600;
  font-size: 12px;
}

.lock-chip button {
  background: transparent;
  border: none;
  color: inherit;
  cursor: pointer;
  font-weight: 800;
}

.muted-note {
  font-size: 12px;
  color: var(--fg-muted);
}

/* ==================== Live Translation Tab ==================== */
.tr-page {
  display: flex;
  flex-direction: column;
  gap: 8px;
  height: 100%;
  min-height: 0;
  overflow-y: auto;
}

.tr-card {
  padding: 9px 11px;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.tr-live-badge {
  font-size: 11.5px;
  font-weight: 700;
  padding: 2px 7px;
  border-radius: 3px;
  background: rgba(148, 163, 184, 0.25);
  color: var(--fg);
}

.tr-live-badge.active {
  background: #16a34a;
  color: #ffffff;
}

.tr-progress-wrap {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.tr-bar {
  height: 8px;
  border-radius: 4px;
  background: rgba(0, 0, 0, 0.28);
  overflow: hidden;
}

.tr-bar-fill {
  height: 100%;
  background: linear-gradient(90deg, #38bdf8, #22c55e);
  transition: width 0.2s ease;
}

.tr-stats {
  display: flex;
  justify-content: space-between;
  font-size: 11.5px;
  color: var(--fg-muted);
  flex-wrap: wrap;
  gap: 6px;
}

.tr-cfg-body {
  display: flex;
  flex-direction: column;
  gap: 7px;
}

.mt-window select.mt-select {
  height: 24px;
  width: auto;
  padding: 0 7px;
  font-size: 12px;
  background: var(--input-bg);
  color: var(--input-fg);
  border: 1px solid var(--input-border);
  border-radius: 4px;
  outline: none;
}

.theme-teal select.mt-select option {
  background: #0b495a;
  color: #eef8fb;
}

.theme-dark select.mt-select option {
  background: #1d2736;
  color: #eef4fc;
}

.w-sel {
  min-width: 240px;
}

.tr-test-out {
  padding: 5px 8px;
  border-radius: 3px;
  background: rgba(0, 0, 0, 0.26);
  font-size: 11.5px;
  color: var(--fg);
  word-break: break-all;
}

.tr-sub-card {
  min-height: 0;
  overflow: hidden;
}

.tr-entry-scroll {
  flex: 1;
  min-height: 150px;
}

.tr-file-cell {
  font-size: 11px;
  color: var(--fg-muted);
  max-width: 112px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.tr-src-cell {
  font-size: 12px;
  word-break: break-word;
  user-select: text;
}

.mt-window input.tr-edit-input {
  width: 100%;
  height: 22px;
}

/* ==================== Debug Page ==================== */
.debug-page {
  display: flex;
  flex-direction: column;
  gap: 8px;
  height: 100%;
  min-height: 0;
}

.debug-box {
  padding: 8px 10px;
  background: var(--panel-bg);
  border: 1px solid var(--panel-border);
  border-radius: 4px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.event-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 4px 12px;
  font-size: 12px;
}

.event-params {
  grid-column: 1 / -1;
  color: var(--fg-muted);
  word-break: break-all;
}

.mt-window textarea.js-input {
  width: 100%;
  resize: vertical;
  padding: 6px 8px;
  background: var(--input-bg);
  color: var(--input-fg);
  border: 1px solid var(--input-border);
  border-radius: 4px;
  font-size: 12px;
  box-sizing: border-box;
  outline: none;
}

.mt-window textarea.js-input:focus {
  background: var(--input-focus-bg);
  border-color: var(--accent);
}

.js-output {
  flex: 1;
  min-height: 80px;
  margin: 0;
  padding: 8px;
  background: rgba(0, 0, 0, 0.35);
  color: #d1fae5;
  border-radius: 3px;
  font-size: 11.5px;
  overflow: auto;
  white-space: pre-wrap;
  word-break: break-all;
  user-select: text;
}

.js-output.err {
  color: #fecaca;
}

/* ==================== Toast ==================== */
.mt-toast {
  position: absolute;
  right: 12px;
  bottom: 10px;
  padding: 5px 12px;
  border-radius: 4px;
  background: rgba(15, 23, 42, 0.92);
  color: #f8fafc;
  border: 1px solid rgba(56, 189, 248, 0.5);
  font-size: 12px;
  font-weight: 600;
  pointer-events: none;
  z-index: 99;
}
</style>
