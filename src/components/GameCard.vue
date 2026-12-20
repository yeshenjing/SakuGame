<script setup lang="ts">
import { ref, computed, onMounted, onUpdated, onUnmounted, watch } from "vue";
import { convertFileSrc } from "@tauri-apps/api/core";
import { ENGINE_SHORT_LABELS } from "../homeFilterState";
import { PLAY_STATUS_OPTIONS, classifyTagDimension } from "../libraryEnhancements";
import type { GameRow, ViewDensity } from "../types";

const props = defineProps<{
  game: GameRow;
  /** v0.5.0：多选模式（显示复选框，点击卡片切换选中而非进入详情） */
  selectable?: boolean;
  /** v0.5.0：当前是否已选中 */
  selected?: boolean;
  /** 游戏库优化：卡片密度（gallery / normal / compact） */
  density?: ViewDensity;
}>();
const emit = defineEmits<{
  open: [id: number];
  toggleSelect: [id: number];
  /** v0.6.0 v3：快捷下载元数据（未获取档案的封面右下角按钮） */
  downloadMeta: [id: number];
  /** 卡片快捷编辑档案（原地打开编辑弹窗，不跳转详情页） */
  edit: [id: number];
  /** 游戏库优化：右键菜单 */
  contextMenu: [payload: { game: GameRow; x: number; y: number }];
}>();

const tagsBoxEl = ref<HTMLElement | null>(null);

const missing = computed(() => props.game.status === "missing");
const badge = computed(() => (props.game.game_code ? props.game.game_code : null));
const tags = computed(() => props.game.meta_tags ?? []);
const densityClass = computed(() => `density-${props.density ?? "normal"}`);

/** 个人评分优先，其次元数据评分；两者都缺失时隐藏评分 */
const hasUserRating = computed(
  () => props.game.user_rating !== null && props.game.user_rating !== undefined,
);
const hasMetaRating = computed(
  () => props.game.meta_rating !== null && props.game.meta_rating !== undefined,
);
const hasRating = computed(() => hasUserRating.value || hasMetaRating.value);
const ratingText = computed(() => {
  if (hasUserRating.value) return (props.game.user_rating as number).toFixed(1);
  if (hasMetaRating.value) return (props.game.meta_rating as number).toFixed(2);
  return "";
});
const ratingTitle = computed(() => (hasUserRating.value ? "个人评分" : "元数据评分"));

const shortMemo = computed(() => {
  const memo = props.game.short_memo;
  return memo && memo.trim() ? memo : null;
});

const playStatusInfo = computed(() => {
  const status = props.game.play_status;
  if (!status) return null;
  return PLAY_STATUS_OPTIONS.find((option) => option.value === status) ?? null;
});

const failedSrcs = ref<Set<string>>(new Set());

const coverSrc = computed(() => {
  const path = props.game.meta_cover_path || props.game.cover_path;
  if (!path) return null;
  const base = convertFileSrc(path);
  const url = props.game.updated_at
    ? `${base}?v=${encodeURIComponent(props.game.updated_at)}`
    : base;
  return failedSrcs.value.has(url) ? null : url;
});

/** 封面预览序列：[主封面, ...元数据样本图]（自动过滤加载失败项，避免卡裂图） */
const previewImages = computed(() => {
  const list: string[] = [];
  if (coverSrc.value) list.push(coverSrc.value);
  for (const path of props.game.meta_samples ?? []) {
    if (path && path.trim()) {
      const url = convertFileSrc(path);
      if (!failedSrcs.value.has(url)) list.push(url);
    }
  }
  return list;
});
const previewIndex = ref(0);
const hasPreview = computed(() => previewImages.value.length > 1);
const displayedCover = computed(
  () => previewImages.value[previewIndex.value] ?? previewImages.value[0] ?? null,
);

/** 鼠标相对横向比例切换展示图 */
function onCoverMouseMove(event: MouseEvent) {
  const count = previewImages.value.length;
  if (count <= 1) {
    previewIndex.value = 0;
    return;
  }
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
  if (rect.width <= 0) return;
  const ratio = Math.min(0.999999, Math.max(0, (event.clientX - rect.left) / rect.width));
  previewIndex.value = Math.floor(ratio * count);
}

function onCoverMouseLeave() {
  previewIndex.value = 0;
}

function onCoverImageError() {
  const cur = displayedCover.value;
  if (cur && !failedSrcs.value.has(cur)) {
    const next = new Set(failedSrcs.value);
    next.add(cur);
    failedSrcs.value = next;
  }
  previewIndex.value = 0;
}

watch(
  () => [
    props.game.id,
    props.game.cover_path,
    props.game.meta_cover_path,
    props.game.updated_at,
    props.game.meta_samples,
  ],
  () => {
    failedSrcs.value = new Set();
    previewIndex.value = 0;
  },
);

