<script setup lang="ts">
import { computed, nextTick, ref } from "vue";
import { errorText } from "../api";
import {
  appliedFilter,
  countActiveFilters,
  resetFilter,
  serializeFilter,
  setCoverStatus,
  setTranslationStatus,
  togglePlayStatusIncludeExclude,
  toggleTagIncludeExclude,
  type CoverStatusFilter,
} from "../homeFilterState";
import { sortState } from "../homeSortState";
import {
  TAG_DIMENSION_LABELS,
  classifyTagDimension,
  playStatusLabel,
  smartViews,
  upsertSmartView,
} from "../libraryEnhancements";
import type { GameRow, HomeScope, PlayProgressStatus, SmartView } from "../types";

const props = defineProps<{
  /** 当前档案库（标签与状态计数来源） */
  games: GameRow[];
  /** 当前主页次级范围（一并存入智能视图） */
  scope: HomeScope;
}>();

const emit = defineEmits<{
  toast: [text: string, error?: boolean];
}>();

// ---------------------------------------------------------------------------
// 标签：把 meta_tag_ids 与 meta_tags 按下标对齐，统计出现次数后自动分组
// ---------------------------------------------------------------------------

const DIMENSION_LABELS = TAG_DIMENSION_LABELS as unknown as Record<string, string>;
const GROUP_ORDER = ["视角", "玩法", "题材", "其他"];

interface TagStat {
  id: string;
  name: string;
  count: number;
}

interface TagGroup {
  key: string;
  label: string;
  tags: TagStat[];
}

const tagGroups = computed<TagGroup[]>(() => {
  const stats = new Map<string, TagStat>();

  for (const game of props.games) {
    const ids = game.meta_tag_ids ?? [];
    const names = game.meta_tags ?? [];
    const aligned = Math.min(ids.length, names.length);
    const seen = new Set<string>();
    for (let i = 0; i < aligned; i += 1) {
      const id = ids[i];
      const name = names[i];
      if (!id || seen.has(id)) continue;
      seen.add(id);
      const current = stats.get(id);
      if (current) {
        current.count += 1;
      } else {
        stats.set(id, { id, name, count: 1 });
      }
    }
  }

  const buckets = new Map<string, TagStat[]>();
  for (const stat of stats.values()) {
    const dimensionKey = String(classifyTagDimension(stat.name) ?? "");
    const label = DIMENSION_LABELS[dimensionKey] ?? "其他";
    const bucket = buckets.get(label);
    if (bucket) bucket.push(stat);
    else buckets.set(label, [stat]);
  }

  const rank = (label: string) => {
    const index = GROUP_ORDER.indexOf(label);
    return index === -1 ? GROUP_ORDER.length : index;
  };

  return [...buckets.entries()]
    .map(([label, tags]) => ({
      key: label,
      label,
      tags: [...tags].sort(
        (a, b) => b.count - a.count || a.name.localeCompare(b.name, "zh-CN"),
      ),
    }))
    .sort((a, b) => rank(a.label) - rank(b.label));
});

// ---------------------------------------------------------------------------
// 状态胶囊计数与实际筛选条件
// ---------------------------------------------------------------------------

const PLAY_STATUSES: PlayProgressStatus[] = ["want", "playing", "completed", "dropped"];

interface Counters {
  want: number;
  playing: number;
  completed: number;
  dropped: number;
  unplayed: number;
  translated: number;
  missingCover: number;
  realCover: number;
}

const counters = computed<Counters>(() => {
  const result: Counters = {
    want: 0,
    playing: 0,
    completed: 0,
    dropped: 0,
    unplayed: 0,
    translated: 0,
    missingCover: 0,
    realCover: 0,
  };
  for (const game of props.games) {
    const status = game.play_status;
    if (status === "want" || status === "playing" || status === "completed" || status === "dropped") {
      result[status] += 1;
    } else if (
      (game.total_play_secs ?? 0) === 0 &&
      !game.last_played_at &&
      !game.play_status
    ) {
      result.unplayed += 1;
    }
    if (game.has_translation) result.translated += 1;
    if (game.has_real_cover) result.realCover += 1;
    else result.missingCover += 1;
  }
  return result;
});

