<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText } from "../api";
import { askConfirm } from "../confirm";
import type { TranslationConfig, TranslationJobSnapshot, TranslationStatus } from "../types";

const props = defineProps<{
  open: boolean;
  gameId: number;
}>();

const emit = defineEmits<{
  close: [];
  toast: [text: string, error?: boolean];
  changed: [];
}>();

const config = ref<TranslationConfig | null>(null);
const status = ref<TranslationStatus | null>(null);
const loading = ref(false);
const extracting = ref(false);
const translating = ref(false);
const applying = ref(false);
const restoring = ref(false);
const importing = ref(false);
const exporting = ref(false);
const overwriteMtool = ref(true);
const testing = ref(false);
const loadingModels = ref(false);
const localModels = ref<string[]>([]);
const cancelRequested = ref(false);
const errorMsg = ref("");
const progressText = ref("");
const testMsg = ref("");
const testError = ref(false);
const jobSnap = ref<TranslationJobSnapshot | null>(null);
let pollTimer: number | null = null;
let loadSeq = 0;

const ONLINE_PRESETS: Record<string, { label: string; baseUrl: string; model: string }> = {
  deepseek: {
    label: "DeepSeek",
    baseUrl: "https://api.deepseek.com/v1",
    model: "deepseek-chat",
  },
  siliconflow: {
    label: "硅基流动 SiliconFlow",
    baseUrl: "https://api.siliconflow.cn/v1",
    model: "Qwen/Qwen2.5-7B-Instruct",
  },
  openrouter: {
    label: "OpenRouter",
    baseUrl: "https://openrouter.ai/api/v1",
    model: "deepseek/deepseek-chat",
  },
  openai: {
    label: "OpenAI",
    baseUrl: "https://api.openai.com/v1",
    model: "gpt-4o-mini",
  },
};

const isVisionLocalModel = computed(() => {
  const m = (config.value?.local_model ?? "").toLowerCase();
  return m.includes("vl") || m.includes("vision") || m.includes("llava");
});

function applyOnlinePreset(key: string) {
  const preset = ONLINE_PRESETS[key];
  if (!preset || !config.value) return;
  config.value.online_base_url = preset.baseUrl;
  config.value.online_model = preset.model;
  emit("toast", `已填入 ${preset.label} 预设，请填写 API Key 后保存或测试`);
}

async function refreshLocalModels() {
  if (!config.value || loadingModels.value) return;
  loadingModels.value = true;
  try {
    const list = await api.translationListLocalModels(config.value.local_base_url);
    localModels.value = list;
    if (list.length === 0) {
      emit("toast", "已连上本地服务，但未发现已安装的模型", true);
    } else {
      emit("toast", `已检测到 ${list.length} 个本地模型`);
    }
  } catch (e) {
    emit("toast", errorText(e), true);
  } finally {
    loadingModels.value = false;
  }
}

const busy = computed(
  () =>
    extracting.value ||
    translating.value ||
    applying.value ||
    restoring.value ||
    importing.value ||
    exporting.value,
);
const providerLabel = computed(() => {
  if (config.value?.provider === "free") {
    if (config.value.free_engine === "google") return "免费翻译（谷歌）";
    if (config.value.free_engine === "bing") return "免费翻译（必应直连）";
    return "免费翻译（国内必应直连优先，限流切谷歌）";
  }
  if (config.value?.provider === "online") return "在线 API";
  return "本地模型";
});
const engineLabel = computed(() => {
  const eng = status.value?.engine ?? "";
  return eng === "vxace" ? "VX ACE" : eng.toUpperCase();
});

function clearPollTimer() {
  if (pollTimer !== null) {
    window.clearInterval(pollTimer);
    pollTimer = null;
  }
}

