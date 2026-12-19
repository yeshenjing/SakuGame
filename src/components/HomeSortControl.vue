<script setup lang="ts">
/**
 * v0.5.0：主页排序胶囊（两段式）。
 *
 * 左段：排序维度下拉（编号 / 标题 / 档案时间 / 发售日 / 个人评分 / 最近游玩 /
 * 未玩优先 / 体积大小 / 随机洗牌），点选即时生效；
 * 右段：顺序 / 逆序切换（仅反转主排序维度，tooltip 明确当前语义）；
 * 随机维度下右段变为 🎲 重新洗牌按钮。
 * 样式见 `src/styles.css` 的「主页排序胶囊」段；状态与比较器见 `src/homeSortState.ts`。
 */
import { computed, onMounted, onUnmounted, ref } from "vue";
import {
  reshuffleRandom,
  setSortField,
  sortState,
  toggleSortDirection,
  type SortField,
} from "../homeSortState";

const FIELDS: SortField[] = [
  "code",
  "title",
  "archive_time",
  "release_date",
  "user_rating",
  "last_played",
  "unplayed",
  "size",
  "random",
];

const FIELD_LABELS: Record<SortField, string> = {
  code: "编号",
  title: "标题",
  archive_time: "档案时间",
  release_date: "发售日",
  user_rating: "个人评分",
  last_played: "最近游玩",
  unplayed: "未玩优先",
  size: "体积大小",
  random: "随机洗牌",
};

const open = ref(false);
const wrapEl = ref<HTMLElement | null>(null);

const fieldLabel = computed(() => FIELD_LABELS[sortState.field]);
const arrow = computed(() => (sortState.direction === "normal" ? "↓" : "↑"));
const isRandom = computed(() => sortState.field === "random");

/** 方向 tooltip：说明当前语义与点击后的语义 */
const directionTitle = computed(() => {
  if (isRandom.value) return "重新随机洗牌";
  const reverse = sortState.direction === "reverse";
  switch (sortState.field) {
    case "code":
      return reverse ? "当前：小 → 大（点击切换大 → 小）" : "当前：大 → 小（点击切换小 → 大）";
    case "title":
      return reverse ? "当前：Z → A（点击切换 A → Z）" : "当前：A → Z（点击切换 Z → A）";
    case "archive_time":
    case "release_date":
      return reverse ? "当前：最早优先（点击切换最新优先）" : "当前：最新优先（点击切换最早优先）";
    case "user_rating":
      return reverse ? "当前：低分优先（点击切换高分优先）" : "当前：高分优先（点击切换低分优先）";
    case "last_played":
      return reverse
        ? "当前：最早玩过优先（点击切换最近玩过优先）"
        : "当前：最近玩过优先（点击切换最早玩过优先）";
    case "unplayed":
      return reverse ? "当前：已玩优先（点击切换未玩优先）" : "当前：未玩优先（点击切换已玩优先）";
    case "size":
      return reverse
        ? "当前：体积小优先（点击切换体积大优先）"
        : "当前：体积大优先（点击切换体积小优先）";
    case "random":
      return "重新随机洗牌";
  }
});

function onDirectionClick() {
  if (isRandom.value) {
    reshuffleRandom();
    return;
  }
  toggleSortDirection();
}

function choose(field: SortField) {
  setSortField(field);
  open.value = false;
}

function toggleOpen() {
  open.value = !open.value;
}

function onDocumentMouseDown(e: MouseEvent) {
  if (!open.value) return;
  const target = e.target as Node | null;
  if (wrapEl.value && target && !wrapEl.value.contains(target)) {
    open.value = false;
  }
}

function onDocumentKeydown(e: KeyboardEvent) {
  if (e.key === "Escape") open.value = false;
}

onMounted(() => {
  document.addEventListener("mousedown", onDocumentMouseDown);
  document.addEventListener("keydown", onDocumentKeydown);
});

onUnmounted(() => {
  document.removeEventListener("mousedown", onDocumentMouseDown);
  document.removeEventListener("keydown", onDocumentKeydown);
});
</script>

<template>
  <div ref="wrapEl" class="sort-control">
    <div class="sort-field">
      <button
        type="button"
        class="sort-btn sort-field-btn"
        :class="{ open }"
        :title="`当前维度：${fieldLabel}`"
        @click="toggleOpen"
      >
        <span>{{ fieldLabel }}</span>
        <span class="sort-caret">▾</span>
      </button>

      <!-- 紧凑浮层：列全部 9 个维度，当前项高亮 + 勾标；点选后即时生效并收起 -->
      <div v-if="open" class="sort-popover" role="menu">
        <button
          v-for="field in FIELDS"
          :key="field"
          type="button"
          class="sort-option"
          :class="{ active: field === sortState.field }"
          role="menuitemradio"
          :aria-checked="field === sortState.field"
          @click="choose(field)"
        >
          <span>{{ FIELD_LABELS[field] }}</span>
          <span v-if="field === sortState.field" class="sort-check">✓</span>
        </button>
      </div>
    </div>

    <span class="sort-divider" aria-hidden="true" />

    <button
      type="button"
      class="sort-btn sort-direction-btn"
      :title="directionTitle"
      @click="onDirectionClick"
    >
      <span class="sort-arrow">{{ isRandom ? "🎲" : arrow }}</span>
    </button>
  </div>
</template>