/** homeFilterState 识别的「未玩」筛选哨兵值 */
const UNPLAYED_STATUS = "unplayed";

const playPills = computed(() =>
  PLAY_STATUSES.map((status) => ({
    value: status,
    label: playStatusText(status),
    count: counters.value[status],
    active: appliedFilter.includePlayStatuses.includes(status),
    excluded: appliedFilter.excludePlayStatuses.includes(status),
  })),
);

function playStatusText(status: PlayProgressStatus): string {
  return playStatusLabel(status) ?? status;
}

const unplayedPill = computed(() => ({
  count: counters.value.unplayed,
  active: appliedFilter.includePlayStatuses.includes(UNPLAYED_STATUS),
  excluded: appliedFilter.excludePlayStatuses.includes(UNPLAYED_STATUS),
}));

const translatedPill = computed(() => ({
  count: counters.value.translated,
  active: appliedFilter.translationStatus === "translated",
  excluded: appliedFilter.translationStatus === "untranslated",
}));

const COVER_ALL: CoverStatusFilter = "all";
const COVER_REAL: CoverStatusFilter = "real";
const COVER_PLACEHOLDER: CoverStatusFilter = "placeholder";

const coverPills = computed(() => [
  {
    key: "placeholder",
    label: "缺真封面",
    value: COVER_PLACEHOLDER,
    count: counters.value.missingCover,
    active: appliedFilter.coverStatus === COVER_PLACEHOLDER,
    excluded: appliedFilter.coverStatus === COVER_REAL,
  },
  {
    key: "real",
    label: "有真封面",
    value: COVER_REAL,
    count: counters.value.realCover,
    active: appliedFilter.coverStatus === COVER_REAL,
    excluded: appliedFilter.coverStatus === COVER_PLACEHOLDER,
  },
]);

const activeCount = computed(() => countActiveFilters());

function toggleTag(id: string, mode: "include" | "exclude") {
  toggleTagIncludeExclude(id, mode);
}

function togglePlay(status: PlayProgressStatus, mode: "include" | "exclude") {
  togglePlayStatusIncludeExclude(status, mode);
}

function toggleUnplayed(mode: "include" | "exclude") {
  togglePlayStatusIncludeExclude(UNPLAYED_STATUS, mode);
}

function toggleTranslated() {
  if (appliedFilter.translationStatus === "translated") setTranslationStatus("all");
  else setTranslationStatus("translated");
}

function excludeTranslated() {
  if (appliedFilter.translationStatus !== "untranslated") setTranslationStatus("untranslated");
}

function toggleCover(value: CoverStatusFilter) {
  if (appliedFilter.coverStatus === value) setCoverStatus(COVER_ALL);
  else setCoverStatus(value);
}

/** 右键「排除」某类封面 = 只保留另一类封面 */
function excludeCover(value: CoverStatusFilter) {
  const opposite = value === COVER_PLACEHOLDER ? COVER_REAL : COVER_PLACEHOLDER;
  if (appliedFilter.coverStatus !== opposite) setCoverStatus(opposite);
}

// ---------------------------------------------------------------------------
// 收起 / 展开（localStorage 持久化）
// ---------------------------------------------------------------------------

const COLLAPSE_KEY = "saku.home.quickbar.collapsed";

function readCollapsed(): boolean {
  try {
    return localStorage.getItem(COLLAPSE_KEY) === "1";
  } catch {
    return false;
  }
}

const collapsed = ref(readCollapsed());

function toggleCollapsed() {
  collapsed.value = !collapsed.value;
  try {
    localStorage.setItem(COLLAPSE_KEY, collapsed.value ? "1" : "0");
  } catch {
    /* localStorage 不可用时仅保留内存态 */
  }
}

