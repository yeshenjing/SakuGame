<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api } from "../api";
import type { LiveCheatSnapshot } from "../types";

const SPEED_OPTIONS = [2, 3, 5, 10];
const PARAM_LABELS = ["最大HP", "最大MP", "攻击", "防御", "魔法", "魔防", "敏捷", "幸运"];

const compact = ref(false);
const activeTab = ref<"quick" | "stats" | "items" | "flags">("quick");
const snap = ref<LiveCheatSnapshot | null>(null);
const toastText = ref("");
let toastTimer: number | null = null;
let lastToastSeq = 0;
let pollTimer: number | null = null;
let reqSeq = 1;

// Stats tab state
const goldDraft = ref("0");
const goldEditing = ref(false);
const selectedActorId = ref<number>(0);
const levelDraft = ref("1");

// Items tab state
const itemSubTab = ref<"items" | "weapons" | "armors">("items");
const itemQuery = ref("");
const itemTotal = ref(0);
const itemRows = ref<Array<{ id: number; name: string; count?: number }>>([]);

// Flags tab state
const flagSubTab = ref<"switches" | "variables">("switches");
const flagQuery = ref("");
const flagNonZeroOnly = ref(false);
const flagTotal = ref(0);
const flagRows = ref<Array<{ id: number; name: string; value?: unknown }>>([]);
const varDrafts = ref<Record<number, string>>({});

function showToast(msg: string) {
  toastText.value = msg;
  if (toastTimer !== null) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    toastText.value = "";
  }, 1800);
}

const speedBadgeText = computed(() => {
  const s = snap.value;
  if (!s) return "Ctrl 3x";
  if (s.active_speed > 1) return `⚡${s.active_speed}x`;
  if (s.toggles.ctrlSpeedup) return `Ctrl ${s.toggles.speedRate || 3}x`;
  return "1x";
});

const speedActive = computed(() => (snap.value?.active_speed ?? 1) > 1);

const currentActor = computed(() => {
  const actors = snap.value?.actors ?? [];
  if (actors.length === 0) return null;
  const found = actors.find((a) => a.id === selectedActorId.value);
  return found ?? actors.find((a) => a.in_party) ?? actors[0];
});

watch(currentActor, (a) => {
  if (a) {
    selectedActorId.value = a.id;
    levelDraft.value = String(a.level);
  }
});

async function sendCmd(cmd: Record<string, unknown>, feedback?: string) {
  try {
    await api.cheatSendCommand(cmd);
    if (feedback) showToast(feedback);
  } catch (e) {
    showToast(`指令发送失败: ${String(e)}`);
  }
}

async function setToggle(key: string, value: boolean | number) {
  if (snap.value) {
    (snap.value.toggles as unknown as Record<string, unknown>)[key] = value;
  }
  await sendCmd({ type: "setToggle", key, value });
}

async function requestItems() {
  if (!snap.value?.ready) return;
  const id = ++reqSeq;
  await sendCmd({
    type: "queryItems",
    reqId: id,
    subTab: itemSubTab.value,
    query: itemQuery.value,
  });
}

async function requestFlags() {
  if (!snap.value?.ready) return;
  const id = ++reqSeq;
  await sendCmd({
    type: "queryFlags",
    reqId: id,
    subTab: flagSubTab.value,
    query: flagQuery.value,
    nonZeroOnly: flagNonZeroOnly.value,
  });
}

watch([activeTab, itemSubTab, itemQuery], () => {
  if (activeTab.value === "items") void requestItems();
});

watch([activeTab, flagSubTab, flagQuery, flagNonZeroOnly], () => {
  if (activeTab.value === "flags") void requestFlags();
});

async function pollLive() {
  try {
    const next = await api.cheatLiveState();
    const becameReady = !snap.value?.ready && next.ready;
    snap.value = next;
    if (!goldEditing.value) {
      goldDraft.value = String(next.gold ?? 0);
    }
    if (next.toast_seq > lastToastSeq && next.last_toast) {
      lastToastSeq = next.toast_seq;
      showToast(next.last_toast);
    }
    if (next.query_result) {
      if (next.query_result.kind === "items" && next.query_result.sub_tab === itemSubTab.value) {
        itemTotal.value = next.query_result.total;
        itemRows.value = next.query_result.rows;
      } else if (next.query_result.kind === "flags" && next.query_result.sub_tab === flagSubTab.value) {
        flagTotal.value = next.query_result.total;
        flagRows.value = next.query_result.rows;
      }
    }
    if (becameReady) {
      if (activeTab.value === "items") void requestItems();
      if (activeTab.value === "flags") void requestFlags();
    }
  } catch {
    // ignore transient poll error
  }
}