function formatJobProgress(snap: TranslationJobSnapshot): string {
  const pct = snap.total > 0 ? Math.floor((snap.translated / snap.total) * 100) : 0;
  const tmPart = snap.tm_hits > 0 ? ` · 记忆库秒填 ${snap.tm_hits} 条` : "";
  const engPart = snap.active_engine ? ` · ${snap.active_engine}` : "";
  return `已翻译 ${snap.translated} / ${snap.total}（${pct}%，约 ${snap.speed_per_sec.toFixed(1)} 条/秒${tmPart}${engPart}）`;
}

async function pollJobOnce() {
  try {
    const snap = await api.translationJobStatus(props.gameId);
    jobSnap.value = snap;
    if (status.value && snap.total > 0) {
      status.value = {
        ...status.value,
        total: snap.total,
        translated: snap.translated,
        pending: snap.pending,
        tm_total: snap.tm_total,
      };
    }
    if (snap.running && snap.game_id === props.gameId) {
      translating.value = true;
      progressText.value = formatJobProgress(snap);
      return;
    }
    clearPollTimer();
    const wasTranslating = translating.value;
    translating.value = false;
    if (wasTranslating) {
      status.value = await api.translationStatus(props.gameId);
      emit("changed");
      if (snap.error) {
        errorMsg.value = snap.error;
        emit("toast", snap.error, true);
      } else if (snap.cancelled) {
        emit("toast", `已停止翻译（已保存 ${snap.translated} / ${snap.total}）`);
      } else {
        emit("toast", `翻译完成：${snap.translated} / ${snap.total}（用时 ${(snap.elapsed_ms / 1000).toFixed(1)}s）`);
      }
      progressText.value = "";
    }
  } catch (e) {
    clearPollTimer();
    translating.value = false;
    errorMsg.value = errorText(e);
  }
}

function startPolling() {
  clearPollTimer();
  pollTimer = window.setInterval(() => {
    void pollJobOnce();
  }, 500);
}

onBeforeUnmount(() => {
  clearPollTimer();
});

