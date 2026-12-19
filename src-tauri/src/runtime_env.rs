//! 便携运行环境体检：WebView2 Runtime 与 RPG Maker VX Ace RTP 的检测、登记与打包。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

/// 运行时条目 ID：RPG Maker VX Ace RTP。
pub const RTP_ID_VXACE: &str = "rgss3_vxace";
/// 运行时条目展示名。
pub const RTP_NAME_VXACE: &str = "RPG Maker VX Ace RTP";
/// 官方运行库下载页。
pub const RTP_DOWNLOAD_URL: &str = "https://www.rpgmakerweb.com/run-time-package";

/// 便携运行库中 VX Ace RTP 的子目录名。
const VXACE_RTP_DIR_NAME: &str = "RPGVXAce_RTP";
/// 便携运行库中 WebView2 离线安装器的文件名。
const WEBVIEW2_SETUP_FILE: &str = "MicrosoftEdgeWebview2Setup.exe";
/// WebView2 Runtime 的 EdgeUpdate 客户端 GUID。
#[cfg(windows)]
const WEBVIEW2_CLIENT_GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RtpItemStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub installed_path: Option<String>,
    pub installed_scope: Option<String>,
    pub portable_bundled: bool,
    pub portable_path: String,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeEnvStatus {
    pub portable_mode: bool,
    pub runtime_root: String,
    pub webview2_installed: bool,
    pub webview2_version: Option<String>,
    pub webview2_setup_bundled: bool,
    pub runtimes: Vec<RtpItemStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchRuntimePreflight {
    pub ok: bool,
    pub missing_id: Option<String>,
    pub missing_name: Option<String>,
    pub portable_bundled: bool,
    pub portable_path: String,
    pub download_url: String,
    pub reason: String,
}

/// 解析 `Game.ini` 中的 `RTP=` / `RTP1=` / `RTP2=` / `RTP3=` 字段。
///
/// 输入可以是任意单字节兼容编码（UTF-8、UTF-8 BOM、Shift-JIS、Latin1）解码后的文本：
/// RTP 字段只含 ASCII，按行解析不受非 ASCII 字符解码方式影响。返回去重后的非空值列表。
pub fn parse_game_ini_rtp(ini_content: &str) -> Vec<String> {
    let text = ini_content.strip_prefix('\u{feff}').unwrap_or(ini_content);
    let mut result: Vec<String> = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let is_rtp_key = matches!(
            key.to_ascii_uppercase().as_str(),
            "RTP" | "RTP1" | "RTP2" | "RTP3"
        );
        if !is_rtp_key {
            continue;
        }
        let value = value.trim().trim_matches('"').trim();
        if value.is_empty() {
            continue;
        }
        if !result
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(value))
        {
            result.push(value.to_string());
        }
    }
    result
}

/// 容错解码文本：剥离 UTF-8 BOM，优先按 UTF-8 解码，失败时按 Latin1 逐字节兜底。
///
/// 对于 `Game.ini` 只关心 ASCII 字段（RTP / Title / Scripts），Shift-JIS 等双字节编码的
/// 非 ASCII 注释即使被兜底成 Latin1 也不会影响 RTP 字段的解析。
fn decode_text_lossy(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.iter().map(|&byte| byte as char).collect(),
    }
}

fn find_file_ci(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let direct = dir.join(file_name);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(file_name)
            && entry.path().is_file()
        {
            return Some(entry.path());
        }
    }
    None
}

fn has_subdir_ci(dir: &Path, name: &str) -> bool {
    if dir.join(name).is_dir() {
        return true;
    }
    fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry.path().is_dir()
                    && entry
                        .file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(name)
            })
        })
        .unwrap_or(false)
}

/// 判断目录是否为有效的 RPG Maker VX Ace RTP 目录：存在 `Graphics` 或 `Audio` 子目录。
pub fn is_valid_vxace_rtp_dir(dir: &Path) -> bool {
    dir.is_dir() && (has_subdir_ci(dir, "Graphics") || has_subdir_ci(dir, "Audio"))
}