async function toggleCompact(nextCompact: boolean) {
  compact.value = nextCompact;
  try {
    await api.cheatSetWindowCompact(nextCompact);
  } catch {}
}

async function closeWindow() {
  try {
    await getCurrentWindow().close();
  } catch {}
}

function setGold() {
  const v = parseInt(goldDraft.value, 10);
  if (Number.isFinite(v)) {
    goldEditing.value = false;
    void sendCmd({ type: "setGold", value: v });
  }
}

function setLevel() {
  const a = currentActor.value;
  const lv = parseInt(levelDraft.value, 10);
  if (a && Number.isFinite(lv) && lv >= 1) {
    void sendCmd({ type: "setActorLevel", actorId: a.id, level: lv });
  }
}

async function gainItem(id: number, delta: number) {
  await sendCmd({ type: "gainItem", subTab: itemSubTab.value, id, delta });
  window.setTimeout(() => void requestItems(), 320);
}

async function gainAllFiltered() {
  await sendCmd({
    type: "gainAllFilteredItems",
    subTab: itemSubTab.value,
    query: itemQuery.value,
    delta: 99,
  });
  window.setTimeout(() => void requestItems(), 380);
}

async function toggleSwitch(id: number, currentVal: unknown) {
  await sendCmd({ type: "setSwitch", id, value: !currentVal });
  window.setTimeout(() => void requestFlags(), 320);
}

async function applyVariable(id: number, fallback: unknown) {
  const val = varDrafts.value[id] ?? String(fallback ?? 0);
  await sendCmd({ type: "setVariable", id, value: val });
  window.setTimeout(() => void requestFlags(), 320);
}

onMounted(() => {
  if (window.innerWidth <= 210) {
    compact.value = true;
  }
  void pollLive();
  pollTimer = window.setInterval(() => void pollLive(), 300);
});

onBeforeUnmount(() => {
  if (pollTimer !== null) window.clearInterval(pollTimer);
  if (toastTimer !== null) window.clearTimeout(toastTimer);
});
</script>

