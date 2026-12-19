<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import { convertFileSrc } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { api, errorText, onLocalArtProgress } from "../api";
import type {
  BatchLocalArtSummary,
  GameRow,
  LocalArtCandidate,
  LocalArtProgressEvent,
} from "../types";

const props = defineProps<{
  open: boolean;
  games: GameRow[];
}>();

const emit = defineEmits<{
  close: [];
  refresh: [];
  toast: [text: string, error?: boolean];
}>();

const PAGE_SIZE = 24;

// ---------------------------------------------------------------------------
// 统计 / 选项 / 批量提取进度
// ---------------------------------------------------------------------------

const realCount = computed(() => props.games.filter((game) => game.has_real_cover).length);
const totalCount = computed(() => props.games.length);
const missingCount = computed(() => props.games.length - realCount.value);

const overwriteExisting = ref(false);
const fillCodes = ref(true);
const extractPreviews = ref(true);

const batchActive = ref(false);

const progress = reactive({
  done: 0,
  total: 0,
  updated_covers: 0,
  updated_samples: 0,
  updated_codes: 0,
  current_name: "",
});

const summary = ref<BatchLocalArtSummary | null>(null);

let unlisten: UnlistenFn | null = null;
let disposed = false;

function handleProgress(payload: LocalArtProgressEvent) {
  if (!batchActive.value) return;
  progress.done = payload.done;
  progress.total = payload.total;
  progress.updated_covers = payload.updated_covers;
  progress.updated_samples = payload.updated_samples;
  progress.updated_codes = payload.updated_codes;
  progress.current_name = payload.current_name;
  if (payload.current_name) {
    const current = props.games.find((game) => game.display_name === payload.current_name);
    if (current && !processedIds.value.includes(current.id)) {
      processedIds.value = [...processedIds.value, current.id];
    }
  }
}

onMounted(() => {
  document.addEventListener("keydown", handleKeydown);
  void onLocalArtProgress(handleProgress)
    .then((off) => {
      if (disposed) {
        off();
        return;
      }
      unlisten = off;
    })
    .catch(() => {
      /* 监听失败时仍可正常执行批量提取，只是没有实时进度 */
    });
});

onUnmounted(() => {
  disposed = true;
  unlisten?.();
  unlisten = null;
  document.removeEventListener("keydown", handleKeydown);
});

function handleKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && props.open) {
    event.preventDefault();
    emit("close");
  }
}

const progressPercent = computed(() => {
  if (progress.total <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((progress.done / progress.total) * 100)));
});

function batchToast(result: BatchLocalArtSummary): string {
  const parts: string[] = [];
  if (result.updated_covers > 0) parts.push(`封面 ${result.updated_covers}`);
  if (result.updated_samples > 0) parts.push(`样本 ${result.updated_samples}`);
  if (result.updated_codes > 0) parts.push(`编号 ${result.updated_codes}`);
  if (parts.length === 0) {
    return result.no_art_found > 0
      ? "没有找到可用的本地封面或样本"
      : "批量提取完成，没有可更新的内容";
  }
  const skipped = result.skipped_existing > 0 ? `（跳过已有真封面 ${result.skipped_existing} 款）` : "";
  return `已更新 ${parts.join(" / ")}${skipped}`;
}

async function startBatch() {
  if (batchActive.value) return;
  if (totalCount.value === 0) {
    emit("toast", "当前档案库为空", true);
    return;
  }
  if (!overwriteExisting.value && missingCount.value === 0) {
    emit("toast", "当前没有缺失真实封面的游戏；如需重新提取请勾选「覆盖已有真封面」", true);
    return;
  }
  batchActive.value = true;
  summary.value = null;
  progress.done = 0;
  progress.total = 0;
  progress.updated_covers = 0;
  progress.updated_samples = 0;
  progress.updated_codes = 0;
  progress.current_name = "";
  processedIds.value = [];
  activeTab.value = "missing";
  page.value = 1;
  expandedId.value = null;
  try {
    const result = await api.batchExtractLocalArt(
      overwriteExisting.value,
      fillCodes.value,
      extractPreviews.value ? 5 : 0,
    );
    summary.value = result;
    progress.done = result.total;
    progress.total = result.total;
    progress.updated_covers = result.updated_covers;
    progress.updated_samples = result.updated_samples;
    progress.updated_codes = result.updated_codes;
    progress.current_name = "";
    processedIds.value = Array.isArray(result.updated_game_ids) ? [...result.updated_game_ids] : [];
    emit("refresh");
    emit("toast", batchToast(result));
    if (processedIds.value.length > 0) {
      activeTab.value = "extracted";
      page.value = 1;
    }
  } catch (e) {
    emit("toast", `批量提取失败：${errorText(e)}`, true);
  } finally {
    batchActive.value = false;
  }
}