fn read_game_ini_rtp(root: &Path) -> Option<Vec<String>> {
    let ini_path = find_file_ci(root, "Game.ini")?;
    let bytes = fs::read(ini_path).ok()?;
    Some(parse_game_ini_rtp(&decode_text_lossy(&bytes)))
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

/// 解析便携模式与运行库根目录。
fn resolve_portable_env() -> (bool, PathBuf) {
    let exe_dir = exe_dir();
    let mut portable_mode = exe_dir.join(crate::PORTABLE_FLAG).is_file();
    #[cfg(windows)]
    {
        if !portable_mode && Path::new("Z:\\portable.flag").is_file() {
            portable_mode = true;
        }
    }
    let runtime_root = if portable_mode && z_root_available() {
        PathBuf::from("Z:\\SakuRuntime")
    } else {
        exe_dir.join("SakuRuntime")
    };
    (portable_mode, runtime_root)
}

// ---------------------------------------------------------------------------
// 注册表访问（Windows 使用 windows-sys，非 Windows 提供空实现保证跨平台编译）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum RegRoot {
    Hklm,
    Hkcu,
}

#[cfg(windows)]
mod win_reg {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
        KEY_SET_VALUE, REG_SZ,
    };

    use super::RegRoot;

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain(Some(0)).collect()
    }

    fn root_hkey(root: RegRoot) -> HKEY {
        match root {
            RegRoot::Hklm => HKEY_LOCAL_MACHINE,
            RegRoot::Hkcu => HKEY_CURRENT_USER,
        }
    }

    /// 读取 `REG_SZ` 字符串值；键或值不存在时返回 `None`。
    pub fn read_string(root: RegRoot, subkey: &str, value: &str) -> Option<String> {
        let subkey_w = wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                root_hkey(root),
                subkey_w.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
        };
        if rc != 0 || hkey.is_null() {
            return None;
        }

        let value_w = wide(value);
        let mut ty: u32 = 0;
        let mut size: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null(),
                &mut ty,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if rc != 0 || size == 0 || ty != REG_SZ {
            unsafe { RegCloseKey(hkey) };
            return None;
        }

        let mut buf = vec![0u16; (size as usize / 2) + 1];
        let mut size2 = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null(),
                &mut ty,
                buf.as_mut_ptr() as *mut u8,
                &mut size2,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc != 0 {
            return None;
        }
        let chars = (size2 as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..chars]);
        let text = text.trim_end_matches('\0').to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// 在 `HKCU` 下创建/打开子键并写入 `REG_SZ` 值（无需管理员权限）。
    pub fn write_hkcu_string(subkey: &str, value: &str, data: &str) -> Result<(), String> {
        let subkey_w = wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != 0 || hkey.is_null() {
            return Err(format!("打开注册表 HKCU\\{subkey} 失败（错误码 {rc}）"));
        }

        let value_w = wide(value);
        let data_w = wide(data);
        let bytes = unsafe {
            std::slice::from_raw_parts(data_w.as_ptr() as *const u8, data_w.len() * 2)
        };
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                value_w.as_ptr(),
                0,
                REG_SZ,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc != 0 {
            Err(format!("写入注册表值失败（错误码 {rc}）"))
        } else {
            Ok(())
        }
    }

    /// 删除 `HKCU` 下指定子键中的值；子键或值不存在时视为成功。
    pub fn delete_hkcu_value(subkey: &str, value: &str) -> Result<(), String> {
        let subkey_w = wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc != 0 || hkey.is_null() {
            return Ok(());
        }
        let value_w = wide(value);
        let rc = unsafe { RegDeleteValueW(hkey, value_w.as_ptr()) };
        unsafe { RegCloseKey(hkey) };
        // ERROR_SUCCESS = 0，ERROR_FILE_NOT_FOUND = 2（值已不存在）
        if rc == 0 || rc == 2 {
            Ok(())
        } else {
            Err(format!("删除注册表值失败（错误码 {rc}）"))
        }
    }
}

#[cfg(windows)]
fn reg_read_string(root: RegRoot, subkey: &str, value: &str) -> Option<String> {
    win_reg::read_string(root, subkey, value)
}

#[cfg(not(windows))]
fn reg_read_string(_root: RegRoot, _subkey: &str, _value: &str) -> Option<String> {
    None
}

