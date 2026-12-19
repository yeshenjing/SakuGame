/**
 * 游戏库优化：标签维度、游玩状态、拼音首字母搜索、视图密度与智能视图的模块级状态。
 *
 * 本文件与 `homeFilterState.ts` 单向依赖（后者使用 `matchesPinyinInitials`），
 * 供卡片 / 筛选 / 搜索 / 排序组件共用。
 */
import { ref } from "vue";
import { api } from "./api";
import type { PlayProgressStatus, SmartView, ViewDensity } from "./types";
export type { ViewDensity };

// ---------------------------------------------------------------------------
// 标签维度
// ---------------------------------------------------------------------------

export type TagDimension = "protagonist" | "gameplay" | "theme" | "other";

export const TAG_DIMENSION_LABELS: Record<TagDimension, string> = {
  protagonist: "视角",
  gameplay: "玩法",
  theme: "题材",
  other: "其他",
};

const PROTAGONIST_TAGS = new Set(["女主", "男主", "未分类", "双主角", "群像"]);

const GAMEPLAY_TAGS = new Set([
  "rpg",
  "act",
  "slg",
  "adv",
  "gal",
  "avg",
  "stg",
  "srpg",
  "arpg",
  "模拟",
  "养成",
  "卡牌",
  "动作",
  "策略",
  "解谜",
  "文字冒险",
]);

const THEME_TAGS = new Set([
  "堕落",
  "ntr",
  "屈辱",
  "催眠",
  "露出",
  "ts",
  "后宫",
  "触手",
  "纯爱",
  "调教",
  "恶堕",
  "扶她",
  "兽耳",
  "魔物娘",
  "校园",
  "奇幻",
  "异世界",
  "战败",
]);

/** 标签名 → 维度（ASCII 部分大小写不敏感；未命中归入 `other`） */
export function classifyTagDimension(tagName: string): TagDimension {
  const name = tagName.trim().toLowerCase();
  if (PROTAGONIST_TAGS.has(name)) return "protagonist";
  if (GAMEPLAY_TAGS.has(name)) return "gameplay";
  if (THEME_TAGS.has(name)) return "theme";
  return "other";
}

// ---------------------------------------------------------------------------
// 游玩状态
// ---------------------------------------------------------------------------

export const PLAY_STATUS_OPTIONS: Array<{
  value: PlayProgressStatus;
  label: string;
  colorClass: string;
}> = [
  { value: "want", label: "想玩", colorClass: "status-want" },
  { value: "playing", label: "在玩", colorClass: "status-playing" },
  { value: "completed", label: "通关", colorClass: "status-completed" },
  { value: "dropped", label: "搁置", colorClass: "status-dropped" },
];

/** 状态值 → 中文标签；未知 / 空返回 null */
export function playStatusLabel(status: PlayProgressStatus | null | undefined): string | null {
  if (!status) return null;
  return PLAY_STATUS_OPTIONS.find((option) => option.value === status)?.label ?? null;
}

// ---------------------------------------------------------------------------
// 拼音首字母搜索
// ---------------------------------------------------------------------------

/** 23 个拼音首字母边界字（供 `Intl.Collator("zh-CN")` 按拼音排序定位声母） */
const PINYIN_BOUNDARY_CHARS = [
  "阿",
  "芭",
  "擦",
  "搭",
  "蛾",
  "发",
  "噶",
  "哈",
  "击",
  "喀",
  "垃",
  "妈",
  "拿",
  "哦",
  "啪",
  "期",
  "然",
  "撒",
  "塌",
  "挖",
  "昔",
  "压",
  "匝",
];

const PINYIN_BOUNDARY_INITIALS = [
  "a",
  "b",
  "c",
  "d",
  "e",
  "f",
  "g",
  "h",
  "j",
  "k",
  "l",
  "m",
  "n",
  "o",
  "p",
  "q",
  "r",
  "s",
  "t",
  "w",
  "x",
  "y",
  "z",
];

const pinyinCollator = new Intl.Collator("zh-CN");