// ---------------------------------------------------------------------------
// 快速微调画廊：待补真封面 / 本次已提取，分页 24 张
// ---------------------------------------------------------------------------

const activeTab = ref<"missing" | "extracted">("missing");
const page = ref(1);
const processedIds = ref<number[]>([]);

const missingGames = computed(() => props.games.filter((game) => !game.has_real_cover));

const extractedGames = computed(() => {
  const byId = new Map(props.games.map((game) => [game.id, game]));
  return processedIds.value
    .map((id) => byId.get(id))
    .filter((game): game is GameRow => !!game);
});

const activeList = computed(() =>
  activeTab.value === "missing" ? missingGames.value : extractedGames.value,
);

const pageCount = computed(() => Math.max(1, Math.ceil(activeList.value.length / PAGE_SIZE)));
const currentPage = computed(() => Math.min(Math.max(1, page.value), pageCount.value));
const pagedList = computed(() => {
  const start = (currentPage.value - 1) * PAGE_SIZE;
  return activeList.value.slice(start, start + PAGE_SIZE);
});

function switchTab(tab: "missing" | "extracted") {
  activeTab.value = tab;
  page.value = 1;
  expandedId.value = null;
}

function prevPage() {
  page.value = Math.max(1, currentPage.value - 1);
}

function nextPage() {
  page.value = Math.min(pageCount.value, currentPage.value + 1);
}

const imageErrorIds = ref<Set<number>>(new Set());

watch(
  () => props.open,
  (open) => {
    if (open) {
      page.value = 1;
      expandedId.value = null;
    }
  },
);

watch(
  () => props.games,
  () => {
    imageErrorIds.value = new Set();
  },
);

// ---------------------------------------------------------------------------
// 图片地址与本地文件读取
// ---------------------------------------------------------------------------

function toAssetUrl(path: string, version?: string): string {
  const clean = path.trim();
  if (!clean) return "";
  if (/^(https?:|data:|blob:|asset:)/i.test(clean)) return clean;
  try {
    const converted = convertFileSrc(clean);
    if (!converted) return clean;
    if (!version) return converted;
    return `${converted}${converted.includes("?") ? "&" : "?"}v=${encodeURIComponent(version)}`;
  } catch {
    return clean;
  }
}

function coverSrc(game: GameRow): string {
  if (imageErrorIds.value.has(game.id)) return "";
  const path = game.meta_cover_path || game.cover_path;
  if (!path) return "";
  return toAssetUrl(path, game.updated_at);
}

function markCoverError(game: GameRow) {
  const next = new Set(imageErrorIds.value);
  next.add(game.id);
  imageErrorIds.value = next;
}

// ---------------------------------------------------------------------------
// 候选图 / 粘贴封面
// ---------------------------------------------------------------------------

const candidates = reactive<Record<number, LocalArtCandidate[]>>({});
const expandedId = ref<number | null>(null);
const candidatesLoading = ref<number | null>(null);
const applyingId = ref<number | null>(null);
const pastingId = ref<number | null>(null);

function candidateThumb(candidate: LocalArtCandidate): string {
  return toAssetUrl(candidate.preview_path || candidate.source_path);
}

function candidatesFor(game: GameRow): LocalArtCandidate[] {
  return candidates[game.id] ?? [];
}

