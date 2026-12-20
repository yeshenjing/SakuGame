<script setup lang="ts">
import { ref, reactive, computed, onMounted, onUnmounted } from "vue";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, errorText, formatBytes, onScanFailed, onScanFinished, onScanProgress } from "../api";
import MarkdownSubsetCard from "../components/MarkdownSubsetCard.vue";
import MissingGamesDialog from "../components/MissingGamesDialog.vue";
import { askConfirm } from "../confirm";
import type {
  AppPathsInfo,
  AppUpdateInfo,
  BlocklistRow,
  CacheUsage,
  NewRepository,
  OcrEngineStatus,
  PluginInfo,
  PluginPythonStatus,
  PluginSettingDef,
  QuickScanSummary,
  RepositoryRow,
  RtpItemStatus,
  RuntimeEnvStatus,
  ScanProgress,
  StorageType,
  UnityPluginPackInfo,
  UnityPluginsStatus,
} from "../types";

const emit = defineEmits<{ toast: [text: string, error?: boolean]; changed: [] }>();

const tab = ref<
  "repos" | "general" | "network" | "runtime" | "blocklist" | "plugins" | "about"
>("repos");

// ---- v0.6.0 v3：常规（界面偏好） ----
/** 「Markdown 渲染默认开关」：仅作用于新建的随笔段落 */
const markdownDefaultEnabled = ref(false);
const generalSaving = ref(false);

