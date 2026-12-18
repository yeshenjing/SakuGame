<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText } from "../api";
import { askConfirm } from "../confirm";
import type { TranslationConfig, TranslationStatus } from "../types";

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
const cancelRequested = ref(false);
const errorMsg = ref("");
const progressText = ref("");
const testMsg = ref("");
const testError = ref(false);
let loadSeq = 0;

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
    if (config.value.free_engine === "bing") return "免费翻译（必应）";
    return "免费翻译（谷歌/必应自动切换）";
  }
  if (config.value?.provider === "online") return "在线 API";
  return "本地模型";
});

async function load() {
  const seq = ++loadSeq;
  loading.value = true;
  errorMsg.value = "";
  testMsg.value = "";
  try {
    const [cfg, st] = await Promise.all([
      api.translationGetConfig(),
      api.translationStatus(props.gameId),
    ]);
    if (seq !== loadSeq) return;
    config.value = cfg;
    status.value = st;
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
  config.value.batch_size = Number.isFinite(batch) ? Math.max(1, Math.min(100, Math.round(batch))) : 20;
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
    `将按“${providerLabel.value}”逐批翻译，每批 ${config.value.batch_size} 条文本，\n目标语言：${config.value.target_lang}。翻译过程不会修改游戏文件，完成后需要手动点“应用到游戏”。`,
    { confirmText: "开始翻译" },
  );
  if (!ok) return;
  if (!(await saveConfig(false))) return;
  translating.value = true;
  cancelRequested.value = false;
  errorMsg.value = "";
  progressText.value = "准备翻译…";
  try {
    while (!cancelRequested.value) {
      const res = await api.translationTranslateBatch(props.gameId);
      status.value = res.status;
      progressText.value = `已翻译 ${res.status.translated} / ${res.status.total}`;
      emit("changed");
      if (res.remaining <= 0 || res.batch <= 0 || res.translated <= 0) break;
    }
    if (cancelRequested.value) {
      emit("toast", "已停止翻译（当前批次已完成）");
    } else {
      emit("toast", `翻译完成：${status.value?.translated ?? 0} / ${status.value?.total ?? 0}`);
    }
  } catch (e) {
    errorMsg.value = errorText(e);
    emit("toast", errorMsg.value, true);
  } finally {
    translating.value = false;
    progressText.value = "";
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
  cancelRequested.value = true;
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
            {{ status.supported ? status.engine.toUpperCase() : "不支持" }}
          </span>
        </div>
        <button class="sm" :disabled="busy" @click="close">关闭</button>
      </div>

      <div class="meta-dialog-body">
        <div v-if="loading" class="tr-muted">正在读取翻译设置…</div>
        <div v-else-if="errorMsg" class="tr-error">{{ errorMsg }}</div>

        <template v-if="status">
          <div v-if="!status.supported" class="tr-warn">
            当前游戏引擎暂不支持翻译。第一版仅支持 RPG Maker MV / MZ。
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
            <button v-if="translating" class="danger" @click="cancelRequested = true">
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
              <option value="auto">自动切换（谷歌优先，限流自动切必应 · 推荐）</option>
              <option value="google">仅谷歌免费翻译</option>
              <option value="bing">仅微软必应免费翻译</option>
            </select>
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
              <input v-model="config.local_model" placeholder="qwen2.5vl:7b" />
            </div>
            <div class="tr-row">
              <label>API Key</label>
              <input v-model="config.local_api_key" type="password" placeholder="本地可留空" />
            </div>
            <p class="tr-hint">本地默认校验 Ollama 的 /chat/completions 接口，先启动 Ollama 并准备文本模型。</p>
          </template>
          <template v-else-if="config.provider === 'online'">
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
          </template>
          <p v-else class="tr-hint">
            免 API Key 免费翻译，内置 RPG Maker 控制符（\N[1]、\C[2]、%1 等）自动保护与多轮批量落盘。
            推荐“自动切换”：默认走谷歌免费接口，遇限流或网络异常自动无缝切到微软必应通道；请在 SakuGame 设置里按需配置代理。
          </p>
          <div class="tr-row">
            <label>每批条数</label>
            <input v-model.number="config.batch_size" type="number" min="1" max="100" />
          </div>
          <div class="tr-row">
            <label>源语言</label>
            <input v-model="config.source_lang" placeholder="auto" />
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
.tr-row select {
  width: 100%;
  min-width: 0;
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 6px 8px;
  color: var(--text);
  font-size: 12px;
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