fn detect_webview2() -> (bool, Option<String>) {
    #[cfg(windows)]
    {
        let candidates = [
            (
                RegRoot::Hklm,
                format!(
                    "SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{WEBVIEW2_CLIENT_GUID}"
                ),
            ),
            (
                RegRoot::Hkcu,
                format!("Software\\Microsoft\\EdgeUpdate\\Clients\\{WEBVIEW2_CLIENT_GUID}"),
            ),
        ];
        for (root, subkey) in candidates {
            if let Some(version) = reg_read_string(root, &subkey, "pv") {
                let version = version.trim().to_string();
                if !version.is_empty() && version != "0.0.0.0" {
                    return (true, Some(version));
                }
            }
        }
        (false, None)
    }
    #[cfg(not(windows))]
    {
        // WebView2 仅 Windows 需要；非 Windows 平台视为无需处理。
        (true, None)
    }
}

fn detect_installed_vxace_rtp() -> (bool, Option<String>, Option<String>) {
    #[cfg(windows)]
    {
        let candidates = [
            (
                "hklm",
                RegRoot::Hklm,
                "SOFTWARE\\WOW6432Node\\Enterbrain\\RGSS3\\RTP",
            ),
            ("hklm", RegRoot::Hklm, "SOFTWARE\\Enterbrain\\RGSS3\\RTP"),
            ("hkcu", RegRoot::Hkcu, "SOFTWARE\\Enterbrain\\RGSS3\\RTP"),
        ];
        for (scope, root, subkey) in candidates {
            if let Some(path) = reg_read_string(root, subkey, "RPGVXAce") {
                let path = path.trim().trim_matches('"').to_string();
                if !path.is_empty() && is_valid_vxace_rtp_dir(Path::new(&path)) {
                    return (true, Some(path), Some(scope.to_string()));
                }
            }
        }
        (false, None, None)
    }
    #[cfg(not(windows))]
    {
        (false, None, None)
    }
}

/// 体检当前电脑的运行环境：便携模式、WebView2、VX Ace RTP。
pub fn get_env_status() -> RuntimeEnvStatus {
    let (portable_mode, runtime_root) = resolve_portable_env();

    let (webview2_installed, webview2_version) = detect_webview2();
    let webview2_setup_bundled =
        find_file_ci(&runtime_root, WEBVIEW2_SETUP_FILE).is_some();

    let portable_rtp_dir = runtime_root.join(VXACE_RTP_DIR_NAME);
    let portable_bundled = is_valid_vxace_rtp_dir(&portable_rtp_dir);

    let (installed, installed_path, installed_scope) = detect_installed_vxace_rtp();

    let vxace = RtpItemStatus {
        id: RTP_ID_VXACE.to_string(),
        name: RTP_NAME_VXACE.to_string(),
        installed,
        installed_path,
        installed_scope,
        portable_bundled,
        portable_path: portable_rtp_dir.to_string_lossy().to_string(),
        download_url: RTP_DOWNLOAD_URL.to_string(),
    };

    RuntimeEnvStatus {
        portable_mode,
        runtime_root: runtime_root.to_string_lossy().to_string(),
        webview2_installed,
        webview2_version,
        webview2_setup_bundled,
        runtimes: vec![vxace],
    }
}

fn ok_preflight(download_url: &str, reason: &str) -> LaunchRuntimePreflight {
    LaunchRuntimePreflight {
        ok: true,
        missing_id: None,
        missing_name: None,
        portable_bundled: false,
        portable_path: String::new(),
        download_url: download_url.to_string(),
        reason: reason.to_string(),
    }
}