async function load() {
  const seq = ++loadSeq;
  loading.value = true;
  errorMsg.value = "";
  testMsg.value = "";
  clearPollTimer();
  try {
    const [cfg, st, snap] = await Promise.all([
      api.translationGetConfig(),
      api.translationStatus(props.gameId),
      api.translationJobStatus(props.gameId),
    ]);
    if (seq !== loadSeq) return;
    config.value = cfg;
    status.value = st;
    jobSnap.value = snap;
    if (snap.running && snap.game_id === props.gameId) {
      translating.value = true;
      progressText.value = formatJobProgress(snap);
      startPolling();
    } else {
      translating.value = false;
    }
  } catch (e) {
    if (seq !== loadSeq) return;
    errorMsg.value = errorText(e);
    config.value = null;
    status.value = null;
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

watch(
  () => props.open,
  (open) => {
    if (open) {
      cancelRequested.value = false;
      progressText.value = "";
      void load();
    } else {
      cancelRequested.value = true;
    }
  },
  { immediate: true },
);

watch(
  () => props.gameId,
  () => {
    if (props.open) {
      cancelRequested.value = true;
      void load();
    }
  },
);

async function saveConfig(showToast = true): Promise<TranslationConfig | null> {
  if (!config.value) return null;
  const batch = Number(config.value.batch_size);
  config.value.batch_size = Number.isFinite(batch) ? Math.max(1, Math.min(100, Math.round(batch))) : 50;
  const freeConc = Number(config.value.free_concurrency);
  config.value.free_concurrency = Number.isFinite(freeConc) ? Math.max(1, Math.min(12, Math.round(freeConc))) : 6;
  const conc = Number(config.value.online_concurrency);
  config.value.online_concurrency = Number.isFinite(conc) ? Math.max(1, Math.min(10, Math.round(conc))) : 4;
  try {
    const saved = await api.translationSetConfig(config.value);
    config.value = saved;
    status.value = await api.translationStatus(props.gameId);
    if (showToast) emit("toast", "翻译设置已保存");
    return saved;
  } catch (e) {
    emit("toast", errorText(e), true);
    return null;
  }
}

async function extractTexts() {
  if (!status.value?.supported || busy.value) return;
  extracting.value = true;
  errorMsg.value = "";
  try {
    if (!(await saveConfig(false))) return;
    status.value = await api.translationExtract(props.gameId);
    emit("toast", `已扫描到 ${status.value.total} 条可翻译文本`);
    emit("changed");
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    extracting.value = false;
  }
}

async function translateAll() {
  if (!status.value?.supported || busy.value) return;
  if (!config.value) return;
  if (status.value.pending === 0) {
    emit("toast", "没有待翻译的文本，请先点“扫描文本”或“应用翻译”");
    return;
  }
  const ok = await askConfirm(
    "开始翻译",
    `将按“${providerLabel.value}”在后台内存并发翻译，每批 ${config.value.batch_size} 条文本，\n目标语言：${config.value.target_lang}。翻译过程不会修改游戏文件，完成后需要手动点“应用到游戏”。`,
    { confirmText: "开始翻译" },
  );
  if (!ok) return;
  if (!(await saveConfig(false))) return;
  translating.value = true;
  cancelRequested.value = false;
  errorMsg.value = "";
  progressText.value = "正在启动后台并发翻译任务…";
  try {
    const snap = await api.translationStartJob(props.gameId);
    jobSnap.value = snap;
    if (!snap.running) {
      translating.value = false;
      status.value = await api.translationStatus(props.gameId);
      emit("changed");
      progressText.value = "";
      emit(
        "toast",
        snap.tm_hits > 0
          ? `翻译完成！跨游戏记忆库直接命中 ${snap.tm_hits} 条`
          : `翻译完成：${snap.translated} / ${snap.total}`,
      );
      return;
    }
    progressText.value = formatJobProgress(snap);
    startPolling();
  } catch (e) {
    translating.value = false;
    progressText.value = "";
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  }
}

async function stopTranslation() {
  cancelRequested.value = true;
  progressText.value = "正在停止并保存已翻译进度…";
  try {
    await api.translationStopJob();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function applyTranslation() {
  if (!status.value || busy.value) return;
  if (status.value.translated === 0) {
    emit("toast", "还没有已翻译文本", true);
    return;
  }
  const ok = await askConfirm(
    "应用到游戏",
    "将把译文写回游戏数据文件，并在游戏目录的 .saku/backups 中自动保留原文备份。\n请先关闭游戏。确定继续吗？",
    { confirmText: "应用翻译", danger: true },
  );
  if (!ok) return;
  applying.value = true;
  errorMsg.value = "";
  try {
    if (!(await saveConfig(false))) return;
    status.value = await api.translationApply(props.gameId);
    emit("toast", "已应用到游戏，重新启动游戏后生效");
    emit("changed");
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    applying.value = false;
  }
}

async function restoreOriginal() {
  if (!status.value || busy.value) return;
  const ok = await askConfirm(
    "还原原文",
    "将用 .saku/backups 中保存的原始文件还原游戏数据。建议先关闭游戏。确定继续吗？",
    { confirmText: "还原原文", danger: true },
  );
  if (!ok) return;
  restoring.value = true;
  errorMsg.value = "";
  try {
    status.value = await api.translationRestore(props.gameId);
    emit("toast", "已还原为游戏原文");
    emit("changed");
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    restoring.value = false;
  }
}

async function importMtool() {
  if (!status.value?.supported || busy.value) return;
  let picked: string | string[] | null;
  try {
    picked = await openDialog({
      multiple: false,
      title: "选择 MTool 翻译文件（ManualTransFile.json / Tradata.json）",
      filters: [{ name: "MTool JSON", extensions: ["json"] }],
    });
  } catch (e) {
    emit("toast", errorText(e), true);
    return;
  }
  if (typeof picked !== "string") return;
  if (!(await saveConfig(false))) return;
  importing.value = true;
  errorMsg.value = "";
  progressText.value = "正在导入 MTool 翻译…";
  try {
    const res = await api.translationImportMtool(props.gameId, picked, overwriteMtool.value);
    status.value = res.status;
    emit("changed");
    const summary = `可用 ${res.usable} 条，匹配 ${res.matched} 条，写入 ${res.updated} 条，跳过 ${res.skipped} 条`;
    emit("toast", res.updated > 0 ? `MTool 翻译已导入：${summary}` : `MTool 文件未产生更新：${summary}`, res.updated === 0);
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    importing.value = false;
    progressText.value = "";
  }
}

async function exportMtool() {
  if (!status.value || status.value.translated === 0 || busy.value) return;
  let picked: string | null;
  try {
    picked = await saveDialog({
      title: "导出为 MTool 翻译文件",
      defaultPath: "ManualTransFile.json",
      filters: [{ name: "MTool JSON", extensions: ["json"] }],
    });
  } catch (e) {
    emit("toast", errorText(e), true);
    return;
  }
  if (!picked) return;
  exporting.value = true;
  errorMsg.value = "";
  try {
    const res = await api.translationExportMtool(props.gameId, picked);
    emit("toast", `已导出 ${res.exported} 条译文到 MTool JSON`);
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    exporting.value = false;
  }
}

async function testConnection() {
  if (!config.value || testing.value) return;
  testing.value = true;
  testMsg.value = "";
  testError.value = false;
  try {
    if (!(await saveConfig(false))) return;
    const cfg = config.value;
    if (!cfg) return;
    const result = await api.translationTest(cfg);
    testMsg.value = `接口测试成功，返回：${result}`;
    testError.value = false;
  } catch (e) {
    testMsg.value = errorText(e);
    testError.value = true;
  } finally {
    testing.value = false;
  }
}

function close() {
  clearPollTimer();
  emit("close");
}
</script>

<template>
  <div v-if="open" class="meta-mask" @click.self="close">
    <div class="meta-dialog tr-dialog">
      <div class="meta-dialog-head">
        <div class="meta-dialog-title">
          <span>游戏文本翻译</span>
          <span v-if="status" class="tr-pill" :class="{ off: !status.supported }">
            {{ status.supported ? engineLabel : "不支持" }}
          </span>
        </div>
        <button class="sm" :disabled="busy" @click="close">关闭</button>
      </div>

      <div class="meta-dialog-body">
        <div v-if="loading" class="tr-muted">正在读取翻译设置…</div>
        <div v-else-if="errorMsg" class="tr-error">{{ errorMsg }}</div>

        <template v-if="status">
          <div v-if="!status.supported" class="tr-warn">
            当前游戏引擎暂不支持翻译。目前支持 RPG Maker MV / MZ / VX Ace。
          </div>
          <div v-if="status.engine === 'vxace'" class="tr-vxace">
            <span class="tr-vxace-badge">VX ACE</span>
            <span>
              支持直接读取加密包 <code>Game.rgss3a</code>（不修改原加密包），应用译文时会自动备份原散装数据并补齐中文字体兜底，随时可一键无痕还原。
            </span>
          </div>

          <section class="tr-box">
            <div class="tr-grid">
              <div><span>目标语言</span><b>{{ status.target_lang }}</b></div>
              <div><span>文本总数</span><b>{{ status.total }}</b></div>
              <div><span>已翻译</span><b>{{ status.translated }}</b></div>
              <div><span>待翻译</span><b>{{ status.pending }}</b></div>
              <div>
                <span>应用状态</span>
                <b>{{ status.applied ? "已应用" : "未应用" }}</b>
              </div>
            </div>
            <div v-if="status.data_dir" class="tr-path">数据目录：{{ status.data_dir }}</div>
            <div v-if="status.project_path" class="tr-path">翻译工程：{{ status.project_path }}</div>
          </section>

          <section class="tr-actions">
            <button :disabled="!status.supported || busy" @click="extractTexts">
              {{ extracting ? "扫描中…" : "① 扫描文本" }}
            </button>
            <button
              class="primary"
              :disabled="!status.supported || busy || status.pending === 0"
              @click="translateAll"
            >
              ② 翻译全部
            </button>
            <button :disabled="busy || status.translated === 0" @click="applyTranslation">
              {{ applying ? "应用中…" : "③ 应用到游戏" }}
            </button>
            <button :disabled="busy || !status.applied" @click="restoreOriginal">
              {{ restoring ? "还原中…" : "还原原文" }}
            </button>
            <button :disabled="busy || !status.supported" @click="importMtool">
              {{ importing ? "导入中…" : "导入 MTool 翻译" }}
            </button>
            <button :disabled="busy || status.translated === 0" @click="exportMtool">
              {{ exporting ? "导出中…" : "导出 MTool 翻译" }}
            </button>
            <label class="tr-check" title="勾选后用 MTool 译文覆盖已有译文；不勾选只补全空白译文">
              <input v-model="overwriteMtool" type="checkbox" :disabled="busy" />
              覆盖已有译文
            </label>
            <button v-if="translating" class="danger" @click="stopTranslation">
              停止
            </button>
          </section>
          <div v-if="progressText" class="tr-progress">{{ progressText }}</div>
          <p class="tr-hint">
            翻译结果先写入独立工程；只有点击“应用到游戏”才改写游戏数据，应用前会自动备份原文。
            应用或还原前请先关闭游戏。
            可导入 MTool 的 ManualTransFile.json / Tradata.json（{ 原文: 译文 } 扁平 JSON）；
            导入只改翻译工程，不会直接修改游戏文件。
          </p>
        </template>

        <section v-if="config" class="tr-config">
          <h4>翻译接口设置</h4>
          <div class="tr-row">
            <label>翻译渠道</label>
            <select v-model="config.provider">
              <option value="free">免费翻译（免 Key：谷歌 / 必应）</option>
              <option value="online">在线 API（OpenAI 兼容）</option>
              <option value="local">本地模型（Ollama 兼容）</option>
            </select>
          </div>
          <div v-if="config.provider === 'free'" class="tr-row">
            <label>免费通道</label>
            <select v-model="config.free_engine">
              <option value="auto">自动（国内必应直连优先，限流自动切谷歌 · 推荐）</option>
              <option value="bing">仅微软必应免费（国内直连）</option>
              <option value="google">仅谷歌免费翻译（需代理）</option>
            </select>
          </div>
          <div v-if="config.provider === 'free'" class="tr-row">
            <label>免费并发数</label>
            <input v-model.number="config.free_concurrency" type="number" min="1" max="12" />
          </div>
          <div class="tr-row">
            <label>目标语言</label>
            <select v-model="config.target_lang">
              <option value="zh-CN">简体中文</option>
              <option value="zh-TW">繁体中文</option>
              <option value="en">English</option>
              <option value="ja">日本語</option>
            </select>
          </div>
          <template v-if="config.provider === 'local'">
            <div class="tr-row">
              <label>接口地址</label>
              <input v-model="config.local_base_url" placeholder="http://127.0.0.1:11434/v1" />
            </div>
            <div class="tr-row">
              <label>模型</label>
              <div class="tr-inline">
                <input
                  v-model="config.local_model"
                  list="saku-local-models"
                  placeholder="sakura-7b / qwen2.5:7b"
                />
                <datalist id="saku-local-models">
                  <option v-for="m in localModels" :key="m" :value="m" />
                </datalist>
                <button type="button" class="sm" :disabled="loadingModels || busy" @click="refreshLocalModels">
                  {{ loadingModels ? "检测中…" : "检测模型" }}
                </button>
              </div>
            </div>
            <div v-if="isVisionLocalModel" class="tr-warn">
              检测到当前填写的是视觉多模态模型（VL），翻译纯文本速度较慢且易复读报错；建议改用纯文本或日语翻译微调模型（如 Sakura-7B / qwen2.5:7b），每批建议 10–15 条。
            </div>
            <div class="tr-row">
              <label>API Key</label>
              <input v-model="config.local_api_key" type="password" placeholder="本地可留空" />
            </div>
            <div class="tr-row">
              <label>术语/要求</label>
              <textarea
                v-model="config.custom_prompt"
                rows="2"
                placeholder="可选：如「アリス=爱丽丝；保持轻小说/RPG口语风格」"
              />
            </div>
            <p class="tr-hint">
              支持 Ollama / LM Studio / llama.cpp 等 OpenAI 兼容本地服务，内置字符限批（1200 字）、HTTP 500 自动拆批与漏译补译。
            </p>
          </template>
          <template v-else-if="config.provider === 'online'">
            <div class="tr-row">
              <label>快捷预设</label>
              <div class="tr-presets">
                <button
                  v-for="(preset, key) in ONLINE_PRESETS"
                  :key="key"
                  type="button"
                  class="sm"
                  :disabled="busy"
                  @click="applyOnlinePreset(String(key))"
                >
                  {{ preset.label }}
                </button>
              </div>
            </div>
            <div class="tr-row">
              <label>接口地址</label>
              <input v-model="config.online_base_url" placeholder="https://api.deepseek.com/v1" />
            </div>
            <div class="tr-row">
              <label>模型</label>
              <input v-model="config.online_model" placeholder="deepseek-chat" />
            </div>
            <div class="tr-row">
              <label>API Key</label>
              <input v-model="config.online_api_key" type="password" placeholder="在线接口需要填写" />
            </div>
            <div class="tr-row">
              <label>并发数</label>
              <input v-model.number="config.online_concurrency" type="number" min="1" max="10" />
            </div>
            <div class="tr-row">
              <label>术语/要求</label>
              <textarea
                v-model="config.custom_prompt"
                rows="2"
                placeholder="可选：如「アリス=爱丽丝；保持自然口语」"
              />
            </div>
            <p class="tr-hint">
              支持多批次并发（建议 3–6 并发）批量落盘，内置 429/5xx 退避重试、异常拆批与漏 key 补译。
            </p>
          </template>
          <p v-else class="tr-hint">
            免 API Key 高速免费翻译：默认走微软必应国内直连 6 路并发（无需翻墙），遇限流/异常自动熔断切换谷歌；
            内置 RPG Maker 控制符保护与后台内存流水线（每 10 秒自动存盘保护外接机械盘）。
          </p>
          <div class="tr-row">
            <label>翻译记忆库</label>
            <label class="tr-check" title="自动复用之前翻译过的通用词条与对话，多款 MV/MZ/VX Ace 游戏越翻越快">
              <input v-model="config.use_tm" type="checkbox" :disabled="busy" />
              启用跨游戏翻译记忆复用（当前已缓存 {{ status?.tm_total ?? 0 }} 条）
            </label>
          </div>
          <div class="tr-row">
            <label>每批条数</label>
            <input v-model.number="config.batch_size" type="number" min="1" max="100" />
          </div>
          <div class="tr-row">
            <label>源语言</label>
            <select v-model="config.source_lang" :disabled="busy">
              <option value="auto">自动检测（日/英/韩/俄）</option>
              <option value="ja">日语 (ja)</option>
              <option value="en">英语 (en)</option>
              <option value="ko">韩语 (ko)</option>
              <option value="ru">俄语 (ru)</option>
            </select>
          </div>
          <div class="tr-config-buttons">
            <button :disabled="busy" @click="saveConfig()">保存设置</button>
            <button :disabled="testing || busy" @click="testConnection">
              {{ testing ? "测试中…" : "测试接口" }}
            </button>
            <span v-if="testMsg" class="tr-test" :class="{ error: testError }">{{ testMsg }}</span>
          </div>
        </section>
      </div>

      <div class="meta-dialog-foot">
        <span class="meta-foot-note">翻译工程保存在游戏目录的 .saku/translations 中，会随游戏一起移动。</span>
        <div class="meta-foot-btns">
          <button class="sm" :disabled="busy" @click="close">关闭</button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.tr-dialog {
  width: min(760px, 95vw);
}
.tr-pill {
  font-size: 11px;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgba(76, 175, 125, 0.15);
  color: var(--ok);
  border: 1px solid rgba(76, 175, 125, 0.32);
}
.tr-pill.off {
  background: rgba(230, 138, 0, 0.14);
  color: #e6a23c;
  border-color: rgba(230, 138, 0, 0.35);
}
.tr-muted {
  color: var(--text-faint);
  font-size: 13px;
}
.tr-error {
  margin-bottom: 12px;
  padding: 8px 10px;
  border: 1px solid rgba(220, 80, 80, 0.4);
  border-radius: 8px;
  color: #ff9a9a;
  background: rgba(220, 80, 80, 0.08);
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
}
.tr-warn {
  margin-bottom: 12px;
  padding: 10px 12px;
  border: 1px solid rgba(230, 162, 60, 0.35);
  border-radius: 8px;
  color: #e6a23c;
  background: rgba(230, 162, 60, 0.08);
  font-size: 13px;
}
.tr-vxace {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin-bottom: 12px;
  padding: 10px 12px;
  border: 1px solid rgba(76, 175, 125, 0.35);
  border-radius: 8px;
  color: var(--text-dim);
  background: rgba(76, 175, 125, 0.08);
  font-size: 12px;
  line-height: 1.6;
}
.tr-vxace-badge {
  flex: none;
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.04em;
  padding: 1px 8px;
  border-radius: 999px;
  background: rgba(76, 175, 125, 0.16);
  color: var(--ok);
  border: 1px solid rgba(76, 175, 125, 0.32);
}
.tr-vxace code {
  font-family: Consolas, "Courier New", monospace;
  font-size: 11px;
  padding: 0 4px;
  border-radius: 4px;
  background: var(--bg);
  border: 1px solid var(--border);
}
.tr-box {
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 12px;
  margin-bottom: 12px;
}
.tr-grid {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 10px;
  margin-bottom: 10px;
}
.tr-grid > div {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.tr-grid span {
  font-size: 11px;
  color: var(--text-faint);
}
.tr-grid b {
  font-size: 16px;
  color: var(--text);
}
.tr-path {
  font-size: 11px;
  color: var(--text-faint);
  word-break: break-all;
  line-height: 1.5;
}
.tr-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 8px;
}
.tr-check {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--text-faint);
  user-select: none;
}
.tr-check input {
  margin: 0;
}
.tr-progress {
  font-size: 12px;
  color: var(--accent);
  margin-bottom: 8px;
}
.tr-hint {
  margin: 6px 0 0;
  font-size: 12px;
  line-height: 1.55;
  color: var(--text-faint);
}
.tr-config {
  border-top: 1px solid var(--border);
  padding-top: 12px;
  margin-top: 14px;
}
.tr-config h4 {
  margin: 0 0 10px;
  font-size: 13px;
  color: var(--text);
}
.tr-row {
  display: grid;
  grid-template-columns: 96px 1fr;
  align-items: center;
  gap: 10px;
  margin-bottom: 8px;
}
.tr-row label {
  font-size: 12px;
  color: var(--text-faint);
}
.tr-row input,
.tr-row select,
.tr-row textarea {
  width: 100%;
  min-width: 0;
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 6px 8px;
  color: var(--text);
  font-size: 12px;
}

.tr-row textarea {
  resize: vertical;
  font-family: inherit;
}

.tr-inline,
.tr-presets {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  align-items: center;
  min-width: 0;
}

.tr-inline input {
  flex: 1;
  min-width: 140px;
}
.tr-config-buttons {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 10px;
}
.tr-test {
  font-size: 12px;
  color: var(--ok);
  white-space: pre-wrap;
  word-break: break-word;
}
.tr-test.error {
  color: #ff9a9a;
}
@media (max-width: 640px) {
  .tr-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
