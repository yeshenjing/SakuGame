<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { api, errorText } from "../api";
import { askConfirm } from "../confirm";
import type { CheatConfig, CheatStatus } from "../types";

const props = defineProps<{
  open: boolean;
  gameId: number;
}>();

const emit = defineEmits<{
  close: [];
  toast: [text: string, error?: boolean];
}>();

const status = ref<CheatStatus | null>(null);
const config = ref<CheatConfig>({
  auto_open_on_launch: true,
  ctrl_speedup: true,
  speed_rate: 3,
  start_collapsed: false,
  auto_minimize_main: true,
  auto_close_cheat_on_exit: false,
});
const loading = ref(false);
const working = ref(false);
const errorMsg = ref("");
let loadSeq = 0;

const SPEED_OPTIONS = [2, 3, 5, 10];
const busy = computed(() => loading.value || working.value);

async function load() {
  const seq = ++loadSeq;
  loading.value = true;
  errorMsg.value = "";
  try {
    const st = await api.cheatStatus(props.gameId);
    if (seq !== loadSeq) return;
    status.value = st;
    config.value = { ...st.config };
  } catch (e) {
    if (seq !== loadSeq) return;
    errorMsg.value = errorText(e);
    status.value = null;
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

watch(
  () => props.open,
  (open) => {
    if (open) void load();
  },
  { immediate: true },
);

watch(
  () => props.gameId,
  () => {
    if (props.open) void load();
  },
);

async function saveDefaults() {
  if (busy.value) return;
  working.value = true;
  errorMsg.value = "";
  try {
    const saved = await api.cheatSaveConfig(config.value);
    config.value = { ...saved };
    if (status.value?.supported && status.value.installed) {
      status.value = await api.cheatInstall(props.gameId, saved);
    }
    emit("toast", "修改器全局默认设置已保存");
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    working.value = false;
  }
}

async function openFloatingWindow() {
  try {
    await api.cheatSaveConfig(config.value);
    await api.cheatOpenWindow();
    emit("toast", "已打开独立置顶修改器窗口（可自由拖到游戏窗口外）");
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function uninstallCheat() {
  if (!status.value?.installed || busy.value) return;
  const ok = await askConfirm(
    "卸载桥接插件并还原",
    "将移除该游戏目录中的 SakuCheat.js，并从备份 100% 还原原始 plugins.js。\n建议先关闭游戏。确定继续吗？",
    { confirmText: "卸载还原", danger: true },
  );
  if (!ok) return;
  working.value = true;
  errorMsg.value = "";
  try {
    const updated = await api.cheatUninstall(props.gameId);
    status.value = updated;
    emit("toast", "已卸载桥接插件并还原原始 plugins.js");
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    working.value = false;
  }
}

function close() {
  if (!working.value) emit("close");
}
</script>

<template>
  <div v-if="open" class="meta-mask" @click.self="close">
    <div class="meta-dialog ch-dialog">
      <div class="meta-dialog-head">
        <div class="meta-dialog-title">
          <span>独立实时修改器设置</span>
          <span v-if="status" class="ch-pill" :class="{ off: !status.supported, on: status.installed }">
            {{ !status.supported ? "非 MV/MZ" : status.installed ? `${status.engine.toUpperCase()} · 已接入` : `${status.engine.toUpperCase()} · 启动自动接入` }}
          </span>
        </div>
        <button class="sm" :disabled="working" @click="close">关闭</button>
      </div>

      <div class="meta-dialog-body">
        <div v-if="loading" class="ch-muted">正在检测游戏引擎与修改器状态…</div>
        <div v-else-if="errorMsg" class="ch-error">{{ errorMsg }}</div>

        <template v-if="status">
          <div v-if="!status.supported" class="ch-warn">
            当前游戏不是 RPG Maker MV / MZ 引擎，启动时不会自动接入修改器。
          </div>

          <section class="ch-box">
            <div class="ch-feat-title">独立置顶窗口（属于 SakuGame 进程，不占游戏画面、可拖到游戏外任意位置）</div>
            <ul>
              <li><b>开游即弹</b>：默认开启后，从 SakuGame 启动任意 MV/MZ 游戏都会自动接入并弹出独立修改器窗口，无需每次手工配置。</li>
              <li><b>零遮挡</b>：游戏内只注入极简无 UI 桥接插件，修改器窗口本身独立悬停在桌面，可拖出游戏窗外、点「—」化小成悬浮胶囊。</li>
              <li><b>左 Ctrl 实时加速</b>：游戏内按住左下角 <code>Ctrl</code> 键立即加速（2x / 3x / 5x / 10x），松开恢复。</li>
            </ul>
            <div v-if="status.js_dir" class="ch-path">
              桥接目录：{{ status.js_dir }}/plugins/SakuCheat.js
              <span v-if="status.has_backup"> · 已备份原始 plugins.js</span>
            </div>
          </section>

          <section class="ch-config">
            <h4>全局默认设置</h4>
            <div class="ch-row">
              <label>自动弹出</label>
              <label class="ch-check">
                <input v-model="config.auto_open_on_launch" type="checkbox" :disabled="busy" />
                启动 MV/MZ 游戏时自动接入并弹出独立修改器窗口（推荐）
              </label>
            </div>
            <div class="ch-row">
              <label>左 Ctrl 加速</label>
              <label class="ch-check">
                <input v-model="config.ctrl_speedup" type="checkbox" :disabled="busy" />
                启用按住左下角 Ctrl 加速游戏
              </label>
            </div>
            <div class="ch-row">
              <label>默认倍率</label>
              <div class="ch-speeds">
                <button
                  v-for="r in SPEED_OPTIONS"
                  :key="r"
                  type="button"
                  class="sm"
                  :class="{ primary: config.speed_rate === r }"
                  :disabled="busy"
                  @click="config.speed_rate = r"
                >
                  {{ r }}x
                </button>
              </div>
            </div>
            <div class="ch-row">
              <label>初始形态</label>
              <label class="ch-check">
                <input v-model="config.start_collapsed" type="checkbox" :disabled="busy" />
                弹出时先化小为悬浮胶囊（随时点击 ⤢ 展开）
              </label>
            </div>
          </section>

          <section class="ch-actions">
            <button class="primary" :disabled="busy" @click="saveDefaults">
              {{ working ? "保存中…" : "保存默认设置" }}
            </button>
            <button :disabled="busy" @click="openFloatingWindow">
              立即打开独立修改器窗口
            </button>
            <button
              v-if="status.supported"
              class="danger"
              :disabled="busy || !status.installed"
              @click="uninstallCheat"
            >
              卸载并还原原游戏
            </button>
          </section>
          <p class="ch-hint">
            首次自动接入前会自动将游戏原始 plugins.js 备份到 .saku/cheat_backup/；随时可点「卸载并还原原游戏」100% 恢复原样。
          </p>
        </template>
      </div>

      <div class="meta-dialog-foot">
        <span class="meta-foot-note">SakuCheat v{{ status?.plugin_version ?? "2.0.0" }} · SakuGame 独立子窗口 + 本地桥接</span>
        <div class="meta-foot-btns">
          <button class="sm" :disabled="working" @click="close">关闭</button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ch-dialog {
  width: min(570px, 94vw);
}
.ch-pill {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-elev);
  border: 1px solid var(--border);
  color: var(--text-dim);
}
.ch-pill.on {
  background: rgba(52, 211, 153, 0.16);
  border-color: rgba(52, 211, 153, 0.45);
  color: #6ee7b7;
}
.ch-pill.off {
  opacity: 0.7;
}
.ch-muted {
  color: var(--text-faint);
  font-size: 13px;
}
.ch-error {
  padding: 10px 12px;
  border-radius: 8px;
  background: rgba(224, 92, 92, 0.14);
  border: 1px solid rgba(224, 92, 92, 0.4);
  color: #fca5a5;
  font-size: 12.5px;
}
.ch-warn {
  padding: 10px 12px;
  border-radius: 8px;
  background: rgba(245, 158, 11, 0.12);
  border: 1px solid rgba(245, 158, 11, 0.35);
  color: #fcd34d;
  font-size: 12.5px;
}
.ch-box {
  padding: 12px;
  border-radius: 9px;
  background: var(--bg-elev);
  border: 1px solid var(--border);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.ch-feat-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text);
}
.ch-box ul {
  margin: 0;
  padding-left: 18px;
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-dim);
}
.ch-path {
  font-size: 11.5px;
  color: var(--text-faint);
  word-break: break-all;
}
.ch-config {
  padding: 12px;
  border-radius: 9px;
  background: var(--bg-elev);
  border: 1px solid var(--border);
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.ch-config h4 {
  margin: 0;
  font-size: 13px;
  color: var(--text);
}
.ch-row {
  display: grid;
  grid-template-columns: 92px 1fr;
  align-items: center;
  gap: 10px;
  font-size: 12.5px;
}
.ch-row > label:first-child {
  color: var(--text-faint);
}
.ch-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
  color: var(--text);
}
.ch-speeds {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.ch-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.ch-hint {
  margin: 0;
  font-size: 11.5px;
  color: var(--text-faint);
  line-height: 1.5;
}
</style>
