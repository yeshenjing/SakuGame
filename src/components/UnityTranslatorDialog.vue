<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText } from "../api";
import type { UnityGameProfile, UnityPluginsStatus } from "../types";

const props = defineProps<{
  open: boolean;
  gameId: number;
  gameTitle: string;
}>();

const emit = defineEmits<{
  close: [];
  toast: [msg: string, isError?: boolean];
  updated: [];
}>();

const SOURCE_LANG_OPTIONS = [
  { value: "ja", label: "日语 (ja · 日文游戏推荐)" },
  { value: "en", label: "英语 (en · 英文游戏推荐)" },
  { value: "ko", label: "韩语 (ko)" },
  { value: "ru", label: "俄语 (ru)" },
  { value: "auto", label: "自动检测 (auto)" },
];

function guessDefaultSourceLang(title: string, root: string): string {
  const sample = `${title} ${root}`;
  if (/[\u3040-\u30ff]|\b(RJ|VJ|BJ)\d{5,}/i.test(sample)) return "ja";
  if (/[\uac00-\ud7af]/.test(sample)) return "ko";
  if (/[\u0400-\u04ff]/.test(sample)) return "ru";
  if (/^[ -~]+$/.test(title.trim()) && /[a-zA-Z]{3,}/.test(title)) return "en";
  return "ja";
}

const profile = ref<UnityGameProfile | null>(null);
const status = ref<UnityPluginsStatus | null>(null);
const loading = ref(false);
const errorMsg = ref("");
const sourceLang = ref("ja");
const overrideFontZh = ref(false);
const keepTranslations = ref(true);
const configTouched = ref(false);
const action = ref<"" | "install" | "update" | "uninstall">("");
const packBusy = ref("");

let loadSeq = 0;

const isBusy = computed(() => action.value !== "" || packBusy.value !== "");
const runtimeLabel = computed(() => {
  const raw = (profile.value?.runtime ?? "").trim();
  const low = raw.toLowerCase();
  if (low === "il2cpp") return "IL2CPP";
  if (low === "mono") return "Mono";
  return raw || "未知";
});
const archLabel = computed(() => {
  const raw = (profile.value?.arch ?? "").trim();
  const low = raw.toLowerCase();
  if (low === "x64" || low === "x86") return low;
  return raw || "未知";
});

const installState = computed<{ label: string; tone: "ok" | "warn" | "off" }>(() => {
  const p = profile.value;
  if (!p) return { label: "读取中…", tone: "off" };
  if (!p.installed) return { label: "未安装", tone: "off" };
  if (p.managed_by_saku) return { label: "SakuGame 已托管", tone: "ok" };
  if (p.has_bepinex) return { label: "检测到外部 BepInEx 将采用增量模式", tone: "warn" };
  return { label: "已安装", tone: "ok" };
});

