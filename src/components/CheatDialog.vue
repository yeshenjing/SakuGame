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
  ctrl_speedup: true,
  speed_rate: 3,
  start_collapsed: false,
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

async function installCheat() {
  if (!status.value?.supported || busy.value) return;
  working.value = true;
  errorMsg.value = "";
  try {
    const updated = await api.cheatInstall(props.gameId, config.value);
    status.value = updated;
    config.value = { ...updated.config };
    emit(
      "toast",
      updated.installed
        ? "已启用游戏内实时修改器，启动游戏后悬浮窗将直接常驻显示"
        : "修改器配置已更新",
    );
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    working.value = false;
  }
}

async function uninstallCheat() {
  if (!status.value?.installed || busy.value) return;
  const ok = await askConfirm(
    "卸载修改器并还原",
    "将移除游戏目录中的 SakuCheat.js，并从备份 100% 还原原始 plugins.js。\n建议先关闭游戏。确定继续吗？",
    { confirmText: "卸载还原", danger: true },
  );
  if (!ok) return;
  working.value = true;
  errorMsg.value = "";
  try {
    const updated = await api.cheatUninstall(props.gameId);
    status.value = updated;
    emit("toast", "已卸载修改器并还原原始 plugins.js");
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
          <span>游戏内实时修改器</span>
          <span v-if="status" class="ch-pill" :class="{ off: !status.supported, on: status.installed }">
            {{ !status.supported ? "不支持" : status.installed ? `${status.engine.toUpperCase()} · 已启用` : `${status.engine.toUpperCase()} · 未启用` }}
          </span>
        </div>
        <button class="sm" :disabled="working" @click="close">关闭</button>
      </div>

      <div class="meta-dialog-body">
        <div v-if="loading" class="ch-muted">正在检测游戏引擎与修改器状态…</div>
        <div v-else-if="errorMsg" class="ch-error">{{ errorMsg }}</div>

        <template v-if="status">
          <div v-if="!status.supported" class="ch-warn">
            当前游戏暂不支持实时修改器注入（目前支持 RPG Maker MV / MZ）。
          </div>

          <section class="ch-box">
            <div class="ch-features">
              <div class="ch-feat-title">进游戏自动常驻悬浮窗（和 MTool 一样可自由拖动、点「—」化小）</div>
              <ul>
                <li><b>左 Ctrl 游戏加速</b>：按住左下角 <code>Ctrl</code> 键实时加速（2x / 3x / 5x / 10x），松开即恢复，也支持面板内切换常驻加速。</li>
                <li><b>常用开关</b>：无敌锁血、一击必杀、战斗直接胜利、不遇敌、地图穿墙、走路加速、随时强制存档。</li>
                <li><b>数值与物品</b>：实时修改金钱、角色等级/HP/MP/八维属性/解锁全技能；按名搜索增减道具、武器、防具。</li>
                <li><b>开关与变量</b>：按编号或名称实时检索并修改游戏 Switches / Variables（好感 / CG / 回想调试）。</li>
              </ul>
            </div>
            <div v-if="status.js_dir" class="ch-path">
              插件目录：{{ status.js_dir }}/plugins/SakuCheat.js
              <span v-if="status.has_backup"> · 已备份原始 plugins.js</span>
            </div>
          </section>

          <section v-if="status.supported" class="ch-config">
            <h4>默认启动参数</h4>
            <div class="ch-row">
              <label>左 Ctrl 加速</label>
              <label class="ch-check">
                <input v-model="config.ctrl_speedup" type="checkbox" :disabled="busy" />
                启用按住左下角 Ctrl 加速游戏
              </label>
            </div>
            <div class="ch-row">
              <label>默认加速倍率</label>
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
                启动游戏时先化小为悬浮胶囊（随时点击展开、自由拖动）
              </label>
            </div>
          </section>

          <section v-if="status.supported" class="ch-actions">
            <button class="primary" :disabled="busy" @click="installCheat">
              {{ working ? "处理中…" : status.installed ? "更新修改器配置" : "启用实时修改器" }}
            </button>
            <button class="danger" :disabled="busy || !status.installed" @click="uninstallCheat">
              卸载并还原原游戏
            </button>
          </section>
          <p class="ch-hint">
            首次启用前会自动把游戏原始 plugins.js 备份到 .saku/cheat_backup/；卸载后 100% 还原，不留任何残留。请先关闭游戏再启用或卸载。
          </p>
        </template>
      </div>

      <div class="meta-dialog-foot">
        <span class="meta-foot-note">SakuCheat v{{ status?.plugin_version ?? "1.0.0" }} · 仅注入游戏内悬浮面板，不修改存档结构</span>
        <div class="meta-foot-btns">
          <button class="sm" :disabled="working" @click="close">关闭</button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ch-dialog {
  width: min(560px, 94vw);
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
  margin-bottom: 6px;
}
.ch-features ul {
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
  grid-template-columns: 96px 1fr;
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
