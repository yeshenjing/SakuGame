<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { api, errorText } from "../api";
import type { OcrRegion } from "../types";

type SnipMode = "once" | "watch";

interface Point {
  x: number;
  y: number;
}

interface SelectionRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

function readMode(): SnipMode {
  const raw = new URLSearchParams(window.location.search).get("mode");
  return raw === "watch" ? "watch" : "once";
}

const mode = readMode();
const hintText =
  mode === "watch"
    ? "拖动鼠标框选游戏对话框区域（锁定自动追翻） · 右键或 Esc 取消"
    : "拖动鼠标框选要翻译的区域（单次识别） · 右键或 Esc 取消";

const dragging = ref(false);
const locked = ref(false);
const submitting = ref(false);
const startPoint = ref<Point | null>(null);
const currentPoint = ref<Point | null>(null);
const errorMessage = ref("");

let dragListenersAttached = false;

function clampPoint(x: number, y: number): Point {
  return {
    x: Math.min(Math.max(x, 0), Math.max(0, window.innerWidth)),
    y: Math.min(Math.max(y, 0), Math.max(0, window.innerHeight)),
  };
}

const selection = computed<SelectionRect | null>(() => {
  const start = startPoint.value;
  const end = currentPoint.value;
  if (!start || !end) return null;
  return {
    left: Math.min(start.x, end.x),
    top: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x),
    height: Math.abs(end.y - start.y),
  };
});

const hasSelection = computed(() => {
  const rect = selection.value;
  return Boolean(rect && rect.width > 0 && rect.height > 0);
});

const showSelectionLayer = computed(
  () => Boolean(selection.value) && (dragging.value || hasSelection.value),
);

const physical = computed<OcrRegion | null>(() => {
  const rect = selection.value;
  if (!rect) return null;
  const dpr = window.devicePixelRatio || 1;
  const winX = window.screenX || 0;
  const winY = window.screenY || 0;
  return {
    x: Math.round((rect.left + winX) * dpr),
    y: Math.round((rect.top + winY) * dpr),
    width: Math.round(rect.width * dpr),
    height: Math.round(rect.height * dpr),
  };
});

const maskStyles = computed(() => {
  const rect = selection.value;
  if (!rect) return null;
  return {
    top: {
      left: "0px",
      top: "0px",
      width: "100%",
      height: `${rect.top}px`,
    },
    left: {
      left: "0px",
      top: `${rect.top}px`,
      width: `${rect.left}px`,
      height: `${rect.height}px`,
    },
    right: {
      left: `${rect.left + rect.width}px`,
      top: `${rect.top}px`,
      right: "0px",
      height: `${rect.height}px`,
    },
    bottom: {
      left: "0px",
      top: `${rect.top + rect.height}px`,
      right: "0px",
      bottom: "0px",
    },
  };
});

const boxStyle = computed(() => {
  const rect = selection.value;
  if (!rect) return undefined;
  return {
    left: `${rect.left}px`,
    top: `${rect.top}px`,
    width: `${rect.width}px`,
    height: `${rect.height}px`,
  };
});

function applyTransparentBackground(): void {
  document.documentElement.style.background = "transparent";
  document.body.style.background = "transparent";
}

function handleWindowMouseMove(event: MouseEvent): void {
  if (!dragging.value) return;
  currentPoint.value = clampPoint(event.clientX, event.clientY);
}

function attachDragListeners(): void {
  if (dragListenersAttached) return;
  window.addEventListener("mousemove", handleWindowMouseMove);
  window.addEventListener("mouseup", handleWindowMouseUp);
  dragListenersAttached = true;
}

function detachDragListeners(): void {
  if (!dragListenersAttached) return;
  window.removeEventListener("mousemove", handleWindowMouseMove);
  window.removeEventListener("mouseup", handleWindowMouseUp);
  dragListenersAttached = false;
}

function stopDragging(): void {
  detachDragListeners();
  dragging.value = false;
}

function resetSelection(): void {
  startPoint.value = null;
  currentPoint.value = null;
}

function onMouseDown(event: MouseEvent): void {
  if (event.button !== 0 || locked.value) return;
  event.preventDefault();
  const point = clampPoint(event.clientX, event.clientY);
  errorMessage.value = "";
  startPoint.value = point;
  currentPoint.value = point;
  dragging.value = true;
  attachDragListeners();
}

function handleWindowMouseUp(event: MouseEvent): void {
  if (!dragging.value || event.button !== 0) return;
  currentPoint.value = clampPoint(event.clientX, event.clientY);
  stopDragging();
  void submitSelection();
}

