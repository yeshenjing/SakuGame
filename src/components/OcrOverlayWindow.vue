<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen } from "@tauri-apps/api/event";
import { api, errorText } from "../api";
import type { OcrStateSnapshot } from "../types";

interface LangOption {
  value: string;
  label: string;
}

const LANGUAGES: LangOption[] = [
  { value: "ja", label: "日语" },
  { value: "en", label: "英语" },
  { value: "ko", label: "韩语" },
  { value: "ru", label: "俄语" },
];

const STORAGE_KEY_OPACITY = "saku_ocr_overlay_opacity";
const STORAGE_KEY_FONT_SIZE = "saku_ocr_overlay_font_size";
const STORAGE_KEY_SHOW_SOURCE = "saku_ocr_overlay_show_source";
const OPACITY_MIN = 0.35;
const OPACITY_MAX = 0.95;
const OPACITY_DEFAULT = 0.78;
const FONT_SIZE_MIN = 14;
const FONT_SIZE_MAX = 32;
const FONT_SIZE_DEFAULT = 20;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function readStoredNumber(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw === null) return fallback;
    const parsed = Number(raw);
    return Number.isFinite(parsed) ? clamp(parsed, min, max) : fallback;
  } catch {
    return fallback;
  }
}

function readStoredBoolean(key: string, fallback: boolean): boolean {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw === "1" || raw === "true") return true;
    if (raw === "0" || raw === "false") return false;
    return fallback;
  } catch {
    return fallback;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // localStorage 不可用时仅丢失本次偏好，不影响字幕功能。
  }
}

const state = ref<OcrStateSnapshot | null>(null);
const actionError = ref("");
const busy = ref(false);

const panelOpacity = ref(
  readStoredNumber(STORAGE_KEY_OPACITY, OPACITY_DEFAULT, OPACITY_MIN, OPACITY_MAX),
);
const fontSize = ref(
  Math.round(readStoredNumber(STORAGE_KEY_FONT_SIZE, FONT_SIZE_DEFAULT, FONT_SIZE_MIN, FONT_SIZE_MAX)),
);
const showSource = ref(readStoredBoolean(STORAGE_KEY_SHOW_SOURCE, true));

const sourceLang = computed(() => state.value?.source_lang || "ja");
const isWatching = computed(() => Boolean(state.value?.watching));
const hasRegion = computed(() => Boolean(state.value?.last_region));
const isClickThrough = computed(() => Boolean(state.value?.click_through));
const hasSource = computed(() => Boolean(state.value?.last_source?.trim()));
const hasTranslation = computed(() => Boolean(state.value?.last_translated?.trim()));
const hasResult = computed(() => hasTranslation.value || (showSource.value && hasSource.value));
const elapsedMs = computed(() => Math.max(0, Math.round(state.value?.last_elapsed_ms ?? 0)));
const opacityPercent = computed(() => Math.round(panelOpacity.value * 100));

const panelStyle = computed(() => ({
  backgroundColor: `rgba(15, 23, 42, ${panelOpacity.value.toFixed(2)})`,
}));
const subtitleStyle = computed(() => ({ fontSize: `${fontSize.value}px` }));

watch(panelOpacity, (value) => writeStorage(STORAGE_KEY_OPACITY, String(value)));
watch(fontSize, (value) => writeStorage(STORAGE_KEY_FONT_SIZE, String(value)));
watch(showSource, (value) => writeStorage(STORAGE_KEY_SHOW_SOURCE, value ? "1" : "0"));

function toggleSource(): void {
  showSource.value = !showSource.value;
}

function changeFontSize(delta: number): void {
  fontSize.value = clamp(Math.round(fontSize.value + delta), FONT_SIZE_MIN, FONT_SIZE_MAX);
}

function applyTransparentBackground(): void {
  document.documentElement.style.background = "transparent";
  document.body.style.background = "transparent";
}

let unlistenState: (() => void) | null = null;
let disposed = false;
let eventReceived = false;

