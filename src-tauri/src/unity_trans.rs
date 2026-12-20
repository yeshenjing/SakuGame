//! Unity 游戏自动汉化（BepInEx + XUnity.AutoTranslator）：
//! 游戏画像探测、便携插件包管理、清单式无痕装卸与常驻本地 HTTP 翻译网关。

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::error::{AppError, AppResult};

/// 翻译网关首选监听端口。
const DEFAULT_GATEWAY_PORT: u16 = 17654;
/// 翻译网关最大并发连接数。
const MAX_GATEWAY_CONCURRENCY: usize = 12;
/// 进程内翻译热缓存的最大条目数。
const CACHE_MAX_ENTRIES: usize = 20_000;

/// SakuGame 安装清单所在目录（相对游戏根目录）。
const MANIFEST_DIR: &str = ".saku";
/// SakuGame 安装清单文件名。
const MANIFEST_FILE: &str = "unity_trans_manifest.json";

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnityPluginPackInfo {
    pub id: String,
    pub label: String,
    pub runtime: String,
    pub arch: String,
    pub kind: String,
    pub filename: String,
    pub download_url: String,
    pub installed: bool,
    pub file_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnityPluginsStatus {
    pub plugins_dir: String,
    pub packs: Vec<UnityPluginPackInfo>,
    pub gateway_url: String,
    pub gateway_running: bool,
    pub gateway_requests: u64,
    pub gateway_cache_hits: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnityGameProfile {
    pub is_unity: bool,
    pub game_root: String,
    pub runtime: String,
    pub arch: String,
    pub has_bepinex: bool,
    pub has_auto_translator: bool,
    pub has_reipatcher: bool,
    pub managed_by_saku: bool,
    pub installed: bool,
    pub required_pack_ids: Vec<String>,
    pub missing_pack_ids: Vec<String>,
    pub source_lang: String,
    pub override_font_zh: bool,
    pub cached_translation_count: usize,
    pub translation_dir: String,
    pub gateway_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UnityInstallOptions {
    pub source_lang: Option<String>,
    pub override_font_zh: Option<bool>,
}

/// 清单式无痕安装记录：只删除这里登记的文件。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct UnityManifest {
    #[serde(default)]
    created_files: Vec<String>,
    #[serde(default)]
    incremental_mode: bool,
    #[serde(default)]
    installed_at: String,
}

// ---------------------------------------------------------------------------
// 便携插件包目录
// ---------------------------------------------------------------------------

struct PackDef {
    id: &'static str,
    label: &'static str,
    runtime: &'static str,
    arch: &'static str,
    kind: &'static str,
    filename: &'static str,
    download_url: &'static str,
}

static PLUGIN_PACKS: &[PackDef] = &[
    PackDef {
        id: "bepinex5-mono-x64",
        label: "BepInEx 5.4.23.6 (Mono x64 · 支持 Unity 6)",
        runtime: "mono",
        arch: "x64",
        kind: "bepinex",
        filename: "BepInEx_win_x64_5.4.23.2.zip",
        download_url: "https://github.com/BepInEx/BepInEx/releases/download/v5.4.23.6/BepInEx_win_x64_5.4.23.6.zip",
    },
    PackDef {
        id: "bepinex5-mono-x86",
        label: "BepInEx 5.4.23.6 (Mono x86 · 支持 Unity 6)",
        runtime: "mono",
        arch: "x86",
        kind: "bepinex",
        filename: "BepInEx_win_x86_5.4.23.2.zip",
        download_url: "https://github.com/BepInEx/BepInEx/releases/download/v5.4.23.6/BepInEx_win_x86_5.4.23.6.zip",
    },
    PackDef {
        id: "bepinex6-il2cpp-x64",
        label: "BepInEx 6.0.0-be.794 (IL2CPP x64 · 支持 Unity 6)",
        runtime: "il2cpp",
        arch: "x64",
        kind: "bepinex",
        filename: "BepInEx-Unity.IL2CPP-win-x64-6.0.0-pre.2.zip",
        download_url: "https://builds.bepinex.dev/projects/bepinex_be/794/BepInEx-Unity.IL2CPP-win-x64-6.0.0-be.794%2B54792c7.zip",
    },
    PackDef {
        id: "bepinex6-il2cpp-x86",
        label: "BepInEx 6.0.0-be.794 (IL2CPP x86 · 支持 Unity 6)",
        runtime: "il2cpp",
        arch: "x86",
        kind: "bepinex",
        filename: "BepInEx-Unity.IL2CPP-win-x86-6.0.0-pre.2.zip",
        download_url: "https://builds.bepinex.dev/projects/bepinex_be/794/BepInEx-Unity.IL2CPP-win-x86-6.0.0-be.794%2B54792c7.zip",
    },
    PackDef {
        id: "xunity-mono",
        label: "XUnity.AutoTranslator 5.6.4 (Mono / BepInEx 5)",
        runtime: "mono",
        arch: "any",
        kind: "xunity",
        filename: "XUnity.AutoTranslator-BepInEx-5.4.5.zip",
        download_url: "https://github.com/bbepis/XUnity.AutoTranslator/releases/download/v5.6.4/XUnity.AutoTranslator-BepInEx-5.6.4.zip",
    },
    PackDef {
        id: "xunity-il2cpp",
        label: "XUnity.AutoTranslator 5.6.4 (IL2CPP / BepInEx 6)",
        runtime: "il2cpp",
        arch: "any",
        kind: "xunity",
        filename: "XUnity.AutoTranslator-BepInEx-IL2CPP-5.4.5.zip",
        download_url: "https://github.com/bbepis/XUnity.AutoTranslator/releases/download/v5.6.4/XUnity.AutoTranslator-BepInEx-IL2CPP-5.6.4.zip",
    },
];

fn find_pack(pack_id: &str) -> Option<&'static PackDef> {
    PLUGIN_PACKS.iter().find(|pack| pack.id == pack_id)
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 便携盘是否可挂载为 `Z:\`（启动脚本会把盘符根目录 subst 到 Z:）。
fn z_root_available() -> bool {
    #[cfg(windows)]
    {
        Path::new("Z:\\portable.flag").is_file() || Path::new("Z:\\SakuData").is_dir()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 与 `runtime_env.rs` 一致的运行库根目录解析：便携模式（且有 Z: 盘）落在
/// `Z:\SakuRuntime`，其余情况落在 `<exe_dir>/SakuRuntime`。
fn runtime_root_dir() -> PathBuf {
    let exe_dir = exe_dir();
    let mut portable_mode = exe_dir.join(crate::PORTABLE_FLAG).is_file();
    #[cfg(windows)]
    {
        if !portable_mode && Path::new("Z:\\portable.flag").is_file() {
            portable_mode = true;
        }
    }
    if portable_mode && z_root_available() {
        PathBuf::from("Z:\\SakuRuntime")
    } else {
        exe_dir.join("SakuRuntime")
    }
}

/// 便携插件包目录：`<runtime_root>/UnityPlugins`。
pub fn unity_plugins_dir() -> PathBuf {
    runtime_root_dir().join("UnityPlugins")
}

fn pack_info(def: &PackDef, plugins_dir: &Path) -> UnityPluginPackInfo {
    let path = plugins_dir.join(def.filename);
    let (installed, file_size) = match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => (true, meta.len()),
        _ => (false, 0),
    };
    UnityPluginPackInfo {
        id: def.id.to_string(),
        label: def.label.to_string(),
        runtime: def.runtime.to_string(),
        arch: def.arch.to_string(),
        kind: def.kind.to_string(),
        filename: def.filename.to_string(),
        download_url: def.download_url.to_string(),
        installed,
        file_size,
    }
}

/// 汇总 6 个官方插件包的本地安装状态与网关统计。
pub fn get_plugins_status(gateway: &UnityTranslateGateway) -> UnityPluginsStatus {
    let plugins_dir = unity_plugins_dir();
    let packs = PLUGIN_PACKS
        .iter()
        .map(|def| pack_info(def, &plugins_dir))
        .collect();
    let (running, url, requests, cache_hits) = gateway.stats();
    UnityPluginsStatus {
        plugins_dir: plugins_dir.to_string_lossy().to_string(),
        packs,
        gateway_url: url,
        gateway_running: running,
        gateway_requests: requests,
        gateway_cache_hits: cache_hits,
    }
}

fn rename_replace(part: &Path, target: &Path) -> AppResult<()> {
    match fs::rename(part, target) {
        Ok(()) => Ok(()),
        Err(first_error) => {
            if target.exists() {
                let _ = fs::remove_file(target);
                fs::rename(part, target).map_err(AppError::Io)
            } else {
                Err(AppError::Io(first_error))
            }
        }
    }
}

fn validate_zip_file(path: &Path) -> AppResult<()> {
    let file = fs::File::open(path)?;
    let archive = zip::ZipArchive::new(file).map_err(|error| {
        AppError::InvalidInput(format!("无效的 zip 文件（{}）：{error}", path.display()))
    })?;
    if archive.len() == 0 {
        return Err(AppError::InvalidInput(format!(
            "zip 文件为空（{}）",
            path.display()
        )));
    }
    Ok(())
}

/// 从 GitHub Release 下载官方插件包到便携目录。
///
/// 先写入 `.part` 临时文件，校验非空且以 `PK` 开头后再原子重命名为目标 zip；
/// 任何一步失败都会清理 `.part`。
pub fn download_plugin_pack(pack_id: &str) -> AppResult<UnityPluginPackInfo> {
    let def = find_pack(pack_id)
        .ok_or_else(|| AppError::InvalidInput(format!("未知的 Unity 插件包：{pack_id}")))?;
    let plugins_dir = unity_plugins_dir();
    fs::create_dir_all(&plugins_dir)?;
    let target = plugins_dir.join(def.filename);
    let part = plugins_dir.join(format!("{}.part", def.filename));
    let _ = fs::remove_file(&part);

    let result = (|| -> AppResult<()> {
        let client = reqwest::blocking::Client::builder()
            .user_agent("SakuGame (+https://github.com/yeonalbus/SakuGame)")
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|error| AppError::Network(format!("创建下载客户端失败：{error}")))?;
        let mut response = client
            .get(def.download_url)
            .send()
            .map_err(|error| AppError::Network(format!("下载 {} 失败：{error}", def.filename)))?;
        if !response.status().is_success() {
            return Err(AppError::Network(format!(
                "下载 {} 失败：HTTP {}",
                def.filename,
                response.status()
            )));
        }
        let mut file = fs::File::create(&part)?;
        std::io::copy(&mut response, &mut file)
            .map_err(|error| AppError::Network(format!("写入 {} 失败：{error}", def.filename)))?;
        file.flush()?;
        drop(file);

        let meta = fs::metadata(&part)?;
        if meta.len() < 2 {
            return Err(AppError::Network(format!(
                "下载的插件包为空：{}",
                def.filename
            )));
        }
        let mut head = [0u8; 2];
        let mut probe = fs::File::open(&part)?;
        probe.read_exact(&mut head)?;
        if &head != b"PK" {
            return Err(AppError::Network(format!(
                "下载的插件包不是有效的 zip：{}",
                def.filename
            )));
        }
        rename_replace(&part, &target)?;
        Ok(())
    })();

    if let Err(error) = result {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    Ok(pack_info(def, &plugins_dir))
}

/// 导入本地已有的官方插件 zip 到便携插件目录（校验有效后复制）。
pub fn import_plugin_zip(pack_id: &str, src_zip: &Path) -> AppResult<UnityPluginPackInfo> {
    let def = find_pack(pack_id)
        .ok_or_else(|| AppError::InvalidInput(format!("未知的 Unity 插件包：{pack_id}")))?;
    if !src_zip.is_file() {
        return Err(AppError::InvalidInput(format!(
            "待导入的 zip 文件不存在：{}",
            src_zip.display()
        )));
    }
    validate_zip_file(src_zip)?;

    let plugins_dir = unity_plugins_dir();
    fs::create_dir_all(&plugins_dir)?;
    let target = plugins_dir.join(def.filename);
    let part = plugins_dir.join(format!("{}.part", def.filename));
    let _ = fs::remove_file(&part);

    let result = (|| -> AppResult<()> {
        fs::copy(src_zip, &part)?;
        rename_replace(&part, &target)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    Ok(pack_info(def, &plugins_dir))
}

// ---------------------------------------------------------------------------
// Unity 游戏画像探测
// ---------------------------------------------------------------------------

fn find_file_ci(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let direct = dir.join(file_name);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry.path().is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(file_name)
        {
            return Some(entry.path());
        }
    }
    None
}

fn find_subdir_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry.path().is_dir()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        {
            return Some(entry.path());
        }
    }
    None
}

fn has_data_dir(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.path().is_dir()
            && entry
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with("_data")
    })
}

fn has_unity_marker(dir: &Path) -> bool {
    find_file_ci(dir, "UnityPlayer.dll").is_some()
        || find_file_ci(dir, "GameAssembly.dll").is_some()
        || has_data_dir(dir)
}

/// 检查 `root` 自身及 1 级子目录，找到第一个 Unity 游戏根目录。
pub fn resolve_unity_root(root: &Path) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    if has_unity_marker(root) {
        return Some(root.to_path_buf());
    }
    let mut subdirs: Vec<PathBuf> = fs::read_dir(root)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .collect();
    subdirs.sort();
    subdirs
        .into_iter()
        .find(|dir| has_unity_marker(dir))
}

/// 纯 Rust 读取 PE 头判断架构：
/// `0x3C` 偏移的 `e_lfanew` → `PE\0\0` → `Machine` u16。
pub fn detect_pe_arch(path: &Path) -> &'static str {
    let Ok(mut file) = fs::File::open(path) else {
        return "unknown";
    };
    let mut dos_header = [0u8; 64];
    if file.read_exact(&mut dos_header).is_err() {
        return "unknown";
    }
    if &dos_header[0..2] != b"MZ" {
        return "unknown";
    }
    let e_lfanew = u32::from_le_bytes([
        dos_header[0x3C],
        dos_header[0x3D],
        dos_header[0x3E],
        dos_header[0x3F],
    ]) as u64;
    if file.seek(SeekFrom::Start(e_lfanew)).is_err() {
        return "unknown";
    }
    let mut signature = [0u8; 4];
    if file.read_exact(&mut signature).is_err() || &signature != b"PE\0\0" {
        return "unknown";
    }
    let mut machine = [0u8; 2];
    if file.read_exact(&mut machine).is_err() {
        return "unknown";
    }
    match u16::from_le_bytes(machine) {
        0x8664 => "x64",
        0x014c => "x86",
        _ => "unknown",
    }
}

fn exe_has_data_dir(root: &Path, exe: &Path) -> bool {
    let Some(stem) = exe.file_stem() else {
        return false;
    };
    let data_name = format!("{}_Data", stem.to_string_lossy());
    find_subdir_ci(root, &data_name).is_some()
}

fn main_exe_candidates(root: &Path) -> Vec<PathBuf> {
    let mut exes: Vec<PathBuf> = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return exes;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !lower.ends_with(".exe") {
            continue;
        }
        if lower.starts_with("unitycrashhandler") || lower.starts_with("unins") {
            continue;
        }
        exes.push(path);
    }
    exes.sort_by(|left, right| {
        let left_has_data = exe_has_data_dir(root, left);
        let right_has_data = exe_has_data_dir(root, right);
        match (left_has_data, right_has_data) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => left.cmp(right),
        }
    });
    exes
}

fn detect_game_arch(root: &Path) -> &'static str {
    if let Some(dll) = find_file_ci(root, "UnityPlayer.dll") {
        let arch = detect_pe_arch(&dll);
        if arch != "unknown" {
            return arch;
        }
    }
    for exe in main_exe_candidates(root) {
        let arch = detect_pe_arch(&exe);
        if arch != "unknown" {
            return arch;
        }
    }
    "unknown"
}

fn required_packs_for(runtime: &str, arch: &str) -> Vec<String> {
    let (bepinex, xunity) = match (runtime, arch) {
        ("mono", "x64") => ("bepinex5-mono-x64", "xunity-mono"),
        ("mono", "x86") => ("bepinex5-mono-x86", "xunity-mono"),
        ("il2cpp", "x64") => ("bepinex6-il2cpp-x64", "xunity-il2cpp"),
        ("il2cpp", "x86") => ("bepinex6-il2cpp-x86", "xunity-il2cpp"),
        _ => return Vec::new(),
    };
    vec![bepinex.to_string(), xunity.to_string()]
}

fn manifest_path(root: &Path) -> PathBuf {
    root.join(MANIFEST_DIR).join(MANIFEST_FILE)
}

fn config_path(root: &Path) -> PathBuf {
    root.join("BepInEx")
        .join("config")
        .join("AutoTranslatorConfig.ini")
}

fn zh_translation_dir(root: &Path) -> PathBuf {
    root.join("BepInEx").join("Translation").join("zh-CN")
}

fn translation_cache_path(root: &Path) -> PathBuf {
    zh_translation_dir(root)
        .join("Text")
        .join("_AutoGeneratedTranslations.txt")
}

/// 按 XUnity 规则找到首个未转义的 `=`，返回 (原文, 译文) 原始片段。
fn split_xunity_pair(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'=' => return Some((&line[..i], &line[i + 1..])),
            _ => i += 1,
        }
    }
    None
}

/// 清理 `_AutoGeneratedTranslations.txt` 中「原文=原文」的透传条目，
/// 以便修正源语言或网关透传规则后，XUnity 会重新请求翻译。返回清理条数。
fn prune_identity_translations(root: &Path) -> usize {
    let path = translation_cache_path(root);
    let Ok(bytes) = fs::read(&path) else {
        return 0;
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut removed = 0usize;
    let kept: Vec<&str> = text
        .lines()
        .filter(|raw| {
            let line = raw.trim_start_matches('\u{feff}');
            match split_xunity_pair(line) {
                Some((src, dst)) if !src.trim().is_empty() && src == dst => {
                    removed += 1;
                    false
                }
                _ => true,
            }
        })
        .collect();
    if removed > 0 {
        let mut out = kept.join(newline);
        if !out.is_empty() {
            out.push_str(newline);
        }
        let _ = fs::write(&path, out);
    }
    removed
}

fn count_translation_cache(root: &Path) -> usize {
    let Ok(bytes) = fs::read(translation_cache_path(root)) else {
        return 0;
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    text.lines()
        .filter(|raw| {
            let line = raw.trim();
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with(';')
                && line.contains('=')
        })
        .count()
}

fn has_active_bepinex_loader(game_root: &Path) -> bool {
    let has_doorstop = find_file_ci(game_root, "winhttp.dll").is_some()
        || find_file_ci(game_root, "doorstop_config.ini").is_some();
    if !has_doorstop {
        return false;
    }
    let core_dir = game_root.join("BepInEx").join("core");
    if !core_dir.is_dir() {
        return false;
    }
    fs::read_dir(&core_dir)
        .ok()
        .map(|entries| {
            entries.flatten().any(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                name.starts_with("bepinex") && name.ends_with(".dll")
            })
        })
        .unwrap_or(false)
}

fn detect_auto_translator(root: &Path, bepinex_dir: &Path) -> bool {
    if bepinex_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(bepinex_dir.join("plugins")) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("xunity") || name.contains("autotranslator") {
                    return true;
                }
            }
        }
        if bepinex_dir
            .join("config")
            .join("AutoTranslatorConfig.ini")
            .is_file()
        {
            return true;
        }
    }
    root.join("AutoTranslator").is_dir() || root.join("AutoTranslatorConfig.ini").is_file()
}

fn trim_ini_value(value: &str) -> String {
    value.trim().trim_matches('"').trim().to_string()
}

/// 读取 INI 中指定 section 的 key（section / key 大小写不敏感）。
fn read_ini_value(content: &str, section: &str, key: &str) -> Option<String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut current_section = String::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.len() >= 2 && line.starts_with('[') && line.ends_with(']') {
            current_section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if !current_section.eq_ignore_ascii_case(section) {
            continue;
        }
        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        if raw_key.trim().eq_ignore_ascii_case(key) {
            return Some(raw_value.trim().to_string());
        }
    }
    None
}

/// 探测 Unity 游戏画像。`root` 可以是游戏根目录或其上级目录（会自动下探 1 级）。
pub fn inspect_game(root: &Path, gateway: &UnityTranslateGateway) -> AppResult<UnityGameProfile> {
    inspect_game_with_plugins_dir(root, gateway, &unity_plugins_dir())
}

fn inspect_game_with_plugins_dir(
    root: &Path,
    gateway: &UnityTranslateGateway,
    plugins_dir: &Path,
) -> AppResult<UnityGameProfile> {
    let game_root = resolve_unity_root(root).unwrap_or_else(|| root.to_path_buf());
    let is_unity = game_root.is_dir() && has_unity_marker(&game_root);
    let runtime = if !is_unity {
        "unknown"
    } else if find_file_ci(&game_root, "GameAssembly.dll").is_some() {
        "il2cpp"
    } else {
        "mono"
    };
    let arch = if is_unity {
        detect_game_arch(&game_root)
    } else {
        "unknown"
    };

    let bepinex_dir = game_root.join("BepInEx");
    let has_bepinex = has_active_bepinex_loader(&game_root);
    let auto_translator = detect_auto_translator(&game_root, &bepinex_dir);
    let has_reipatcher = game_root.join("ReiPatcher").is_dir()
        || find_file_ci(&game_root, "ReiPatcher.exe").is_some();
    let managed_by_saku = manifest_path(&game_root).is_file();
    let installed = is_unity && has_bepinex && auto_translator;

    let config = fs::read_to_string(config_path(&game_root)).ok();
    let source_lang = config
        .as_deref()
        .and_then(|text| read_ini_value(text, "General", "FromLanguage"))
        .map(|value| trim_ini_value(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    let override_font_zh = config
        .as_deref()
        .map(|text| {
            let has_ugui = read_ini_value(text, "Behaviour", "OverrideFont")
                .map(|value| !trim_ini_value(&value).is_empty())
                .unwrap_or(false);
            let has_tmp = read_ini_value(text, "Behaviour", "FallbackFontTextMeshPro")
                .map(|value| !trim_ini_value(&value).is_empty())
                .unwrap_or(false);
            has_ugui || has_tmp
        })
        .unwrap_or(false);

    let required_pack_ids = required_packs_for(runtime, arch);
    let missing_pack_ids: Vec<String> = required_pack_ids
        .iter()
        .filter(|pack_id| match find_pack(pack_id.as_str()) {
            Some(def) => !plugins_dir.join(def.filename).is_file(),
            None => true,
        })
        .cloned()
        .collect();
    let cached_translation_count = count_translation_cache(&game_root);

    Ok(UnityGameProfile {
        is_unity,
        game_root: game_root.to_string_lossy().to_string(),
        runtime: runtime.to_string(),
        arch: arch.to_string(),
        has_bepinex,
        has_auto_translator: auto_translator,
        has_reipatcher,
        managed_by_saku,
        installed,
        required_pack_ids,
        missing_pack_ids,
        source_lang,
        override_font_zh,
        cached_translation_count,
        translation_dir: zh_translation_dir(&game_root).to_string_lossy().to_string(),
        gateway_url: gateway.translate_url(),
    })
}

// ---------------------------------------------------------------------------
// 清单式无痕安装 / 配置更新 / 卸载
// ---------------------------------------------------------------------------

/// 把 zip 内的相对路径安全化：拒绝 `..`、绝对路径、盘符与 ADS。
fn safe_zip_rel_path(name: &str) -> Option<PathBuf> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".."
            || segment.contains(':')
            || segment
                .trim_end_matches(|c| c == ' ' || c == '.')
                .is_empty()
        {
            return None;
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn push_created_file(files: &mut Vec<String>, rel: &str) {
    if !files.iter().any(|existing| existing == rel) {
        files.push(rel.to_string());
    }
}

fn load_manifest(root: &Path) -> AppResult<Option<UnityManifest>> {
    let path = manifest_path(root);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        AppError::Internal(format!(
            "读取 Unity 翻译安装清单失败（{}）：{error}",
            path.display()
        ))
    })?;
    let manifest = serde_json::from_str::<UnityManifest>(&text).map_err(|error| {
        AppError::Internal(format!(
            "解析 Unity 翻译安装清单失败（{}）：{error}",
            path.display()
        ))
    })?;
    Ok(Some(manifest))
}

fn save_manifest(root: &Path, manifest: &UnityManifest) -> AppResult<()> {
    let path = manifest_path(root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(manifest)
        .map_err(|error| AppError::Internal(format!("序列化 Unity 翻译安装清单失败：{error}")))?;
    fs::write(&path, text)?;
    Ok(())
}

/// 解压单个插件包到游戏根目录。
///
/// - 仅登记本次真正新建的文件到 `created_files`；
/// - `incremental == true` 时跳过所有已存在的文件；
/// - 非增量模式下，已存在且不属于本清单的外部文件同样跳过，避免误覆盖；
/// - 目录条目直接忽略，目录按需由文件父路径创建，避免产生空目录。
fn extract_pack(
    root: &Path,
    zip_path: &Path,
    incremental: bool,
    created_files: &mut Vec<String>,
) -> AppResult<()> {
    let file = fs::File::open(zip_path).map_err(|error| {
        AppError::InvalidInput(format!("无法打开插件包 {}：{error}", zip_path.display()))
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| {
        AppError::InvalidInput(format!("无效的插件包 zip {}：{error}", zip_path.display()))
    })?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            AppError::InvalidInput(format!("读取插件包 {} 失败：{error}", zip_path.display()))
        })?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        let Some(rel) = safe_zip_rel_path(&name) else {
            return Err(AppError::InvalidInput(format!(
                "插件包 {} 包含不安全的路径：{name}",
                zip_path.display()
            )));
        };
        let target = root.join(&rel);
        let rel_text = rel.to_string_lossy().replace('\\', "/");
        if target.exists() {
            if incremental || !created_files.iter().any(|file| file == &rel_text) {
                continue;
            }
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&target)?;
        push_created_file(created_files, &rel_text);
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
    }
    Ok(())
}

fn detect_unity_major_version(game_root: &Path) -> Option<u32> {
    let entries = fs::read_dir(game_root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.ends_with("_data") {
            continue;
        }
        for candidate in ["globalgamemanagers", "data.unity3d", "mainData"] {
            let file = path.join(candidate);
            let Ok(mut f) = fs::File::open(&file) else {
                continue;
            };
            let mut buf = [0u8; 256];
            let Ok(n) = f.read(&mut buf) else {
                continue;
            };
            let text = String::from_utf8_lossy(&buf[..n]);
            for token in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
                if let Some((major_str, rest)) = token.split_once('.') {
                    if rest.contains('.') && (rest.contains('f') || rest.contains('p') || rest.contains('b')) {
                        if let Ok(major) = major_str.parse::<u32>() {
                            if (5..=9999).contains(&major) {
                                return Some(major);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn pick_tmp_fallback_font(plugins_dir: &Path, major: Option<u32>) -> Option<(String, PathBuf)> {
    let fonts_dir = plugins_dir.join("TMP_Fonts");
    if !fonts_dir.is_dir() {
        return None;
    }
    let candidates: &[&str] = match major {
        Some(m) if m >= 6000 => &["arialuni_sdf_u6000", "arialuni_sdf_u2022"],
        Some(2022) => &["arialuni_sdf_u2022", "arialuni_sdf_u2021"],
        Some(2021) => &["arialuni_sdf_u2021", "arialuni_sdf_u2022", "arialuni_sdf_u2019"],
        Some(2019 | 2020) => &["arialuni_sdf_u2019", "arialuni_sdf_u2018"],
        Some(2018) => &["arialuni_sdf_u2018", "arialuni_sdf_u2019"],
        Some(_) => &["arialuni_sdf-u55to2017", "arialuni_sdf_u2018"],
        None => &["arialuni_sdf_u2022", "arialuni_sdf_u2019", "arialuni_sdf_u6000"],
    };
    for name in candidates {
        let p = fonts_dir.join(name);
        if p.is_file() {
            return Some(((*name).to_string(), p));
        }
    }
    None
}

fn deploy_tmp_fallback_font(
    game_root: &Path,
    plugins_dir: &Path,
    manifest: Option<&mut UnityManifest>,
) -> Option<String> {
    let major = detect_unity_major_version(game_root);
    let (font_name, src_path) = pick_tmp_fallback_font(plugins_dir, major)?;
    let dst_path = game_root.join(&font_name);
    let existed = dst_path.is_file();
    if !existed {
        if fs::hard_link(&src_path, &dst_path).is_err() {
            fs::copy(&src_path, &dst_path).ok()?;
        }
        if let Some(m) = manifest {
            push_created_file(&mut m.created_files, &font_name);
        }
    }
    Some(font_name)
}

fn build_config_updates(
    source_lang: &str,
    override_font_zh: bool,
    tmp_fallback_font: Option<&str>,
    gateway_url: &str,
) -> Vec<(&'static str, &'static str, String)> {
    let ugui_font = if override_font_zh && tmp_fallback_font.is_none() {
        "Microsoft YaHei".to_string()
    } else {
        String::new()
    };
    let tmp_font = if override_font_zh {
        tmp_fallback_font.unwrap_or("").to_string()
    } else {
        String::new()
    };
    vec![
        ("Service", "Endpoint", "CustomTranslate".to_string()),
        ("Service", "FallbackEndpoint", String::new()),
        ("General", "Language", "zh-CN".to_string()),
        ("General", "FromLanguage", source_lang.to_string()),
        ("Custom", "Url", gateway_url.to_string()),
        ("Custom", "EnableShortDelay", "True".to_string()),
        ("Custom", "DisableSpamChecks", "True".to_string()),
        (
            "Behaviour",
            "MaxCharactersPerTranslation",
            "500".to_string(),
        ),
        ("Behaviour", "OverrideFont", ugui_font),
        ("Behaviour", "FallbackFontTextMeshPro", tmp_font),
        (
            "Behaviour",
            "OutputFile",
            "Translation\\{Lang}\\Text\\_AutoGeneratedTranslations.txt".to_string(),
        ),
    ]
}

/// 原地更新 INI 文本：替换/补全指定 section 的 key，其余行（注释、用户手改项、顺序）
/// 原样保留。返回更新后的完整文本。
fn update_config_text(existing: &str, updates: &[(&str, &str, String)]) -> String {
    let existing = existing.strip_prefix('\u{feff}').unwrap_or(existing);
    let newline = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = existing.lines().map(|line| line.to_string()).collect();
    let mut used = vec![false; updates.len()];
    let mut current_section = String::new();

    for line in lines.iter_mut() {
        let trimmed = line.trim();
        if trimmed.len() >= 2 && trimmed.starts_with('[') && trimmed.ends_with(']') {
            current_section = trimmed[1..trimmed.len() - 1].trim().to_string();
            continue;
        }
        if trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_key, _)) = trimmed.split_once('=') else {
            continue;
        };
        let key = raw_key.trim().to_string();
        let mut updated_line: Option<String> = None;
        for (index, (section, update_key, value)) in updates.iter().enumerate() {
            if current_section.eq_ignore_ascii_case(section)
                && key.eq_ignore_ascii_case(update_key)
            {
                updated_line = Some(format!("{}={}", update_key, value));
                used[index] = true;
            }
        }
        if let Some(new_line) = updated_line {
            *line = new_line;
        }
    }

    for (index, (section, update_key, value)) in updates.iter().enumerate() {
        if used[index] {
            continue;
        }
        let header_index = lines.iter().position(|line| {
            let trimmed = line.trim();
            trimmed.len() >= 2
                && trimmed.starts_with('[')
                && trimmed.ends_with(']')
                && trimmed[1..trimmed.len() - 1]
                    .trim()
                    .eq_ignore_ascii_case(section)
        });
        match header_index {
            Some(header) => {
                let mut insert_at = header + 1;
                while insert_at < lines.len() {
                    let trimmed = lines[insert_at].trim();
                    if trimmed.starts_with('[') && trimmed.ends_with(']') {
                        break;
                    }
                    insert_at += 1;
                }
                lines.insert(insert_at, format!("{}={}", update_key, value));
            }
            None => {
                if !lines.is_empty()
                    && !lines
                        .last()
                        .map(|line| line.trim().is_empty())
                        .unwrap_or(false)
                {
                    lines.push(String::new());
                }
                lines.push(format!("[{section}]"));
                lines.push(format!("{}={}", update_key, value));
            }
        }
    }

    let mut text = lines.join(newline);
    if !text.is_empty() {
        text.push_str(newline);
    }
    text
}

fn write_install_config(
    game_root: &Path,
    plugins_dir: &Path,
    manifest: &mut UnityManifest,
    source_lang: &str,
    override_font_zh: bool,
    gateway_url: &str,
) -> AppResult<()> {
    let path = config_path(game_root);
    let existed = path.is_file();
    let existing = if existed {
        fs::read_to_string(&path).ok()
    } else {
        None
    };
    let tmp_font = if override_font_zh {
        deploy_tmp_fallback_font(game_root, plugins_dir, Some(manifest))
    } else {
        None
    };
    let updates = build_config_updates(
        source_lang,
        override_font_zh,
        tmp_font.as_deref(),
        gateway_url,
    );
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = update_config_text(existing.as_deref().unwrap_or(""), &updates);
    fs::write(&path, text)?;
    if !existed {
        if let Ok(rel) = path.strip_prefix(game_root) {
            push_created_file(
                &mut manifest.created_files,
                &rel.to_string_lossy().replace('\\', "/"),
            );
        }
    }
    Ok(())
}

/// 安装 / 更新翻译插件。
///
/// - 校验必需插件包已存在于便携目录；
/// - 预存 BepInEx 且无 Saku manifest 时进入增量模式：不解压 BepInEx 框架包，
///   只解压 `xunity-*` 并跳过已存在的旧文件；
/// - 只把本次新建的文件记入 `.saku/unity_trans_manifest.json`。
pub fn install_translator(
    root: &Path,
    opts: UnityInstallOptions,
    gateway: &UnityTranslateGateway,
) -> AppResult<UnityGameProfile> {
    install_translator_with_plugins_dir(root, opts, gateway, &unity_plugins_dir())
}

fn install_translator_with_plugins_dir(
    root: &Path,
    opts: UnityInstallOptions,
    gateway: &UnityTranslateGateway,
    plugins_dir: &Path,
) -> AppResult<UnityGameProfile> {
    let game_root = resolve_unity_root(root).unwrap_or_else(|| root.to_path_buf());
    if !game_root.is_dir() || !has_unity_marker(&game_root) {
        return Err(AppError::InvalidInput(format!(
            "不是有效的 Unity 游戏目录：{}",
            root.display()
        )));
    }
    let profile = inspect_game_with_plugins_dir(&game_root, gateway, plugins_dir)?;
    if profile.required_pack_ids.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "无法识别 Unity 运行时或架构（runtime={}, arch={}），无法确定所需的翻译插件包",
            profile.runtime, profile.arch
        )));
    }
    for pack_id in &profile.required_pack_ids {
        let def = find_pack(pack_id.as_str())
            .ok_or_else(|| AppError::Internal(format!("未定义的 Unity 插件包：{pack_id}")))?;
        if !plugins_dir.join(def.filename).is_file() {
            return Err(AppError::InvalidInput(format!(
                "缺少必需的 Unity 翻译插件包 {pack_id}（{}），请先下载或导入到 {}",
                def.filename,
                plugins_dir.display()
            )));
        }
    }

    let existing_manifest = load_manifest(&game_root)?;
    let incremental_mode = existing_manifest.is_none() && has_active_bepinex_loader(&game_root);
    let mut manifest = existing_manifest.unwrap_or_default();
    manifest.incremental_mode = incremental_mode;
    manifest.installed_at = chrono::Utc::now().to_rfc3339();

    let extract_result = (|| -> AppResult<()> {
        for pack_id in &profile.required_pack_ids {
            let def = find_pack(pack_id.as_str())
                .ok_or_else(|| AppError::Internal(format!("未定义的 Unity 插件包：{pack_id}")))?;
            if incremental_mode && !def.id.starts_with("xunity-") {
                continue;
            }
            extract_pack(
                &game_root,
                &plugins_dir.join(def.filename),
                incremental_mode,
                &mut manifest.created_files,
            )?;
        }
        Ok(())
    })();
    if let Err(error) = extract_result {
        // 解压中途失败时也尽量落盘已新建文件，保证之后可以无痕卸载。
        if !manifest.created_files.is_empty() {
            let _ = save_manifest(&game_root, &manifest);
        }
        return Err(error);
    }
    save_manifest(&game_root, &manifest)?;

    let source_lang = opts
        .source_lang
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("auto")
        .to_string();
    let override_font_zh = opts.override_font_zh.unwrap_or(false);
    write_install_config(
        &game_root,
        plugins_dir,
        &mut manifest,
        &source_lang,
        override_font_zh,
        &gateway.translate_url(),
    )?;
    save_manifest(&game_root, &manifest)?;
    prune_identity_translations(&game_root);

    inspect_game_with_plugins_dir(&game_root, gateway, plugins_dir)
}

/// 原地更新 `AutoTranslatorConfig.ini` 的 `FromLanguage`、`OverrideFont` 与 `Url`，
/// 其余用户手改项保持不变。
pub fn update_config(
    root: &Path,
    opts: UnityInstallOptions,
    gateway: &UnityTranslateGateway,
) -> AppResult<UnityGameProfile> {
    let game_root = resolve_unity_root(root).unwrap_or_else(|| root.to_path_buf());
    let path = config_path(&game_root);
    if !path.is_file() {
        return Err(AppError::InvalidInput(format!(
            "未找到 AutoTranslator 配置文件：{}，请先安装翻译插件",
            path.display()
        )));
    }
    let existing_text = fs::read_to_string(&path)?;
    let existing_source = read_ini_value(&existing_text, "General", "FromLanguage")
        .map(|value| trim_ini_value(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    let existing_override = read_ini_value(&existing_text, "Behaviour", "OverrideFont")
        .map(|value| !trim_ini_value(&value).is_empty())
        .unwrap_or(false)
        || read_ini_value(&existing_text, "Behaviour", "FallbackFontTextMeshPro")
            .map(|value| !trim_ini_value(&value).is_empty())
            .unwrap_or(false);

    let source_lang = opts
        .source_lang
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or(existing_source);
    let override_font_zh = opts.override_font_zh.unwrap_or(existing_override);
    let mut manifest_opt = load_manifest(&game_root).ok().flatten();
    let tmp_font = if override_font_zh {
        deploy_tmp_fallback_font(&game_root, &unity_plugins_dir(), manifest_opt.as_mut())
    } else {
        None
    };
    if let Some(ref m) = manifest_opt {
        let _ = save_manifest(&game_root, m);
    }
    let updates = vec![
        ("General", "FromLanguage", source_lang),
        (
            "Behaviour",
            "OverrideFont",
            if override_font_zh && tmp_font.is_none() {
                "Microsoft YaHei".to_string()
            } else {
                String::new()
            },
        ),
        (
            "Behaviour",
            "FallbackFontTextMeshPro",
            if override_font_zh {
                tmp_font.unwrap_or_default()
            } else {
                String::new()
            },
        ),
        ("Custom", "Url", gateway.translate_url()),
    ];
    let text = update_config_text(&existing_text, &updates);
    fs::write(&path, text)?;
    prune_identity_translations(&game_root);

    inspect_game(&game_root, gateway)
}

fn cleanup_empty_dirs(mut dir: PathBuf, root: &Path) {
    loop {
        if dir == root || !dir.starts_with(root) {
            break;
        }
        if fs::remove_dir(&dir).is_err() {
            break;
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => break,
        }
    }
}

/// 清单式无痕卸载：只删除 manifest 中登记的 `created_files`，
/// `keep_translations == true` 时保留 `BepInEx/Translation/` 下的译文文件。
pub fn uninstall_translator(
    root: &Path,
    keep_translations: bool,
    gateway: &UnityTranslateGateway,
) -> AppResult<UnityGameProfile> {
    uninstall_translator_with_plugins_dir(root, keep_translations, gateway, &unity_plugins_dir())
}

fn uninstall_translator_with_plugins_dir(
    root: &Path,
    keep_translations: bool,
    gateway: &UnityTranslateGateway,
    plugins_dir: &Path,
) -> AppResult<UnityGameProfile> {
    let game_root = resolve_unity_root(root).unwrap_or_else(|| root.to_path_buf());
    let manifest_file = manifest_path(&game_root);
    let manifest = load_manifest(&game_root)?.ok_or_else(|| {
        AppError::InvalidInput(format!(
            "未找到 SakuGame 的 Unity 翻译安装清单：{}，无法无痕卸载",
            manifest_file.display()
        ))
    })?;

    let mut touched_parents: Vec<PathBuf> = Vec::new();
    for rel in &manifest.created_files {
        let normalized = rel.replace('\\', "/");
        if keep_translations && normalized.to_ascii_lowercase().starts_with("bepinex/translation/") {
            continue;
        }
        let Some(safe_rel) = safe_zip_rel_path(rel) else {
            continue;
        };
        let target = game_root.join(&safe_rel);
        let Ok(metadata) = fs::symlink_metadata(&target) else {
            continue;
        };
        // 只删文件（或符号链接本身），绝不递归删除目录。
        if metadata.file_type().is_dir() {
            continue;
        }
        if fs::remove_file(&target).is_ok() {
            if let Some(parent) = target.parent() {
                touched_parents.push(parent.to_path_buf());
            }
        }
    }

    // 非增量模式（由 SakuGame 完整安装的 BepInEx）顺手清理 BepInEx 运行期生成的日志/缓存/interop，
    // 防止残留空壳目录导致下次重装误判，同时绝不触碰 Translation 译文目录。
    if !manifest.incremental_mode {
        let bep_dir = game_root.join("BepInEx");
        for file_rel in ["LogOutput.log", "config/BepInEx.cfg"] {
            let p = bep_dir.join(file_rel);
            if p.is_file() {
                let _ = fs::remove_file(&p);
            }
        }
        for dir_rel in ["cache", "interop", "unhollowed", "patchers"] {
            let p = bep_dir.join(dir_rel);
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            }
        }
        touched_parents.push(bep_dir.join("config"));
        touched_parents.push(bep_dir);
    }

    touched_parents.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    touched_parents.dedup();
    for parent in touched_parents {
        cleanup_empty_dirs(parent, &game_root);
    }

    // 最后删除 manifest 本身；`.saku` 空了也一并清掉。
    fs::remove_file(&manifest_file)?;
    let _ = fs::remove_dir(game_root.join(MANIFEST_DIR));

    inspect_game_with_plugins_dir(&game_root, gateway, plugins_dir)
}

// ---------------------------------------------------------------------------
// 常驻本地 HTTP 翻译网关
// ---------------------------------------------------------------------------

struct GatewayInner {
    started: AtomicBool,
    port: AtomicU16,
    requests: AtomicU64,
    cache_hits: AtomicU64,
    active: AtomicUsize,
    cache: Mutex<HashMap<(String, String, String), String>>,
    start_lock: Mutex<()>,
}

/// 本地 HTTP 翻译网关：XUnity.AutoTranslator 通过 `Url` 调用本机翻译服务。
pub struct UnityTranslateGateway {
    inner: Arc<GatewayInner>,
}

impl Default for UnityTranslateGateway {
    fn default() -> Self {
        Self::new()
    }
}

impl UnityTranslateGateway {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(GatewayInner {
                started: AtomicBool::new(false),
                port: AtomicU16::new(DEFAULT_GATEWAY_PORT),
                requests: AtomicU64::new(0),
                cache_hits: AtomicU64::new(0),
                active: AtomicUsize::new(0),
                cache: Mutex::new(HashMap::new()),
                start_lock: Mutex::new(()),
            }),
        }
    }

    /// 幂等启动网关；优先绑定 `127.0.0.1:17654`，被占用时退回随机端口。
    pub fn ensure_started(&self, db: Arc<Db>) -> AppResult<String> {
        if self.inner.started.load(Ordering::SeqCst) {
            return Ok(self.translate_url());
        }
        let _guard = self
            .inner
            .start_lock
            .lock()
            .map_err(|_| AppError::Internal("翻译网关启动锁已中毒".to_string()))?;
        if self.inner.started.load(Ordering::SeqCst) {
            return Ok(self.translate_url());
        }
        let listener = match TcpListener::bind(format!("127.0.0.1:{DEFAULT_GATEWAY_PORT}")) {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind("127.0.0.1:0")
                .map_err(|error| AppError::Internal(format!("启动本地翻译网关失败：{error}")))?,
        };
        let port = listener
            .local_addr()
            .map(|addr| addr.port())
            .map_err(|error| AppError::Internal(format!("获取本地翻译网关端口失败：{error}")))?;
        self.inner.port.store(port, Ordering::SeqCst);
        self.inner.started.store(true, Ordering::SeqCst);

        let inner = self.inner.clone();
        let spawn_result = thread::Builder::new()
            .name("saku-unity-gateway".to_string())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else {
                        continue;
                    };
                    if inner.active.load(Ordering::SeqCst) >= MAX_GATEWAY_CONCURRENCY {
                        continue;
                    }
                    inner.active.fetch_add(1, Ordering::SeqCst);
                    let connection_inner = inner.clone();
                    let connection_db = db.clone();
                    let spawn_result = thread::Builder::new()
                        .name("saku-unity-gateway-conn".to_string())
                        .spawn(move || {
                            handle_connection(stream, &connection_inner, &connection_db);
                            connection_inner.active.fetch_sub(1, Ordering::SeqCst);
                        });
                    if spawn_result.is_err() {
                        inner.active.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            });
        if let Err(error) = spawn_result {
            self.inner.started.store(false, Ordering::SeqCst);
            self.inner.port.store(0, Ordering::SeqCst);
            return Err(AppError::Internal(format!(
                "启动本地翻译网关线程失败：{error}"
            )));
        }
        Ok(self.translate_url())
    }

    /// 返回网关翻译端点 `http://127.0.0.1:{port}/translate`。
    pub fn translate_url(&self) -> String {
        let port = self.inner.port.load(Ordering::SeqCst);
        format!("http://127.0.0.1:{port}/translate")
    }

    /// 返回 `(running, url, requests, cache_hits)`。
    pub fn stats(&self) -> (bool, String, u64, u64) {
        let running = self.inner.started.load(Ordering::SeqCst)
            && self.inner.port.load(Ordering::SeqCst) != 0;
        (
            running,
            self.translate_url(),
            self.inner.requests.load(Ordering::SeqCst),
            self.inner.cache_hits.load(Ordering::SeqCst),
        )
    }
}

fn decode_query_component(raw: &str) -> String {
    let raw = raw.replace('+', " ");
    urlencoding::decode(&raw)
        .map(|decoded| decoded.into_owned())
        .unwrap_or(raw)
}

/// 解析 URL query 为键值对（百分号解码，`+` 视为空格）。
pub fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut params = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        if raw_key.is_empty() {
            continue;
        }
        params.insert(
            decode_query_component(raw_key),
            decode_query_component(raw_value),
        );
    }
    params
}

fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let body_bytes = body.as_bytes();
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body_bytes);
    let _ = stream.flush();
}

fn handle_connection(mut stream: TcpStream, inner: &GatewayInner, db: &Arc<Db>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut request_line = String::new();
    {
        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        if reader.read_line(&mut request_line).is_err() {
            return;
        }
        if request_line.len() > 16 * 1024 {
            return;
        }
        let mut header_line = String::new();
        let mut header_bytes = request_line.len();
        loop {
            header_line.clear();
            match reader.read_line(&mut header_line) {
                Ok(0) => break,
                Ok(read) => {
                    header_bytes += read;
                    if header_bytes > 64 * 1024 {
                        return;
                    }
                    if header_line == "\r\n" || header_line == "\n" {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }

    let request_line = request_line.trim();
    let mut parts = request_line.split_whitespace();
    let Some(method) = parts.next() else {
        return;
    };
    let Some(target) = parts.next() else {
        return;
    };
    if method != "GET" {
        write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "only GET is supported",
        );
        return;
    }
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    };
    match path {
        "/health" => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            "{\"ok\":true}",
        ),
        "/translate" => {
            let params = parse_query_params(query);
            let from = params
                .get("from")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .unwrap_or("auto")
                .to_string();
            let to = params
                .get("to")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .unwrap_or("zh-CN")
                .to_string();
            let text = params.get("text").cloned().unwrap_or_default();
            inner.requests.fetch_add(1, Ordering::SeqCst);
            if text.is_empty() {
                write_response(&mut stream, "200 OK", "text/plain; charset=utf-8", "");
                return;
            }
            let key = (from.clone(), to.clone(), text.clone());
            let cached = {
                let cache = inner.cache.lock().unwrap_or_else(|error| error.into_inner());
                cache.get(&key).cloned()
            };
            if let Some(translated) = cached {
                inner.cache_hits.fetch_add(1, Ordering::SeqCst);
                write_response(
                    &mut stream,
                    "200 OK",
                    "text/plain; charset=utf-8",
                    &translated,
                );
                return;
            }
            match crate::translation::translate_live_text(db.as_ref(), &text, &from, &to) {
                Ok(translated) => {
                    {
                        let mut cache = inner.cache.lock().unwrap_or_else(|error| error.into_inner());
                        if cache.len() >= CACHE_MAX_ENTRIES {
                            cache.clear();
                        }
                        cache.insert(key, translated.clone());
                    }
                    write_response(
                        &mut stream,
                        "200 OK",
                        "text/plain; charset=utf-8",
                        &translated,
                    );
                }
                Err(error) => {
                    let message = format!("translation failed: {error}");
                    write_response(
                        &mut stream,
                        "500 Internal Server Error",
                        "text/plain; charset=utf-8",
                        &message,
                    );
                }
            }
        }
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found",
        ),
    }
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "saku_unity_trans_{tag}_{}_{nanos}",
            std::process::id()
        ))
    }

    fn write_fake_pe(path: &Path, machine: u16) {
        let mut bytes = vec![0u8; 0x40];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        bytes[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        bytes.extend_from_slice(b"PE\0\0");
        bytes.extend_from_slice(&machine.to_le_bytes());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, bytes) in entries {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    fn write_mono_game(root: &Path, exe_name: &str) {
        fs::create_dir_all(root.join(format!("{exe_name}_Data"))).unwrap();
        write_fake_pe(&root.join(format!("{exe_name}.exe")), 0x8664);
    }

    #[test]
    fn detects_pe_architecture_from_headers() {
        let base = unique_temp_dir("pe");
        let x64 = base.join("x64.dll");
        let x86 = base.join("x86.dll");
        let other = base.join("arm.dll");
        let not_pe = base.join("readme.txt");
        write_fake_pe(&x64, 0x8664);
        write_fake_pe(&x86, 0x014c);
        write_fake_pe(&other, 0xAA64);
        fs::write(&not_pe, b"not a pe").unwrap();

        assert_eq!(detect_pe_arch(&x64), "x64");
        assert_eq!(detect_pe_arch(&x86), "x86");
        assert_eq!(detect_pe_arch(&other), "unknown");
        assert_eq!(detect_pe_arch(&not_pe), "unknown");
        assert_eq!(detect_pe_arch(&base.join("missing.dll")), "unknown");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn inspects_mono_and_il2cpp_unity_games() {
        let base = unique_temp_dir("inspect");
        let plugins = base.join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        let gateway = UnityTranslateGateway::new();

        let mono = base.join("mono_game");
        write_mono_game(&mono, "MonoGame");
        let profile = inspect_game_with_plugins_dir(&mono, &gateway, &plugins).unwrap();
        assert!(profile.is_unity);
        assert_eq!(profile.runtime, "mono");
        assert_eq!(profile.arch, "x64");
        assert_eq!(
            profile.required_pack_ids,
            vec![
                "bepinex5-mono-x64".to_string(),
                "xunity-mono".to_string()
            ]
        );
        assert_eq!(profile.missing_pack_ids, profile.required_pack_ids);
        assert_eq!(profile.source_lang, "auto");
        assert!(!profile.installed);

        fs::write(plugins.join("BepInEx_win_x64_5.4.23.2.zip"), b"PK").unwrap();
        fs::write(plugins.join("XUnity.AutoTranslator-BepInEx-5.4.5.zip"), b"PK").unwrap();
        let profile_with_packs = inspect_game_with_plugins_dir(&mono, &gateway, &plugins).unwrap();
        assert!(profile_with_packs.missing_pack_ids.is_empty());

        let il2cpp = base.join("il2cpp_game");
        fs::create_dir_all(il2cpp.join("IL2CPPGame_Data")).unwrap();
        write_fake_pe(&il2cpp.join("UnityPlayer.dll"), 0x8664);
        write_fake_pe(&il2cpp.join("GameAssembly.dll"), 0x8664);
        let il2cpp_profile = inspect_game_with_plugins_dir(&il2cpp, &gateway, &plugins).unwrap();
        assert!(il2cpp_profile.is_unity);
        assert_eq!(il2cpp_profile.runtime, "il2cpp");
        assert_eq!(il2cpp_profile.arch, "x64");
        assert_eq!(
            il2cpp_profile.required_pack_ids,
            vec![
                "bepinex6-il2cpp-x64".to_string(),
                "xunity-il2cpp".to_string()
            ]
        );
        assert!(il2cpp_profile
            .missing_pack_ids
            .contains(&"bepinex6-il2cpp-x64".to_string()));

        // resolve_unity_root：支持 1 级子目录
        let parent = base.join("library");
        fs::create_dir_all(&parent).unwrap();
        assert!(resolve_unity_root(&parent).is_none());
        let nested = parent.join("nested");
        write_mono_game(&nested, "Nested");
        assert_eq!(resolve_unity_root(&parent), Some(nested));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn installs_cleanly_and_uninstalls_keeping_translations() {
        let base = unique_temp_dir("install_clean");
        let plugins = base.join("plugins");
        let root = base.join("game");
        write_mono_game(&root, "CleanGame");
        fs::write(root.join("external.txt"), b"keep me").unwrap();
        fs::create_dir_all(root.join("UserMods")).unwrap();
        fs::write(root.join("UserMods").join("keep.dll"), b"external mod").unwrap();

        write_zip(
            &plugins.join("BepInEx_win_x64_5.4.23.2.zip"),
            &[
                ("winhttp.dll", b"bepinex winhttp"),
                ("doorstop_config.ini", b"[UnityDoorstop]\r\nenabled=true\r\n"),
                ("BepInEx/core/BepInEx.dll", b"bepinex core"),
            ],
        );
        write_zip(
            &plugins.join("XUnity.AutoTranslator-BepInEx-5.4.5.zip"),
            &[
                (
                    "BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.Core.dll",
                    b"xunity core",
                ),
                (
                    "BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.BepInEx.dll",
                    b"xunity bepinex",
                ),
                (
                    "BepInEx/config/AutoTranslatorConfig.ini",
                    b"[General]\r\nLanguage=ja\r\nUserSetting=keep\r\n",
                ),
            ],
        );

        let gateway = UnityTranslateGateway::new();
        let profile = install_translator_with_plugins_dir(
            &root,
            UnityInstallOptions {
                source_lang: Some("ja".to_string()),
                override_font_zh: Some(true),
            },
            &gateway,
            &plugins,
        )
        .unwrap();

        assert!(profile.installed);
        assert!(profile.has_bepinex);
        assert!(profile.has_auto_translator);
        assert!(profile.managed_by_saku);
        assert_eq!(profile.source_lang, "ja");
        assert!(profile.override_font_zh);
        assert!(profile.missing_pack_ids.is_empty());
        assert_eq!(
            profile.required_pack_ids,
            vec![
                "bepinex5-mono-x64".to_string(),
                "xunity-mono".to_string()
            ]
        );

        assert_eq!(
            fs::read(root.join("winhttp.dll")).unwrap(),
            b"bepinex winhttp"
        );
        let config_file = root
            .join("BepInEx")
            .join("config")
            .join("AutoTranslatorConfig.ini");
        let config = fs::read_to_string(&config_file).unwrap();
        assert!(config.contains("[Service]"));
        assert!(config.contains("Endpoint=CustomTranslate"));
        assert!(config.contains("FallbackEndpoint="));
        assert!(config.contains("Language=zh-CN"));
        assert!(config.contains("FromLanguage=ja"));
        assert!(config.contains(&format!("Url={}", gateway.translate_url())));
        assert!(config.contains("EnableShortDelay=True"));
        assert!(config.contains("DisableSpamChecks=True"));
        assert!(config.contains("MaxCharactersPerTranslation=500"));
        assert!(config.contains("OverrideFont=Microsoft YaHei"));
        assert!(config.contains("OutputFile=Translation\\{Lang}\\Text\\_AutoGeneratedTranslations.txt"));
        assert!(config.contains("UserSetting=keep"));

        let manifest_text = fs::read_to_string(manifest_path(&root)).unwrap();
        let manifest: UnityManifest = serde_json::from_str(&manifest_text).unwrap();
        assert!(!manifest.incremental_mode);
        assert!(!manifest.installed_at.is_empty());
        assert!(manifest.created_files.contains(&"winhttp.dll".to_string()));
        assert!(manifest
            .created_files
            .contains(&"BepInEx/config/AutoTranslatorConfig.ini".to_string()));
        assert!(manifest.created_files.contains(
            &"BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.Core.dll"
                .to_string()
        ));
        assert!(!manifest.created_files.contains(&"external.txt".to_string()));

        // 译文统计
        let translation_file = root
            .join("BepInEx")
            .join("Translation")
            .join("zh-CN")
            .join("Text")
            .join("_AutoGeneratedTranslations.txt");
        fs::create_dir_all(translation_file.parent().unwrap()).unwrap();
        fs::write(
            &translation_file,
            "# comment\nHello=你好\n\nWorld=世界\nNoEquals\n; semi=comment\n",
        )
        .unwrap();
        let inspected = inspect_game_with_plugins_dir(&root, &gateway, &plugins).unwrap();
        assert_eq!(inspected.cached_translation_count, 2);

        let after = uninstall_translator_with_plugins_dir(&root, true, &gateway, &plugins).unwrap();
        assert!(translation_file.is_file());
        assert!(!root.join("winhttp.dll").exists());
        assert!(!root.join("doorstop_config.ini").exists());
        assert!(!root.join("BepInEx/core/BepInEx.dll").exists());
        assert!(!config_file.exists());
        assert!(!root
            .join("BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.Core.dll")
            .exists());
        assert!(root.join("external.txt").is_file());
        assert!(root.join("UserMods").join("keep.dll").is_file());
        assert!(!manifest_path(&root).exists());
        assert!(!root.join(".saku").exists());
        assert!(!after.managed_by_saku);
        assert!(!after.has_auto_translator);
        assert!(!after.installed);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn incremental_install_preserves_external_bepinex_and_uninstalls_only_saku_files() {
        let base = unique_temp_dir("install_incremental");
        let plugins = base.join("plugins");
        let root = base.join("game");
        write_mono_game(&root, "ModGame");

        // 外部已有的 BepInEx 安装与配置文件
        fs::create_dir_all(root.join("BepInEx").join("core")).unwrap();
        fs::create_dir_all(root.join("BepInEx").join("config")).unwrap();
        fs::create_dir_all(root.join("BepInEx").join("plugins").join("KeepPlugin")).unwrap();
        fs::write(root.join("winhttp.dll"), b"EXTERNAL WINHTTP").unwrap();
        fs::write(
            root.join("doorstop_config.ini"),
            b"[UnityDoorstop]\r\nenabled=true\r\n",
        )
        .unwrap();
        fs::write(
            root.join("BepInEx").join("core").join("BepInEx.dll"),
            b"EXTERNAL CORE",
        )
        .unwrap();
        fs::write(
            root.join("BepInEx")
                .join("plugins")
                .join("KeepPlugin")
                .join("keep.dll"),
            b"KEEP",
        )
        .unwrap();
        let external_config = "[Service]\r\nEndpoint=GoogleTranslate\r\n\r\n[General]\r\nLanguage=en\r\nFromLanguage=en\r\nUserSetting=keep\r\n\r\n[Custom]\r\nUrl=https://example.invalid/\r\nUserCustom=1\r\n";
        fs::write(config_path(&root), external_config).unwrap();
        let xunity_dir = root
            .join("BepInEx")
            .join("plugins")
            .join("XUnity.AutoTranslator");
        fs::create_dir_all(&xunity_dir).unwrap();
        fs::write(
            xunity_dir.join("XUnity.AutoTranslator.Plugin.Core.dll"),
            b"OLD XUNITY",
        )
        .unwrap();

        write_zip(
            &plugins.join("BepInEx_win_x64_5.4.23.2.zip"),
            &[
                ("winhttp.dll", b"bepinex winhttp"),
                ("BepInEx/core/BepInEx.dll", b"bepinex core"),
            ],
        );
        write_zip(
            &plugins.join("XUnity.AutoTranslator-BepInEx-5.4.5.zip"),
            &[
                (
                    "BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.Core.dll",
                    b"NEW XUNITY",
                ),
                (
                    "BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.BepInEx.dll",
                    b"XUNITY BEPINEX",
                ),
            ],
        );

        let gateway = UnityTranslateGateway::new();
        let profile = install_translator_with_plugins_dir(
            &root,
            UnityInstallOptions {
                source_lang: Some("ja".to_string()),
                override_font_zh: Some(false),
            },
            &gateway,
            &plugins,
        )
        .unwrap();
        assert!(profile.installed);
        assert_eq!(
            fs::read(root.join("winhttp.dll")).unwrap(),
            b"EXTERNAL WINHTTP"
        );
        assert_eq!(
            fs::read(root.join("BepInEx").join("core").join("BepInEx.dll")).unwrap(),
            b"EXTERNAL CORE"
        );
        assert_eq!(
            fs::read(xunity_dir.join("XUnity.AutoTranslator.Plugin.Core.dll")).unwrap(),
            b"OLD XUNITY"
        );
        assert!(xunity_dir
            .join("XUnity.AutoTranslator.Plugin.BepInEx.dll")
            .is_file());
        assert_eq!(
            fs::read(
                root.join("BepInEx")
                    .join("plugins")
                    .join("KeepPlugin")
                    .join("keep.dll")
            )
            .unwrap(),
            b"KEEP"
        );

        let config = fs::read_to_string(config_path(&root)).unwrap();
        assert!(config.contains("FromLanguage=ja"));
        assert!(config.contains("Language=zh-CN"));
        assert!(config.contains("Endpoint=CustomTranslate"));
        assert!(config.contains("UserSetting=keep"));
        assert!(config.contains("UserCustom=1"));
        assert!(config.contains("OverrideFont=\r\n") || config.contains("OverrideFont=\n"));
        assert!(config.contains(&format!("Url={}", gateway.translate_url())));

        let manifest: UnityManifest = serde_json::from_str(
            &fs::read_to_string(manifest_path(&root)).unwrap(),
        )
        .unwrap();
        assert!(manifest.incremental_mode);
        assert!(!manifest.created_files.contains(&"winhttp.dll".to_string()));
        assert!(!manifest
            .created_files
            .contains(&"BepInEx/config/AutoTranslatorConfig.ini".to_string()));
        assert!(!manifest.created_files.contains(
            &"BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.Core.dll"
                .to_string()
        ));
        assert!(manifest.created_files.contains(
            &"BepInEx/plugins/XUnity.AutoTranslator/XUnity.AutoTranslator.Plugin.BepInEx.dll"
                .to_string()
        ));

        let after = uninstall_translator_with_plugins_dir(&root, false, &gateway, &plugins).unwrap();
        assert!(root.join("winhttp.dll").is_file());
        assert!(root.join("BepInEx/core/BepInEx.dll").is_file());
        assert!(xunity_dir.join("XUnity.AutoTranslator.Plugin.Core.dll").is_file());
        assert!(!xunity_dir
            .join("XUnity.AutoTranslator.Plugin.BepInEx.dll")
            .exists());
        assert!(root.join("BepInEx/plugins/KeepPlugin/keep.dll").is_file());
        assert!(config_path(&root).is_file());
        assert!(!manifest_path(&root).exists());
        assert_eq!(
            fs::read(root.join("winhttp.dll")).unwrap(),
            b"EXTERNAL WINHTTP"
        );
        assert!(!after.managed_by_saku);
        assert!(after.has_bepinex);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn updates_config_in_place_preserving_user_edits() {
        let base = unique_temp_dir("config_update");
        let root = base.join("game");
        write_mono_game(&root, "CfgGame");
        let config_file = config_path(&root);
        fs::create_dir_all(config_file.parent().unwrap()).unwrap();
        fs::write(
            &config_file,
            "[Service]\r\nEndpoint=GoogleTranslate\r\nFallbackEndpoint=BingTranslate\r\n\r\n[General]\r\nLanguage=en\r\nFromLanguage=en\r\nUserSetting=keep\r\n\r\n[Behaviour]\r\nOverrideFont=Arial\r\nMaxCharactersPerTranslation=200\r\n\r\n[Custom]\r\nUrl=http://old.invalid/translate\r\n",
        )
        .unwrap();

        let gateway = UnityTranslateGateway::new();
        let profile = update_config(
            &root,
            UnityInstallOptions {
                source_lang: Some("ja".to_string()),
                override_font_zh: Some(true),
            },
            &gateway,
        )
        .unwrap();
        assert_eq!(profile.source_lang, "ja");
        assert!(profile.override_font_zh);

        let text = fs::read_to_string(&config_file).unwrap();
        assert!(text.contains("Endpoint=GoogleTranslate"));
        assert!(text.contains("Language=en"));
        assert!(text.contains("MaxCharactersPerTranslation=200"));
        assert!(text.contains("FromLanguage=ja"));
        assert!(text.contains("OverrideFont=Microsoft YaHei"));
        assert!(text.contains(&format!("Url={}", gateway.translate_url())));
        assert!(text.contains("UserSetting=keep"));
        assert!(!text.contains("FromLanguage=en"));
        assert!(!text.contains("OverrideFont=Arial"));
        assert!(!text.contains("http://old.invalid/translate"));

        // None 选项：保留已有 FromLanguage / OverrideFont
        let profile_again = update_config(
            &root,
            UnityInstallOptions {
                source_lang: None,
                override_font_zh: None,
            },
            &gateway,
        )
        .unwrap();
        assert_eq!(profile_again.source_lang, "ja");
        assert!(profile_again.override_font_zh);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_and_decodes_query_params() {
        let params = parse_query_params(
            "from=ja&to=zh-CN&text=%E3%81%93%E3%82%93%E3%81%AB%E3%81%A1%E3%81%AF+world%21&flag",
        );
        assert_eq!(params.get("from").map(String::as_str), Some("ja"));
        assert_eq!(params.get("to").map(String::as_str), Some("zh-CN"));
        assert_eq!(
            params.get("text").map(String::as_str),
            Some("こんにちは world!")
        );
        assert_eq!(params.get("flag").map(String::as_str), Some(""));
        assert!(parse_query_params("").is_empty());
    }
}
