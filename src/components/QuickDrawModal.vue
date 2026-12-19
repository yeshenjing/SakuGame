<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from "vue";
import { convertFileSrc } from "@tauri-apps/api/core";
import { api, errorText, formatBytes } from "../api";
import { classifyTagDimension, playStatusLabel } from "../libraryEnhancements";
import { launchGameWithRuntimeCheck } from "../runtimeGuard";
import type { GameRow } from "../types";

const props = defineProps<{
  open: boolean;
  pool: GameRow[];
}>();

const emit = defineEmits<{
  close: [];
  openDetail: [id: number];
  toast: [text: string, error?: boolean];
}>();

const picks = ref<GameRow[]>([]);
const selectedSample = ref<Record<number, number>>({});
const mainFailed = ref<Record<number, boolean>>({});
const launchingId = ref<number | null>(null);

function hasCover(game: GameRow): boolean {
  return !!(game.meta_cover_path || game.cover_path);
}

function assetUrl(path: string, version?: string): string {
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

function coverUrl(game: GameRow): string {
  const path = game.meta_cover_path || game.cover_path;
  return path ? assetUrl(path, game.updated_at) : "";
}

function samplePaths(game: GameRow): string[] {
  return Array.isArray(game.meta_samples) ? game.meta_samples : [];
}

function sampleUrl(game: GameRow, sample: string): string {
  return assetUrl(sample, game.updated_at);
}

function mainSrc(game: GameRow): string {
  if (mainFailed.value[game.id]) return "";
  const index = selectedSample.value[game.id] ?? -1;
  const samples = samplePaths(game);
  if (index >= 0 && samples[index]) return sampleUrl(game, samples[index]);
  const cover = coverUrl(game);
  if (cover) return cover;
  return samples[0] ? sampleUrl(game, samples[0]) : "";
}

function markMainFailed(game: GameRow) {
  mainFailed.value = { ...mainFailed.value, [game.id]: true };
}

function selectSample(gameId: number, index: number) {
  selectedSample.value = { ...selectedSample.value, [gameId]: index };
  mainFailed.value = { ...mainFailed.value, [gameId]: false };
}

function draw() {
  const shuffled = [...props.pool];
  for (let i = shuffled.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [shuffled[i], shuffled[j]] = [shuffled[j], shuffled[i]];
  }
  const picked = shuffled.slice(0, 3);
  picks.value = picked;
  const selection: Record<number, number> = {};
  for (const game of picked) {
    if (!hasCover(game) && samplePaths(game).length > 0) selection[game.id] = 0;
  }
  selectedSample.value = selection;
  mainFailed.value = {};
}

watch(
  () => props.open,
  (open) => {
    if (open) draw();
  },
  { immediate: true },
);

watch(
  () => props.pool.length,
  () => {
    if (props.open) draw();
  },
);

onMounted(() => {
  document.addEventListener("keydown", handleKeydown);
});

onUnmounted(() => {
  document.removeEventListener("keydown", handleKeydown);
});

function handleKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && props.open) {
    event.preventDefault();
    emit("close");
  }
}

function playText(game: GameRow): string {
  return playStatusLabel(game.play_status ?? null) ?? "未标记";
}

function playClass(game: GameRow): string {
  return `status-${game.play_status ?? "unplayed"}`;
}

function tagPills(game: GameRow): Array<{ name: string; dim: string }> {
  const tags = Array.isArray(game.meta_tags) ? game.meta_tags : [];
  const seen = new Set<string>();
  const pills: Array<{ name: string; dim: string }> = [];
  for (const name of tags) {
    if (!name || seen.has(name)) continue;
    seen.add(name);
    pills.push({ name, dim: classifyTagDimension(name) });
    if (pills.length >= 10) break;
  }
  return pills;
}

async function launch(game: GameRow) {
  if (launchingId.value !== null) return;
  launchingId.value = game.id;
  try {
    const launched = await launchGameWithRuntimeCheck(game.id);
    if (!launched) return;
    emit("toast", `已启动「${game.display_name}」`);
  } catch (e) {
    emit("toast", `启动失败：${errorText(e)}`, true);
  } finally {
    launchingId.value = null;
  }
}