async function initOcr(): Promise<void> {
  try {
    const unlisten = await listen<OcrStateSnapshot>("ocr://state", (event) => {
      if (disposed) return;
      eventReceived = true;
      state.value = event.payload;
    });
    if (disposed) {
      unlisten();
      return;
    }
    unlistenState = unlisten;
  } catch (err) {
    if (!disposed) {
      actionError.value = errorText(err);
    }
  }

  if (disposed) return;
  try {
    const snapshot = await api.ocrGetState();
    if (!disposed && !eventReceived) {
      state.value = snapshot;
    }
  } catch (err) {
    if (!disposed) {
      const message = errorText(err);
      actionError.value = actionError.value ? `${actionError.value}；${message}` : message;
    }
  }
}

onMounted(() => {
  applyTransparentBackground();
  void initOcr();
});

onBeforeUnmount(() => {
  disposed = true;
  if (unlistenState) {
    try {
      unlistenState();
    } catch {
      // 监听器已失效时忽略。
    }
    unlistenState = null;
  }
});

async function runAction<T>(action: () => Promise<T>): Promise<T | undefined> {
  if (busy.value) return undefined;
  busy.value = true;
  actionError.value = "";
  try {
    return await action();
  } catch (err) {
    actionError.value = errorText(err);
    return undefined;
  } finally {
    busy.value = false;
  }
}

function startOnceSnip(): void {
  void runAction(async () => {
    await api.ocrStartSnip("once");
  });
}

function startWatchSnip(): void {
  void runAction(async () => {
    await api.ocrStartSnip("watch");
  });
}

function toggleWatch(): void {
  void runAction(async () => {
    if (isWatching.value) {
      state.value = await api.ocrSetWatching(false);
      return;
    }
    if (hasRegion.value) {
      state.value = await api.ocrSetWatching(true);
      return;
    }
    await api.ocrStartSnip("watch");
  });
}

function runOnce(): void {
  if (!hasRegion.value) return;
  void runAction(async () => {
    await api.ocrRunOnce();
  });
}

function enableClickThrough(): void {
  void runAction(async () => {
    state.value = await api.ocrSetConfig({ click_through: true });
  });
}

async function onLanguageChange(event: Event): Promise<void> {
  const select = event.target as HTMLSelectElement;
  const value = select.value;
  const next = await runAction(async () => {
    return api.ocrSetConfig({ source_lang: value });
  });
  if (!next) {
    select.value = sourceLang.value;
    return;
  }
  state.value = next;
}

function closeOverlay(): void {
  actionError.value = "";
  void api.ocrCloseOverlay().catch((err) => {
    if (!disposed) {
      actionError.value = errorText(err);
    }
  });
}
</script>

