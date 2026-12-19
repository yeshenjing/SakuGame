<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import { api, errorText } from "../api";
import { PLAY_STATUS_OPTIONS, playStatusLabel } from "../libraryEnhancements";
import { launchGameWithRuntimeCheck } from "../runtimeGuard";
import type { GameRow, PlayProgressStatus, TagItem } from "../types";

const props = defineProps<{
  open: boolean;
  game: GameRow | null;
  x: number;
  y: number;
  customTags: TagItem[];
}>();

const emit = defineEmits<{
  close: [];
  openDetail: [id: number];
  edit: [id: number];
  updated: [];
  toast: [text: string, error?: boolean];
}>();

const menuEl = ref<HTMLElement | null>(null);
const position = reactive({ left: props.x, top: props.y });

const playStatus = ref<PlayProgressStatus | null>(null);
const rating = ref<number | null>(null);
const memo = ref("");
const ownedTagIds = ref<Set<string>>(new Set());

const prefBusy = ref(false);
const launchBusy = ref(false);
const coverBusy = ref<"paste" | "extract" | null>(null);
const tagBusy = ref<string | null>(null);

function normalizeRating(value: number | null | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) return null;
  return Math.max(1, Math.min(5, Math.round(value)));
}

function syncFromGame() {
  const game = props.game;
  if (!game) {
    playStatus.value = null;
    rating.value = null;
    memo.value = "";
    ownedTagIds.value = new Set();
    return;
  }
  const status = game.play_status ?? null;
  playStatus.value = PLAY_STATUS_OPTIONS.some((option) => option.value === status)
    ? status
    : null;
  rating.value = normalizeRating(game.user_rating);
  memo.value = game.short_memo ?? "";
  ownedTagIds.value = new Set(game.meta_tag_ids ?? []);
}

function place() {
  const el = menuEl.value;
  const margin = 8;
  const rect = el?.getBoundingClientRect();
  const width = rect?.width ?? 340;
  const height = rect?.height ?? 500;
  let left = props.x;
  let top = props.y;
  if (left + width + margin > window.innerWidth) {
    left = window.innerWidth - width - margin;
  }
  if (top + height + margin > window.innerHeight) {
    top = window.innerHeight - height - margin;
  }
  position.left = Math.max(margin, left);
  position.top = Math.max(margin, top);
}

watch(
  () => [props.open, props.game?.id, props.x, props.y] as const,
  async ([open]) => {
    if (!open) return;
    syncFromGame();
    await nextTick();
    place();
  },
  { immediate: true },
);

function handleDocumentMouseDown(event: MouseEvent) {
  if (!props.open) return;
  const target = event.target;
  if (menuEl.value && target instanceof Node && menuEl.value.contains(target)) return;
  emit("close");
}

function handleDocumentKeyDown(event: KeyboardEvent) {
  if (event.key === "Escape" && props.open) {
    event.preventDefault();
    emit("close");
  }
}

function handleWindowResize() {
  if (!props.open) return;
  void nextTick().then(place);
}

onMounted(() => {
  document.addEventListener("mousedown", handleDocumentMouseDown);
  document.addEventListener("keydown", handleDocumentKeyDown);
  window.addEventListener("resize", handleWindowResize);
});

onUnmounted(() => {
  document.removeEventListener("mousedown", handleDocumentMouseDown);
  document.removeEventListener("keydown", handleDocumentKeyDown);
  window.removeEventListener("resize", handleWindowResize);
});

// ---------------------------------------------------------------------------
// 快捷动作
// ---------------------------------------------------------------------------

async function launch() {
  const game = props.game;
  if (!game || launchBusy.value) return;
  launchBusy.value = true;
  try {
    const launched = await launchGameWithRuntimeCheck(game.id);
    if (!launched) return;
    emit("toast", `已启动「${game.display_name}」`);
    emit("close");
  } catch (e) {
    emit("toast", `启动失败：${errorText(e)}`, true);
  } finally {
    launchBusy.value = false;
  }
}

function openDetail() {
  const game = props.game;
  if (!game) return;
  emit("openDetail", game.id);
  emit("close");
}

function edit() {
  const game = props.game;
  if (!game) return;
  emit("edit", game.id);
  emit("close");
}