async function loadGeneral() {
  try {
    markdownDefaultEnabled.value = await api.getMarkdownDefaultEnabled();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function onMarkdownDefaultChange(e: Event) {
  if (generalSaving.value) return;
  const next = (e.target as HTMLInputElement).checked;
  generalSaving.value = true;
  try {
    markdownDefaultEnabled.value = await api.setMarkdownDefaultEnabled(next);
    emit("toast", next ? "已开启 Markdown 渲染默认开关" : "已关闭 Markdown 渲染默认开关");
  } catch (err) {
    // 写入失败时回滚复选框显示，避免与后端状态不一致
    markdownDefaultEnabled.value = !next;
    emit("toast", errorText(err), true);
  } finally {
    generalSaving.value = false;
  }
}

// ---- v0.8.0：运行环境（WebView2 / RTP 便携运行库） ----
const runtimeEnv = ref<RuntimeEnvStatus | null>(null);
const runtimeLoading = ref(false);
const rtpRegBusyId = ref<string | null>(null);
const rtpBundleBusyId = ref<string | null>(null);

async function loadRuntimeEnv(notifyError = true) {
  if (runtimeLoading.value) return;
  runtimeLoading.value = true;
  try {
    runtimeEnv.value = await api.runtimeEnvStatus();
  } catch (e) {
    if (notifyError) emit("toast", `运行环境体检失败：${errorText(e)}`, true);
  } finally {
    runtimeLoading.value = false;
  }
}

// ---- 便携离线 OCR 悬浮翻译引擎（RapidOCR-json） ----
const ocrEngine = ref<OcrEngineStatus | null>(null);
const ocrLoading = ref(false);

async function loadOcrEngine(notifyError = true) {
  if (ocrLoading.value) return;
  ocrLoading.value = true;
  try {
    ocrEngine.value = await api.ocrEngineStatus();
  } catch (e) {
    if (notifyError) emit("toast", `OCR 引擎状态读取失败：${errorText(e)}`, true);
  } finally {
    ocrLoading.value = false;
  }
}

async function openOcrOverlay() {
  try {
    await api.ocrOpenOverlay();
  } catch (e) {
    emit("toast", `打开屏幕翻译失败：${errorText(e)}`, true);
  }
}

async function openOcrDir() {
  const dir = ocrEngine.value?.ocr_dir;
  if (!dir) return;
  try {
    await api.openInExplorer(dir, false);
  } catch (e) {
    emit("toast", `打开 OCR 目录失败：${errorText(e)}`, true);
  }
}

async function openOcrDownload() {
  const url = ocrEngine.value?.download_url;
  if (!url) return;
  try {
    await openUrl(url);
  } catch (e) {
    emit("toast", `打开下载页失败：${errorText(e)}`, true);
  }
}

async function enterRuntimeTab() {
  tab.value = "runtime";
  await Promise.all([loadRuntimeEnv(), loadUnityPlugins(), loadOcrEngine()]);
}

async function refreshRuntimeEnv() {
  await Promise.all([loadRuntimeEnv(), loadUnityPlugins(), loadOcrEngine()]);
  if (runtimeEnv.value) emit("toast", "运行环境体检已刷新");
}

// ---- Unity 自动汉化插件包 & 本地翻译网关 ----
const unityPlugins = ref<UnityPluginsStatus | null>(null);
const unityLoading = ref(false);
const unityBusy = ref("");

async function loadUnityPlugins(notifyError = true) {
  if (unityLoading.value) return;
  unityLoading.value = true;
  try {
    unityPlugins.value = await api.unityPluginsStatus();
  } catch (e) {
    if (notifyError) {
      emit("toast", `Unity 插件状态读取失败：${errorText(e)}`, true);
    }
  } finally {
    unityLoading.value = false;
  }
}

function unityRuntimeLabel(value: string): string {
  const low = value.toLowerCase();
  if (low === "il2cpp") return "IL2CPP";
  if (low === "mono") return "Mono";
  return value;
}

function unityArchLabel(value: string): string {
  const low = value.toLowerCase();
  if (low === "x64" || low === "x86") return low;
  return value;
}

async function openUnityPluginsDir() {
  const dir = unityPlugins.value?.plugins_dir;
  if (!dir) return;
  try {
    await api.openInExplorer(dir, false);
  } catch (e) {
    emit("toast", `打开插件包目录失败：${errorText(e)}`, true);
  }
}

async function downloadUnityPack(pack: UnityPluginPackInfo) {
  if (unityBusy.value) return;
  unityBusy.value = `download:${pack.id}`;
  try {
    const info = await api.unityDownloadPluginPack(pack.id);
    emit("toast", `已下载插件包：${info.label || pack.label || pack.id}`);
    await loadUnityPlugins(false);
  } catch (e) {
    emit("toast", `下载失败：${errorText(e)}`, true);
  } finally {
    unityBusy.value = "";
  }
}

async function importUnityPackZip(pack: UnityPluginPackInfo) {
  if (unityBusy.value) return;
  let selected: string | string[] | null;
  try {
    selected = await openDialog({
      multiple: false,
      title: `导入 ${pack.label || pack.id} 本地 zip`,
      filters: [{ name: "ZIP", extensions: ["zip"] }],
    });
  } catch (e) {
    emit("toast", `选择 zip 文件失败：${errorText(e)}`, true);
    return;
  }
  if (typeof selected !== "string" || !selected) return;
  unityBusy.value = `import:${pack.id}`;
  try {
    const info = await api.unityImportPluginZip(pack.id, selected);
    emit("toast", `已导入插件包：${info.label || pack.label || pack.id}`);
    await loadUnityPlugins(false);
  } catch (e) {
    emit("toast", `导入失败：${errorText(e)}`, true);
  } finally {
    unityBusy.value = "";
  }
}

async function registerRtp(item: RtpItemStatus, customDir?: string | null) {
  if (rtpRegBusyId.value) return;
  rtpRegBusyId.value = item.id;
  try {
    runtimeEnv.value = await api.runtimeRegisterRtp(item.id, customDir ?? null);
    emit("toast", `已登记「${item.name}」`);
  } catch (e) {
    emit("toast", `登记失败：${errorText(e)}`, true);
  } finally {
    rtpRegBusyId.value = null;
  }
}

async function pickAndRegisterRtp(item: RtpItemStatus) {
  if (rtpRegBusyId.value) return;
  let picked: string | string[] | null;
  try {
    picked = await openDialog({
      directory: true,
      multiple: false,
      title: `选择 ${item.name} 所在目录`,
    });
  } catch (e) {
    emit("toast", `选择目录失败：${errorText(e)}`, true);
    return;
  }
  if (typeof picked !== "string" || !picked) return;
  await registerRtp(item, picked);
}

async function bundleRtpToPortable(item: RtpItemStatus) {
  if (rtpBundleBusyId.value) return;
  rtpBundleBusyId.value = item.id;
  try {
    runtimeEnv.value = await api.runtimeBundleRtpToPortable(item.id);
    emit("toast", `已将「${item.name}」封装到外接盘`);
  } catch (e) {
    emit("toast", `封装失败：${errorText(e)}`, true);
  } finally {
    rtpBundleBusyId.value = null;
  }
}

async function unregisterRtp(item: RtpItemStatus) {
  if (rtpRegBusyId.value) return;
  rtpRegBusyId.value = item.id;
  try {
    runtimeEnv.value = await api.runtimeUnregisterRtp(item.id);
    emit("toast", `已清除「${item.name}」的临时登记`);
  } catch (e) {
    emit("toast", `清除登记失败：${errorText(e)}`, true);
  } finally {
    rtpRegBusyId.value = null;
  }
}

async function openRuntimeRoot() {
  const root = runtimeEnv.value?.runtime_root;
  if (!root) return;
  try {
    await api.openInExplorer(root, false);
  } catch (e) {
    emit("toast", `打开目录失败：${errorText(e)}`, true);
  }
}

async function openRtpDownload(item: RtpItemStatus) {
  if (!item.download_url) return;
  try {
    await openUrl(item.download_url);
  } catch (e) {
    emit("toast", `打开下载页失败：${errorText(e)}`, true);
  }
}

function scopeLabel(scope: string | null): string {
  if (scope === "hkcu") return "HKCU（当前用户）";
  if (scope === "hklm") return "HKLM（本机全局）";
  return scope ?? "";
}

// ---- v0.3.0：网络与代理配置 ----
const proxyMode = ref<"manual" | "system">("manual");
const proxyAddr = ref("127.0.0.1:7897");
const downloadVideo = ref(false);
// v0.4.0：允许自签证书（兼容 SteamTools 等加速器）
const allowInsecureTls = ref(false);
const networkSaving = ref(false);

async function loadNetwork() {
  try {
    const cfg = await api.getNetworkConfig();
    proxyMode.value = cfg.proxy_mode === "system" ? "system" : "manual";
    proxyAddr.value = cfg.proxy_addr || "127.0.0.1:7897";
    downloadVideo.value = cfg.download_video;
    allowInsecureTls.value = cfg.allow_insecure_tls;
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function saveNetwork() {
  if (networkSaving.value) return;
  networkSaving.value = true;
  try {
    await api.setNetworkConfig({
      proxy_mode: proxyMode.value,
      proxy_addr: proxyAddr.value.trim() || "127.0.0.1:7897",
      download_video: downloadVideo.value,
      allow_insecure_tls: allowInsecureTls.value,
    });
    emit("toast", "网络配置已保存");
  } catch (e) {
    emit("toast", errorText(e), true);
  } finally {
    networkSaving.value = false;
  }
}
// ---- v0.4.0：扩展插槽 ----
const plugins = ref<PluginInfo[]>([]);
const pluginPython = ref<PluginPythonStatus | null>(null);
const pluginBusy = ref(false);
const pluginConfigs = reactive<Record<string, Record<string, unknown>>>({});
const openDrawer = reactive<Record<string, "config" | "log" | null>>({});
const pluginLogs = reactive<Record<string, string | null>>({});
const customPyOpen = ref(false);
const customPyValue = ref("");
const pwdVisible = reactive<Record<string, boolean>>({});

function applyPluginList(list: PluginInfo[]) {
  plugins.value = list;
  for (const p of list) {
    pluginConfigs[p.id] = { ...(p.config ?? {}) };
  }
}

async function loadPlugins(scan = false, refreshPython = false) {
  if (pluginBusy.value) return;
  pluginBusy.value = true;
  try {
    const [list, py] = await Promise.all([
      scan ? api.scanPlugins() : api.listPlugins(),
      refreshPython || !pluginPython.value
        ? api.pluginPythonStatus(refreshPython)
        : Promise.resolve(pluginPython.value),
    ]);
    applyPluginList(list);
    pluginPython.value = py;
    customPyValue.value = py?.custom ? py.program : "";
  } catch (e) {
    emit("toast", errorText(e), true);
  } finally {
    pluginBusy.value = false;
  }
}

async function enterPluginsTab() {
  tab.value = "plugins";
  await loadPlugins(false, false);
}

async function rescanPlugins() {
  await loadPlugins(true, true);
  emit("toast", `已重新扫描：${plugins.value.length} 个插件`);
}

async function togglePlugin(p: PluginInfo) {
  if (pluginBusy.value) return;
  pluginBusy.value = true;
  try {
    applyPluginList(await api.setPluginEnabled(p.id, !p.enabled));
  } catch (e) {
    emit("toast", errorText(e), true);
  } finally {
    pluginBusy.value = false;
  }
}

function configValue(p: PluginInfo, key: string): unknown {
  const saved = pluginConfigs[p.id];
  if (saved && key in saved) return saved[key];
  return p.settingsSchema.find((f) => f.key === key)?.default;
}

function setConfigValue(p: PluginInfo, key: string, value: unknown) {
  pluginConfigs[p.id] = { ...(pluginConfigs[p.id] ?? {}), [key]: value };
}

/**
 * v0.7.0 v2：`type === "file"` 设置项的文件选择（协议 §4）。
 * `file_filters` 非空时按其扩展名过滤，选中后回填绝对路径；手动输入仍可用。
 */
async function browsePluginFile(p: PluginInfo, field: PluginSettingDef) {
  try {
    const current = String(configValue(p, field.key) ?? "").trim();
    const picked = await openDialog({
      multiple: false,
      directory: false,
      defaultPath: current || undefined,
      filters: field.file_filters?.length
        ? [{ name: "可执行文件", extensions: field.file_filters }]
        : undefined,
    });
    const path = Array.isArray(picked) ? picked[0] : picked;
    if (typeof path === "string" && path) setConfigValue(p, field.key, path);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function savePluginConfig(p: PluginInfo) {
  try {
    await api.setPluginConfig(p.id, pluginConfigs[p.id] ?? {});
    openDrawer[p.id] = null;
    emit("toast", `已保存「${p.name}」的配置`);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

function togglePluginDrawer(p: PluginInfo, kind: "config" | "log") {
  const next = openDrawer[p.id] === kind ? null : kind;
  openDrawer[p.id] = next;
  if (next === "log") {
    void api
      .getPluginLogs(p.id)
      .then((text) => {
        pluginLogs[p.id] = text ?? "";
      })
      .catch((e) => emit("toast", errorText(e), true));
  }
}

async function openPluginDir() {
  try {
    await api.openPluginDir();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function applyCustomPython() {
  try {
    await api.setPluginPythonPath(customPyValue.value.trim());
    const py = await api.pluginPythonStatus(true);
    pluginPython.value = py;
    customPyValue.value = py?.custom ? py.program : "";
    emit(
      "toast",
      customPyValue.value.trim() ? "已应用自定义 Python 路径" : "已恢复自动探测 Python",
    );
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

const pluginSummary = computed(() => {
  const enabled = plugins.value.filter((p) => p.enabled);
  return {
    enabled: enabled.length,
    sources: enabled.reduce((n, p) => n + p.providers.length, 0),
    tags: enabled.reduce((n, p) => n + (p.catalog?.tags ?? 0), 0),
  };
});

const repos = ref<RepositoryRow[]>([]);
const blocklist = ref<BlocklistRow[]>([]);
const progress = ref<ScanProgress | null>(null);
const version = ref("");
const showForm = ref(false);
const busy = ref(false);
const quickScanBusy = ref(false);
const missingDialogRepo = ref<{ id: number; name: string } | null>(null);

// ---- v0.7.0 v2：Git 版本更新检测（关于页手动检查）----
const updateChecking = ref(false);
const updateResult = ref<AppUpdateInfo | null>(null);
const updateError = ref("");

async function checkAppUpdate() {
  if (updateChecking.value) return;
  updateChecking.value = true;
  updateError.value = "";
  try {
    updateResult.value = await api.checkAppUpdate();
  } catch (e) {
    updateResult.value = null;
    updateError.value = errorText(e);
  } finally {
    updateChecking.value = false;
  }
}

const ISSUES_URL = "https://github.com/yeonalbus/SakuGame/issues";

/** 用系统默认浏览器打开 GitHub Issues 问题反馈页面 */
async function openIssuesPage() {
  try {
    await openUrl(ISSUES_URL);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

/** 用系统默认浏览器打开最新 Release 页面 */
async function openReleasePage() {
  const url = updateResult.value?.release_url;
  if (!url) return;
  try {
    await openUrl(url);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

/** 最近一次扫描的可见性告警明细 */
const lastWarnings = ref<{
  root_loose_files: number;
  truncated_with_version_dirs: number;
  enum_failed: number;
  anchor_failed: number;
} | null>(null);

const form = reactive({
  drive: "",
  ip: "",
  host: "",
  /** v0.7.0：仓库类型（hdd 走缓存池搬运后启动；ssd 原地直玩） */
  storageType: "hdd" as StorageType,
});
/** 正在编辑的仓库 id（null = 新建） */
const editingRepoId = ref<number | null>(null);
const unlisteners: UnlistenFn[] = [];

// ---- v2：缓存池 ----
const cacheRoot = ref("");
const cacheQuotaValue = ref(10);
const cacheUnit = ref<"MB" | "GB">("GB");
const cacheUsage = ref<CacheUsage | null>(null);
/** 有缓存或在途任务时只锁「路径」；容量随时可改（受缩容/扩容校验约束） */
const cachePathLocked = ref(false);

const cacheQuotaBytes = computed(() =>
  cacheUnit.value === "GB"
    ? Math.round(cacheQuotaValue.value * 1024 * 1024 * 1024)
    : Math.round(cacheQuotaValue.value * 1024 * 1024),
);
const cachePct = computed(() => {
  const u = cacheUsage.value;
  if (!u || u.quota_bytes <= 0) return 0;
  return Math.min(100, (u.used_bytes / u.quota_bytes) * 100);
});

/** 可设容量范围：下限 = 已用（缩容），上限 = 已用 + 物理可用（扩容） */
const quotaRange = computed(() => {
  const u = cacheUsage.value;
  if (!u || !u.disk_total_bytes) return null;
  return {
    min: u.used_bytes,
    max: u.used_bytes + Math.max(0, u.available_bytes),
  };
});

const quotaInvalid = computed(() => {
  const r = quotaRange.value;
  if (!r) return false;
  const q = cacheQuotaBytes.value;
  return q < r.min || q > r.max;
});

async function loadCache() {
  try {
    const [cfg, usage] = await api.getCacheConfig();
    cacheRoot.value = cfg.root ?? "";
    cacheUsage.value = usage;
    const gb = cfg.quota_bytes / 1024 / 1024 / 1024;
    if (Number.isInteger(gb) && gb >= 1) {
      cacheUnit.value = "GB";
      cacheQuotaValue.value = gb;
    } else {
      cacheUnit.value = "MB";
      cacheQuotaValue.value = Math.round(cfg.quota_bytes / 1024 / 1024);
    }
    // 有缓存或有在途任务时锁定路径（后端仍会二次校验）
    cachePathLocked.value = usage.used_bytes > 0;
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function saveCache() {
  const root = cacheRoot.value.trim() || null;
  const quota = cacheQuotaBytes.value;
  if (!Number.isFinite(quota) || quota <= 0) {
    emit("toast", "容量必须为正整数", true);
    return;
  }
  try {
    await api.setCacheConfig(root, quota);
    await loadCache();
    emit("toast", "缓存池配置已保存");
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

const scanning = computed(
  () => progress.value?.phase === "scanning" || progress.value?.phase === "paused",
);
const paused = computed(() => progress.value?.phase === "paused");
const pct = computed(() => {
  const p = progress.value;
  if (!p || !p.total) return 0;
  return Math.min(100, Math.round((p.done / p.total) * 100));
});
const warningTotal = computed(() => {
  const w = lastWarnings.value;
  if (!w) return 0;
  return w.root_loose_files + w.truncated_with_version_dirs + w.enum_failed + w.anchor_failed;
});

/** 黑名单收纳层：以档案为顶层折叠显示（"ABC/" 仅作视觉归纳，不承担功能） */
interface BlockGroup {
  key: string;
  firstAt: string;
  items: BlocklistRow[];
}

const blockGroups = computed<BlockGroup[]>(() => {
  const map = new Map<string, BlockGroup>();
  for (const row of blocklist.value) {
    const key =
      row.kind === "game" ? row.relative_path : (row.relative_path.split("/")[0] ?? row.relative_path);
    let group = map.get(key);
    if (!group) {
      group = { key, firstAt: row.created_at, items: [] };
      map.set(key, group);
    } else if (row.created_at < group.firstAt) {
      group.firstAt = row.created_at;
    }
    group.items.push(row);
  }
  const groups = [...map.values()];
  for (const group of groups) {
    // 平铺层：档案在前、版本在后；同类按路径排序
    group.items.sort((a, b) => {
      if (a.kind !== b.kind) return a.kind === "game" ? -1 : 1;
      return a.relative_path.localeCompare(b.relative_path);
    });
  }
  // 收纳层：按拉黑顺序（最早的在前）
  groups.sort((a, b) => a.firstAt.localeCompare(b.firstAt));
  return groups;
});

function shortVersionName(path: string): string {
  const parts = path.split("/");
  return parts.length > 1 ? parts[parts.length - 1] : path;
}

async function loadRepos() {
  try {
    repos.value = await api.listRepositories();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function loadBlocklist() {
  try {
    blocklist.value = await api.listBlocklist();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function refreshProgress() {
  try {
    progress.value = await api.scanStatus();
  } catch {
    /* 忽略 */
  }
}

async function scan(repo: RepositoryRow) {
  try {
    busy.value = true;
    lastWarnings.value = null;
    await api.startScan(repo.id);
    await refreshProgress();
  } catch (e) {
    emit("toast", errorText(e), true);
  } finally {
    busy.value = false;
  }
}

function quickScanToast(res: QuickScanSummary): string {
  const changed = res.added > 0 || res.restored > 0 || res.marked_missing > 0;
  if (!changed) return `已是最新，未发现新增或移除的游戏（${res.elapsed_ms} ms）`;
  let text = `新增 ${res.added} 款游戏`;
  if (res.covers_extracted > 0) text += `，自动提取 ${res.covers_extracted} 张封面`;
  if (res.restored > 0) text += `，恢复 ${res.restored} 款`;
  if (res.marked_missing > 0) text += `，缺失 ${res.marked_missing} 款`;
  text += `（${res.elapsed_ms} ms）`;
  return text;
}

async function quickScan(repo: RepositoryRow) {
  if (quickScanBusy.value) return;
  quickScanBusy.value = true;
  try {
    const res = await api.quickScanNewGames(repo.id);
    await loadRepos();
    if (res.added > 0 || res.restored > 0 || res.marked_missing > 0) {
      emit("changed");
    }
    emit("toast", quickScanToast(res));
  } catch (e) {
    emit("toast", errorText(e), true);
  } finally {
    quickScanBusy.value = false;
  }
}

async function pause() {
  try {
    await api.pauseScan();
    await refreshProgress();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function resume() {
  try {
    await api.resumeScan();
    await refreshProgress();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function cancel() {
  try {
    await api.cancelScan();
    progress.value = null;
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function unblock(row: BlocklistRow) {
  try {
    const outcome = await api.unblock(row.id);
    await loadBlocklist();
    emit("toast", outcome.message, false);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

function lastSegment(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

/** v0.7.0：从现有仓库回填表单（编辑流程） */
function startEdit(repo: RepositoryRow) {
  const locatorOf = (kind: string) =>
    repo.locators.find((l) => l.kind === kind)?.path_template ?? "";
  form.drive = locatorOf("drive");
  form.ip = locatorOf("ip");
  form.host = locatorOf("host");
  form.storageType = repo.storage_type;
  editingRepoId.value = repo.id;
  showForm.value = true;
}

function resetRepoForm() {
  form.drive = "";
  form.ip = "";
  form.host = "";
  form.storageType = "hdd";
  editingRepoId.value = null;
  showForm.value = false;
}

async function submitRepo() {
  const drive = form.drive.trim();
  if (!drive) {
    emit("toast", "盘符路径为必填项", true);
    return;
  }
  const locators: NewRepository["locators"] = [{ kind: "drive", path_template: drive }];
  if (form.ip.trim()) locators.push({ kind: "ip", path_template: form.ip.trim() });
  if (form.host.trim()) locators.push({ kind: "host", path_template: form.host.trim() });

  const payload: NewRepository = {
    relative_root: lastSegment(drive),
    locators,
    storage_type: form.storageType,
  };
  const editingId = editingRepoId.value;
  if (editingId !== null) {
    // v0.7.0：切换仓库类型会改变整个存储管理逻辑，提交前二次确认
    const before = repos.value.find((r) => r.id === editingId);
    if (before && before.storage_type !== form.storageType) {
      const ok = await askConfirm(
        "更改仓库类型",
        "更改仓库类型将切换存储管理逻辑，请确认后继续。",
        { confirmText: "确认更改" },
      );
      if (!ok) return;
    }
    try {
      await api.updateRepository(editingId, payload);
      resetRepoForm();
      await loadRepos();
      emit("changed");
      emit("toast", "仓库已更新");
    } catch (e) {
      // 被后端硬约束拦截（已缓存 / 在途任务 / 运行中游戏）时原样展示原因
      emit("toast", errorText(e), true);
    }
    return;
  }
  try {
    await api.addRepository(payload);
    resetRepoForm();
    await loadRepos();
    // v0.5.0：通知 App.vue 重拉仓库 + 全库档案（侧栏与主页同步刷新）
    emit("changed");
    emit("toast", "仓库已添加");
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function removeRepo(repo: RepositoryRow) {
  let extra = "";
  let blocked = false;
  try {
    const pv = await api.getRepositoryDeletePreview(repo.id);
    if (pv.active_task_count > 0) {
      emit("toast", "该仓库还有搬运任务，请先取消任务再删除", true);
      blocked = true;
    } else if (pv.storage_type === "ssd") {
      // v0.7.0：本机 SSD 原地直玩，不涉及缓存池副本，提示只说明删元数据
      extra = "\n\n该仓库为本机 SSD（原地直玩）：仅移除库内档案与元数据，不删除磁盘上的游戏源文件。";
    } else if (pv.cache_count > 0) {
      extra =
        `\n\n该仓库有 ${pv.cache_count} 个游戏在缓存池中（占用 ${formatBytes(pv.cache_bytes)}），` +
        `删除仓库会一并清理这些池内文件。`;
    }
  } catch {
    /* 预览失败不阻塞删除流程 */
  }
  if (blocked) return;
  const ok = await askConfirm(
    "删除仓库",
    `将删除仓库「${repo.name}」。\n\n` +
      `该仓库下所有档案与版本都会被一并删除（含手填的名称、编号、封面），` +
      `且不进入黑名单；重新添加后需要重新扫描。` +
      extra,
    { confirmText: "删除仓库", danger: true },
  );
  if (!ok) return;
  try {
    await api.deleteRepository(repo.id);
    await loadRepos();
    await loadBlocklist();
    await loadCache();
    // v0.5.0：通知 App.vue 重拉仓库 + 全库档案（删除当前激活仓库时自动回退「全部」）
    emit("changed");
    emit("toast", "仓库已删除");
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

async function checkRepo(repo: RepositoryRow) {
  try {
    const updated = await api.checkRepository(repo.id);
    await loadRepos();
    emit(
      "toast",
      updated.is_offline
        ? "仓库不可达，请检查网络配置"
        : `可达：${updated.resolved_path ?? updated.name}`,
      updated.is_offline,
    );
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

// ---------------------------------------------------------------------------
// v0.5.0：仓库路径 / 应用路径点击直达
// ---------------------------------------------------------------------------

const appPaths = ref<AppPathsInfo | null>(null);

async function loadAppPaths() {
  try {
    appPaths.value = await api.getAppPaths();
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

/** `select = true` 时在文件管理器中定位并高亮目标（`.db` 文件用） */
async function openAppPath(key: keyof AppPathsInfo, select: boolean) {
  const paths = appPaths.value;
  if (!paths) return;
  try {
    await api.openInExplorer(paths[key], select);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

/**
 * 仓库当前可达根路径。
 *
 * `list_repositories` 的 `resolved_path` 只是 active_locator 对应的 path_template、从不探测，
 * 新加或未点过「检测」的仓库为 null —— 此时回退到首个定位项，并标注「未检测」。
 */
function repoRootPath(repo: RepositoryRow): string | null {
  const resolved = repo.resolved_path?.trim();
  if (resolved) return resolved;
  const first = repo.locators[0]?.path_template?.trim();
  return first ? first : null;
}

async function openRepoRoot(repo: RepositoryRow) {
  try {
    await api.openRepositoryPath(repo.id);
  } catch (e) {
    emit("toast", errorText(e), true);
  }
}

function fmtTime(v: string | null): string {
  if (!v) return "—";
  const d = new Date(v);
  if (Number.isNaN(d.getTime())) return v;
  return d.toLocaleString();
}

onMounted(async () => {
  await loadRepos();
  await loadBlocklist();
  await loadCache();
  await loadNetwork();
  await loadGeneral();
  await refreshProgress();
  void loadAppPaths();
  version.value = await getVersion().catch(() => "0.1.0");
  unlisteners.push(
    await onScanProgress((p) => {
      progress.value = p;
    }),
  );
  unlisteners.push(
    await onScanFinished((s) => {
      progress.value = null;
      lastWarnings.value = {
        root_loose_files: s.root_loose_files,
        truncated_with_version_dirs: s.truncated_with_version_dirs,
        enum_failed: s.enum_failed,
        anchor_failed: s.anchor_failed,
      };
      void loadRepos();
      const scopeText = s.scope === "single" ? "（单档案）" : "";
      emit(
        "toast",
        `扫描完成${scopeText}：新增 ${s.added}，更新 ${s.updated}，缺失 ${s.missing}，警告 ${s.warning_count}`,
        false,
      );
    }),
  );
  unlisteners.push(
    await onScanFailed((p) => {
      progress.value = null;
      emit("toast", p.message, true);
    }),
  );
});

onUnmounted(() => {
  unlisteners.forEach((fn) => fn());
});
</script>

<template>
  <div class="settings-layout">
    <nav class="sub-nav">
      <button class="nav-item" :class="{ active: tab === 'repos' }" @click="tab = 'repos'">
        仓库管理
      </button>
      <button class="nav-item" :class="{ active: tab === 'general' }" @click="tab = 'general'">
        常规
      </button>
      <button class="nav-item" :class="{ active: tab === 'network' }" @click="tab = 'network'">
        网络
      </button>
      <button
        class="nav-item"
        :class="{ active: tab === 'blocklist' }"
        @click="
          tab = 'blocklist';
          loadBlocklist();
        "
      >
        黑名单（{{ blocklist.length }}）
      </button>
      <button
        class="nav-item"
        :class="{ active: tab === 'plugins' }"
        @click="enterPluginsTab"
      >
        扩展插槽
      </button>
      <button
        class="nav-item"
        :class="{ active: tab === 'runtime' }"
        @click="enterRuntimeTab"
      >
        运行环境
      </button>
      <button class="nav-item" :class="{ active: tab === 'about' }" @click="tab = 'about'">
        关于
      </button>
    </nav>

    <div v-if="tab === 'general'" class="section">
      <h3>常规</h3>
      <div class="net-form-grid">
        <div class="net-form-row">
          <span class="net-form-label">Markdown 渲染默认开关</span>
          <div class="net-form-ctrl">
            <label class="net-switch">
              <input
                type="checkbox"
                :checked="markdownDefaultEnabled"
                :disabled="generalSaving"
                @change="onMarkdownDefaultChange"
              />
              <span class="net-slider" />
            </label>
            <span class="faint">
              {{
                markdownDefaultEnabled
                  ? "已开启：新建的随笔段落默认启用 Markdown 渲染（仅影响之后新建的段落，不回溯已保存内容）"
                  : "当前关闭（默认）：新建的随笔段落按纯文本展示，可在段落上单独开启 md"
              }}
            </span>
          </div>
        </div>
      </div>

      <section class="general-md-card">
        <div class="general-md-header">
          <span class="general-md-title">支持的 Markdown 格式子集</span>
          <span class="general-md-scope-badge">
            <span class="general-md-scope-dot" />
            仅作用于「我的随笔」· 段落小标题仅支持行内语法
          </span>
        </div>
        <MarkdownSubsetCard />
      </section>
    </div>

    <div v-else-if="tab === 'network'" class="section">
      <h3>网络</h3>
      <div class="net-form-grid">
        <div class="net-form-row">
          <span class="net-form-label">代理配置</span>
          <div class="net-form-ctrl">
            <div class="unit-switch">
              <button
                type="button"
                :class="{ active: proxyMode === 'manual' }"
                @click="proxyMode = 'manual'"
              >
                手动端口
              </button>
              <button
                type="button"
                :class="{ active: proxyMode === 'system' }"
                @click="proxyMode = 'system'"
              >
                跟随系统代理
              </button>
            </div>
            <input
              v-model="proxyAddr"
              type="text"
              class="net-proxy-input"
              :disabled="proxyMode === 'system'"
              placeholder="127.0.0.1:7897"
            />
            <span class="faint">
              {{
                proxyMode === "manual"
                  ? "默认 127.0.0.1:7897；用于在线元数据与媒体资源请求"
                  : "自动调用系统现有代理（适用于已开启 VPN 软件但未开 TUN 模式的环境）"
              }}
            </span>
          </div>
        </div>

        <div class="net-form-row">
          <span class="net-form-label">下载视频资源到本地</span>
          <div class="net-form-ctrl">
            <label class="net-switch">
              <input v-model="downloadVideo" type="checkbox" />
              <span class="net-slider" />
            </label>
            <span class="faint">
              {{
                downloadVideo
                  ? "已开启：获取元数据时将视频下载到 SakuMeta，同时保留外链作为本地损坏时的兜底"
                  : "当前关闭（默认）：仅存储视频外链并在详情页内嵌播放"
              }}
            </span>
          </div>
        </div>

        <div class="net-form-row">
          <span class="net-form-label">允许自签证书（兼容加速器）</span>
          <div class="net-form-ctrl">
            <label class="net-switch">
              <input v-model="allowInsecureTls" type="checkbox" />
              <span class="net-slider" />
            </label>
            <span class="faint">
              {{
                allowInsecureTls
                  ? "已开启：爬虫请求将接受自签证书（SteamTools 等加速器会替换 HTTPS 证书）。仅影响元数据抓取，不影响其他网络行为。"
                  : "当前关闭（默认）。若开启 SteamTools 等加速器后抓取报 TLS 证书错误，再打开此项。"
              }}
            </span>
          </div>
        </div>

        <div>
          <button class="primary" :disabled="networkSaving" @click="saveNetwork">
            {{ networkSaving ? "保存中..." : "保存网络配置" }}
          </button>
        </div>
      </div>
    </div>

    <div v-else-if="tab === 'runtime'" class="section">
      <div class="sec-head">
        <div>
          <h3 class="sec-title">运行环境</h3>
          <p class="sec-desc">
            检查 WebView2 与游戏运行库（RTP）的安装状态；便携模式下可从外接盘一键登记，或把本机已安装的 RTP 封装进外接盘。
          </p>
        </div>
        <div class="sec-actions">
          <button type="button" class="sm primary" :disabled="runtimeLoading" @click="refreshRuntimeEnv">
            {{ runtimeLoading ? "体检中..." : "刷新体检" }}
          </button>
        </div>
      </div>

      <div v-if="!runtimeEnv" class="rtp-empty">
        {{ runtimeLoading ? "正在体检运行环境..." : "尚未获取运行环境信息，点击右上角「刷新体检」重试。" }}
      </div>

      <template v-else>
        <div class="env-card" :class="{ warn: !runtimeEnv.webview2_installed }">
          <div class="env-top">
            <div class="env-status">
              <span class="dot" :class="runtimeEnv.webview2_installed ? 'ok' : 'warn'" />
              <div>
                <div>
                  WebView2 Runtime ·
                  {{
                    runtimeEnv.webview2_installed
                      ? `已安装${runtimeEnv.webview2_version ? " · v" + runtimeEnv.webview2_version : ""}`
                      : "未安装"
                  }}
                  <span v-if="runtimeEnv.webview2_setup_bundled" class="rtp-tag">安装包已内置</span>
                </div>
                <div class="env-sub">
                  {{
                    runtimeEnv.webview2_installed
                      ? "SakuGame 界面渲染依赖 WebView2 Runtime，当前状态正常"
                      : "缺少 WebView2 Runtime，界面可能无法正常显示；请先安装系统组件"
                  }}
                </div>
              </div>
            </div>
          </div>
        </div>

        <div class="env-card">
          <div class="env-top">
            <div class="env-status">
              <span class="dot ok" />
              <div>
                <div>
                  当前模式：
                  <b>{{ runtimeEnv.portable_mode ? "便携模式" : "标准模式" }}</b>
                </div>
                <div class="env-sub rtp-root-row">
                  <span>运行库目录：</span>
                  <code class="rtp-root-path" :title="runtimeEnv.runtime_root">{{ runtimeEnv.runtime_root }}</code>
                  <button
                    type="button"
                    class="sm"
                    :disabled="!runtimeEnv.runtime_root"
                    @click="openRuntimeRoot"
                  >
                    打开文件夹
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>

        <div class="rtp-list">
          <div v-for="item in runtimeEnv.runtimes" :key="item.id" class="rtp-card">
            <div class="rtp-card-head">
              <div class="rtp-card-title">
                <span class="rtp-name">{{ item.name }}</span>
                <span class="rtp-id">{{ item.id }}</span>
              </div>
              <span class="rtp-state" :class="item.installed ? 'ok' : 'warn'">
                {{ item.installed ? "本机已就绪" : "本机未安装" }}
              </span>
            </div>

            <div class="rtp-info-grid">
              <div class="rtp-info-item">
                <span class="rtp-info-label">本机登记状态</span>
                <div v-if="item.installed" class="rtp-info-value">
                  <span class="rtp-ok-text">已就绪</span>
                  <span v-if="item.installed_scope" class="rtp-tag">
                    {{ scopeLabel(item.installed_scope) }}
                  </span>
                  <div class="rtp-path" :title="item.installed_path ?? ''">
                    {{ item.installed_path ?? "（未提供路径）" }}
                  </div>
                </div>
                <div v-else class="rtp-info-value rtp-warn-text">未安装</div>
              </div>
              <div class="rtp-info-item">
                <span class="rtp-info-label">外接盘便携包</span>
                <div v-if="item.portable_bundled" class="rtp-info-value">
                  <span class="rtp-ok-text">已封装</span>
                  <div class="rtp-path" :title="item.portable_path">{{ item.portable_path }}</div>
                </div>
                <div v-else class="rtp-info-value rtp-muted-text">未封装</div>
              </div>
            </div>

            <div class="rtp-actions">
              <button
                v-if="item.installed"
                type="button"
                class="sm"
                :disabled="rtpBundleBusyId === item.id"
                @click="bundleRtpToPortable(item)"
              >
                {{
                  rtpBundleBusyId === item.id
                    ? "封装中…"
                    : item.portable_bundled
                      ? "更新外接盘封装"
                      : "封装本机 RTP 到外接盘"
                }}
              </button>
              <button
                v-if="item.portable_bundled"
                type="button"
                class="sm primary"
                :disabled="rtpRegBusyId === item.id"
                @click="registerRtp(item)"
              >
                {{ rtpRegBusyId === item.id ? "登记中…" : "一键登记外接盘 RTP 到当前电脑" }}
              </button>
              <button
                type="button"
                class="sm"
                :disabled="rtpRegBusyId === item.id"
                @click="pickAndRegisterRtp(item)"
              >
                手动指定 RTP 目录登记
              </button>
              <button
                v-if="item.installed_scope === 'hkcu'"
                type="button"
                class="sm"
                :disabled="rtpRegBusyId === item.id"
                @click="unregisterRtp(item)"
              >
                清除当前电脑临时登记
              </button>
              <button
                type="button"
                class="sm ghost"
                :disabled="!item.download_url"
                @click="openRtpDownload(item)"
              >
                官方下载页
              </button>
            </div>
          </div>
          <div v-if="runtimeEnv.runtimes.length === 0" class="rtp-empty">
            当前没有需要检查的运行库组件。
          </div>
        </div>
      </template>

      <div class="env-card unity-card">
        <div class="unity-card-head">
          <div>
            <h4 class="unity-card-title">Unity 自动汉化插件包 &amp; 本地翻译网关</h4>
            <div class="unity-card-desc">
              为 Unity 游戏提供 BepInEx、XUnity.AutoTranslator 等运行插件包，并内置本地翻译网关。
            </div>
          </div>
          <button
            type="button"
            class="sm"
            :disabled="unityLoading"
            @click="loadUnityPlugins()"
          >
            {{ unityLoading ? "刷新中..." : "刷新状态" }}
          </button>
        </div>

        <div v-if="!unityPlugins" class="rtp-empty">
          {{ unityLoading ? "正在读取 Unity 插件包状态..." : "尚未获取 Unity 插件包状态，点击右上角「刷新状态」重试。" }}
        </div>

        <template v-else>
          <div class="unity-gateway-row">
            <span
              class="dot"
              :class="unityPlugins.gateway_running ? 'ok' : 'warn'"
            />
            <span>
              本地翻译网关：
              <b>{{ unityPlugins.gateway_running ? "运行中" : "未运行" }}</b>
              · 地址：<code>{{ unityPlugins.gateway_url || "—" }}</code>
              · 请求数 {{ unityPlugins.gateway_requests }}
              · 命中数 {{ unityPlugins.gateway_cache_hits }}
            </span>
          </div>

          <div class="unity-dir-row">
            <span>插件包目录：</span>
            <code class="rtp-root-path" :title="unityPlugins.plugins_dir">
              {{ unityPlugins.plugins_dir || "（未提供）" }}
            </code>
            <button
              type="button"
              class="sm"
              :disabled="!unityPlugins.plugins_dir"
              @click="openUnityPluginsDir"
            >
              打开目录
            </button>
          </div>

          <div class="unity-pack-list">
            <div
              v-for="pack in unityPlugins.packs"
              :key="pack.id"
              class="unity-pack-row"
            >
              <div class="unity-pack-info">
                <span class="unity-pack-name">{{ pack.label || pack.id }}</span>
                <span class="rtp-tag">{{ unityRuntimeLabel(pack.runtime) }}</span>
                <span class="rtp-tag">{{ unityArchLabel(pack.arch) }}</span>
                <span
                  class="rtp-state"
                  :class="pack.installed ? 'ok' : 'warn'"
                >
                  {{ pack.installed ? "已就绪" : "未下载" }}
                </span>
              </div>
              <div class="unity-pack-actions">
                <button
                  type="button"
                  class="sm primary"
                  :disabled="!!unityBusy"
                  @click="downloadUnityPack(pack)"
                >
                  {{ unityBusy === `download:${pack.id}` ? "下载中…" : "⬇ 下载" }}
                </button>
                <button
                  type="button"
                  class="sm"
                  :disabled="!!unityBusy"
                  @click="importUnityPackZip(pack)"
                >
                  {{ unityBusy === `import:${pack.id}` ? "导入中…" : "📁 导入 zip" }}
                </button>
              </div>
            </div>
            <div v-if="unityPlugins.packs.length === 0" class="faint">
              暂无可用 Unity 插件包。
            </div>
          </div>
        </template>
      </div>

      <div class="env-card unity-card">
        <div class="unity-card-head">
          <div>
            <h4 class="unity-card-title">离线屏幕 OCR 翻译引擎（RapidOCR-json）</h4>
            <div class="unity-card-desc">
              便携离线 OCR 悬浮翻译使用 RapidOCR-json 常驻引擎，按语种在 models/ 目录加载识别模型。
            </div>
          </div>
          <button
            type="button"
            class="sm"
            :disabled="ocrLoading"
            @click="loadOcrEngine()"
          >
            {{ ocrLoading ? "刷新中..." : "刷新状态" }}
          </button>
        </div>

        <div v-if="!ocrEngine" class="rtp-empty">
          {{ ocrLoading ? "正在检测 RapidOCR 引擎..." : "尚未获取 OCR 引擎状态，点击右上角「刷新状态」重试。" }}
        </div>

        <template v-else>
          <div class="unity-gateway-row">
            <span class="dot" :class="ocrEngine.installed ? 'ok' : 'warn'" />
            <span>
              引擎状态：
              <b>{{ ocrEngine.installed ? "已就绪" : "未安装" }}</b>
            </span>
          </div>

          <div class="unity-dir-row">
            <span>OCR 目录：</span>
            <code class="rtp-root-path" :title="ocrEngine.ocr_dir">
              {{ ocrEngine.ocr_dir || "（未提供）" }}
            </code>
            <button
              type="button"
              class="sm"
              :disabled="!ocrEngine.ocr_dir"
              @click="openOcrDir"
            >
              📂 打开目录
            </button>
          </div>

          <div class="unity-pack-row">
            <div class="unity-pack-info">
              <span class="unity-pack-name">可用语种</span>
              <template v-if="ocrEngine.available_langs.length > 0">
                <span
                  v-for="lang in ocrEngine.available_langs"
                  :key="lang"
                  class="rtp-tag"
                >
                  {{ lang }}
                </span>
              </template>
              <span v-else class="faint">未识别到语种模型（请把模型放入 models/ 目录）</span>
            </div>
            <div class="unity-pack-actions">
              <button type="button" class="sm primary" @click="openOcrOverlay">
                🔍 打开屏幕翻译
              </button>
              <button
                v-if="!ocrEngine.installed && ocrEngine.download_url"
                type="button"
                class="sm ghost"
                @click="openOcrDownload"
              >
                ⬇ 官方下载
              </button>
            </div>
          </div>
        </template>
      </div>
    </div>

    <div v-else-if="tab === 'repos'">
      <!-- v2：缓存池 -->
      <div class="section cache-section">
        <h3>缓存管理</h3>
        <div class="cache-row">
          <div class="cache-ring">
            <svg viewBox="0 0 36 36">
              <circle cx="18" cy="18" r="15.915" class="ring-bg" />
              <circle
                cx="18"
                cy="18"
                r="15.915"
                class="ring-fg"
                :style="{ strokeDasharray: cachePct + ' 100' }"
              />
            </svg>
            <div class="ring-text">{{ cachePct.toFixed(0) }}%</div>
          </div>
          <div class="cache-info">
            <div class="cache-line">
              已用 {{ formatBytes(cacheUsage?.used_bytes ?? 0) }} /
              {{ formatBytes(cacheUsage?.quota_bytes ?? 0) }}
            </div>
            <div class="faint">剩余配额 {{ formatBytes(cacheUsage?.free_bytes ?? 0) }}</div>
            <div class="faint">
              盘剩余 {{ formatBytes(cacheUsage?.disk_free_bytes ?? 0) }} · 安全线
              {{ formatBytes(cacheUsage?.safety_bytes ?? 0) }} · 可用
              {{ formatBytes(cacheUsage?.available_bytes ?? 0) }}
            </div>
          </div>
        </div>

        <div class="field">
          <label>缓存池路径</label>
          <input
            v-model="cacheRoot"
            :disabled="cachePathLocked"
            placeholder="例如 D:\SakuCache"
          />
          <div v-if="cachePathLocked" class="faint">
            已有缓存或搬运任务，路径已锁定；请先清空缓存池再修改
          </div>
        </div>

        <div class="field">
          <label>容量</label>
          <div class="quota-row">
            <input
              v-model.number="cacheQuotaValue"
              type="number"
              min="1"
              step="1"
            />
            <div class="unit-toggle">
              <button :class="{ active: cacheUnit === 'GB' }" @click="cacheUnit = 'GB'">GB</button>
              <button :class="{ active: cacheUnit === 'MB' }" @click="cacheUnit = 'MB'">MB</button>
            </div>
          </div>
          <div class="faint">
            默认 10 GB；缩容不低于已用，扩容后盘上至少留出盘总容量 10% 的余量
          </div>
          <div class="faint" v-if="quotaRange">
            可设范围：{{ formatBytes(quotaRange.min) }} ~ {{ formatBytes(quotaRange.max) }}
            <span v-if="quotaInvalid" class="error-text">（当前输入超出范围）</span>
          </div>
        </div>

        <button class="primary" :disabled="quotaInvalid" @click="saveCache">
          保存缓存池配置
        </button>
      </div>

      <!-- 上栏：进度区 -->
      <div class="progress-area">
        <div v-if="progress">
          <div class="progress-row">
            <span>{{ progress.done }} / {{ progress.total }}</span>
            <span class="muted">
              {{ progress.scope === "single" ? "单档案重扫" : "已发现 " + progress.found_games + " 个" }}
            </span>
          </div>
          <div class="progress-bar"><i :style="{ width: pct + '%' }"></i></div>
          <div class="faint" style="margin-top: 6px">
            {{ progress.current || "准备中…" }}
          </div>
          <div style="display: flex; gap: 8px; margin-top: 12px">
            <button v-if="!paused" @click="pause">暂停</button>
            <button v-else @click="resume">继续</button>
            <button class="danger" @click="cancel">取消</button>
          </div>
        </div>
        <div v-else class="muted">当前没有正在进行的扫描</div>
      </div>

      <!-- 可见性告警明细 -->
      <div v-if="lastWarnings && warningTotal > 0" class="warn-box">
        <div class="warn-title">上次扫描告警（{{ warningTotal }}）</div>
        <div v-if="lastWarnings.root_loose_files" class="warn-line">
          · 仓库根目录下有 {{ lastWarnings.root_loose_files }} 个散落文件未被识别（请放入子目录）
        </div>
        <div v-if="lastWarnings.truncated_with_version_dirs" class="warn-line">
          · {{ lastWarnings.truncated_with_version_dirs }} 个目录因自身含直属 .exe 或压缩包被截断，其子目录未参与版本识别
        </div>
        <div v-if="lastWarnings.enum_failed" class="warn-line">
          · {{ lastWarnings.enum_failed }} 个目录枚举失败（权限 / 长路径 / 网络）
        </div>
        <div v-if="lastWarnings.anchor_failed" class="warn-line">
          · {{ lastWarnings.anchor_failed }} 个版本的 .SakuAnchor.json 写入失败（仓库只读 / 网络异常 / 权限），
          该版本将退回仓库定位方式寻找路径
        </div>
      </div>

      <!-- 下栏：扫描按钮 + 路径条目 -->
      <div class="section">
        <h3>仓库路径</h3>

        <div v-for="r in repos" :key="r.id" class="repo-item">
          <div class="repo-head">
            <div>
              <span class="tag" :class="r.is_offline ? 'off' : 'ok'">
                {{ r.is_offline ? "离线" : "已配置" }}
              </span>
              <button
                v-if="r.missing_count + r.missing_resolved_count > 0"
                type="button"
                class="missing-pill"
                :class="{ resolved: r.missing_count === 0 }"
                title="查看并管理已失效的游戏文件夹记录"
                @click="missingDialogRepo = { id: r.id, name: r.name }"
              >
                {{
                  r.missing_count > 0
                    ? `失效 ${r.missing_count}`
                    : `已找回 ${r.missing_resolved_count}`
                }}
              </button>
              <span class="muted" style="margin-left: 8px">{{ r.name }}</span>
              <!-- v0.7.0：仓库类型标识 -->
              <span
                class="tag"
                :class="r.storage_type === 'ssd' ? 'ok' : ''"
                style="margin-left: 6px"
                :title="
                  r.storage_type === 'ssd'
                    ? '本机 SSD：原地直玩，不占用缓存池'
                    : 'HDD：先搬运到缓存池再启动'
                "
              >
                {{ r.storage_type === "ssd" ? "本机 SSD" : "HDD" }}
              </span>
            </div>
            <div style="display: flex; gap: 6px">
              <button
                :disabled="scanning || busy"
                title="全量重新扫描该仓库全部游戏与文件体积"
                @click="scan(r)"
              >
                扫描
              </button>
              <button
                :disabled="scanning || busy || quickScanBusy"
                title="仅快速扫描新放入或已删除的游戏目录，跳过已有游戏（通常 <1 秒）"
                @click="quickScan(r)"
              >
                ⚡ 扫新增
              </button>
              <button @click="checkRepo(r)">检测</button>
              <button :disabled="scanning || busy" @click="startEdit(r)">编辑</button>
              <button class="danger" :disabled="scanning" @click="removeRepo(r)">删除</button>
            </div>
          </div>
          <div class="repo-path">
            <button
              v-if="repoRootPath(r)"
              type="button"
              class="path-link mono"
              title="点击在文件管理器中打开仓库根目录"
              @click="openRepoRoot(r)"
            >
              {{ repoRootPath(r) }}
            </button>
            <span v-else class="faint">未配置路径</span>
            <span v-if="repoRootPath(r) && !r.resolved_path" class="faint">（未检测）</span>
            <div v-if="r.locators.length > 0" class="repo-locators mono">
              {{ r.locators.map((l) => l.path_template).join("  |  ") }}
            </div>
          </div>
          <div class="faint" style="margin-top: 4px">
            上次扫描：{{ fmtTime(r.last_scan_at) }}
          </div>
        </div>

        <div v-if="repos.length === 0" class="faint" style="padding: 12px 0">
          还没有配置仓库路径
        </div>

        <button class="primary" style="margin-top: 6px" @click="showForm = !showForm">
          {{ showForm ? "收起" : "添加路径" }}
        </button>

        <div v-if="showForm" class="repo-item" style="margin-top: 12px">
          <div v-if="editingRepoId !== null" class="faint" style="margin-bottom: 8px">
            正在编辑已有仓库：#{{ editingRepoId }}（修改后点「保存修改」）
          </div>
          <div class="field">
            <label>盘符路径 *</label>
            <input v-model="form.drive" placeholder="例如 Z:\Game" />
          </div>
          <div class="field">
            <label>IP 路径</label>
            <input v-model="form.ip" placeholder="可选，例如 \\192.168.1.10\资源盘\Game" />
          </div>
          <div class="field">
            <label>主机名路径</label>
            <input v-model="form.host" placeholder="可选，例如 \\nas\资源盘\Game" />
          </div>
          <!-- v0.7.0：仓库类型 -->
          <div class="field">
            <label>仓库类型</label>
            <div
              class="unit-toggle"
              title="HDD：先搬运到缓存池再启动，保护仓库本体；SSD：原地直玩，不占用缓存池。建库后可改，但需先清空该仓库缓存并停止游戏。"
            >
              <button
                type="button"
                :class="{ active: form.storageType === 'hdd' }"
                @click="form.storageType = 'hdd'"
              >
                HDD（默认）
              </button>
              <button
                type="button"
                :class="{ active: form.storageType === 'ssd' }"
                @click="form.storageType = 'ssd'"
              >
                SSD
              </button>
            </div>
          </div>
          <div class="faint" style="margin: 4px 0 12px">
            盘符为必填；检测与扫描时按 盘符 → IP → 主机名 的可达性依次尝试。<br />
            HDD：先搬运到缓存池再启动，保护仓库本体；SSD：原地直玩，不占用缓存池。
            建库后可改类型，但需先清空该仓库缓存并停止游戏。
          </div>
          <div style="display: flex; gap: 8px">
            <button class="primary" @click="submitRepo">
              {{ editingRepoId !== null ? "保存修改" : "确认添加" }}
            </button>
            <button v-if="editingRepoId !== null" @click="resetRepoForm">取消编辑</button>
          </div>
        </div>
      </div>
    </div>

    <div v-else-if="tab === 'plugins'">
      <div class="section">
        <div class="sec-head">
          <div>
            <h3 class="sec-title">扩展插槽</h3>
            <p class="sec-desc">
              插件放入 <code>SakuPlugin/</code> 后可提供额外词表与数据源；数据源通过 Python
              短进程 JSON CLI 执行，仅在搜索 / 抓取时临时拉起。静态词表类扩展不依赖 Python。
            </p>
          </div>
          <div class="sec-actions">
            <button type="button" class="sm" @click="openPluginDir">打开插件目录</button>
            <button type="button" class="sm primary" :disabled="pluginBusy" @click="rescanPlugins">
              {{ pluginBusy ? "扫描中..." : "重新扫描" }}
            </button>
          </div>
        </div>

        <div class="env-card" :class="{ warn: !pluginPython?.available }">
          <div class="env-top">
            <div class="env-status">
              <span class="dot" :class="pluginPython?.available ? 'ok' : 'warn'" />
              <div>
                <div>
                  {{
                    pluginPython?.available
                      ? `Python ${pluginPython.version} · ${
                          pluginPython.custom
                            ? "自定义路径"
                            : `系统默认（${pluginPython.program}）`
                        }`
                      : "未检测到 Python"
                  }}
                </div>
                <div class="env-sub">
                  {{
                    pluginPython?.available
                      ? "插件数据源通过短进程 JSON CLI 执行，仅在搜索或抓取时临时拉起"
                      : "静态词表类扩展仍可使用；需要 Python 才能使用插件数据源。可在下方指定解释器路径。"
                  }}
                </div>
              </div>
            </div>
            <button type="button" class="sm" @click="customPyOpen = !customPyOpen">
              {{ customPyOpen ? "收起" : "自定义路径" }}
            </button>
          </div>
          <div class="env-custom" :class="{ open: customPyOpen }">
            <input
              v-model="customPyValue"
              class="mono"
              type="text"
              placeholder="例如 C:\Python311\python.exe；留空恢复自动探测"
            />
            <button type="button" class="sm primary" @click="applyCustomPython">应用</button>
          </div>
        </div>

        <div class="summary-strip">
          <span>已启用 <b>{{ pluginSummary.enabled }}</b> / {{ plugins.length }} 个插件</span>
          <span>数据源 <b>{{ pluginSummary.sources }}</b> 个</span>
          <span>词表扩展 <b>+{{ pluginSummary.tags }}</b> 条</span>
        </div>

        <div class="plugin-list">
          <div
            v-for="p in plugins"
            :key="p.id"
            class="plugin-card"
            :class="p.enabled ? 'enabled' : 'disabled'"
          >
            <div class="plugin-main">
              <div class="plugin-info">
                <div class="plugin-title-row">
                  <span class="plugin-name">{{ p.name }}</span>
                  <span v-if="p.version" class="plugin-ver">v{{ p.version }}</span>
                  <span class="plugin-id mono">{{ p.id }}</span>
                  <span v-if="!p.enabled" class="cap-badge">已禁用</span>
                  <span v-if="p.error" class="cap-badge err" :title="p.error">加载失败</span>
                </div>
                <div class="plugin-desc">{{ p.error ?? p.description ?? "（无简介）" }}</div>
                <div class="cap-row">
                  <span v-if="p.providers.length" class="cap-badge src">
                    数据源：{{ p.providers.map((x) => x.label).join(" / ") }}
                  </span>
                  <span v-if="p.catalog" class="cap-badge cat">
                    词表扩展 +{{ p.catalog.tags }}
                  </span>
                  <span v-if="p.launchers?.length" class="cap-badge launch" title="可在「编辑档案 → 插件配置」中勾选">
                    启动器 ×{{ p.launchers.length }}
                  </span>
                  <span v-if="p.catalog?.badge" class="cap-badge">{{ p.catalog.badge }}</span>
                </div>
              </div>
              <div class="plugin-right">
                <button
                  type="button"
                  class="switch"
                  :class="{ on: p.enabled }"
                  :title="p.enabled ? '点击禁用' : '点击启用'"
                  :disabled="pluginBusy || Boolean(p.error)"
                  @click="togglePlugin(p)"
                />
                <div class="plugin-tools">
                  <button
                    v-if="p.settingsSchema.length"
                    type="button"
                    class="xs"
                    @click="togglePluginDrawer(p, 'config')"
                  >
                    {{ openDrawer[p.id] === "config" ? "收起配置" : "配置" }}
                  </button>
                  <button type="button" class="xs" @click="togglePluginDrawer(p, 'log')">
                    {{ openDrawer[p.id] === "log" ? "收起日志" : "日志" }}
                  </button>
                </div>
              </div>
            </div>

            <!-- 配置抽屉：按 settings_schema 动态渲染 -->
            <div v-if="openDrawer[p.id] === 'config'" class="plugin-drawer open">
              <div class="schema-grid">
                <div
                  v-for="field in p.settingsSchema"
                  :key="field.key"
                  class="schema-field"
                  :class="{ full: field.type === 'boolean' || field.type === 'select' }"
                >
                  <div v-if="field.type === 'boolean'" class="bool-row">
                    <span>{{ field.label }}</span>
                    <button
                      type="button"
                      class="switch"
                      :class="{ on: Boolean(configValue(p, field.key)) }"
                      @click="setConfigValue(p, field.key, !configValue(p, field.key))"
                    />
                  </div>
                  <template v-else-if="field.type === 'select'">
                    <label class="schema-label">{{ field.label }}</label>
                    <select
                      :value="String(configValue(p, field.key) ?? '')"
                      @change="
                        setConfigValue(
                          p,
                          field.key,
                          ($event.target as HTMLSelectElement).value,
                        )
                      "
                    >
                      <option
                        v-for="opt in field.options ?? []"
                        :key="opt.value"
                        :value="opt.value"
                      >
                        {{ opt.label || opt.value }}
                      </option>
                    </select>
                  </template>
                  <template v-else>
                    <label class="schema-label">{{ field.label }}</label>
                    <div class="pwd-wrap">
                      <input
                        class="mono"
                        :type="
                          field.type === 'password' && !pwdVisible[p.id + ':' + field.key]
                            ? 'password'
                            : 'text'
                        "
                        :placeholder="field.placeholder ?? ''"
                        :value="String(configValue(p, field.key) ?? '')"
                        @input="
                          setConfigValue(
                            p,
                            field.key,
                            ($event.target as HTMLInputElement).value,
                          )
                        "
                      />
                      <!-- v0.7.0 v2：file 设置项支持「浏览…」回填绝对路径 -->
                      <button
                        v-if="field.type === 'file'"
                        type="button"
                        class="xs"
                        :title="
                          field.file_filters?.length
                            ? `选择文件（${field.file_filters.join(' / ')}）`
                            : '选择文件'
                        "
                        @click="browsePluginFile(p, field)"
                      >
                        浏览…
                      </button>
                      <button
                        v-if="field.type === 'password'"
                        type="button"
                        class="xs"
                        @click="
                          pwdVisible[p.id + ':' + field.key] =
                            !pwdVisible[p.id + ':' + field.key]
                        "
                      >
                        {{ pwdVisible[p.id + ":" + field.key] ? "隐藏" : "显示" }}
                      </button>
                    </div>
                  </template>
                </div>
              </div>
              <div class="drawer-foot">
                <span class="drawer-hint">
                  配置仅保存在本机数据库 settings 表，调用插件时通过 stdin 透传
                </span>
                <button type="button" class="xs primary" @click="savePluginConfig(p)">
                  保存插件配置
                </button>
              </div>
            </div>

            <!-- 日志抽屉 -->
            <div v-if="openDrawer[p.id] === 'log'" class="plugin-drawer open">
              <div class="log-box">{{ pluginLogs[p.id] || "暂无执行记录" }}</div>
            </div>
          </div>

          <div v-if="plugins.length === 0" class="faint" style="padding: 8px 2px">
            未发现插件：将插件文件夹放入 SakuPlugin/ 后点击「重新扫描」。
          </div>
        </div>
      </div>
    </div>

    <div v-else-if="tab === 'blocklist'">
      <div class="section">
        <h3>黑名单</h3>
        <div class="faint" style="margin-bottom: 12px; line-height: 1.8">
          删除的档案与版本会保留在这里，避免下次扫描重复判定。<br />
          取消拉黑会<strong>立即恢复</strong>（档案 → 主页；版本 → 所属档案），不必等下一次扫描。<br />
          但已丢弃的手填数据（名称 / 编号 / 封面 / 版本配置）不会恢复。
        </div>

        <div v-for="g in blockGroups" :key="g.key" class="block-group">
          <div class="block-group-head">
            <span class="block-group-name">{{ g.key }}/</span>
            <span class="faint">{{ g.items.length }} 条</span>
          </div>
          <div v-for="row in g.items" :key="row.id" class="block-row">
            <span class="tag" :class="row.kind === 'game' ? 'ok' : ''">
              {{ row.kind === "game" ? "档案" : "版本" }}
            </span>
            <span class="mono block-path" :title="row.relative_path">
              {{ row.kind === "game" ? row.relative_path : shortVersionName(row.relative_path) }}
            </span>
            <button @click="unblock(row)">取消拉黑</button>
          </div>
        </div>

        <div v-if="blocklist.length === 0" class="faint">黑名单为空</div>
      </div>
    </div>

    <div v-else>
      <div class="section">
        <h3>关于</h3>
        <div class="kv">
          <dt>版本号</dt>
          <dd>{{ version }}</dd>
          <dt>构筑版本号</dt>
          <dd>{{ version }}</dd>
          <dt>更新检查</dt>
          <dd>
            <div class="update-check-row">
              <button type="button" class="sm" :disabled="updateChecking" @click="checkAppUpdate">
                {{ updateChecking ? "检查中…" : "检查更新" }}
              </button>
              <span v-if="updateResult" class="update-check-result">
                <template v-if="updateResult.has_update">
                  发现新版本 v{{ updateResult.latest_version }}，
                  <button type="button" class="path-link" @click="openReleasePage">
                    前往下载
                  </button>
                </template>
                <template v-else>已是最新版本（v{{ updateResult.current_version }}）</template>
              </span>
              <span v-else-if="updateError" class="update-check-error" :title="updateError">
                {{ updateError }}
              </span>
            </div>
          </dd>
          <dt>SakuGame 数据库路径</dt>
          <dd>
            <button
              v-if="appPaths"
              type="button"
              class="path-link mono"
              title="点击在文件管理器中打开并定位该文件"
              @click="openAppPath('db_path', true)"
            >
              {{ appPaths.db_path }}
            </button>
            <span v-else class="faint">获取中…</span>
          </dd>
          <dt>SakuGame 插件库路径</dt>
          <dd>
            <button
              v-if="appPaths"
              type="button"
              class="path-link mono"
              title="点击在文件管理器中打开插件库目录"
              @click="openAppPath('plugin_dir', false)"
            >
              {{ appPaths.plugin_dir }}
            </button>
            <span v-else class="faint">获取中…</span>
          </dd>
          <dt>SakuGame 运行日志路径</dt>
          <dd>
            <button
              v-if="appPaths"
              type="button"
              class="path-link mono"
              title="点击在文件管理器中打开运行日志目录"
              @click="openAppPath('log_dir', false)"
            >
              {{ appPaths.log_dir }}
            </button>
            <span v-else class="faint">获取中…</span>
          </dd>
          <dt>问题反馈</dt>
          <dd>
            <div class="update-check-row">
              <button type="button" class="sm" @click="openIssuesPage">
                前往 GitHub Issues 提交反馈
              </button>
              <span class="faint">反馈时建议附上版本号与 SakuLog 当日日志</span>
            </div>
          </dd>
          <dt>SakuGame 本地元数据路径</dt>
          <dd>
            <button
              v-if="appPaths"
              type="button"
              class="path-link mono"
              title="点击在文件管理器中打开本地元数据目录"
              @click="openAppPath('meta_dir', false)"
            >
              {{ appPaths.meta_dir }}
            </button>
            <span v-else class="faint">获取中…</span>
          </dd>
        </div>
      </div>
    </div>

    <MissingGamesDialog
      v-if="missingDialogRepo"
      :repo-id="missingDialogRepo.id"
      :repo-name="missingDialogRepo.name"
      @close="missingDialogRepo = null"
      @changed="loadRepos"
      @toast="(text, err) => emit('toast', text, err)"
    />
  </div>
</template>

<style scoped>
/* v0.7.0 v2：关于页「更新检查」行 */
.update-check-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
}

.update-check-result {
  font-size: 12px;
  color: var(--text-dim);
}

.update-check-error {
  font-size: 12px;
  color: var(--danger);
  max-width: 460px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* v0.8.0：运行环境页 */
.rtp-empty {
  margin: 12px 0;
  padding: 18px;
  border: 1px dashed var(--border);
  border-radius: 10px;
  color: var(--text-faint);
  font-size: 13px;
  text-align: center;
}
.rtp-tag {
  display: inline-block;
  margin-left: 6px;
  font-size: 11px;
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(76, 175, 125, 0.14);
  color: var(--ok);
  border: 1px solid rgba(76, 175, 125, 0.3);
  vertical-align: middle;
}
.rtp-root-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 4px;
}
.rtp-root-path {
  font-family: Consolas, "Courier New", monospace;
  font-size: 11px;
  color: var(--text-dim);
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 2px 6px;
  max-width: 520px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.rtp-list {
  display: flex;
  flex-direction: column;
  gap: 12px;
  margin-top: 12px;
}
.rtp-card {
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--bg);
  padding: 12px 14px;
}
.rtp-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-bottom: 10px;
}
.rtp-card-title {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 8px;
  min-width: 0;
}
.rtp-name {
  font-size: 14px;
  font-weight: 600;
  color: var(--text);
}
.rtp-id {
  font-size: 11px;
  color: var(--text-faint);
  font-family: Consolas, "Courier New", monospace;
}
.rtp-state {
  flex: none;
  font-size: 11px;
  padding: 2px 8px;
  border-radius: 999px;
  border: 1px solid var(--border);
}
.rtp-state.ok {
  color: var(--ok);
  background: rgba(76, 175, 125, 0.12);
  border-color: rgba(76, 175, 125, 0.32);
}
.rtp-state.warn {
  color: #e6a23c;
  background: rgba(230, 162, 60, 0.12);
  border-color: rgba(230, 162, 60, 0.35);
}
.rtp-info-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  margin-bottom: 10px;
}
.rtp-info-item {
  min-width: 0;
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 8px 10px;
  background: var(--bg-elev);
}
.rtp-info-label {
  display: block;
  font-size: 11px;
  color: var(--text-faint);
  margin-bottom: 4px;
}
.rtp-info-value {
  font-size: 12px;
  color: var(--text);
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
  min-width: 0;
}
.rtp-ok-text {
  color: var(--ok);
  font-weight: 600;
}
.rtp-warn-text {
  color: #e6a23c;
}
.rtp-muted-text {
  color: var(--text-faint);
}
.rtp-path {
  flex-basis: 100%;
  min-width: 0;
  font-size: 11px;
  color: var(--text-dim);
  word-break: break-all;
  line-height: 1.5;
  font-family: Consolas, "Courier New", monospace;
}
.rtp-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.unity-card {
  margin-top: 16px;
}
.unity-card-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.unity-card-title {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--text);
}
.unity-card-desc {
  margin-top: 4px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-faint);
}
.unity-gateway-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 12px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-dim);
}
.unity-gateway-row code {
  font-family: Consolas, "Courier New", monospace;
  color: var(--text);
  word-break: break-all;
}
.unity-dir-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
  font-size: 12px;
  color: var(--text-faint);
}
.unity-pack-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 12px;
}
.unity-pack-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 11px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-elev);
}
.unity-pack-info {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  min-width: 0;
  flex: 1;
}
.unity-pack-name {
  font-size: 13px;
  font-weight: 600;
  color: var(--text);
  word-break: break-word;
}
.unity-pack-actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: 6px;
  flex: none;
}
@media (max-width: 640px) {
  .rtp-info-grid {
    grid-template-columns: 1fr;
  }
  .unity-card-head,
  .unity-pack-row {
    flex-direction: column;
    align-items: stretch;
  }
  .unity-card-head > button {
    align-self: flex-start;
  }
  .unity-pack-actions {
    justify-content: flex-start;
  }
}
</style>