function openDetail(game: GameRow) {
  emit("openDetail", game.id);
  emit("close");
}
</script>

<template>
  <Teleport to="body">
    <div v-if="open" class="quick-draw-mask" @mousedown.self="emit('close')">
      <section class="quick-draw-modal" role="dialog" aria-modal="true" aria-label="随机抽 3 款">
        <header class="quick-draw-head">
          <div class="quick-draw-head-text">
            <h2>🎲 从当前筛选里抽 3 款</h2>
            <p>候选池 {{ pool.length }} 款 · 随机无放回抽取</p>
          </div>
          <div class="quick-draw-head-actions">
            <button
              type="button"
              class="quick-draw-reroll"
              :disabled="pool.length === 0"
              @click="draw"
            >
              🎲 换 3 款
            </button>
            <button
              type="button"
              class="quick-draw-close"
              title="关闭"
              aria-label="关闭抽 3 款弹窗"
              @click="emit('close')"
            >
              ×
            </button>
          </div>
        </header>

        <div v-if="picks.length === 0" class="quick-draw-empty">
          <div class="quick-draw-empty-icon">🎲</div>
          <div>当前筛选结果为空，先放宽筛选条件再抽吧。</div>
        </div>

        <div v-else class="quick-draw-grid">
          <article v-for="game in picks" :key="game.id" class="quick-draw-card">
            <div class="quick-draw-cover-wrap">
              <div v-if="mainSrc(game)" class="quick-draw-cover">
                <img
                  :src="mainSrc(game)"
                  :alt="game.display_name"
                  @error="markMainFailed(game)"
                />
              </div>
              <div v-else class="quick-draw-cover placeholder">
                <span>{{ game.display_name.slice(0, 2) }}</span>
              </div>
              <span class="card-play-status-badge" :class="playClass(game)">
                {{ playText(game) }}
              </span>
            </div>

            <div
              v-if="hasCover(game) || samplePaths(game).length > 0"
              class="quick-draw-samples"
            >
              <button
                v-if="coverUrl(game)"
                type="button"
                class="quick-draw-sample"
                :class="{ on: (selectedSample[game.id] ?? -1) === -1 }"
                title="使用封面图"
                @click="selectSample(game.id, -1)"
              >
                <img :src="coverUrl(game)" alt="封面" loading="lazy" />
              </button>
              <button
                v-for="(sample, index) in samplePaths(game)"
                :key="sample + ':' + index"
                type="button"
                class="quick-draw-sample"
                :class="{ on: selectedSample[game.id] === index }"
                :title="`样本图 ${index + 1}`"
                @click="selectSample(game.id, index)"
              >
                <img :src="sampleUrl(game, sample)" alt="" loading="lazy" />
              </button>
            </div>

            <div class="quick-draw-info">
              <h3 class="quick-draw-title" :title="game.display_name">{{ game.display_name }}</h3>

              <div class="quick-draw-tags">
                <span
                  v-for="tag in tagPills(game)"
                  :key="tag.name"
                  class="card-tag-pill"
                  :class="'dim-' + tag.dim"
                >
                  {{ tag.name }}
                </span>
              </div>

              <div v-if="game.short_memo" class="quick-draw-memo">{{ game.short_memo }}</div>

              <div class="quick-draw-meta">
                <span>{{ formatBytes(game.size_bytes) }}</span>
              </div>

              <div class="quick-draw-actions">
                <button
                  type="button"
                  class="quick-draw-launch"
                  :disabled="launchingId !== null"
                  @click="launch(game)"
                >
                  {{ launchingId === game.id ? "启动中…" : "▶ 启动游戏" }}
                </button>
                <button type="button" class="quick-draw-detail" @click="openDetail(game)">
                  打开详情
                </button>
              </div>
            </div>
          </article>
        </div>
      </section>
    </div>
  </Teleport>
</template>