async function openFolder() {
  const game = props.game;
  if (!game) return;
  try {
    const detail = await api.getGame(game.id);
    if (!detail.absolute_path) {
      emit("toast", "当前游戏目录不可达（请检查仓库盘符）", true);
      return;
    }
    await api.openInExplorer(detail.absolute_path, false);
    emit("close");
  } catch (e) {
    emit("toast", `打开目录失败：${errorText(e)}`, true);
  }
}

// ---------------------------------------------------------------------------
// 个人偏好：游玩状态 / 评分 / 短评
// ---------------------------------------------------------------------------

async function persistPref(
  nextStatus: PlayProgressStatus | null,
  nextRating: number | null,
  nextMemo: string | null,
): Promise<boolean> {
  const game = props.game;
  if (!game || prefBusy.value) return false;
  prefBusy.value = true;
  try {
    await api.setGameUserPref(game.id, nextStatus, nextRating, nextMemo);
    return true;
  } catch (e) {
    emit("toast", `保存失败：${errorText(e)}`, true);
    return false;
  } finally {
    prefBusy.value = false;
  }
}

async function setPlayStatus(status: PlayProgressStatus | null) {
  const ok = await persistPref(status, rating.value, memo.value.trim() || null);
  if (!ok) return;
  playStatus.value = status;
  emit("updated");
}

async function rate(star: number) {
  const next = rating.value === star ? null : star;
  const ok = await persistPref(playStatus.value, next, memo.value.trim() || null);
  if (!ok) return;
  rating.value = next;
  emit("updated");
}

async function saveMemo() {
  const note = memo.value.trim();
  const ok = await persistPref(playStatus.value, rating.value, note || null);
  if (!ok) return;
  memo.value = note;
  emit("updated");
  emit("toast", note ? "短评已保存" : "短评已清除");
}

// ---------------------------------------------------------------------------
// 封面快捷
// ---------------------------------------------------------------------------

async function pasteCover() {
  const game = props.game;
  if (!game || coverBusy.value) return;
  coverBusy.value = "paste";
  try {
    await api.quickPasteGameCover(game.id);
    emit("toast", "已粘贴剪贴板封面");
    emit("updated");
    emit("close");
  } catch (e) {
    emit("toast", `粘贴封面失败：${errorText(e)}`, true);
  } finally {
    coverBusy.value = null;
  }
}

async function extractCover() {
  const game = props.game;
  if (!game || coverBusy.value) return;
  coverBusy.value = "extract";
  try {
    const result = await api.extractGameLocalArt(game.id, true, 5);
    const changed = result.cover_updated || result.samples_added > 0 || !!result.code_filled;
    if (!changed) {
      emit("toast", "未找到可用的本地封面", true);
      return;
    }
    if (result.cover_updated) {
      emit("toast", "已提取本地封面");
    } else if (result.samples_added > 0) {
      emit("toast", `已提取 ${result.samples_added} 张样本图`);
    } else {
      emit("toast", `已回填编号 ${result.code_filled}`);
    }
    emit("updated");
    emit("close");
  } catch (e) {
    emit("toast", `提取本地封面失败：${errorText(e)}`, true);
  } finally {
    coverBusy.value = null;
  }
}

// ---------------------------------------------------------------------------
// 快速分类标签
// ---------------------------------------------------------------------------

async function toggleTag(tag: TagItem) {
  const game = props.game;
  if (!game || tagBusy.value) return;
  const has = ownedTagIds.value.has(tag.id);
  tagBusy.value = tag.id;
  try {
    await api.quickToggleGameTag(game.id, tag.id, !has);
    const next = new Set(ownedTagIds.value);
    if (has) next.delete(tag.id);
    else next.add(tag.id);
    ownedTagIds.value = next;
    emit("updated");
  } catch (e) {
    emit("toast", `更新标签失败：${errorText(e)}`, true);
  } finally {
    tagBusy.value = null;
  }
}

function tagStateLabel(tag: TagItem): string {
  return ownedTagIds.value.has(tag.id)
    ? `移除「${tag.name}」标签`
    : `添加「${tag.name}」标签`;
}