/** 按真实容器宽度智能计算 2 行可容纳的 Tag 数量，并按获取顺序截断 */
function fitTags() {
  const box = tagsBoxEl.value;
  if (!box) return;
  const children = Array.from(box.children) as HTMLElement[];
  children.forEach((el) => {
    el.style.display = "";
  });
  if (tags.value.length === 0) return;

  const maxBottom = box.getBoundingClientRect().top + 48; // 2 行总高 22*2 + 4
  let hiding = false;
  for (const el of children) {
    if (hiding) {
      el.style.display = "none";
      continue;
    }
    const rect = el.getBoundingClientRect();
    if (rect.bottom > maxBottom + 1) {
      el.style.display = "none";
      hiding = true;
    }
  }
}

let resizeObserver: ResizeObserver | null = null;

onMounted(() => {
  fitTags();
  if (tagsBoxEl.value && typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => fitTags());
    resizeObserver.observe(tagsBoxEl.value);
  }
});
onUpdated(fitTags);
onUnmounted(() => {
  resizeObserver?.disconnect();
});

function open() {
  if (props.selectable) {
    emit("toggleSelect", props.game.id);
    return;
  }
  if (missing.value) return;
  emit("open", props.game.id);
}
</script>

<template>
  <article
    class="card"
    :class="[densityClass, { missing, selected: selectable && selected, selectable }]"
    :title="missing ? '缺失：仓库中已找不到该游戏' : game.display_name"
    @click="open"
    @contextmenu.prevent="emit('contextMenu', { game, x: $event.clientX, y: $event.clientY })"
  >
    <div class="cover" @mousemove="onCoverMouseMove" @mouseleave="onCoverMouseLeave">
      <img v-if="displayedCover" :src="displayedCover" alt="" @error="onCoverImageError" />
      <div v-else class="placeholder">{{ game.display_name }}</div>
      <!-- 封面悬停预览：分段进度条（当前帧高亮） -->
      <div v-if="hasPreview" class="card-preview-bars">
        <span
          v-for="(_, i) in previewImages"
          :key="i"
          class="card-preview-bar"
          :class="{ active: i === previewIndex }"
        />
      </div>
      <span v-if="selectable" class="card-select-box" :class="{ on: selected }">
        <svg v-if="selected" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3">
          <path d="m5 12 5 5 9-10" />
        </svg>
      </span>
      <span v-if="game.version_count > 1" class="version-badge">{{ game.version_count }} 版本</span>
      <span
        v-if="playStatusInfo"
        class="card-play-status-badge"
        :class="playStatusInfo.colorClass"
        :title="`游玩状态：${playStatusInfo.label}`"
      >
        {{ playStatusInfo.label }}
      </span>
      <span v-if="missing" class="missing-badge">路径缺失</span>
      <!-- 封面左下角标签：已译角标 + 引擎短标（避开左上多选框、右上版本徽章与右下快捷操作） -->
      <div
        v-if="
          !missing &&
          (game.has_translation || (game.game_engine && ENGINE_SHORT_LABELS[game.game_engine]))
        "
        class="card-cover-tags"
      >
        <span v-if="game.has_translation" class="translated-badge" title="已有译文">已译</span>
        <span
          v-if="game.game_engine && ENGINE_SHORT_LABELS[game.game_engine]"
          class="engine-badge"
        >
          {{ ENGINE_SHORT_LABELS[game.game_engine] }}
        </span>
      </div>
      <!-- 封面右下角悬停快捷按钮区（多选模式 / 缺失档案隐藏；点击不冒泡到卡片） -->
      <div v-if="!selectable && !missing" class="card-quick-actions">
        <button
          type="button"
          class="card-quick-btn card-edit-btn"
          title="编辑档案（标题 / 编号 / 标签）"
          @click.stop="emit('edit', game.id)"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M12 20h9" />
            <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" />
          </svg>
        </button>
        <button
          v-if="!game.meta_fetched"
          type="button"
          class="card-quick-btn card-meta-dl-btn"
          title="下载元数据"
          @click.stop="emit('downloadMeta', game.id)"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M12 3v11" />
            <path d="m7 9 5 5 5-5" />
            <path d="M4 19h16" />
          </svg>
        </button>
      </div>
    </div>

    <div class="card-body">
      <div class="card-title-box">
        <span v-if="badge" class="card-code-pill">{{ badge }}</span>
        <span>{{ game.display_name }}</span>
      </div>

      <div ref="tagsBoxEl" class="card-tags-box">
        <span
          v-for="(t, i) in tags"
          :key="i"
          class="card-tag-pill"
          :class="`dim-${classifyTagDimension(t)}`"
        >
          {{ t }}
        </span>
      </div>

      <div v-if="shortMemo" class="card-memo-line" :title="shortMemo">{{ shortMemo }}</div>

      <div class="card-rating-row">
        <span
          v-if="hasRating"
          class="card-rating-score"
          :class="{ personal: hasUserRating }"
          :title="ratingTitle"
        >
          <span>★</span>
          <span>{{ ratingText }}</span>
        </span>
        <!-- v0.7.0：本机 SSD 与 HDD 缓存池角标互斥，绝不混用 -->
        <span
          v-if="game.repo_storage_type === 'ssd'"
          class="tag ok"
          title="本机 SSD：原地直玩，不占用缓存池"
        >
          本机
        </span>
        <span
          v-else-if="game.has_cached_version"
          class="tag"
          title="已缓存到 HDD 缓存池"
        >
          缓存
        </span>
      </div>
    </div>
  </article>
</template>