async function submitSelection(): Promise<void> {
  if (locked.value) return;
  const region = physical.value;
  if (!region || region.width < 8 || region.height < 8) {
    void cancelSnip();
    return;
  }

  locked.value = true;
  submitting.value = true;
  errorMessage.value = "";
  try {
    await api.ocrSubmitRegion(mode, { ...region });
    // 提交成功后由后端关闭选区窗；期间保持锁定，避免重复提交。
  } catch (err) {
    locked.value = false;
    submitting.value = false;
    resetSelection();
    errorMessage.value = errorText(err);
  }
}

async function cancelSnip(): Promise<void> {
  if (locked.value || submitting.value) return;
  stopDragging();
  resetSelection();
  locked.value = true;
  errorMessage.value = "";
  try {
    await api.ocrCancelSnip();
  } catch (err) {
    locked.value = false;
    errorMessage.value = errorText(err);
  }
}

function requestCancel(): void {
  void cancelSnip();
}

function handleKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape") return;
  event.preventDefault();
  void cancelSnip();
}

onMounted(() => {
  applyTransparentBackground();
  window.addEventListener("keydown", handleKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", handleKeydown);
  detachDragListeners();
});
</script>

<template>
  <div
    class="snip-root"
    :class="{ 'has-selection': showSelectionLayer }"
    @mousedown="onMouseDown"
    @contextmenu.prevent="requestCancel"
    @dragstart.prevent
  >
    <div class="hint-wrap">
      <div class="snip-hint">{{ hintText }}</div>
      <div v-if="errorMessage" class="snip-error" role="alert">{{ errorMessage }}</div>
    </div>

    <template v-if="showSelectionLayer && selection">
      <div class="snip-mask" :style="maskStyles?.top" />
      <div class="snip-mask" :style="maskStyles?.left" />
      <div class="snip-mask" :style="maskStyles?.right" />
      <div class="snip-mask" :style="maskStyles?.bottom" />

      <div class="selection-box" :style="boxStyle">
        <span v-if="physical && physical.width > 0 && physical.height > 0" class="size-label">
          {{ physical.width }} × {{ physical.height }}
        </span>
      </div>
    </template>
  </div>
</template>

<style scoped>
.snip-root {
  position: fixed;
  inset: 0;
  overflow: hidden;
  background: rgba(0, 0, 0, 0.25);
  color: #f8fafc;
  font-family: "Segoe UI", "Microsoft YaHei", "PingFang SC", "Noto Sans SC", system-ui, sans-serif;
  color-scheme: dark;
  cursor: crosshair;
  user-select: none;
  -webkit-user-select: none;
}

.snip-root.has-selection {
  background: transparent;
}

.hint-wrap {
  position: absolute;
  top: 22px;
  left: 50%;
  z-index: 10;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  max-width: calc(100vw - 32px);
  transform: translateX(-50%);
  pointer-events: none;
}

.snip-hint {
  max-width: 100%;
  padding: 8px 18px;
  overflow: hidden;
  border: 1px solid rgba(148, 163, 184, 0.28);
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.72);
  box-shadow: 0 6px 22px rgba(0, 0, 0, 0.3);
  color: #e2e8f0;
  font-size: 14px;
  line-height: 1.45;
  letter-spacing: 0.01em;
  text-align: center;
  text-overflow: ellipsis;
  white-space: nowrap;
  backdrop-filter: blur(8px);
  -webkit-backdrop-filter: blur(8px);
}

.snip-error {
  max-width: 100%;
  padding: 5px 12px;
  border: 1px solid rgba(251, 113, 133, 0.45);
  border-radius: 8px;
  background: rgba(127, 29, 29, 0.82);
  color: #fecaca;
  font-size: 12px;
  line-height: 1.4;
  text-align: center;
  overflow-wrap: anywhere;
}

.snip-mask {
  position: absolute;
  z-index: 1;
  background: rgba(0, 0, 0, 0.25);
  pointer-events: none;
}

.selection-box {
  position: absolute;
  z-index: 2;
  box-sizing: border-box;
  border: 2px solid #38bdf8;
  border-radius: 1px;
  background: transparent;
  box-shadow:
    0 0 0 1px rgba(2, 6, 23, 0.35),
    0 0 14px rgba(56, 189, 248, 0.3);
  pointer-events: none;
}

.size-label {
  position: absolute;
  right: 6px;
  bottom: 6px;
  padding: 2px 7px;
  border: 1px solid rgba(125, 211, 252, 0.55);
  border-radius: 5px;
  background: rgba(2, 132, 199, 0.92);
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.35);
  color: #f0f9ff;
  font-family: Consolas, "Courier New", monospace;
  font-size: 12px;
  font-weight: 700;
  line-height: 1.35;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

@media (max-width: 620px) {
  .snip-hint {
    border-radius: 14px;
    white-space: normal;
  }
}
</style>