// ---------------------------------------------------------------------------
// 存为智能视图
// ---------------------------------------------------------------------------

const saveOpen = ref(false);
const saveName = ref("");
const saveInputEl = ref<HTMLInputElement | null>(null);
const saving = ref(false);

function toggleSave() {
  saveOpen.value = !saveOpen.value;
  if (saveOpen.value) {
    saveName.value = "";
    void nextTick(() => saveInputEl.value?.focus());
  }
}

function cancelSave() {
  saveOpen.value = false;
  saveName.value = "";
}

function makeViewId(): string {
  try {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return crypto.randomUUID();
    }
  } catch {
    /* 回退到时间戳 + 随机串 */
  }
  return `view-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

/**
 * smartViews 在隔壁模块可能是 ref 也可能是 reactive 数组，这里做一次宽容读取，
 * 仅用于同名视图复用 id（让「存为视图」具备 upsert 语义）。
 */
function currentSmartViews(): SmartView[] {
  const raw = smartViews as unknown;
  if (Array.isArray(raw)) return raw as SmartView[];
  const value = (raw as { value?: unknown } | null)?.value;
  return Array.isArray(value) ? (value as SmartView[]) : [];
}

async function saveView() {
  const name = saveName.value.trim();
  if (!name) {
    emit("toast", "请输入视图名称", true);
    return;
  }
  if (saving.value) return;
  saving.value = true;
  try {
    const existing = currentSmartViews().find(
      (view) => (view as unknown as { name?: unknown }).name === name,
    );
    const existingRecord = existing as unknown as Record<string, unknown> | undefined;
    const scopeFields = scopeToSmartViewFields(props.scope);
    const view = {
      ...(existingRecord ?? {}),
      id:
        (existingRecord && typeof existingRecord.id === "string" ? existingRecord.id : "") ||
        makeViewId(),
      name,
      filter_json: serializeFilter(),
      sort_field: sortState.field,
      sort_direction: sortState.direction,
      scope_kind: scopeFields.scope_kind,
      scope_id: scopeFields.scope_id,
    } as unknown as SmartView;

    await upsertSmartView(view);
    saveOpen.value = false;
    saveName.value = "";
    emit("toast", `已保存智能视图「${name}」`);
  } catch (e) {
    emit("toast", `保存视图失败：${errorText(e)}`, true);
  } finally {
    saving.value = false;
  }
}

/** HomeScope → SmartView 的 scope_kind / scope_id 存储字段 */
function scopeToSmartViewFields(scope: HomeScope): {
  scope_kind: string | null;
  scope_id: number | null;
} {
  if (scope.kind === "repo") return { scope_kind: "repo", scope_id: scope.repoId };
  if (scope.kind === "collection") {
    return { scope_kind: "collection", scope_id: scope.collectionId };
  }
  return { scope_kind: scope.kind, scope_id: null };
}
</script>

<template>
  <div class="quick-cat-bar" :class="{ collapsed }">
    <div v-if="!collapsed" class="quick-cat-body">
      <div class="quick-cat-scroll">
        <div v-for="group in tagGroups" :key="group.key" class="quick-cat-group">
          <span class="quick-cat-group-label">{{ group.label }}</span>
          <div class="quick-cat-pills">
            <button
              v-for="tag in group.tags"
              :key="tag.id"
              type="button"
              class="quick-cat-pill"
              :class="{
                on: appliedFilter.includeTags.includes(tag.id),
                exc: appliedFilter.excludeTags.includes(tag.id),
              }"
              :title="`${tag.name} · ${tag.count} 款 · 左键包含 · 右键排除`"
              @click="toggleTag(tag.id, 'include')"
              @contextmenu.prevent="toggleTag(tag.id, 'exclude')"
            >
              <span>{{ tag.name }}</span>
              <span class="quick-cat-count">{{ tag.count }}</span>
            </button>
          </div>
        </div>

        <div class="quick-cat-group">
          <span class="quick-cat-group-label">状态</span>
          <div class="quick-cat-pills">
            <button
              v-for="pill in playPills"
              :key="pill.value"
              type="button"
              class="quick-cat-pill status-pill"
              :class="[`status-${pill.value}`, { on: pill.active, exc: pill.excluded }]"
              :title="`${pill.label} · 左键包含 · 右键排除`"
              @click="togglePlay(pill.value, 'include')"
              @contextmenu.prevent="togglePlay(pill.value, 'exclude')"
            >
              <span>{{ pill.label }}</span>
              <span class="quick-cat-count">{{ pill.count }}</span>
            </button>

            <button
              type="button"
              class="quick-cat-pill status-pill status-unplayed"
              :class="{ on: unplayedPill.active, exc: unplayedPill.excluded }"
              title="未玩 · 左键包含 · 右键排除"
              @click="toggleUnplayed('include')"
              @contextmenu.prevent="toggleUnplayed('exclude')"
            >
              <span>未玩</span>
              <span class="quick-cat-count">{{ unplayedPill.count }}</span>
            </button>

            <button
              type="button"
              class="quick-cat-pill status-pill status-translated"
              :class="{ on: translatedPill.active, exc: translatedPill.excluded }"
              title="已译 · 左键包含 · 右键排除"
              @click="toggleTranslated"
              @contextmenu.prevent="excludeTranslated"
            >
              <span>已译</span>
              <span class="quick-cat-count">{{ translatedPill.count }}</span>
            </button>

            <button
              v-for="pill in coverPills"
              :key="pill.key"
              type="button"
              class="quick-cat-pill status-pill"
              :class="[
                pill.key === 'placeholder' ? 'status-missing-cover' : 'status-real-cover',
                { on: pill.active, exc: pill.excluded },
              ]"
              :title="`${pill.label} · 左键筛选 · 右键排除`"
              @click="toggleCover(pill.value)"
              @contextmenu.prevent="excludeCover(pill.value)"
            >
              <span>{{ pill.label }}</span>
              <span class="quick-cat-count">{{ pill.count }}</span>
            </button>
          </div>
        </div>
      </div>
    </div>

    <div v-else class="quick-cat-collapsed">
      <span class="quick-cat-collapsed-title">快速分类</span>
      <span v-if="activeCount > 0" class="quick-cat-collapsed-count">
        {{ activeCount }} 项条件生效
      </span>
    </div>

    <div class="quick-cat-tools">
      <button
        v-if="activeCount > 0"
        type="button"
        class="quick-cat-tool quick-cat-clear"
        title="清空所有筛选条件"
        @click="resetFilter()"
      >
        清空
      </button>
      <button
        type="button"
        class="quick-cat-tool"
        title="把当前筛选条件、排序与范围保存为智能视图"
        @click="toggleSave"
      >
        + 存为视图
      </button>
      <button
        type="button"
        class="quick-cat-tool"
        :title="collapsed ? '展开快速分类' : '收起快速分类'"
        @click="toggleCollapsed"
      >
        {{ collapsed ? "展开" : "收起" }}
      </button>
    </div>

    <div v-if="saveOpen" class="quick-cat-save">
      <input
        ref="saveInputEl"
        v-model="saveName"
        class="quick-cat-save-input"
        type="text"
        maxlength="24"
        placeholder="视图名称，如：想玩的 RPG"
        @keydown.enter.prevent="saveView"
        @keydown.esc.prevent="cancelSave"
      />
      <button
        type="button"
        class="quick-cat-save-btn primary"
        :disabled="saving"
        @click="saveView"
      >
        保存
      </button>
      <button type="button" class="quick-cat-save-btn" @click="cancelSave">取消</button>
    </div>
  </div>
</template>