/// 启动前运行环境预检：仅当游戏是 VX Ace 且 `Game.ini` 声明了 `RTP=RPGVXAce` 时才校验。
pub fn preflight_game_root(root: &Path) -> LaunchRuntimePreflight {
    if !crate::rgss3::is_vxace_root(root) {
        return ok_preflight(RTP_DOWNLOAD_URL, "非 RPG Maker VX Ace 游戏，跳过运行环境预检");
    }
    let Some(rtp_names) = read_game_ini_rtp(root) else {
        // 没有 Game.ini 或读取失败时宁可不拦截，交给启动流程处理。
        return ok_preflight(RTP_DOWNLOAD_URL, "未找到 Game.ini，跳过运行环境预检");
    };
    let needs_vxace = rtp_names
        .iter()
        .any(|name| name.eq_ignore_ascii_case("rpgvxace"));
    if !needs_vxace {
        return ok_preflight(RTP_DOWNLOAD_URL, "游戏未声明 VX Ace RTP，跳过运行环境预检");
    }

    let env = get_env_status();
    let item = env
        .runtimes
        .iter()
        .find(|item| item.id == RTP_ID_VXACE);
    let installed = item.map(|item| item.installed).unwrap_or(false);
    let portable_bundled = item.map(|item| item.portable_bundled).unwrap_or(false);
    let portable_path = item
        .map(|item| item.portable_path.clone())
        .unwrap_or_default();

    if installed {
        return LaunchRuntimePreflight {
            ok: true,
            missing_id: None,
            missing_name: None,
            portable_bundled,
            portable_path,
            download_url: RTP_DOWNLOAD_URL.to_string(),
            reason: "已检测到有效的 RPG Maker VX Ace RTP，可直接启动".to_string(),
        };
    }

    let reason = if portable_bundled {
        format!(
            "该游戏运行需要 RPG Maker VX Ace RTP，但当前电脑尚未登记有效的 RTP。已检测到随附盘的 RTP：{portable_path}，请在“运行环境”中一键登记后再启动，或从官方页面下载安装。"
        )
    } else {
        format!(
            "该游戏运行需要 RPG Maker VX Ace RTP，但当前电脑未安装/未登记有效的 RTP。请先从官方页面下载安装 RTP，或把 RTP 放到 {portable_path} 后执行“打包到便携盘”并登记，再重新启动游戏。"
        )
    };

    LaunchRuntimePreflight {
        ok: false,
        missing_id: Some(RTP_ID_VXACE.to_string()),
        missing_name: Some(RTP_NAME_VXACE.to_string()),
        portable_bundled,
        portable_path,
        download_url: RTP_DOWNLOAD_URL.to_string(),
        reason,
    }
}

fn ensure_vxace_runtime_id(runtime_id: &str) -> AppResult<()> {
    if runtime_id == RTP_ID_VXACE {
        Ok(())
    } else {
        Err(AppError::InvalidInput(format!(
            "不支持的运行库类型：{runtime_id}（当前仅支持 {RTP_ID_VXACE}）"
        )))
    }
}

#[cfg(windows)]
fn set_vxace_rtp_registry(target: &str) -> AppResult<()> {
    win_reg::write_hkcu_string("SOFTWARE\\Enterbrain\\RGSS3\\RTP", "RPGVXAce", target)
        .map_err(|error| AppError::Internal(format!("登记 RPG Maker VX Ace RTP 失败：{error}")))
}

#[cfg(not(windows))]
fn set_vxace_rtp_registry(_target: &str) -> AppResult<()> {
    Err(AppError::InvalidInput(
        "当前平台不支持登记 RPG Maker VX Ace RTP（仅 Windows 支持）".to_string(),
    ))
}

#[cfg(windows)]
fn clear_vxace_rtp_registry() -> AppResult<()> {
    win_reg::delete_hkcu_value("SOFTWARE\\Enterbrain\\RGSS3\\RTP", "RPGVXAce")
        .map_err(|error| AppError::Internal(format!("取消登记 RPG Maker VX Ace RTP 失败：{error}")))
}

#[cfg(not(windows))]
fn clear_vxace_rtp_registry() -> AppResult<()> {
    Ok(())
}

/// 把目录规范化成适合写入注册表的字符串（去掉 Windows `\\?\` 前缀）。
fn normalize_path_for_registry(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text
    }
}

/// 登记 RTP 到当前用户注册表 `HKCU\SOFTWARE\Enterbrain\RGSS3\RTP`（无需管理员权限）。
pub fn register_rtp(runtime_id: &str, custom_dir: Option<&str>) -> AppResult<RuntimeEnvStatus> {
    ensure_vxace_runtime_id(runtime_id)?;
    let env = get_env_status();
    let portable_path = env
        .runtimes
        .iter()
        .find(|item| item.id == RTP_ID_VXACE)
        .map(|item| item.portable_path.clone())
        .unwrap_or_else(|| {
            PathBuf::from(&env.runtime_root)
                .join(VXACE_RTP_DIR_NAME)
                .to_string_lossy()
                .to_string()
        });
    let target_raw = custom_dir
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or(portable_path);
    let target = PathBuf::from(target_raw);
    if !is_valid_vxace_rtp_dir(&target) {
        return Err(AppError::InvalidInput(format!(
            "所选目录不是有效的 RPG Maker VX Ace RTP 目录：{}（目录需包含 Graphics 或 Audio 子目录）",
            target.display()
        )));
    }
    let registry_path = normalize_path_for_registry(&target);
    set_vxace_rtp_registry(&registry_path)?;
    Ok(get_env_status())
}