function statusLabel(status: PlayProgressStatus): string {
  return playStatusLabel(status) ?? status;
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open && game"
      ref="menuEl"
      class="ctx-menu"
      role="menu"
      :style="{ left: position.left + 'px', top: position.top + 'px' }"
      @contextmenu.prevent
    >
      <div class="ctx-menu-head">
        <div class="ctx-menu-title" :title="game.display_name">{{ game.display_name }}</div>
        <button
          type="button"
          class="ctx-menu-close"
          title="关闭"
          aria-label="关闭快捷菜单"
          @click="emit('close')"
        >
          ×
        </button>
      </div>

      <div class="ctx-menu-section">
        <div class="ctx-menu-section-title">快捷动作</div>
        <div class="ctx-menu-actions">
          <button
            type="button"
            class="ctx-menu-action primary"
            :disabled="launchBusy"
            @click="launch"
          >
            {{ launchBusy ? "启动中…" : "▶ 启动游戏" }}
          </button>
          <button type="button" class="ctx-menu-action" @click="openFolder">📂 打开目录</button>
          <button type="button" class="ctx-menu-action" @click="openDetail">打开详情</button>
          <button type="button" class="ctx-menu-action" @click="edit">编辑完整档案</button>
        </div>
      </div>

      <div class="ctx-menu-section">
        <div class="ctx-menu-section-title">游玩状态</div>
        <div class="ctx-menu-status-row">
          <button
            v-for="option in PLAY_STATUS_OPTIONS"
            :key="option.value"
            type="button"
            class="ctx-status-pill"
            :class="[option.colorClass, { on: playStatus === option.value }]"
            :disabled="prefBusy"
            :title="`标记为${option.label}`"
            @click="setPlayStatus(option.value)"
          >
            {{ statusLabel(option.value) }}
          </button>
          <button
            type="button"
            class="ctx-status-clear"
            :disabled="prefBusy"
            title="清除游玩状态"
            @click="setPlayStatus(null)"
          >
            清除
          </button>
        </div>
      </div>

      <div class="ctx-menu-section">
        <div class="ctx-menu-section-title">个人评分</div>
        <div class="ctx-menu-stars">
          <button
            v-for="star in 5"
            :key="star"
            type="button"
            class="ctx-star"
            :class="{ on: rating !== null && rating >= star }"
            :disabled="prefBusy"
            :title="`${star} 星（再次点击当前星级可清除）`"
            :aria-label="`${star} 星`"
            @click="rate(star)"
          >
            ★
          </button>
          <span class="ctx-menu-rating-text">{{ rating ? `${rating} / 5` : "未评分" }}</span>
        </div>
      </div>

      <div class="ctx-menu-section">
        <div class="ctx-menu-section-title">一句话短评</div>
        <div class="ctx-menu-memo">
          <input
            v-model="memo"
            class="ctx-menu-input"
            type="text"
            maxlength="80"
            placeholder="一句话短评…"
            :disabled="prefBusy"
            @keydown.enter.prevent="saveMemo"
          />
          <button
            type="button"
            class="ctx-menu-save"
            :disabled="prefBusy"
            title="保存短评（回车）"
            @click="saveMemo"
          >
            保存
          </button>
        </div>
      </div>

      <div class="ctx-menu-section">
        <div class="ctx-menu-section-title">封面快捷</div>
        <div class="ctx-menu-actions">
          <button
            type="button"
            class="ctx-menu-action"
            :disabled="coverBusy !== null"
            @click="pasteCover"
          >
            {{ coverBusy === "paste" ? "粘贴中…" : "📋 粘贴剪贴板封面" }}
          </button>
          <button
            type="button"
            class="ctx-menu-action"
            :disabled="coverBusy !== null"
            @click="extractCover"
          >
            {{ coverBusy === "extract" ? "提取中…" : "🖼 提取本地封面" }}
          </button>
        </div>
      </div>

      <div class="ctx-menu-section">
        <div class="ctx-menu-section-title">快速分类标签</div>
        <div v-if="customTags.length > 0" class="ctx-menu-tags">
          <button
            v-for="tag in customTags"
            :key="tag.id"
            type="button"
            class="ctx-tag-pill"
            :class="{ on: ownedTagIds.has(tag.id) }"
            :disabled="tagBusy !== null"
            :title="tagStateLabel(tag)"
            @click="toggleTag(tag)"
          >
            {{ tag.name }}
          </button>
        </div>
        <div v-else class="ctx-menu-hint">还没有自定义标签，可在完整档案中创建。</div>
      </div>
    </div>
  </Teleport>
</template>