async function toggleCandidates(game: GameRow) {
  if (expandedId.value === game.id) {
    expandedId.value = null;
    return;
  }
  expandedId.value = game.id;
  if (candidates[game.id]) return;
  candidatesLoading.value = game.id;
  try {
    const list = await api.listGameLocalArtCandidates(game.id);
    candidates[game.id] = Array.isArray(list) ? list : [];
  } catch (e) {
    candidates[game.id] = [];
    if (expandedId.value === game.id) {
      emit("toast", `读取候选封面失败：${errorText(e)}`, true);
    }
  } finally {
    if (candidatesLoading.value === game.id) candidatesLoading.value = null;
  }
}

async function applyCandidate(game: GameRow, candidate: LocalArtCandidate) {
  if (applyingId.value !== null) return;
  applyingId.value = game.id;
  try {
    await api.applyLocalArtCandidate(game.id, candidate.source_path, "cover");
    delete candidates[game.id];
    expandedId.value = null;
    emit("toast", `已为「${game.display_name}」更换封面`);
    emit("refresh");
  } catch (e) {
    emit("toast", `更换封面失败：${errorText(e)}`, true);
  } finally {
    applyingId.value = null;
  }
}

async function pasteCover(game: GameRow) {
  if (pastingId.value !== null) return;
  pastingId.value = game.id;
  try {
    await api.quickPasteGameCover(game.id);
    delete candidates[game.id];
    if (expandedId.value === game.id) expandedId.value = null;
    emit("toast", `已为「${game.display_name}」粘贴封面`);
    emit("refresh");
  } catch (e) {
    emit("toast", `粘贴封面失败：${errorText(e)}`, true);
  } finally {
    pastingId.value = null;
  }
}

const anyCandidateBusy = computed(
  () => applyingId.value !== null || pastingId.value !== null,
);
</script>