/// 取消当前用户注册表中的 RTP 登记（只删除 HKCU 下的值，不动 HKLM）。
pub fn unregister_rtp(runtime_id: &str) -> AppResult<RuntimeEnvStatus> {
    ensure_vxace_runtime_id(runtime_id)?;
    clear_vxace_rtp_registry()?;
    Ok(get_env_status())
}

fn same_directory(source: &Path, target: &Path) -> bool {
    match (fs::canonicalize(source), fs::canonicalize(target)) {
        (Ok(source), Ok(target)) => source == target,
        _ => false,
    }
}

fn copy_tree_incremental(source: &Path, target: &Path, copied: &mut usize) -> AppResult<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        if file_type.is_dir() {
            fs::create_dir_all(&target_path)?;
            copy_tree_incremental(&source_path, &target_path, copied)?;
        } else if file_type.is_file() {
            if let (Ok(source_meta), Ok(target_meta)) =
                (fs::metadata(&source_path), fs::metadata(&target_path))
            {
                // 增量重跑：目标已存在且字节大小一致时跳过。
                if target_meta.is_file() && source_meta.len() == target_meta.len() {
                    continue;
                }
            }
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&source_path, &target_path)?;
            *copied += 1;
        }
    }
    Ok(())
}

/// 递归复制 RTP 目录，目标已存在且字节大小一致的文件跳过；返回本次复制的文件数。
fn copy_rtp_incrementally(source: &Path, target: &Path) -> AppResult<usize> {
    if same_directory(source, target) {
        return Ok(0);
    }
    fs::create_dir_all(target)?;
    let mut copied = 0usize;
    copy_tree_incremental(source, target, &mut copied)?;
    Ok(copied)
}