<template>
  <div class="overlay-root">
    <section class="overlay-panel" :style="panelStyle">
      <header class="overlay-toolbar" data-tauri-drag-region>
        <span class="drag-grip" data-tauri-drag-region title="拖动窗口" aria-hidden="true">⋮⋮</span>

        <select
          class="lang-select"
          :value="sourceLang"
          :disabled="busy"
          aria-label="识别语种"
          title="识别语种"
          @change="onLanguageChange"
        >
          <option v-for="lang in LANGUAGES" :key="lang.value" :value="lang.value">
            {{ lang.label }}
          </option>
        </select>

        <button
          type="button"
          class="tool-btn"
          :disabled="busy"
          title="框选屏幕区域并翻译一次 (Alt+X)"
          @click="startOnceSnip"
        >
          ✂ 框选 (Alt+X)
        </button>

        <button
          type="button"
          class="tool-btn"
          :disabled="busy"
          :title="isWatching ? '暂停自动追翻 (Alt+Q)' : '锁定并追翻对话框 (Alt+Q)'"
          @click="toggleWatch"
        >
          {{ isWatching ? "⏸ 暂停追翻" : "🔒 锁定追翻" }} (Alt+Q)
        </button>

        <button
          type="button"
          class="tool-btn small-btn"
          :disabled="busy"
          title="重新框选对话框区域"
          @click="startWatchSnip"
        >
          重选区
        </button>

        <button
          type="button"
          class="tool-btn"
          :disabled="!hasRegion || busy"
          title="对当前选区立即重新识别"
          @click="runOnce"
        >
          🔄 重识
        </button>

        <button
          type="button"
          class="tool-btn"
          :class="{ 'is-on': showSource }"
          :aria-pressed="showSource"
          title="显示/隐藏识别出的原文"
          @click="toggleSource"
        >
          原文
        </button>

        <div class="font-controls" :title="`字幕字号：${fontSize}px（14px ~ 32px）`">
          <button
            type="button"
            class="tool-btn icon-btn"
            :disabled="fontSize <= FONT_SIZE_MIN"
            aria-label="减小字号"
            @click="changeFontSize(-1)"
          >
            A-
          </button>
          <button
            type="button"
            class="tool-btn icon-btn"
            :disabled="fontSize >= FONT_SIZE_MAX"
            aria-label="增大字号"
            @click="changeFontSize(1)"
          >
            A+
          </button>
        </div>

        <label class="opacity-control" :title="`背景透明度：${panelOpacity.toFixed(2)}（0.35 ~ 0.95）`">
          <span>透明</span>
          <input
            v-model.number="panelOpacity"
            class="opacity-slider"
            type="range"
            :min="OPACITY_MIN"
            :max="OPACITY_MAX"
            step="0.01"
            aria-label="背景透明度"
          />
          <span class="opacity-value">{{ opacityPercent }}%</span>
        </label>

        <button
          type="button"
          class="tool-btn"
          :disabled="busy || isClickThrough"
          title="开启鼠标穿透，按 Alt+C 恢复操作"
          @click="enableClickThrough"
        >
          🖱 穿透 (Alt+C)
        </button>

        <button
          type="button"
          class="tool-btn close-btn"
          title="关闭悬浮字幕窗"
          aria-label="关闭悬浮字幕窗"
          @click="closeOverlay"
        >
          ✕
        </button>
      </header>

      <main class="ocr-stage">
        <div v-if="!state" class="state-loading">正在读取 OCR 状态…</div>

        <div v-else-if="!state.engine_ready" class="engine-warning" role="alert">
          <div class="engine-warning-title">
            未检测到离线 RapidOCR 引擎（<code>Z:\SakuRuntime\Ocr</code>）
          </div>
          <div class="engine-warning-sub">请先安装离线 RapidOCR 引擎，再使用框选翻译与自动追翻。</div>
        </div>

        <div v-else class="ocr-subtitles" :style="subtitleStyle">
          <div v-if="showSource && hasSource" class="ocr-source">{{ state.last_source }}</div>
          <div v-if="hasTranslation" class="ocr-translation">{{ state.last_translated }}</div>
          <div v-if="!hasResult" class="ocr-empty-hint">
            按 Alt+X 框选翻译，或按 Alt+Q 锁定对话框自动追翻
          </div>
        </div>
      </main>

      <footer class="status-bar">
        <span class="watch-status" :class="{ watching: isWatching }">
          <span class="status-dot" aria-hidden="true"></span>
          {{ isWatching ? "追翻监控中" : "待命" }}
        </span>
        <span v-if="state" class="elapsed-text">耗时 {{ elapsedMs }} ms</span>
        <span v-if="state?.last_error" class="error-text" :title="state.last_error">
          {{ state.last_error }}
        </span>
        <span v-if="actionError" class="error-text" :title="actionError">{{ actionError }}</span>
      </footer>

      <div v-if="isClickThrough" class="click-through-hint" role="status">
        已鼠标穿透 · 按 Alt+C 恢复操作
      </div>
    </section>
  </div>
</template>

<style scoped>
.overlay-root {
  position: fixed;
  inset: 0;
  box-sizing: border-box;
  padding: 4px;
  overflow: hidden;
  background: transparent;
  color: #f8fafc;
  font-family: "Segoe UI", "Microsoft YaHei", "PingFang SC", "Noto Sans SC", system-ui, sans-serif;
  color-scheme: dark;
  user-select: none;
  -webkit-user-select: none;
}

.overlay-panel {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-height: 0;
  overflow: hidden;
  border: 1px solid rgba(148, 163, 184, 0.22);
  border-radius: 14px;
  background-color: rgba(15, 23, 42, 0.78);
  box-shadow:
    0 10px 28px rgba(0, 0, 0, 0.38),
    inset 0 1px 0 rgba(255, 255, 255, 0.05);
  backdrop-filter: blur(12px) saturate(115%);
  -webkit-backdrop-filter: blur(12px) saturate(115%);
}

