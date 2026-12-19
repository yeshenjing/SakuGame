<script setup lang="ts">
import { computed, ref } from "vue";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, errorText } from "../api";
import { resolveRuntimePrompt, runtimePromptState } from "../runtimeGuard";

const emit = defineEmits<{
  toast: [text: string, error?: boolean];
}>();

const busy = ref<"bundle" | "register" | "pick" | null>(null);

const request = computed(() => runtimePromptState.value);
const preflight = computed(() => request.value?.preflight ?? null);
const missingName = computed(
  () => preflight.value?.missing_name || preflight.value?.missing_id || "运行库组件",
);
const missingId = computed(() => preflight.value?.missing_id ?? "");

function onCancel() {
  if (busy.value) return;
  resolveRuntimePrompt("cancel");
}

function onLaunchAnyway() {
  if (busy.value) return;
  resolveRuntimePrompt("launch_anyway");
}

/** 便携模式：把外接盘内置运行库登记到当前电脑后直接启动 */
async function onBundleAndLaunch() {
  const pf = preflight.value;
  if (!pf || !missingId.value || busy.value) return;
  busy.value = "bundle";
  try {
    await api.runtimeRegisterRtp(missingId.value, null);
    emit("toast", `已登记「${missingName.value}」，正在启动游戏`);
    busy.value = null;
    resolveRuntimePrompt("registered");
  } catch (e) {
    emit("toast", `部署失败：${errorText(e)}`, true);
  } finally {
    busy.value = null;
  }
}

/** 非便携模式：打开官方下载页，不做阻断 */
async function onOpenDownload() {
  const pf = preflight.value;
  if (!pf || !pf.download_url) return;
  try {
    await openUrl(pf.download_url);
  } catch (e) {
    emit("toast", `打开下载页失败：${errorText(e)}`, true);
  }
}

/** 非便携模式：选择已有 RTP 目录登记后直接启动 */
async function onPickDirectoryAndLaunch() {
  const pf = preflight.value;
  if (!pf || !missingId.value || busy.value) return;
  busy.value = "pick";
  let selected: string | string[] | null;
  try {
    selected = await openDialog({
      directory: true,
      multiple: false,
      title: `选择 ${missingName.value} 所在目录`,
    });
  } catch (e) {
    emit("toast", `选择目录失败：${errorText(e)}`, true);
    busy.value = null;
    return;
  }
  if (typeof selected !== "string" || !selected) {
    busy.value = null;
    return;
  }
  busy.value = "register";
  try {
    await api.runtimeRegisterRtp(missingId.value, selected);
    emit("toast", `已登记「${missingName.value}」，正在启动游戏`);
    busy.value = null;
    resolveRuntimePrompt("registered");
  } catch (e) {
    emit("toast", `登记失败：${errorText(e)}`, true);
  } finally {
    busy.value = null;
  }
}

async function onCopyPortablePath() {
  const path = preflight.value?.portable_path;
  if (!path) return;
  try {
    await navigator.clipboard.writeText(path);
    emit("toast", "已复制外接盘运行库路径");
  } catch (e) {
    emit("toast", `复制失败：${errorText(e)}`, true);
  }
}
</script>