<template>
  <!-- 化小悬浮胶囊形态（全桌面可自由拖动，位于游戏窗口外） -->
  <div v-if="compact" class="cw-pill">
    <div class="cw-pill-drag" data-tauri-drag-region title="按住拖动到桌面任意位置">
      <span class="cw-dot" :class="{ on: snap?.connected }" />
      <span class="cw-pill-label">修改器</span>
      <span class="cw-speed" :class="{ active: speedActive }">{{ speedBadgeText }}</span>
    </div>
    <button type="button" class="cw-pill-btn" title="展开修改器面板" @click="toggleCompact(false)">
      ⤢
    </button>
  </div>

  <!-- 展开面板形态（SakuGame 独立置顶窗口） -->
  <div v-else class="cw-panel">
    <header class="cw-head" data-tauri-drag-region>
      <div class="cw-head-left" data-tauri-drag-region>
        <span class="cw-dot" :class="{ on: snap?.connected }" />
        <span class="cw-title" data-tauri-drag-region>
          {{ snap?.game_title ? snap.game_title : "Saku 实时修改器" }}
        </span>
      </div>
      <span class="cw-speed" :class="{ active: speedActive }">{{ speedBadgeText }}</span>
      <button type="button" class="cw-icon-btn" title="化小为悬浮胶囊" @click="toggleCompact(true)">
        —
      </button>
      <button type="button" class="cw-icon-btn" title="关闭修改器窗口" @click="closeWindow">
        ×
      </button>
    </header>

    <div class="cw-conn-bar">
      <span v-if="snap?.connected && snap?.ready" class="cw-ok">
        已连接 {{ snap.engine.toUpperCase() }} 游戏 · 实时生效中
      </span>
      <span v-else-if="snap?.connected" class="cw-wait">
        已连上游戏进程 · 进入或读取存档后解锁全部数值
      </span>
      <span v-else class="cw-wait">
        等待游戏连接…（启动 MV/MZ 游戏将自动接入）
      </span>
    </div>

    <nav class="cw-tabs">
      <button type="button" class="cw-tab" :class="{ on: activeTab === 'quick' }" @click="activeTab = 'quick'">
        常用
      </button>
      <button type="button" class="cw-tab" :class="{ on: activeTab === 'stats' }" @click="activeTab = 'stats'">
        属性
      </button>
      <button type="button" class="cw-tab" :class="{ on: activeTab === 'items' }" @click="activeTab = 'items'">
        物品
      </button>
      <button type="button" class="cw-tab" :class="{ on: activeTab === 'flags' }" @click="activeTab = 'flags'">
        开关/变量
      </button>
    </nav>

    <main class="cw-body">
      <!-- Tab 1: 常用 -->
      <template v-if="activeTab === 'quick'">
        <section class="cw-sec">
          <div class="cw-sec-title">游戏加速（按住左下角 Ctrl 生效）</div>
          <div class="cw-row">
            <label class="cw-check">
              <input
                type="checkbox"
                :checked="snap?.toggles.ctrlSpeedup ?? true"
                @change="setToggle('ctrlSpeedup', ($event.target as HTMLInputElement).checked)"
              />
              启用左 Ctrl 加速
            </label>
            <label class="cw-check">
              <input
                type="checkbox"
                :checked="snap?.toggles.alwaysSpeed ?? false"
                @change="setToggle('alwaysSpeed', ($event.target as HTMLInputElement).checked)"
              />
              常驻加速
            </label>
          </div>
          <div class="cw-row">
            <span class="cw-muted">倍率：</span>
            <button
              v-for="r in SPEED_OPTIONS"
              :key="r"
              type="button"
              class="cw-chip"
              :class="{ on: (snap?.toggles.speedRate ?? 3) === r }"
              @click="setToggle('speedRate', r)"
            >
              {{ r }}x
            </button>
          </div>
        </section>

        <section class="cw-sec">
          <div class="cw-sec-title">实时修改开关</div>
          <div class="cw-grid2">
            <button
              type="button"
              class="cw-toggle"
              :class="{ on: snap?.toggles.godMode }"
              @click="setToggle('godMode', !snap?.toggles.godMode)"
            >
              无敌锁血
            </button>
            <button
              type="button"
              class="cw-toggle"
              :class="{ on: snap?.toggles.oneHitKill }"
              @click="setToggle('oneHitKill', !snap?.toggles.oneHitKill)"
            >
              一击必杀
            </button>
            <button
              type="button"
              class="cw-toggle"
              :class="{ on: snap?.toggles.noEncounter }"
              @click="setToggle('noEncounter', !snap?.toggles.noEncounter)"
            >
              不遇敌
            </button>
            <button
              type="button"
              class="cw-toggle"
              :class="{ on: snap?.toggles.noClip }"
              @click="setToggle('noClip', !snap?.toggles.noClip)"
            >
              地图穿墙
            </button>
            <button
              type="button"
              class="cw-toggle"
              :class="{ on: snap?.toggles.fastMove }"
              @click="setToggle('fastMove', !snap?.toggles.fastMove)"
            >
              走路加速
            </button>
          </div>
        </section>

        <section class="cw-sec">
          <div class="cw-sec-title">快捷动作</div>
          <div class="cw-grid2">
            <button type="button" class="cw-btn" @click="sendCmd({ type: 'healAll' })">全队满血满蓝</button>
            <button type="button" class="cw-btn" @click="sendCmd({ type: 'winBattle' })">战斗直接胜利</button>
            <button type="button" class="cw-btn" @click="sendCmd({ type: 'forceSave' })">强制打开存档</button>
            <button type="button" class="cw-btn" @click="sendCmd({ type: 'gotoTitle' })">返回标题画面</button>
          </div>
        </section>
      </template>

      <!-- Tab 2: 属性 -->
      <template v-else-if="activeTab === 'stats'">
        <div v-if="!snap?.ready" class="cw-empty">进入或读取游戏存档后即可修改金钱与角色属性</div>
        <template v-else>
          <section class="cw-sec">
            <div class="cw-sec-title">金钱（当前：{{ snap.gold }}）</div>
            <div class="cw-row">
              <input
                v-model="goldDraft"
                type="number"
                class="cw-input"
                @focus="goldEditing = true"
                @blur="goldEditing = false"
                @keydown.enter="setGold"
              />
              <button type="button" class="cw-mini" @click="setGold">设定</button>
            </div>
            <div class="cw-row">
              <button type="button" class="cw-chip" @click="sendCmd({ type: 'addGold', delta: 10000 })">+1万</button>
              <button type="button" class="cw-chip" @click="sendCmd({ type: 'addGold', delta: 1000000 })">+100万</button>
              <button type="button" class="cw-chip" @click="sendCmd({ type: 'setGold', value: 99999999 })">拉满</button>
            </div>
          </section>

          <section v-if="currentActor" class="cw-sec">
            <div class="cw-sec-title">角色属性</div>
            <div class="cw-row">
              <select v-model.number="selectedActorId" class="cw-input">
                <option v-for="a in snap.actors" :key="a.id" :value="a.id">
                  {{ a.in_party ? "[队] " : "" }}#{{ a.id }} {{ a.name }}
                </option>
              </select>
            </div>
            <div class="cw-row">
              <span class="cw-muted">等级</span>
              <input v-model="levelDraft" type="number" class="cw-num" @keydown.enter="setLevel" />
              <button type="button" class="cw-mini" @click="setLevel">设定</button>
              <button type="button" class="cw-mini" @click="sendCmd({ type: 'maxActorLevel', actorId: currentActor.id })">
                满级
              </button>
              <button type="button" class="cw-mini" @click="sendCmd({ type: 'learnAllSkills', actorId: currentActor.id })">
                全技能
              </button>
            </div>
            <div class="cw-row">
              <span class="cw-muted">
                HP {{ currentActor.hp }}/{{ currentActor.mhp }} · MP {{ currentActor.mp }}/{{ currentActor.mmp }}
              </span>
              <button type="button" class="cw-mini" @click="sendCmd({ type: 'healActor', actorId: currentActor.id })">
                回满
              </button>
            </div>
            <div class="cw-stat-list">
              <div v-for="(label, idx) in PARAM_LABELS" :key="idx" class="cw-stat-row">
                <span>{{ label }} ({{ currentActor.params[idx] ?? 0 }})</span>
                <button
                  type="button"
                  class="cw-mini"
                  @click="sendCmd({ type: 'addActorParam', actorId: currentActor.id, paramIndex: idx, delta: 50 })"
                >
                  +50
                </button>
                <button
                  type="button"
                  class="cw-mini"
                  @click="sendCmd({ type: 'addActorParam', actorId: currentActor.id, paramIndex: idx, delta: 500 })"
                >
                  +500
                </button>
              </div>
            </div>
          </section>
        </template>
      </template>

      <!-- Tab 3: 物品 -->
      <template v-else-if="activeTab === 'items'">
        <div v-if="!snap?.ready" class="cw-empty">进入或读取游戏存档后即可搜索并修改物品</div>
        <template v-else>
          <div class="cw-row">
            <button type="button" class="cw-chip" :class="{ on: itemSubTab === 'items' }" @click="itemSubTab = 'items'">
              道具
            </button>
            <button type="button" class="cw-chip" :class="{ on: itemSubTab === 'weapons' }" @click="itemSubTab = 'weapons'">
              武器
            </button>
            <button type="button" class="cw-chip" :class="{ on: itemSubTab === 'armors' }" @click="itemSubTab = 'armors'">
              防具
            </button>
            <button type="button" class="cw-mini cw-right" @click="gainAllFiltered">当前全+99</button>
          </div>
          <div class="cw-row">
            <input v-model="itemQuery" class="cw-input" placeholder="搜索物品名称或 ID…" />
            <button type="button" class="cw-mini" @click="requestItems">刷新</button>
          </div>
          <div class="cw-list">
            <div v-if="itemRows.length === 0" class="cw-empty">暂无匹配物品</div>
            <div v-for="row in itemRows" :key="row.id" class="cw-list-row">
              <span class="cw-name" :title="row.name">#{{ row.id }} {{ row.name }}</span>
              <span class="cw-count">{{ row.count ?? 0 }}</span>
              <button type="button" class="cw-mini" @click="gainItem(row.id, -1)">-1</button>
              <button type="button" class="cw-mini" @click="gainItem(row.id, 1)">+1</button>
              <button type="button" class="cw-mini" @click="gainItem(row.id, 10)">+10</button>
              <button type="button" class="cw-mini" @click="gainItem(row.id, 99)">+99</button>
            </div>
            <div v-if="itemTotal > itemRows.length" class="cw-muted">
              仅显示前 {{ itemRows.length }} 条（共 {{ itemTotal }} 条），可输入关键词筛选
            </div>
          </div>
        </template>
      </template>

      <!-- Tab 4: 开关/变量 -->
      <template v-else>
        <div v-if="!snap?.ready" class="cw-empty">进入或读取游戏存档后即可检索开关与变量</div>
        <template v-else>
          <div class="cw-row">
            <button
              type="button"
              class="cw-chip"
              :class="{ on: flagSubTab === 'switches' }"
              @click="flagSubTab = 'switches'"
            >
              开关
            </button>
            <button
              type="button"
              class="cw-chip"
              :class="{ on: flagSubTab === 'variables' }"
              @click="flagSubTab = 'variables'"
            >
              变量
            </button>
            <label class="cw-check cw-right">
              <input v-model="flagNonZeroOnly" type="checkbox" />
              仅已开/非零
            </label>
          </div>
          <div class="cw-row">
            <input v-model="flagQuery" class="cw-input" placeholder="搜索编号或名称（如 好感 / CG / 回想）…" />
            <button type="button" class="cw-mini" @click="requestFlags">刷新</button>
          </div>
          <div class="cw-list">
            <div v-if="flagRows.length === 0" class="cw-empty">暂无匹配条目</div>
            <div v-for="row in flagRows" :key="row.id" class="cw-list-row">
              <span class="cw-name" :title="`#${row.id} ${row.name}`">
                #{{ row.id }} {{ row.name || "(未命名)" }}
              </span>
              <template v-if="flagSubTab === 'switches'">
                <button
                  type="button"
                  class="cw-chip"
                  :class="{ on: Boolean(row.value) }"
                  @click="toggleSwitch(row.id, row.value)"
                >
                  {{ row.value ? "ON" : "OFF" }}
                </button>
              </template>
              <template v-else>
                <input
                  class="cw-num"
                  :value="varDrafts[row.id] ?? String(row.value ?? 0)"
                  @input="varDrafts[row.id] = ($event.target as HTMLInputElement).value"
                  @keydown.enter="applyVariable(row.id, row.value)"
                />
                <button type="button" class="cw-mini" @click="applyVariable(row.id, row.value)">改</button>
              </template>
            </div>
            <div v-if="flagTotal > flagRows.length" class="cw-muted">
              仅显示前 {{ flagRows.length }} 条（共 {{ flagTotal }} 条），可输入关键词筛选
            </div>
          </div>
        </template>
      </template>
    </main>

    <div v-if="toastText" class="cw-toast">{{ toastText }}</div>
  </div>