.overlay-toolbar {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
  padding: 7px 9px 6px;
  border-bottom: 1px solid rgba(148, 163, 184, 0.16);
}

.drag-grip {
  flex: 0 0 auto;
  padding: 0 1px;
  color: #64748b;
  font-size: 13px;
  line-height: 1;
  letter-spacing: -2px;
  cursor: move;
}

.lang-select {
  flex: 0 0 auto;
  width: auto;
  max-width: 84px;
  height: 26px;
  padding: 0 22px 0 8px;
  border: 1px solid rgba(148, 163, 184, 0.24);
  border-radius: 7px;
  background-color: rgba(30, 41, 59, 0.64);
  color: #e2e8f0;
  font-family: inherit;
  font-size: 12px;
  line-height: 1;
  outline: none;
  cursor: pointer;
}

.lang-select:focus-visible {
  border-color: rgba(56, 189, 248, 0.7);
  outline: 2px solid #38bdf8;
  outline-offset: 1px;
}

.lang-select:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.tool-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  height: 26px;
  padding: 0 8px;
  border: 1px solid rgba(148, 163, 184, 0.24);
  border-radius: 7px;
  background: rgba(30, 41, 59, 0.64);
  color: #e2e8f0;
  font-family: inherit;
  font-size: 12px;
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
  transition:
    background-color 0.15s ease,
    border-color 0.15s ease,
    color 0.15s ease;
}

.tool-btn:hover:not(:disabled) {
  background: rgba(51, 65, 85, 0.85);
  border-color: rgba(125, 211, 252, 0.5);
  color: #ffffff;
}

.tool-btn:active:not(:disabled) {
  transform: translateY(1px);
}

.tool-btn:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.tool-btn:focus-visible {
  outline: 2px solid #38bdf8;
  outline-offset: 1px;
}

.tool-btn.is-on {
  border-color: rgba(56, 189, 248, 0.7);
  background: rgba(14, 116, 144, 0.55);
  color: #e0f2fe;
}

.small-btn {
  padding: 0 6px;
  color: #cbd5e1;
  font-size: 11px;
}

.icon-btn {
  width: 26px;
  padding: 0;
  font-family: Consolas, "Courier New", monospace;
  font-weight: 700;
}

.close-btn {
  width: 26px;
  padding: 0;
  border-color: rgba(251, 113, 133, 0.3);
  color: #fda4af;
  font-size: 13px;
}

.close-btn:hover:not(:disabled) {
  border-color: rgba(251, 113, 133, 0.7);
  background: rgba(190, 18, 60, 0.55);
  color: #ffffff;
}

.font-controls {
  flex: 0 0 auto;
  display: inline-flex;
  gap: 3px;
}

.opacity-control {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 26px;
  color: #94a3b8;
  font-size: 11px;
  line-height: 1;
  white-space: nowrap;
}

.opacity-slider {
  width: 62px;
  height: 16px;
  margin: 0;
  padding: 0;
  border: 0;
  border-radius: 0;
  background: transparent;
  appearance: none;
  -webkit-appearance: none;
  cursor: pointer;
}

.opacity-slider::-webkit-slider-runnable-track {
  height: 3px;
  border-radius: 999px;
  background: rgba(148, 163, 184, 0.45);
}

.opacity-slider::-webkit-slider-thumb {
  width: 10px;
  height: 10px;
  margin-top: -3.5px;
  border: 1px solid rgba(2, 6, 23, 0.6);
  border-radius: 50%;
  background: #38bdf8;
  box-shadow: 0 0 0 2px rgba(56, 189, 248, 0.18);
  appearance: none;
  -webkit-appearance: none;
}

.opacity-slider:focus-visible {
  outline: 2px solid #38bdf8;
  outline-offset: 2px;
  border-radius: 4px;
}

.opacity-value {
  min-width: 30px;
  color: #cbd5e1;
  text-align: right;
  font-variant-numeric: tabular-nums;
}