<template>
  <div v-if="request && preflight" class="meta-mask" @click.self="onCancel">
    <div class="meta-dialog rtp-dialog">
      <div class="meta-dialog-head">
        <div class="meta-dialog-title">
          <span>缺少运行库组件</span>
          <span class="rtp-pill">运行环境体检</span>
        </div>
        <button type="button" class="sm" :disabled="busy !== null" @click="onCancel">
          取消
        </button>
      </div>

      <div class="meta-dialog-body">
        <div class="rtp-hero">
          <div class="rtp-hero-icon">🧩</div>
          <div class="rtp-hero-text">
            <div class="rtp-hero-name">缺少 {{ missingName }}</div>
            <div class="rtp-hero-reason">
              {{ preflight.reason || "当前电脑尚未安装该游戏运行所需的运行库组件，可能无法正常启动游戏。" }}
            </div>
          </div>
        </div>

        <section v-if="preflight.portable_bundled" class="rtp-box rtp-box-portable">
          <div class="rtp-box-title">外接盘已内置该运行库，可一键免安装部署</div>
          <div class="rtp-box-desc">
            SakuGame 会把外接盘中的运行库登记到当前电脑（仅写入当前用户注册表，不改动系统全局环境），随后立刻启动游戏。
          </div>
          <div v-if="preflight.portable_path" class="rtp-path-row">
            <span class="rtp-path-label">外接盘路径</span>
            <code class="rtp-path" :title="preflight.portable_path">{{ preflight.portable_path }}</code>
            <button type="button" class="sm" @click="onCopyPortablePath">复制路径</button>
          </div>
        </section>

        <section v-else class="rtp-box">
          <div class="rtp-box-title">当前未检测到该运行库</div>
          <div class="rtp-box-desc">
            可以从官方页面下载安装，或选择电脑上已有的 RTP 目录让 SakuGame 登记后启动。
          </div>
          <div class="rtp-alt-actions">
            <button type="button" class="sm" :disabled="!preflight.download_url" @click="onOpenDownload">
              🌐 打开官方下载页
            </button>
            <button
              type="button"
              class="sm primary"
              :disabled="busy !== null || !missingId"
              @click="onPickDirectoryAndLaunch"
            >
              {{ busy === "pick" ? "等待选择…" : busy === "register" ? "登记中…" : "📂 选择已有 RTP 目录登记" }}
            </button>
          </div>
        </section>

        <p class="rtp-hint">
          登记仅在当前电脑生效，不会修改游戏文件；可在「设置 → 运行环境」中随时清除临时登记。
        </p>
      </div>

      <div class="meta-dialog-foot">
        <span class="rtp-foot-note">
          也可以暂不处理，直接尝试启动（游戏可能因缺少运行库而报错）。
        </span>
        <div class="rtp-foot-btns">
          <button type="button" class="sm" :disabled="busy !== null" @click="onLaunchAnyway">
            忽略并仍尝试启动
          </button>
          <button type="button" class="sm" :disabled="busy !== null" @click="onCancel">
            取消
          </button>
          <button
            v-if="preflight.portable_bundled"
            type="button"
            class="sm primary rtp-primary"
            :disabled="busy !== null || !missingId"
            @click="onBundleAndLaunch"
          >
            {{ busy === "bundle" ? "部署中…" : "⚡ 一键免安装部署并启动" }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.rtp-dialog {
  width: min(620px, 95vw);
}
.rtp-pill {
  font-size: 11px;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgba(230, 162, 60, 0.14);
  color: #e6a23c;
  border: 1px solid rgba(230, 162, 60, 0.35);
}
.rtp-hero {
  display: flex;
  gap: 14px;
  align-items: flex-start;
  padding: 12px;
  border-radius: 10px;
  background: var(--bg);
  border: 1px solid var(--border);
  margin-bottom: 12px;
}
.rtp-hero-icon {
  font-size: 30px;
  line-height: 1;
  flex: none;
}
.rtp-hero-name {
  font-size: 15px;
  font-weight: 600;
  color: var(--text);
  margin-bottom: 4px;
}
.rtp-hero-reason {
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-dim);
  white-space: pre-wrap;
  word-break: break-word;
}
.rtp-box {
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 12px;
  margin-bottom: 12px;
  background: var(--bg);
}
.rtp-box-portable {
  border-color: rgba(76, 175, 125, 0.35);
  background: rgba(76, 175, 125, 0.07);
}
.rtp-box-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text);
  margin-bottom: 6px;
}
.rtp-box-desc {
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-dim);
}
.rtp-path-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 10px;
  min-width: 0;
}
.rtp-path-label {
  flex: none;
  font-size: 11px;
  color: var(--text-faint);
}
.rtp-path {
  flex: 1;
  min-width: 0;
  font-size: 11px;
  color: var(--text-dim);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  background: var(--bg-elev);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 4px 6px;
}
.rtp-alt-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 10px;
}
.rtp-hint {
  margin: 0;
  font-size: 12px;
  line-height: 1.55;
  color: var(--text-faint);
}
.rtp-foot-note {
  font-size: 12px;
  color: var(--text-faint);
  flex: 1;
  min-width: 0;
}
.rtp-foot-btns {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  justify-content: flex-end;
}
.rtp-primary {
  box-shadow: 0 0 0 1px rgba(76, 175, 125, 0.35);
}
</style>