<template>
  <Teleport to="body">
    <div v-if="open" class="local-art-mask" @mousedown.self="emit('close')">
      <section
        class="local-art-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="批量提取本地封面"
      >
        <header class="local-art-head">
          <div class="local-art-head-text">
            <h2>🖼 批量提取本地封面</h2>
            <p>从游戏目录里提取真实封面与实机预览图，并可随时快速微调。</p>
          </div>
          <button
            type="button"
            class="local-art-close"
            title="关闭"
            aria-label="关闭批量提取弹窗"
            @click="emit('close')"
          >
            ×
          </button>
        </header>

        <div class="local-art-body">
          <div class="local-art-stats">
            <div class="local-art-stat">
              <span>真实封面</span>
              <strong>{{ realCount }}<em> / {{ totalCount }}</em></strong>
            </div>
            <div class="local-art-stat warn">
              <span>缺真封面</span>
              <strong>{{ missingCount }}</strong>
            </div>
          </div>

          <div class="local-art-options">
            <label class="local-art-check">
              <input v-model="overwriteExisting" type="checkbox" :disabled="batchActive" />
              <span>覆盖已有真封面</span>
            </label>
            <label class="local-art-check">
              <input v-model="fillCodes" type="checkbox" :disabled="batchActive" />
              <span>从目录名自动回填 RJ/VJ 编号</span>
            </label>
            <label class="local-art-check">
              <input v-model="extractPreviews" type="checkbox" :disabled="batchActive" />
              <span>同时提取实机预览图（最多 5 张）</span>
            </label>
          </div>

          <div class="local-art-run">
            <button
              type="button"
              class="local-art-start"
              :disabled="batchActive || totalCount === 0"
              @click="startBatch"
            >
              {{ batchActive ? "正在提取…" : "开始一键提取" }}
            </button>
            <div class="local-art-run-hint">
              只读游戏目录，不会修改原始文件；关闭弹窗不会中断后台提取。
            </div>
          </div>

          <div v-if="batchActive || progress.total > 0" class="local-art-progress">
            <div class="local-art-progress-track">
              <div class="local-art-progress-fill" :style="{ width: progressPercent + '%' }"></div>
            </div>
            <div class="local-art-progress-meta">
              <span>{{ progress.done }} / {{ progress.total || "…" }}</span>
              <span v-if="progress.current_name" class="local-art-current" :title="progress.current_name">
                {{ progress.current_name }}
              </span>
            </div>
            <div class="local-art-progress-counts">
              已更新封面 {{ progress.updated_covers }} · 样本 {{ progress.updated_samples }} · 编号
              {{ progress.updated_codes }}
            </div>
          </div>

          <section class="local-art-gallery">
            <div class="local-art-gallery-head">
              <div class="local-art-gallery-title">快速微调画廊</div>
              <div class="local-art-tabs">
                <button
                  type="button"
                  class="local-art-tab"
                  :class="{ on: activeTab === 'missing' }"
                  @click="switchTab('missing')"
                >
                  待补真封面 <span>{{ missingGames.length }}</span>
                </button>
                <button
                  type="button"
                  class="local-art-tab"
                  :class="{ on: activeTab === 'extracted' }"
                  @click="switchTab('extracted')"
                >
                  本次已提取 <span>{{ extractedGames.length }}</span>
                </button>
              </div>
              <div v-if="pageCount > 1" class="local-art-pager">
                <button type="button" :disabled="currentPage <= 1" @click="prevPage">‹</button>
                <span>{{ currentPage }} / {{ pageCount }}</span>
                <button type="button" :disabled="currentPage >= pageCount" @click="nextPage">›</button>
              </div>
            </div>

            <div v-if="pagedList.length === 0" class="local-art-empty">
              <template v-if="activeTab === 'missing'">全部游戏都已有真实封面了。</template>
              <template v-else>本次还没有提取结果。</template>
            </div>

            <div v-else class="local-art-grid">
              <article v-for="game in pagedList" :key="game.id" class="local-art-item">
                <div class="local-art-item-cover">
                  <img
                    v-if="coverSrc(game)"
                    :src="coverSrc(game)"
                    :alt="game.display_name"
                    loading="lazy"
                    @error="markCoverError(game)"
                  />
                  <div v-else class="local-art-cover-placeholder">
                    {{ game.display_name.slice(0, 2) }}
                  </div>
                </div>
                <div class="local-art-item-title" :title="game.display_name">
                  {{ game.display_name }}
                </div>
                <div class="local-art-item-actions">
                  <button
                    type="button"
                    class="local-art-mini-btn"
                    :class="{ on: expandedId === game.id }"
                    :aria-expanded="expandedId === game.id"
                    :disabled="anyCandidateBusy"
                    @click="toggleCandidates(game)"
                  >
                    换一张候选图
                  </button>
                  <button
                    type="button"
                    class="local-art-mini-btn"
                    :disabled="anyCandidateBusy"
                    @click="pasteCover(game)"
                  >
                    {{ pastingId === game.id ? "粘贴中…" : "📋 粘贴封面" }}
                  </button>
                </div>

                <div v-if="expandedId === game.id" class="local-art-candidates">
                  <div v-if="candidatesLoading === game.id" class="local-art-cand-hint">
                    正在查找候选封面…
                  </div>
                  <div
                    v-else-if="candidatesFor(game).length === 0"
                    class="local-art-cand-hint"
                  >
                    没有发现候选封面
                  </div>
                  <div v-else class="local-art-cand-row">
                    <button
                      v-for="candidate in candidatesFor(game)"
                      :key="candidate.id + ':' + candidate.source_path"
                      type="button"
                      class="local-art-cand"
                      :disabled="applyingId !== null"
                      :title="candidate.label || candidate.source_path"
                      @click="applyCandidate(game, candidate)"
                    >
                      <img
                        v-if="candidateThumb(candidate)"
                        :src="candidateThumb(candidate)"
                        alt=""
                        loading="lazy"
                      />
                      <span v-else>{{ candidate.label || "候选" }}</span>
                    </button>
                  </div>
                </div>
              </article>
            </div>
          </section>
        </div>

        <footer class="local-art-foot">
          <span class="local-art-foot-hint">
            每次换图会刷新列表；一次提取完成后可继续在画廊里微调。
          </span>
          <button type="button" class="local-art-foot-close" @click="emit('close')">关闭</button>
        </footer>
      </section>
    </div>
  </Teleport>
</template>