.ocr-stage {
  flex: 1 1 auto;
  display: flex;
  flex-direction: column;
  min-height: 0;
  padding: 10px 14px 8px;
  overflow-y: auto;
  scrollbar-width: thin;
  scrollbar-color: rgba(148, 163, 184, 0.35) transparent;
}

.state-loading {
  margin: auto;
  color: #cbd5e1;
  font-size: 13px;
  text-align: center;
}

.engine-warning {
  max-width: 100%;
  margin: auto;
  padding: 10px 14px;
  border: 1px solid rgba(251, 113, 133, 0.55);
  border-radius: 10px;
  background: rgba(127, 29, 29, 0.45);
  color: #fee2e2;
  text-align: center;
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06);
}

.engine-warning-title {
  font-size: 14px;
  font-weight: 700;
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.engine-warning-title code {
  padding: 1px 4px;
  border-radius: 4px;
  background: rgba(2, 6, 23, 0.35);
  color: #fde68a;
  font-family: Consolas, "Courier New", monospace;
  font-size: 0.92em;
}

.engine-warning-sub {
  margin-top: 4px;
  color: #fecaca;
  font-size: 11px;
  line-height: 1.5;
  opacity: 0.85;
}

.ocr-subtitles {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
  margin: auto 0;
  text-align: center;
}

.ocr-source {
  color: rgba(226, 232, 240, 0.58);
  font-size: 0.74em;
  line-height: 1.5;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  text-shadow:
    0 1px 2px rgba(0, 0, 0, 0.85),
    0 0 4px rgba(0, 0, 0, 0.55);
}

.ocr-translation {
  color: #ffffff;
  font-size: 1em;
  font-weight: 700;
  line-height: 1.45;
  letter-spacing: 0.01em;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  text-shadow:
    0 1px 0 #000000,
    0 -1px 0 #000000,
    1px 0 0 #000000,
    -1px 0 0 #000000,
    0 0 2px rgba(0, 0, 0, 0.95),
    0 2px 6px rgba(0, 0, 0, 0.9),
    0 3px 12px rgba(0, 0, 0, 0.75);
}

.ocr-empty-hint {
  color: rgba(203, 213, 225, 0.64);
  font-size: 13px;
  line-height: 1.6;
  text-align: center;
  white-space: pre-wrap;
}

.status-bar {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 10px;
  min-height: 22px;
  padding: 4px 12px;
  border-top: 1px solid rgba(148, 163, 184, 0.14);
  color: #cbd5e1;
  font-size: 11px;
  line-height: 1.35;
}

.watch-status {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: #cbd5e1;
  font-weight: 600;
  white-space: nowrap;
}

.status-dot {
  display: inline-block;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #64748b;
}

.watch-status.watching .status-dot {
  background: #22c55e;
  box-shadow: 0 0 6px rgba(34, 197, 94, 0.8);
  animation: ocr-status-pulse 1.4s ease-in-out infinite;
}

@keyframes ocr-status-pulse {
  0%,
  100% {
    opacity: 1;
    transform: scale(1);
  }
  50% {
    opacity: 0.45;
    transform: scale(0.8);
  }
}

.elapsed-text {
  color: #94a3b8;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.error-text {
  min-width: 0;
  max-width: 100%;
  padding: 1px 6px;
  border: 1px solid rgba(251, 113, 133, 0.35);
  border-radius: 6px;
  background: rgba(190, 18, 60, 0.2);
  color: #fb7185;
  font-weight: 600;
  overflow-wrap: anywhere;
}

.click-through-hint {
  flex: 0 0 auto;
  padding: 3px 12px 5px;
  border-top: 1px solid rgba(251, 191, 36, 0.16);
  background: rgba(120, 53, 15, 0.32);
  color: #fde68a;
  font-size: 10px;
  line-height: 1.3;
  letter-spacing: 0.02em;
  text-align: center;
  animation: ocr-hint-in 0.18s ease-out;
}

@keyframes ocr-hint-in {
  from {
    opacity: 0;
    transform: translateY(3px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@media (prefers-reduced-motion: reduce) {
  .watch-status.watching .status-dot,
  .click-through-hint {
    animation: none;
  }
}
</style>