const gatewayRunning = computed(() => status.value?.gateway_running ?? false);
const gatewayUrl = computed(
  () => status.value?.gateway_url || profile.value?.gateway_url || "",
);
const gatewayHost = computed(
  () =>
    gatewayUrl.value
      .replace(/^https?:\/\//i, "")
      .replace(/\/+$/, "") || "—",
);
const gatewayHits = computed(() => status.value?.gateway_cache_hits ?? 0);
const gatewayRequests = computed(() => status.value?.gateway_requests ?? 0);

interface MissingPackRow {
  id: string;
  label: string;
  detail: string;
}

function formatSize(bytes: number): string {
  if (!bytes || bytes <= 0) return "";
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

const missingPackList = computed<MissingPackRow[]>(() => {
  const p = profile.value;
  if (!p) return [];
  const packs = status.value?.packs ?? [];
  return p.missing_pack_ids.map((id) => {
    const info = packs.find((x) => x.id === id);
    if (!info) {
      return { id, label: id, detail: "" };
    }
    const detail = [
      info.runtime,
      info.arch,
      info.kind,
      info.filename,
      formatSize(info.file_size),
    ]
      .filter(Boolean)
      .join(" · ");
    return { id, label: info.label || id, detail };
  });
});

async function load() {
  const seq = ++loadSeq;
  loading.value = true;
  errorMsg.value = "";
  try {
    const [p, s] = await Promise.all([
      api.unityInspectGame(props.gameId),
      api.unityPluginsStatus(),
    ]);
    if (seq !== loadSeq) return;
    profile.value = p;
    status.value = s;
    if (!configTouched.value) {
      sourceLang.value = p.installed
        ? p.source_lang || "ja"
        : guessDefaultSourceLang(props.gameTitle, p.game_root);
      overrideFontZh.value = p.installed ? Boolean(p.override_font_zh) : false;
    }
  } catch (e) {
    if (seq !== loadSeq) return;
    errorMsg.value = errorText(e);
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

watch(
  () => props.open,
  (open) => {
    if (open) {
      profile.value = null;
      status.value = null;
      configTouched.value = false;
      keepTranslations.value = true;
      void load();
    } else {
      loadSeq++;
    }
  },
  { immediate: true },
);

watch(
  () => props.gameId,
  () => {
    if (props.open) {
      profile.value = null;
      status.value = null;
      configTouched.value = false;
      keepTranslations.value = true;
      void load();
    }
  },
);

function close() {
  if (isBusy.value) return;
  emit("close");
}

function installOptions() {
  return {
    source_lang: sourceLang.value,
    override_font_zh: overrideFontZh.value,
  };
}

async function installTranslator() {
  const p = profile.value;
  if (!p || isBusy.value) return;
  if (p.missing_pack_ids.length > 0) {
    emit("toast", "请先下载或导入缺失的 Unity 运行插件包", true);
    return;
  }
  action.value = "install";
  try {
    profile.value = await api.unityInstallTranslator(props.gameId, installOptions());
    emit("toast", "Unity 自动汉化已安装");
    emit("updated");
    await load();
  } catch (e) {
    emit("toast", `安装失败：${errorText(e)}`, true);
  } finally {
    action.value = "";
  }
}

async function updateConfig() {
  if (!profile.value || isBusy.value) return;
  action.value = "update";
  try {
    profile.value = await api.unityUpdateConfig(props.gameId, installOptions());
    emit("toast", "Unity 汉化配置已更新");
    emit("updated");
    await load();
  } catch (e) {
    emit("toast", `更新配置失败：${errorText(e)}`, true);
  } finally {
    action.value = "";
  }
}

async function uninstallTranslator() {
  if (!profile.value || isBusy.value) return;
  action.value = "uninstall";
  try {
    profile.value = await api.unityUninstallTranslator(
      props.gameId,
      keepTranslations.value,
    );
    emit(
      "toast",
      keepTranslations.value ? "已卸载汉化，译文缓存已保留" : "已卸载汉化",
    );
    emit("updated");
    await load();
  } catch (e) {
    emit("toast", `卸载失败：${errorText(e)}`, true);
  } finally {
    action.value = "";
  }
}

async function openTranslationDir() {
  const dir = profile.value?.translation_dir ?? "";
  if (!dir) {
    emit("toast", "译文目录尚未生成", true);
    return;
  }
  try {
    await api.openInExplorer(dir, false);
  } catch (e) {
    emit("toast", `打开译文目录失败：${errorText(e)}`, true);
  }
}

function packLabel(packId: string): string {
  return (
    status.value?.packs.find((x) => x.id === packId)?.label || packId
  );
}

async function downloadPack(packId: string) {
  if (isBusy.value) return;
  packBusy.value = `download:${packId}`;
  try {
    const info = await api.unityDownloadPluginPack(packId);
    emit("toast", `已下载插件包：${info.label || packLabel(packId)}`);
    emit("updated");
    await load();
  } catch (e) {
    emit("toast", `下载失败：${errorText(e)}`, true);
  } finally {
    packBusy.value = "";
  }
}

async function importPackZip(packId: string) {
  if (isBusy.value) return;
  packBusy.value = `import:${packId}`;
  try {
    const selected = await openDialog({
      multiple: false,
      title: `导入 ${packLabel(packId)} 本地 zip`,
      filters: [{ name: "ZIP", extensions: ["zip"] }],
    });
    if (typeof selected !== "string" || !selected) {
      packBusy.value = "";
      return;
    }
    const info = await api.unityImportPluginZip(packId, selected);
    emit("toast", `已导入插件包：${info.label || packLabel(packId)}`);
    emit("updated");
    await load();
  } catch (e) {
    emit("toast", `导入失败：${errorText(e)}`, true);
  } finally {
    packBusy.value = "";
  }
}
</script>

<template>
  <div v-if="open" class="meta-mask" @click.self="close">
    <div class="meta-dialog ut-dialog">
      <div class="meta-dialog-head">
        <div class="meta-dialog-title">
          <span>Unity 自动汉化</span>
          <span v-if="profile" class="ut-pill">{{ runtimeLabel }} · {{ archLabel }}</span>
        </div>
        <button type="button" class="sm" :disabled="isBusy" @click="close">关闭</button>
      </div>

      <div class="meta-dialog-body">
        <div v-if="loading && !profile" class="ut-muted">
          正在读取 Unity 游戏画像与插件状态…
        </div>
        <div v-if="errorMsg" class="ut-error">{{ errorMsg }}</div>

        <template v-if="profile">
          <div v-if="!profile.is_unity" class="ut-warn">
            当前目录未识别为 Unity 游戏，下方信息与安装操作可能不可用。
          </div>

          <section class="ut-box">
            <div class="ut-game-title">{{ gameTitle || "未命名游戏" }}</div>
            <div class="ut-grid">
              <div>
                <span>运行时</span>
                <b>{{ runtimeLabel }}</b>
              </div>
              <div>
                <span>架构</span>
                <b>{{ archLabel }}</b>
              </div>
              <div>
                <span>安装状态</span>
                <b>{{ installState.label }}</b>
              </div>
              <div>
                <span>已缓存译文</span>
                <b>{{ profile.cached_translation_count }} 条</b>
              </div>
            </div>
            <div class="ut-gateway">
              <span class="ut-gateway-dot" :class="{ on: gatewayRunning }"></span>
              <span>
                本地翻译网关：{{ gatewayRunning ? "运行中" : "未运行" }} ·
                {{ gatewayHost }} · 已处理 {{ gatewayRequests }} 次 · 命中
                {{ gatewayHits }} 次
              </span>
            </div>
            <div v-if="profile.translation_dir" class="ut-path">
              译文目录：{{ profile.translation_dir }}
            </div>
          </section>

          <section v-if="missingPackList.length" class="ut-box ut-box-warn">
            <div class="ut-box-title">
              运行插件包缺失（{{ missingPackList.length }}）
            </div>
            <div class="ut-box-desc">
              自动汉化依赖以下 Unity 运行插件包，请先一键下载或导入本地 zip，
              补齐后再安装。
            </div>
            <div class="ut-pack-list">
              <div v-for="pack in missingPackList" :key="pack.id" class="ut-pack-row">
                <div class="ut-pack-info">
                  <div class="ut-pack-name">{{ pack.label }}</div>
                  <div v-if="pack.detail" class="ut-pack-meta">{{ pack.detail }}</div>
                  <div class="ut-pack-id">{{ pack.id }}</div>
                </div>
                <div class="ut-pack-actions">
                  <button
                    type="button"
                    class="sm primary"
                    :disabled="isBusy"
                    @click="downloadPack(pack.id)"
                  >
                    {{
                      packBusy === `download:${pack.id}` ? "下载中…" : "⬇ 一键下载"
                    }}
                  </button>
                  <button
                    type="button"
                    class="sm"
                    :disabled="isBusy"
                    @click="importPackZip(pack.id)"
                  >
                    {{
                      packBusy === `import:${pack.id}` ? "导入中…" : "📁 导入本地 zip"
                    }}
                  </button>
                </div>
              </div>
            </div>
          </section>

          <section class="ut-box">
            <div class="ut-box-title">汉化配置</div>
            <div class="ut-row">
              <label>源语言</label>
              <select
                v-model="sourceLang"
                :disabled="isBusy"
                @change="configTouched = true"
              >
                <option
                  v-for="opt in SOURCE_LANG_OPTIONS"
                  :key="opt.value"
                  :value="opt.value"
                >
                  {{ opt.label }}
                </option>
              </select>
            </div>
            <div class="ut-row">
              <label>字体兜底</label>
              <label class="ut-check">
                <input
                  v-model="overrideFontZh"
                  type="checkbox"
                  :disabled="isBusy"
                  @change="configTouched = true"
                />
                启用中文字体兜底（Microsoft YaHei，防日文游戏汉字变方块）
              </label>
            </div>
          </section>

          <section class="ut-actions">
            <template v-if="!profile.installed">
              <button
                type="button"
                class="primary"
                :disabled="isBusy || missingPackList.length > 0"
                @click="installTranslator"
              >
                {{
                  action === "install"
                    ? "安装中…"
                    : "🚀 一键安装 Unity 自动汉化"
                }}
              </button>
              <span v-if="missingPackList.length" class="ut-hint-warn">
                请先下载或导入缺失的运行插件包
              </span>
            </template>
            <template v-else>
              <button
                type="button"
                class="primary"
                :disabled="isBusy"
                @click="updateConfig"
              >
                {{ action === "update" ? "更新中…" : "💾 更新配置" }}
              </button>
              <button
                type="button"
                :disabled="isBusy || !profile.translation_dir"
                @click="openTranslationDir"
              >
                📂 打开译文目录
              </button>
              <template v-if="profile.managed_by_saku">
                <button
                  type="button"
                  class="danger"
                  :disabled="isBusy"
                  @click="uninstallTranslator"
                >
                  {{ action === "uninstall" ? "卸载中…" : "↩ 卸载汉化" }}
                </button>
                <label class="ut-check">
                  <input
                    v-model="keepTranslations"
                    type="checkbox"
                    :disabled="isBusy"
                  />
                  保留已生成的译文缓存
                </label>
              </template>
            </template>
          </section>
        </template>
      </div>

      <div class="meta-dialog-foot">
        <span class="ut-foot-note">
          安装会部署/增量接入 BepInEx 与 Unity 自动翻译插件；更新配置即时生效，卸载时可按需保留译文缓存。
        </span>
        <div class="ut-foot-btns">
          <button type="button" class="sm" :disabled="isBusy" @click="close">
            关闭
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.ut-dialog {
  width: min(720px, 95vw);
}
.ut-pill {
  font-size: 11px;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgba(91, 140, 255, 0.14);
  color: var(--accent);
  border: 1px solid rgba(91, 140, 255, 0.32);
}
.ut-muted {
  color: var(--text-faint);
  font-size: 13px;
}
.ut-error {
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
.ut-warn {
  margin-bottom: 12px;
  padding: 10px 12px;
  border: 1px solid rgba(230, 162, 60, 0.35);
  border-radius: 8px;
  color: #e6a23c;
  background: rgba(230, 162, 60, 0.08);
  font-size: 13px;
  line-height: 1.6;
}
.ut-box {
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 12px;
  margin-bottom: 12px;
}
.ut-box-warn {
  border-color: rgba(230, 162, 60, 0.35);
  background: rgba(230, 162, 60, 0.06);
}
.ut-box-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text);
  margin-bottom: 6px;
}
.ut-box-desc {
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-dim);
}
.ut-game-title {
  font-size: 14px;
  font-weight: 600;
  color: var(--text);
  margin-bottom: 10px;
  word-break: break-word;
}
.ut-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 10px;
  margin-bottom: 10px;
}
.ut-grid > div {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.ut-grid span {
  font-size: 11px;
  color: var(--text-faint);
}
.ut-grid b {
  font-size: 13px;
  line-height: 1.4;
  color: var(--text);
  word-break: break-word;
}
.ut-gateway {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-dim);
  word-break: break-all;
}
.ut-gateway-dot {
  flex: none;
  width: 8px;
  height: 8px;
  border-radius: 999px;
  background: var(--text-faint);
}
.ut-gateway-dot.on {
  background: var(--ok);
  box-shadow: 0 0 0 2px rgba(76, 175, 125, 0.18);
}
.ut-path {
  margin-top: 6px;
  font-size: 11px;
  line-height: 1.5;
  color: var(--text-faint);
  word-break: break-all;
}
.ut-pack-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 10px;
}
.ut-pack-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 10px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-elev);
}
.ut-pack-info {
  min-width: 0;
  flex: 1;
  line-height: 1.5;
}
.ut-pack-name {
  font-size: 13px;
  font-weight: 600;
  color: var(--text);
  word-break: break-word;
}
.ut-pack-meta {
  font-size: 11px;
  color: var(--text-faint);
  word-break: break-all;
}
.ut-pack-id {
  font-family: Consolas, "Courier New", monospace;
  font-size: 11px;
  color: var(--text-dim);
  word-break: break-all;
}
.ut-pack-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  justify-content: flex-end;
  flex: none;
}
.ut-row {
  display: grid;
  grid-template-columns: 96px 1fr;
  align-items: center;
  gap: 10px;
  margin-bottom: 8px;
}
.ut-row:last-child {
  margin-bottom: 0;
}
.ut-row > label:first-child {
  font-size: 12px;
  color: var(--text-faint);
}
.ut-row select {
  width: 100%;
  min-width: 0;
  background: var(--bg-elev);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 6px 8px;
  color: var(--text);
  font-size: 12px;
}
.ut-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-dim);
  user-select: none;
}
.ut-check input {
  margin: 0;
  flex: none;
}
.ut-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 12px;
}
.ut-hint-warn {
  font-size: 12px;
  color: #e6a23c;
}
.ut-foot-note {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  color: var(--text-faint);
}
.ut-foot-btns {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  justify-content: flex-end;
}
@media (max-width: 640px) {
  .ut-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .ut-row {
    grid-template-columns: 1fr;
    align-items: start;
  }
  .ut-pack-row {
    flex-direction: column;
    align-items: stretch;
  }
  .ut-pack-actions {
    justify-content: flex-start;
  }
}
</style>