const initialsCache = new Map<string, string>();
const INITIALS_CACHE_LIMIT = 4000;

/** 单个汉字 → 对应声母字母；无法归类返回 null */
function pinyinInitialOf(ch: string): string | null {
  if (pinyinCollator.compare(ch, PINYIN_BOUNDARY_CHARS[0]) < 0) return null;
  let lo = 0;
  let hi = PINYIN_BOUNDARY_CHARS.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (pinyinCollator.compare(PINYIN_BOUNDARY_CHARS[mid], ch) <= 0) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return PINYIN_BOUNDARY_INITIALS[lo];
}

const ASCII_LETTER = /[A-Za-z]/;
const CJK_CHAR = /[\u4e00-\u9fff]/;
const PURE_ASCII_LOWER = /^[a-z]+$/;

/** 生成字符串的拼音首字母串（ASCII 字母原样保留小写，汉字取声母，其余忽略） */
function toPinyinInitials(text: string): string {
  const cached = initialsCache.get(text);
  if (cached !== undefined) return cached;

  let out = "";
  for (const ch of text) {
    if (ASCII_LETTER.test(ch)) {
      out += ch.toLowerCase();
    } else if (CJK_CHAR.test(ch)) {
      const initial = pinyinInitialOf(ch);
      if (initial) out += initial;
    }
  }

  if (initialsCache.size >= INITIALS_CACHE_LIMIT) initialsCache.clear();
  initialsCache.set(text, out);
  return out;
}

/**
 * 判断纯 ASCII 小写 query 是否为字符串拼音首字母串的子串。
 * 例：`dl` 命中 `堕落`，`nz` 命中 `女主`。
 */
export function matchesPinyinInitials(text: string, query: string): boolean {
  if (!query || !PURE_ASCII_LOWER.test(query)) return false;
  return toPinyinInitials(text).includes(query);
}

// ---------------------------------------------------------------------------
// 视图密度
// ---------------------------------------------------------------------------

const DENSITY_STORAGE_KEY = "saku.home.density";

function isViewDensity(value: unknown): value is ViewDensity {
  return value === "gallery" || value === "normal" || value === "compact";
}

function loadViewDensity(): ViewDensity {
  try {
    const raw = localStorage.getItem(DENSITY_STORAGE_KEY);
    if (isViewDensity(raw)) return raw;
  } catch {
    /* localStorage 不可用时回退默认密度 */
  }
  return "normal";
}

export const viewDensity = ref<ViewDensity>(loadViewDensity());

export function setViewDensity(d: ViewDensity) {
  viewDensity.value = d;
  try {
    localStorage.setItem(DENSITY_STORAGE_KEY, d);
  } catch {
    /* localStorage 不可用时仅保留内存状态 */
  }
}

// ---------------------------------------------------------------------------
// 智能视图（保存的筛选 + 排序）
// ---------------------------------------------------------------------------

export const smartViews = ref<SmartView[]>([]);

function persistSmartViews(next: SmartView[]): Promise<void> {
  smartViews.value = next;
  return api
    .saveSmartViews(next)
    .then((saved) => {
      if (Array.isArray(saved)) smartViews.value = saved;
    })
    .catch(() => {
      /* 保存失败（如后端尚未实现）时保留本地变更，避免影响交互 */
    });
}

export async function loadSmartViews(): Promise<void> {
  try {
    const list = await api.getSmartViews();
    if (Array.isArray(list)) smartViews.value = list;
  } catch {
    /* 读取失败时保留当前内存列表 */
  }
}

export async function upsertSmartView(v: SmartView): Promise<void> {
  const exists = smartViews.value.some((item) => item.id === v.id);
  const next = exists
    ? smartViews.value.map((item) => (item.id === v.id ? v : item))
    : [...smartViews.value, v];
  await persistSmartViews(next);
}

export async function deleteSmartView(id: string): Promise<void> {
  const next = smartViews.value.filter((item) => item.id !== id);
  await persistSmartViews(next);
}