</template>

<style scoped>
.cw-pill {
  width: 100vw;
  height: 100vh;
  display: flex;
  align-items: center;
  background: #131722;
  border: 1px solid rgba(116, 164, 255, 0.55);
  color: #e8edf7;
  padding: 0 6px 0 9px;
  gap: 6px;
  user-select: none;
  overflow: hidden;
}
.cw-pill-drag {
  flex: 1;
  min-width: 0;
  height: 100%;
  display: flex;
  align-items: center;
  gap: 6px;
  cursor: move;
}
.cw-pill-label {
  font-size: 12px;
  font-weight: 700;
  white-space: nowrap;
}
.cw-pill-btn {
  width: 24px;
  height: 24px;
  border-radius: 6px;
  border: 1px solid rgba(255, 255, 255, 0.22);
  background: rgba(255, 255, 255, 0.09);
  color: #fff;
  cursor: pointer;
  padding: 0;
  font-size: 12px;
}
.cw-pill-btn:hover {
  background: rgba(96, 165, 250, 0.35);
}

.cw-panel {
  width: 100vw;
  height: 100vh;
  display: flex;
  flex-direction: column;
  background: #10141e;
  border: 1px solid rgba(255, 255, 255, 0.16);
  color: #e8edf7;
  font-size: 12px;
  user-select: none;
  position: relative;
  overflow: hidden;
}
.cw-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 8px 10px;
  background: #192030;
  border-bottom: 1px solid rgba(255, 255, 255, 0.1);
  cursor: move;
}
.cw-head-left {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 6px;
}
.cw-title {
  font-weight: 700;
  font-size: 12.5px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cw-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: #f59e0b;
  flex-shrink: 0;
}
.cw-dot.on {
  background: #34d399;
  box-shadow: 0 0 6px #34d399;
}
.cw-speed {
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  background: rgba(255, 255, 255, 0.1);
  color: #b9c7df;
  white-space: nowrap;
}
.cw-speed.active {
  background: #f59e0b;
  color: #111;
  font-weight: 700;
}
.cw-icon-btn {
  width: 24px;
  height: 22px;
  border-radius: 6px;
  border: 1px solid rgba(255, 255, 255, 0.18);
  background: rgba(255, 255, 255, 0.08);
  color: #fff;
  cursor: pointer;
  padding: 0;
  font-weight: 700;
}
.cw-icon-btn:hover {
  background: rgba(255, 255, 255, 0.2);
}
.cw-conn-bar {
  padding: 4px 10px;
  font-size: 11px;
  background: rgba(255, 255, 255, 0.03);
  border-bottom: 1px solid rgba(255, 255, 255, 0.07);
}
.cw-ok {
  color: #6ee7b7;
}
.cw-wait {
  color: #94a3b8;
}
.cw-tabs {
  display: flex;
  background: #141926;
  border-bottom: 1px solid rgba(255, 255, 255, 0.1);
}
.cw-tab {
  flex: 1;
  padding: 7px 4px;
  border: none;
  background: transparent;
  color: #9eb0cc;
  cursor: pointer;
  font-size: 12px;
  font-weight: 600;
  border-bottom: 2px solid transparent;
}
.cw-tab.on {
  color: #fff;
  border-bottom-color: #60a5fa;
  background: rgba(96, 165, 250, 0.1);
}
.cw-body {
  flex: 1;
  overflow-y: auto;
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.cw-sec {
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding: 9px;
  border-radius: 8px;
  background: rgba(255, 255, 255, 0.04);
  border: 1px solid rgba(255, 255, 255, 0.08);
}
.cw-sec-title {
  font-size: 11px;
  color: #93c5fd;
  font-weight: 700;
}
.cw-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}
.cw-right {
  margin-left: auto;
}
.cw-grid2 {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 6px;
}
.cw-toggle,
.cw-btn,
.cw-chip,
.cw-mini {
  border-radius: 6px;
  border: 1px solid rgba(255, 255, 255, 0.18);
  background: rgba(255, 255, 255, 0.07);
  color: #e8edf7;
  cursor: pointer;
  font-size: 12px;
  padding: 5px 8px;
}
.cw-toggle.on,
.cw-chip.on {
  background: rgba(59, 130, 246, 0.34);
  border-color: #60a5fa;
  color: #fff;
  font-weight: 600;
}
.cw-mini {
  padding: 2px 6px;
  font-size: 11px;
}
.cw-toggle:hover,
.cw-btn:hover,
.cw-chip:hover,
.cw-mini:hover {
  background: rgba(255, 255, 255, 0.16);
}
.cw-input,
.cw-num {
  background: #0a0d14;
  border: 1px solid rgba(255, 255, 255, 0.2);
  border-radius: 6px;
  color: #fff;
  padding: 4px 7px;
  font-size: 12px;
  user-select: text;
}
.cw-input {
  flex: 1;
  min-width: 80px;
}
.cw-num {
  width: 68px;
}
.cw-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
}
.cw-muted {
  color: #94a3b8;
  font-size: 11px;
}
.cw-empty {
  padding: 24px 8px;
  text-align: center;
  color: #94a3b8;
}
.cw-stat-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.cw-stat-row {
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 3px 0;
  border-bottom: 1px dashed rgba(255, 255, 255, 0.07);
}
.cw-stat-row span {
  flex: 1;
  font-size: 11.5px;
}
.cw-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.cw-list-row {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 4px;
  border-radius: 5px;
  background: rgba(255, 255, 255, 0.035);
}
.cw-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 11.5px;
}
.cw-count {
  min-width: 26px;
  text-align: right;
  color: #93c5fd;
  font-weight: 700;
  font-size: 11.5px;
}
.cw-toast {
  position: absolute;
  left: 50%;
  bottom: 10px;
  transform: translateX(-50%);
  padding: 4px 12px;
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.96);
  border: 1px solid #60a5fa;
  color: #fff;
  font-size: 11px;
  pointer-events: none;
  white-space: nowrap;
}
</style>