/// 把 RTP 打包到便携运行库目录 `<runtime_root>\RPGVXAce_RTP`。
///
/// 源目录优先取 `source_dir`，否则取当前电脑注册表中有效的 RTP 路径。
pub fn bundle_rtp_to_portable(
    runtime_id: &str,
    source_dir: Option<&str>,
) -> AppResult<RuntimeEnvStatus> {
    ensure_vxace_runtime_id(runtime_id)?;
    let env = get_env_status();
    let item = env.runtimes.iter().find(|item| item.id == RTP_ID_VXACE);
    let source_raw = source_dir
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| item.and_then(|item| item.installed_path.clone()));
    let Some(source_raw) = source_raw else {
        return Err(AppError::InvalidInput(
            "未指定 RTP 源目录，且当前电脑没有已登记的 RPG Maker VX Ace RTP".to_string(),
        ));
    };
    let source = PathBuf::from(source_raw);
    if !is_valid_vxace_rtp_dir(&source) {
        return Err(AppError::InvalidInput(format!(
            "RTP 源目录无效：{}（需包含 Graphics 或 Audio 子目录）",
            source.display()
        )));
    }
    let target = PathBuf::from(&env.runtime_root).join(VXACE_RTP_DIR_NAME);
    if !same_directory(&source, &target) {
        copy_rtp_incrementally(&source, &target)?;
    }
    Ok(get_env_status())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "saku_runtime_env_{tag}_{}_{nanos}",
            std::process::id()
        ))
    }

    fn write_vxace_fixture(root: &Path, rtp_line: &str) {
        fs::create_dir_all(root.join("Data")).unwrap();
        fs::write(root.join("Game.exe"), b"fixture").unwrap();
        fs::write(root.join("Game.rgss3a"), b"fixture").unwrap();
        fs::write(root.join("Data").join("System.rvdata2"), b"fixture").unwrap();
        fs::write(root.join("Data").join("Scripts.rvdata2"), b"fixture").unwrap();
        let ini = format!(
            "[Game]\r\nTitle=Demo\r\nLibrary=System\\RGSS301.dll\r\nScripts=Data\\Scripts.rvdata2\r\n{rtp_line}\r\n"
        );
        fs::write(root.join("Game.ini"), ini).unwrap();
    }

    #[test]
    fn parses_game_ini_rtp_lines() {
        let ini = "\u{feff}[Game]\r\nTitle=Demo\r\nRTP=RPGVXAce\r\nRTP1=rpgvxace\r\nRTP2=\r\nRTP3=Standard\r\nRTP4=Ignored\r\nRTP5=RPGVXAce\r\n";
        assert_eq!(
            parse_game_ini_rtp(ini),
            vec!["RPGVXAce".to_string(), "Standard".to_string()]
        );

        // Latin1 / Shift-JIS 等非 UTF-8 字节经容错解码后，ASCII 的 RTP 行仍可解析。
        let raw = b"RTP=RPGVXAce\r\nTitle=\x83Q\x83\x8B\r\nRTP2=Standard\r\n";
        assert_eq!(
            parse_game_ini_rtp(&decode_text_lossy(raw)),
            vec!["RPGVXAce".to_string(), "Standard".to_string()]
        );

        assert!(parse_game_ini_rtp("[Game]\nTitle=No RTP\n").is_empty());
    }

    #[test]
    fn preflight_skips_when_rtp_empty_and_checks_when_declared() {
        let root = unique_temp_dir("preflight");
        let _ = fs::remove_dir_all(&root);
        write_vxace_fixture(&root, "RTP=");
        assert!(
            crate::rgss3::is_vxace_root(&root),
            "测试夹具应被识别为 VX Ace 根目录"
        );

        // 未声明 RTP（空值）：无论本机是否安装 RTP 都不应拦截。
        let skipped = preflight_game_root(&root);
        assert!(skipped.ok, "RTP 为空时不应拦截：{}", skipped.reason);
        assert!(skipped.missing_id.is_none());

        // 声明 RTP：按本机真实注册表状态校验。
        write_vxace_fixture(&root, "RTP=RPGVXAce");
        let declared = preflight_game_root(&root);
        let installed = get_env_status()
            .runtimes
            .iter()
            .any(|item| item.id == RTP_ID_VXACE && item.installed);
        if installed {
            assert!(declared.ok, "本机已安装有效 RTP 时不应拦截：{}", declared.reason);
            assert!(declared.missing_id.is_none());
        } else {
            assert!(!declared.ok, "本机缺少 RTP 且游戏已声明时应拦截");
            assert_eq!(declared.missing_id.as_deref(), Some(RTP_ID_VXACE));
            assert_eq!(declared.missing_name.as_deref(), Some(RTP_NAME_VXACE));
            assert_eq!(declared.download_url, RTP_DOWNLOAD_URL);
            assert!(!declared.reason.is_empty());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bundles_rtp_directory_incrementally() {
        let base = unique_temp_dir("bundle");
        let _ = fs::remove_dir_all(&base);
        let source = base.join("source_rtp");
        let target = base.join("SakuRuntime").join(VXACE_RTP_DIR_NAME);
        fs::create_dir_all(source.join("Graphics").join("Pictures")).unwrap();
        fs::create_dir_all(source.join("Audio").join("BGM")).unwrap();
        fs::write(
            source.join("Graphics").join("Pictures").join("a.png"),
            b"aaaa",
        )
        .unwrap();
        fs::write(source.join("Audio").join("BGM").join("b.ogg"), b"bbbbbb").unwrap();
        fs::write(source.join("Audio").join("BGM").join("c.ogg"), b"cccc").unwrap();

        let first = copy_rtp_incrementally(&source, &target).unwrap();
        assert_eq!(first, 3, "首次应复制全部 3 个文件");
        assert_eq!(
            fs::read(target.join("Graphics").join("Pictures").join("a.png")).unwrap(),
            b"aaaa"
        );
        assert_eq!(
            fs::read(target.join("Audio").join("BGM").join("b.ogg")).unwrap(),
            b"bbbbbb"
        );

        // 增量重跑：3 个文件都存在且大小一致，全部跳过。
        let second = copy_rtp_incrementally(&source, &target).unwrap();
        assert_eq!(second, 0, "已存在且大小一致的文件应跳过");
        assert!(is_valid_vxace_rtp_dir(&target));

        // 目标端一个文件大小变化后，只重拷该文件。
        fs::write(target.join("Audio").join("BGM").join("b.ogg"), b"changed!").unwrap();
        let third = copy_rtp_incrementally(&source, &target).unwrap();
        assert_eq!(third, 1, "仅大小不一致的文件应重新复制");
        assert_eq!(
            fs::read(target.join("Audio").join("BGM").join("b.ogg")).unwrap(),
            b"bbbbbb"
        );

        // 源目录与目标目录相同（防自拷贝）：直接返回 0。
        let self_copy = copy_rtp_incrementally(&source, &source).unwrap();
        assert_eq!(self_copy, 0);

        let _ = fs::remove_dir_all(&base);
    }
}
