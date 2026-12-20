//! 便携离线屏幕 OCR 翻译后端。
//!
//! 组成：
//! - 便携目录里的常驻 `RapidOCR-json.exe` 子进程（隐藏控制台窗口，按语种懒加载模型）；
//! - Win32 GDI 屏幕区域抓图 + 纯 Rust 24-bit BMP 编码 + 8x8 灰度指纹画面变化检测；
//! - 独立悬浮窗 `ocr-overlay`（`index.html?window=ocr`）与全屏选区遮罩 `ocr-snip`
//!   （`index.html?window=ocr-snip&mode=...`）；
//! - 全局热键 `Alt+X` 单次框选、`Alt+Q` 锁定追翻开关、`Alt+C` 切换鼠标穿透。

use std::cmp::Ordering;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::db::Db;
use crate::error::{AppError, AppResult};

/// 屏幕翻译悬浮窗标签（前端按 `?window=ocr` 渲染）。
pub const OCR_OVERLAY_LABEL: &str = "ocr-overlay";
/// 全屏框选遮罩窗口标签（前端按 `?window=ocr-snip&mode=...` 渲染）。
pub const OCR_SNIP_LABEL: &str = "ocr-snip";

const OCR_STATE_EVENT: &str = "ocr://state";
const RAPIDOCR_DOWNLOAD_URL: &str =
    "https://github.com/hiroi-sora/RapidOCR-json/releases/download/v0.2.0/RapidOCR-json_v0.2.0.7z";
const OVERLAY_WIDTH: f64 = 760.0;
const OVERLAY_HEIGHT: f64 = 190.0;
const DEFAULT_SOURCE_LANG: &str = "ja";
const DEFAULT_WATCH_INTERVAL_MS: u64 = 1000;
const MIN_WATCH_INTERVAL_MS: u64 = 350;
const MAX_WATCH_INTERVAL_MS: u64 = 5000;
const MIN_SCORE: f64 = 0.45;
const MIN_CAPTURE_SIZE: u32 = 4;
const MAX_CAPTURE_SIZE: u32 = 4096;
/// 写入 `CommandExt::creation_flags` 的 `CREATE_NO_WINDOW`。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const HOTKEY_SNIP: i32 = 1;
#[cfg(windows)]
const HOTKEY_WATCH: i32 = 2;
#[cfg(windows)]
const HOTKEY_CLICK_THROUGH: i32 = 3;

// ---------------------------------------------------------------------------
// 公共数据结构
// ---------------------------------------------------------------------------

/// 屏幕逻辑坐标下的抓图区域（物理像素）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// RapidOCR-json 便携引擎状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrEngineStatus {
    pub installed: bool,
    pub ocr_dir: String,
    pub exe_path: String,
    pub available_langs: Vec<String>,
    pub download_url: String,
}

/// 推送/查询给前端的状态快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrStateSnapshot {
    pub overlay_open: bool,
    pub source_lang: String,
    pub watching: bool,
    pub watch_interval_ms: u64,
    pub click_through: bool,
    pub last_region: Option<OcrRegion>,
    pub last_source: String,
    pub last_translated: String,
    pub last_elapsed_ms: u64,
    pub last_error: String,
    pub engine_ready: bool,
}

/// 一次抓图识别 + 翻译的结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrTranslateResult {
    pub source_text: String,
    pub translated_text: String,
    pub elapsed_ms: u64,
    pub from_cache: bool,
    pub line_count: usize,
}

/// RapidOCR 返回的单个文本框（轴对齐包围盒）。
#[derive(Debug, Clone)]
pub struct OcrBlock {
    pub x_min: f64,
    pub y_min: f64,
    pub x_max: f64,
    pub y_max: f64,
    pub score: f64,
    pub text: String,
}

impl OcrBlock {
    pub fn center_y(&self) -> f64 {
        (self.y_min + self.y_max) / 2.0
    }

    pub fn height(&self) -> f64 {
        self.y_max - self.y_min
    }
}

// ---------------------------------------------------------------------------
// 便携 RapidOCR-json 目录探测与语种模型映射
// ---------------------------------------------------------------------------

/// 与 `runtime_env.rs` 一致的便携运行根目录定位：
/// 便携模式（`Z:\portable.flag` 或 exe 同级 `portable.flag` 且 `Z:\SakuRuntime` 存在）为
/// `Z:\SakuRuntime`，否则为 `<exe 目录>/SakuRuntime`；同时兜底探测 `Z:\SakuRuntime`。
fn ocr_search_roots() -> Vec<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let z_flag = Path::new("Z:\\portable.flag").is_file();
    let z_runtime_available = cfg!(windows)
        && (z_flag || Path::new("Z:\\SakuData").is_dir() || Path::new("Z:\\SakuRuntime").is_dir());
    let portable_flag = z_flag || exe_dir.join(crate::PORTABLE_FLAG).is_file();
    let runtime_root = if portable_flag && z_runtime_available {
        PathBuf::from("Z:\\SakuRuntime")
    } else {
        exe_dir.join("SakuRuntime")
    };

    let mut roots = vec![runtime_root.join("Ocr")];
    #[cfg(windows)]
    {
        let z_ocr = PathBuf::from("Z:\\SakuRuntime\\Ocr");
        if !roots.contains(&z_ocr) {
            roots.push(z_ocr);
        }
    }
    let local = exe_dir.join("Ocr");
    if !roots.contains(&local) {
        roots.push(local);
    }
    roots
}

fn find_rapidocr_exe_in(dir: &Path, depth: usize) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return None,
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let is_exe = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.eq_ignore_ascii_case("RapidOCR-json.exe"))
                .unwrap_or(false);
            if is_exe {
                return Some(path);
            }
        } else if path.is_dir() && depth > 0 {
            subdirs.push(path);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        if let Some(found) = find_rapidocr_exe_in(&sub, depth - 1) {
            return Some(found);
        }
    }
    None
}

/// 在便携 `Ocr` 目录内递归 2 层寻找 `RapidOCR-json.exe`。
pub fn find_rapidocr_exe() -> Option<PathBuf> {
    for root in ocr_search_roots() {
        if let Some(found) = find_rapidocr_exe_in(&root, 2) {
            return Some(found);
        }
    }
    None
}

fn default_ocr_root_display() -> String {
    ocr_search_roots()
        .into_iter()
        .next()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| "SakuRuntime\\Ocr".to_string())
}

/// 查询便携 RapidOCR-json 安装状态（不启动子进程）。
pub fn get_engine_status() -> OcrEngineStatus {
    let download_url = RAPIDOCR_DOWNLOAD_URL.to_string();
    let Some(exe) = find_rapidocr_exe() else {
        return OcrEngineStatus {
            installed: false,
            ocr_dir: default_ocr_root_display(),
            exe_path: String::new(),
            available_langs: Vec::new(),
            download_url,
        };
    };
    let ocr_dir = exe
        .parent()
        .map(|parent| parent.to_path_buf())
        .unwrap_or_default();
    let models_dir = ocr_dir.join("models");
    let mut available_langs = Vec::new();
    for lang in ["ja", "en", "ko", "ru", "zh"] {
        let files = model_files_for_lang(lang);
        let ready = models_dir.join(files.det).is_file()
            && models_dir.join(files.cls).is_file()
            && models_dir.join(files.rec).is_file()
            && models_dir.join(files.keys).is_file();
        if ready {
            available_langs.push(lang.to_string());
        }
    }
    OcrEngineStatus {
        installed: true,
        ocr_dir: ocr_dir.to_string_lossy().to_string(),
        exe_path: exe.to_string_lossy().to_string(),
        available_langs,
        download_url,
    }
}

/// 某个语种对应的 `models/` 下模型文件名。
#[derive(Debug, Clone, Copy)]
pub struct OcrModelFiles {
    pub det: &'static str,
    pub cls: &'static str,
    pub rec: &'static str,
    pub keys: &'static str,
}

const DET_V3: &str = "ch_PP-OCRv3_det_infer.onnx";
const DET_V4: &str = "ch_PP-OCRv4_det_infer.onnx";
const CLS_V2: &str = "ch_ppocr_mobile_v2.0_cls_infer.onnx";
const DICT_CHINESE: &str = "dict_chinese.txt";

/// 语种 → 模型文件映射（与实测 `models/configs.txt` 一致）。
/// 注意：英文识别模型必须搭配 `dict_chinese.txt`，`dict_en.txt` 与模型输出的字符表维度不匹配。
pub fn model_files_for_lang(lang: &str) -> OcrModelFiles {
    let normalized = lang.trim().to_ascii_lowercase();
    let base = normalized
        .split(|ch| ch == '-' || ch == '_')
        .next()
        .unwrap_or("");
    match base {
        "ja" | "jp" => OcrModelFiles {
            det: DET_V3,
            cls: CLS_V2,
            rec: "rec_japan_PP-OCRv3_infer.onnx",
            keys: "dict_japan.txt",
        },
        "en" => OcrModelFiles {
            det: DET_V3,
            cls: CLS_V2,
            rec: "rec_en_PP-OCRv3_infer.onnx",
            keys: DICT_CHINESE,
        },
        "ko" | "kr" => OcrModelFiles {
            det: DET_V3,
            cls: CLS_V2,
            rec: "rec_korean_PP-OCRv3_infer.onnx",
            keys: "dict_korean.txt",
        },
        "ru" => OcrModelFiles {
            det: DET_V3,
            cls: CLS_V2,
            rec: "rec_cyrillic_PP-OCRv3_infer.onnx",
            keys: "dict_cyrillic.txt",
        },
        _ => OcrModelFiles {
            det: DET_V4,
            cls: CLS_V2,
            rec: "rec_ch_PP-OCRv4_infer.onnx",
            keys: DICT_CHINESE,
        },
    }
}

/// 生成启动 `RapidOCR-json.exe` 的语种模型参数（`--models` 固定为相对工作目录的 `models`）。
pub fn model_args_for_lang(lang: &str) -> Vec<String> {
    let files = model_files_for_lang(lang);
    vec![
        "--models=models".to_string(),
        format!("--det={}", files.det),
        format!("--cls={}", files.cls),
        format!("--rec={}", files.rec),
        format!("--keys={}", files.keys),
        "--ensureAscii=0".to_string(),
        "--padding=80".to_string(),
        "--unClipRatio=2.0".to_string(),
        "--doAngle=0".to_string(),
        "--maxSideLen=2048".to_string(),
    ]
}

// ---------------------------------------------------------------------------
// 常驻 RapidOCR-json.exe 子进程管理
// ---------------------------------------------------------------------------

struct RunningEngine {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    lang: String,
    work_dir: PathBuf,
}

impl RunningEngine {
    /// 优雅关闭：先关闭 stdin 让常驻进程自行退出，超时后再强杀。
    fn shutdown(mut self) {
        self.stdin.take();
        for _ in 0..20 {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                _ => thread::sleep(Duration::from_millis(15)),
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for RunningEngine {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_engine_line(stdout: &mut BufReader<ChildStdout>) -> std::io::Result<Option<String>> {
    let mut buffer = Vec::new();
    let read = stdout.read_until(b'\n', &mut buffer)?;
    if read == 0 {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buffer).trim().to_string()))
}

fn start_engine(exe_path: &Path, lang: &str) -> AppResult<RunningEngine> {
    let work_dir = exe_path
        .parent()
        .map(|parent| parent.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let args = model_args_for_lang(lang);
    let mut command = Command::new(exe_path);
    command
        .args(&args)
        .current_dir(&work_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 隐藏 RapidOCR-json.exe 的控制台黑框
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|err| AppError::Internal(format!("启动 RapidOCR-json.exe 失败: {err}")))?;
    let stdin = child.stdin.take();
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AppError::Internal(
                "RapidOCR-json 未提供标准输出管道".into(),
            ));
        }
    };
    let mut reader = BufReader::new(stdout);
    let mut ready = false;
    loop {
        match read_engine_line(&mut reader) {
            Ok(Some(line)) => {
                if !line.is_empty() {
                    crate::logger::info("ocr", &format!("RapidOCR: {line}"));
                }
                if line.contains("OCR init completed") {
                    ready = true;
                    break;
                }
            }
            Ok(None) => break,
            Err(err) => {
                crate::logger::warn("ocr", &format!("读取 RapidOCR 启动输出失败: {err}"));
                break;
            }
        }
    }
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(AppError::Internal(format!(
            "RapidOCR 初始化失败（未看到 OCR init completed），参数: {}",
            args.join(" ")
        )));
    }
    Ok(RunningEngine {
        child,
        stdin,
        stdout: reader,
        lang: lang.to_string(),
        work_dir,
    })
}

fn parse_ocr_data(data: &serde_json::Value) -> String {
    let mut blocks = Vec::new();
    if let Some(items) = data.as_array() {
        for item in items {
            let score = item
                .get("score")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            let text = item
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let Some(points) = item.get("box").and_then(serde_json::Value::as_array) else {
                continue;
            };
            let mut x_min = f64::INFINITY;
            let mut y_min = f64::INFINITY;
            let mut x_max = f64::NEG_INFINITY;
            let mut y_max = f64::NEG_INFINITY;
            for point in points {
                let Some(pair) = point.as_array() else {
                    continue;
                };
                if pair.len() < 2 {
                    continue;
                }
                let (Some(px), Some(py)) = (pair[0].as_f64(), pair[1].as_f64()) else {
                    continue;
                };
                x_min = x_min.min(px);
                y_min = y_min.min(py);
                x_max = x_max.max(px);
                y_max = y_max.max(py);
            }
            if !x_min.is_finite() || !y_min.is_finite() {
                continue;
            }
            blocks.push(OcrBlock {
                x_min,
                y_min,
                x_max,
                y_max,
                score,
                text,
            });
        }
    }
    merge_ocr_blocks(&blocks)
}

fn parse_ocr_response(value: &serde_json::Value) -> AppResult<String> {
    let code = value
        .get("code")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let data = value.get("data").cloned().unwrap_or(serde_json::Value::Null);
    match code {
        100 => Ok(parse_ocr_data(&data)),
        101 => Ok(String::new()),
        other => {
            let detail = match &data {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            };
            Err(AppError::Internal(format!(
                "RapidOCR 识别失败（code={other}）: {detail}"
            )))
        }
    }
}

fn request_ocr(engine: &mut RunningEngine, image_path: &Path) -> AppResult<String> {
    let payload = serde_json::json!({
        "image_path": image_path.to_string_lossy().to_string(),
    });
    let mut line = payload.to_string();
    line.push('\n');
    let stdin = engine
        .stdin
        .as_mut()
        .ok_or_else(|| AppError::Internal("RapidOCR 标准输入已关闭".into()))?;
    stdin
        .write_all(line.as_bytes())
        .map_err(|err| AppError::Internal(format!("写入 RapidOCR 请求失败: {err}")))?;
    stdin
        .flush()
        .map_err(|err| AppError::Internal(format!("刷新 RapidOCR 请求失败: {err}")))?;

    for _ in 0..64 {
        let next = match read_engine_line(&mut engine.stdout) {
            Ok(Some(line)) => line,
            Ok(None) => return Err(AppError::Internal("RapidOCR-json.exe 已退出".into())),
            Err(err) => return Err(AppError::Internal(format!("读取 RapidOCR 输出失败: {err}"))),
        };
        if next.is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(&next) {
            Ok(value) if value.get("code").is_some() => return parse_ocr_response(&value),
            _ => {
                crate::logger::info("ocr", &format!("RapidOCR: {next}"));
            }
        }
    }
    Err(AppError::Internal("RapidOCR 未返回识别结果".into()))
}

// ---------------------------------------------------------------------------
// 文本块阅读顺序智能合并
// ---------------------------------------------------------------------------

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xFF00..=0xFFEF
    )
}

struct LineAccum {
    blocks: Vec<OcrBlock>,
    top: f64,
    bottom: f64,
    sum_center_y: f64,
    sum_height: f64,
}

impl LineAccum {
    fn new(block: &OcrBlock) -> Self {
        Self {
            blocks: vec![block.clone()],
            top: block.y_min,
            bottom: block.y_max,
            sum_center_y: block.center_y(),
            sum_height: block.height().max(1.0),
        }
    }

    fn push(&mut self, block: &OcrBlock) {
        self.blocks.push(block.clone());
        self.top = self.top.min(block.y_min);
        self.bottom = self.bottom.max(block.y_max);
        self.sum_center_y += block.center_y();
        self.sum_height += block.height().max(1.0);
    }

    fn count(&self) -> f64 {
        self.blocks.len().max(1) as f64
    }

    fn center_y(&self) -> f64 {
        self.sum_center_y / self.count()
    }

    fn avg_height(&self) -> f64 {
        self.sum_height / self.count()
    }
}

/// 过滤 `score < 0.45` 或空文本；按中心 `y` 排序；相邻块垂直重叠或中心距不超过平均行高的 0.55
/// 倍时归为同一行并按 `x` 升序拼接；不同行用 `\n` 连接。
pub fn merge_ocr_blocks(blocks: &[OcrBlock]) -> String {
    let mut ordered: Vec<OcrBlock> = blocks
        .iter()
        .filter(|block| block.score >= MIN_SCORE && !block.text.trim().is_empty())
        .cloned()
        .collect();
    if ordered.is_empty() {
        return String::new();
    }
    ordered.sort_by(|a, b| {
        a.center_y()
            .partial_cmp(&b.center_y())
            .unwrap_or(Ordering::Equal)
            .then(a.x_min.partial_cmp(&b.x_min).unwrap_or(Ordering::Equal))
    });

    let mut lines: Vec<LineAccum> = Vec::new();
    for block in &ordered {
        let mut merged = false;
        if let Some(line) = lines.last_mut() {
            let avg_height = (line.avg_height() + block.height().max(1.0)) / 2.0;
            let vertical_overlap = block.y_min < line.bottom && line.top < block.y_max;
            let close_center = (block.center_y() - line.center_y()).abs() <= avg_height * 0.55;
            if vertical_overlap || close_center {
                line.push(block);
                merged = true;
            }
        }
        if !merged {
            lines.push(LineAccum::new(block));
        }
    }

    let mut texts: Vec<String> = Vec::new();
    for mut line in lines {
        line.blocks.sort_by(|a, b| {
            a.x_min
                .partial_cmp(&b.x_min)
                .unwrap_or(Ordering::Equal)
        });
        let mut text = String::new();
        for block in &line.blocks {
            let piece = block.text.trim();
            if piece.is_empty() {
                continue;
            }
            if !text.is_empty() {
                let prev_cjk = text.chars().last().map(is_cjk_char).unwrap_or(true);
                let next_cjk = piece.chars().next().map(is_cjk_char).unwrap_or(true);
                if !prev_cjk && !next_cjk {
                    text.push(' ');
                }
            }
            text.push_str(piece);
        }
        if !text.is_empty() {
            texts.push(text);
        }
    }
    texts.join("\n")
}

// ---------------------------------------------------------------------------
// 24-bit BMP 编码、图像指纹、相似度
// ---------------------------------------------------------------------------

/// BGR 像素（自上而下、每行 `width * 3` 字节）→ 标准 24-bit BMP（自下而上、每行 4 字节对齐）。
pub fn encode_bmp_24(bgr: &[u8], width: u32, height: u32) -> Vec<u8> {
    let width = width as usize;
    let height = height as usize;
    let row_bytes = width * 3;
    let stride = (row_bytes + 3) & !3usize;
    let pixel_size = stride * height;
    let file_size = 54usize + pixel_size;

    let mut bmp = vec![0u8; file_size];
    // 14 字节 BMP 文件头
    bmp[0] = b'B';
    bmp[1] = b'M';
    bmp[2..6].copy_from_slice(&(file_size as u32).to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    // 40 字节 BITMAPINFOHEADER
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&(width as i32).to_le_bytes());
    bmp[22..26].copy_from_slice(&(height as i32).to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    bmp[34..38].copy_from_slice(&(pixel_size as u32).to_le_bytes());

    if row_bytes == 0 {
        return bmp;
    }
    for row in 0..height {
        let src_row = &bgr[row * row_bytes..row * row_bytes + row_bytes];
        // BMP 像素行自下而上存储
        let dst_row = (height - 1 - row) * stride;
        bmp[54 + dst_row..54 + dst_row + row_bytes].copy_from_slice(src_row);
    }
    bmp
}

/// 8x8 网格灰度均值的轻量图像指纹（BGR 输入，灰度 = (r + g + b) / 3）。
pub fn compute_frame_fingerprint(bgr: &[u8], width: usize, height: usize) -> [u8; 64] {
    let mut fingerprint = [0u8; 64];
    if width == 0 || height == 0 {
        return fingerprint;
    }
    let row_stride = width * 3;
    if bgr.len() < row_stride * height {
        return fingerprint;
    }
    for gy in 0..8 {
        let y0 = gy * height / 8;
        let y1 = ((gy + 1) * height / 8).max(y0 + 1).min(height);
        for gx in 0..8 {
            let x0 = gx * width / 8;
            let x1 = ((gx + 1) * width / 8).max(x0 + 1).min(width);
            let mut sum: u64 = 0;
            let mut count: u64 = 0;
            for y in y0..y1 {
                let row = y * row_stride;
                for x in x0..x1 {
                    let offset = row + x * 3;
                    let b = bgr[offset] as u64;
                    let g = bgr[offset + 1] as u64;
                    let r = bgr[offset + 2] as u64;
                    sum += r + g + b;
                    count += 3;
                }
            }
            fingerprint[gy * 8 + gx] = if count > 0 {
                (sum / count) as u8
            } else {
                0
            };
        }
    }
    fingerprint
}

/// 两帧指纹平均像素差 <= 3 视为画面未变化。
pub fn frames_similar(a: &[u8; 64], b: &[u8; 64]) -> bool {
    let diff: u32 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs())
        .sum();
    diff <= 3 * 64
}

/// 面向「黑底细白字」游戏对话框的高敏像素级变化检测：
/// 均匀采样约 16,000 个像素点，统计灰度跳变 >= 24 的点数；
/// 只要有 >= 12 个采样点发生明显亮度跳变（哪怕只换了 1~2 个字），立即判为画面变化。
pub fn frames_pixels_changed(
    prev_bgr: &[u8],
    curr_bgr: &[u8],
    width: usize,
    height: usize,
) -> bool {
    if prev_bgr.len() != curr_bgr.len() || width == 0 || height == 0 {
        return true;
    }
    let total_pixels = width.saturating_mul(height);
    let expected_len = total_pixels.saturating_mul(3);
    if prev_bgr.len() < expected_len {
        return true;
    }
    let step = (total_pixels / 16_000).max(1);
    let mut changed_samples = 0usize;
    let mut pixel_idx = 0usize;
    while pixel_idx < total_pixels {
        let off = pixel_idx * 3;
        let l1 = (prev_bgr[off] as i32 + prev_bgr[off + 1] as i32 + prev_bgr[off + 2] as i32) / 3;
        let l2 = (curr_bgr[off] as i32 + curr_bgr[off + 1] as i32 + curr_bgr[off + 2] as i32) / 3;
        if (l1 - l2).abs() >= 24 {
            changed_samples += 1;
            if changed_samples >= 12 {
                return true;
            }
        }
        pixel_idx += step;
    }
    false
}

// ---------------------------------------------------------------------------
// Win32 GDI 屏幕抓图
// ---------------------------------------------------------------------------

/// 抓取屏幕物理坐标 `(x, y, width, height)` 的 BGR 像素（尺寸钳制在 4..=4096）。
#[cfg(windows)]
fn capture_region(x: i32, y: i32, width: u32, height: u32) -> AppResult<(Vec<u8>, u32, u32)> {
    use std::ffi::c_void;
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    let width = width.clamp(MIN_CAPTURE_SIZE, MAX_CAPTURE_SIZE);
    let height = height.clamp(MIN_CAPTURE_SIZE, MAX_CAPTURE_SIZE);
    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return Err(AppError::Internal(
                "无法获取屏幕设备上下文（GetDC 失败）".into(),
            ));
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err(AppError::Internal("CreateCompatibleDC 失败".into()));
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, width as i32, height as i32);
        if bitmap.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err(AppError::Internal("CreateCompatibleBitmap 失败".into()));
        }
        let old = SelectObject(mem_dc, bitmap);
        let copied = BitBlt(
            mem_dc,
            0,
            0,
            width as i32,
            height as i32,
            screen_dc,
            x,
            y,
            SRCCOPY,
        );
        // GetDIBits 要求位图未被选入设备上下文
        SelectObject(mem_dc, old);

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width as i32;
        bmi.bmiHeader.biHeight = -(height as i32); // 负高度 = 自上而下
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 24;
        bmi.bmiHeader.biCompression = BI_RGB;

        let stride = (width as usize * 3 + 3) & !3usize;
        let mut buffer = vec![0u8; stride * height as usize];
        let scan_lines = GetDIBits(
            mem_dc,
            bitmap,
            0,
            height,
            buffer.as_mut_ptr() as *mut c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        DeleteObject(bitmap);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        if copied == 0 {
            return Err(AppError::Internal(
                "BitBlt 抓取屏幕失败（画面可能受保护或设备上下文不可用）".into(),
            ));
        }
        if scan_lines as u32 != height {
            return Err(AppError::Internal("GetDIBits 读取屏幕像素失败".into()));
        }

        let row_bytes = width as usize * 3;
        let mut bgr = Vec::with_capacity(row_bytes * height as usize);
        for row in 0..height as usize {
            let start = row * stride;
            bgr.extend_from_slice(&buffer[start..start + row_bytes]);
        }
        Ok((bgr, width, height))
    }
}

#[cfg(not(windows))]
fn capture_region(_x: i32, _y: i32, _width: u32, _height: u32) -> AppResult<(Vec<u8>, u32, u32)> {
    Err(AppError::Internal("屏幕抓取仅支持 Windows".into()))
}

/// 虚拟桌面物理坐标 `(x, y, width, height)`；失败返回全零。
#[cfg(windows)]
fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0 || height <= 0 {
            (0, 0, 0, 0)
        } else {
            (x, y, width, height)
        }
    }
}

#[cfg(not(windows))]
fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
    (0, 0, 0, 0)
}

// ---------------------------------------------------------------------------
// 窗口构建辅助（在后台线程调用，规避 Windows WebView2 在同步命令里 build 死锁）
// ---------------------------------------------------------------------------

fn normalize_snip_mode(mode: &str) -> &'static str {
    if mode.trim().eq_ignore_ascii_case("watch") {
        "watch"
    } else {
        "once"
    }
}

fn build_overlay_window(app: &AppHandle) -> AppResult<WebviewWindow> {
    WebviewWindowBuilder::new(
        app,
        OCR_OVERLAY_LABEL,
        WebviewUrl::App("index.html?window=ocr".into()),
    )
    .title("SakuGame 屏幕翻译")
    .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
    .position(120.0, 120.0)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .resizable(true)
    .skip_taskbar(false)
    .visible(false)
    .focused(true)
    .build()
    .map_err(|err| AppError::Internal(format!("创建屏幕翻译悬浮窗失败: {err}")))
}

fn build_snip_window(app: &AppHandle, mode: &str) -> AppResult<WebviewWindow> {
    WebviewWindowBuilder::new(
        app,
        OCR_SNIP_LABEL,
        WebviewUrl::App(format!("index.html?window=ocr-snip&mode={mode}").into()),
    )
    .title("SakuGame 屏幕框选")
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .resizable(false)
    .skip_taskbar(true)
    .visible(false)
    .focused(true)
    .shadow(false)
    .build()
    .map_err(|err| AppError::Internal(format!("创建屏幕框选窗口失败: {err}")))
}

/// 把选区遮罩窗口铺满整个虚拟桌面（多显示器物理坐标）。
fn apply_virtual_screen_bounds(win: &WebviewWindow) {
    let (x, y, width, height) = virtual_screen_bounds();
    if width <= 0 || height <= 0 {
        return;
    }
    let _ = win.set_position(PhysicalPosition::new(x, y));
    let _ = win.set_size(PhysicalSize::new(width as u32, height as u32));
}

// ---------------------------------------------------------------------------
// 全局热键（纯 Win32 RegisterHotKey + PeekMessageW 循环）
// ---------------------------------------------------------------------------

struct HotkeyControl {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

#[cfg(windows)]
fn hotkey_loop(
    inner: std::sync::Weak<OcrInner>,
    app: AppHandle,
    db: Arc<Db>,
    stop: Arc<AtomicBool>,
) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};

    let modifiers: HOT_KEY_MODIFIERS = MOD_ALT | MOD_NOREPEAT;
    unsafe {
        let snip_ok = RegisterHotKey(std::ptr::null_mut(), HOTKEY_SNIP, modifiers, 0x58);
        let watch_ok = RegisterHotKey(std::ptr::null_mut(), HOTKEY_WATCH, modifiers, 0x51);
        let click_ok = RegisterHotKey(
            std::ptr::null_mut(),
            HOTKEY_CLICK_THROUGH,
            modifiers,
            0x43,
        );
        if snip_ok == 0 || watch_ok == 0 || click_ok == 0 {
            crate::logger::warn(
                "ocr",
                &format!(
                    "全局热键注册不完整：Alt+X={snip_ok} Alt+Q={watch_ok} Alt+C={click_ok}"
                ),
            );
        }
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while !stop.load(AtomicOrdering::SeqCst) {
        let mut dispatched = false;
        unsafe {
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                dispatched = true;
                if msg.message != WM_HOTKEY {
                    continue;
                }
                let id = msg.wParam as i32;
                let Some(strong) = inner.upgrade() else {
                    break;
                };
                let service = OcrService { inner: strong };
                match id {
                    HOTKEY_SNIP => {
                        if let Err(err) = service.start_snip(&app, "once".to_string()) {
                            crate::logger::warn("ocr", &format!("Alt+X 框选失败: {err}"));
                        }
                    }
                    HOTKEY_WATCH => {
                        let snapshot = service.status();
                        if !snapshot.watching && snapshot.last_region.is_none() {
                            if let Err(err) = service.start_snip(&app, "watch".to_string()) {
                                crate::logger::warn("ocr", &format!("Alt+Q 框选失败: {err}"));
                            }
                        } else if let Err(err) =
                            service.set_watching(&app, Arc::clone(&db), !snapshot.watching)
                        {
                            crate::logger::warn("ocr", &format!("Alt+Q 切换追翻失败: {err}"));
                        }
                    }
                    HOTKEY_CLICK_THROUGH => {
                        let click_through = service.status().click_through;
                        if let Err(err) =
                            service.set_config(&app, None, None, Some(!click_through))
                        {
                            crate::logger::warn("ocr", &format!("Alt+C 切换鼠标穿透失败: {err}"));
                        }
                    }
                    _ => {}
                }
            }
        }
        if !dispatched {
            thread::sleep(Duration::from_millis(10));
        }
    }

    unsafe {
        let hwnd = std::ptr::null_mut();
        UnregisterHotKey(hwnd, HOTKEY_SNIP);
        UnregisterHotKey(hwnd, HOTKEY_WATCH);
        UnregisterHotKey(hwnd, HOTKEY_CLICK_THROUGH);
    }
}

// ---------------------------------------------------------------------------
// 服务内部状态
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct StateInner {
    overlay_open: bool,
    source_lang: String,
    watching: bool,
    watch_interval_ms: u64,
    click_through: bool,
    last_region: Option<OcrRegion>,
    last_source: String,
    last_translated: String,
    last_elapsed_ms: u64,
    last_error: String,
    /// 最近一次翻译所用语种，用于判断 `last_source` 的译文缓存是否仍有效。
    cache_lang: String,
    snip_mode: String,
}

impl Default for StateInner {
    fn default() -> Self {
        Self {
            overlay_open: false,
            source_lang: DEFAULT_SOURCE_LANG.to_string(),
            watching: false,
            watch_interval_ms: DEFAULT_WATCH_INTERVAL_MS,
            click_through: false,
            last_region: None,
            last_source: String::new(),
            last_translated: String::new(),
            last_elapsed_ms: 0,
            last_error: String::new(),
            cache_lang: String::new(),
            snip_mode: String::new(),
        }
    }
}

struct OcrInner {
    state: Mutex<StateInner>,
    engine: Mutex<Option<RunningEngine>>,
    hotkey: Mutex<Option<HotkeyControl>>,
    watch_gen: AtomicU64,
    overlay_creating: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl OcrInner {
    fn new() -> Self {
        Self {
            state: Mutex::new(StateInner::default()),
            engine: Mutex::new(None),
            hotkey: Mutex::new(None),
            watch_gen: AtomicU64::new(0),
            overlay_creating: AtomicBool::new(false),
        }
    }

    fn source_lang(&self) -> String {
        lock(&self.state).source_lang.clone()
    }

    fn is_overlay_open(&self) -> bool {
        lock(&self.state).overlay_open
    }

    fn set_overlay_open(&self, open: bool) {
        lock(&self.state).overlay_open = open;
    }

    fn is_watching(&self) -> bool {
        lock(&self.state).watching
    }

    fn watch_interval_ms(&self) -> u64 {
        lock(&self.state).watch_interval_ms
    }

    fn is_click_through(&self) -> bool {
        lock(&self.state).click_through
    }

    fn last_region(&self) -> Option<OcrRegion> {
        lock(&self.state).last_region.clone()
    }

    fn set_last_region(&self, region: Option<OcrRegion>) {
        lock(&self.state).last_region = region;
    }

    fn snip_mode(&self) -> String {
        lock(&self.state).snip_mode.clone()
    }

    fn set_snip_mode(&self, mode: &str) {
        lock(&self.state).snip_mode = mode.to_string();
    }

    fn set_error(&self, message: String) {
        lock(&self.state).last_error = message;
    }

    fn clear_error(&self) {
        lock(&self.state).last_error.clear();
    }

    fn touch_elapsed(&self, elapsed_ms: u64) {
        lock(&self.state).last_elapsed_ms = elapsed_ms;
    }

    fn cached_translation(&self, source: &str, lang: &str) -> Option<String> {
        let state = lock(&self.state);
        if state.cache_lang == lang && state.last_source == source && !state.last_translated.is_empty()
        {
            Some(state.last_translated.clone())
        } else {
            None
        }
    }

    fn apply_result(&self, source: &str, translated: &str, elapsed_ms: u64, lang: &str) {
        let mut state = lock(&self.state);
        state.last_source = source.to_string();
        state.last_translated = translated.to_string();
        state.last_elapsed_ms = elapsed_ms;
        state.last_error.clear();
        state.cache_lang = lang.to_string();
    }

    fn snapshot(&self) -> OcrStateSnapshot {
        let engine_lang = {
            let guard = lock(&self.engine);
            guard.as_ref().map(|engine| engine.lang.clone())
        };
        let StateInner {
            overlay_open,
            source_lang,
            watching,
            watch_interval_ms,
            click_through,
            last_region,
            last_source,
            last_translated,
            last_elapsed_ms,
            last_error,
            ..
        } = lock(&self.state).clone();
        let engine_ready = engine_lang.as_deref() == Some(source_lang.as_str());
        OcrStateSnapshot {
            overlay_open,
            source_lang,
            watching,
            watch_interval_ms,
            click_through,
            last_region,
            last_source,
            last_translated,
            last_elapsed_ms,
            last_error,
            engine_ready,
        }
    }

    fn watch_generation_active(&self, generation: u64) -> bool {
        self.watch_gen.load(AtomicOrdering::SeqCst) == generation
    }

    fn stop_watch(&self) {
        self.watch_gen.fetch_add(1, AtomicOrdering::SeqCst);
    }

    fn spawn_watch_thread(self: &Arc<Self>, app: AppHandle, db: Arc<Db>) {
        let generation = self.watch_gen.fetch_add(1, AtomicOrdering::SeqCst) + 1;
        let inner = Arc::clone(self);
        thread::spawn(move || {
            let service = OcrService { inner };
            service.watch_loop(app, db, generation);
        });
    }

    fn start_hotkeys(self: &Arc<Self>, app: AppHandle, db: Arc<Db>) {
        let mut guard = lock(&self.hotkey);
        if let Some(control) = guard.as_ref() {
            if !control.stop.load(AtomicOrdering::SeqCst) {
                // 已在监听，幂等返回
                return;
            }
            if let Some(old) = guard.take() {
                if let Some(handle) = old.handle {
                    let _ = handle.join();
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (app, db);
        }
        #[cfg(windows)]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let weak = Arc::downgrade(self);
            let thread_stop = Arc::clone(&stop);
            let handle = thread::spawn(move || hotkey_loop(weak, app, db, thread_stop));
            *guard = Some(HotkeyControl {
                stop,
                handle: Some(handle),
            });
        }
    }

    fn stop_hotkeys(&self) {
        let control = { lock(&self.hotkey).take() };
        if let Some(control) = control {
            control.stop.store(true, AtomicOrdering::SeqCst);
            if let Some(handle) = control.handle {
                let _ = handle.join();
            }
        }
    }

    fn shutdown_engine(&self) {
        let engine = { lock(&self.engine).take() };
        if let Some(engine) = engine {
            engine.shutdown();
        }
    }

    /// 按当前语种懒启动（或切换）常驻 OCR 子进程。
    fn ensure_engine_locked(&self, guard: &mut Option<RunningEngine>, lang: &str) -> AppResult<()> {
        let need_restart = match guard.as_ref() {
            Some(engine) => engine.lang != lang,
            None => true,
        };
        if !need_restart {
            return Ok(());
        }
        // 切换语种：优雅关闭旧子进程
        if let Some(old) = guard.take() {
            old.shutdown();
        }
        if !self.is_overlay_open() {
            return Err(AppError::InvalidInput("屏幕翻译悬浮窗未打开".into()));
        }
        let exe = find_rapidocr_exe().ok_or_else(|| {
            AppError::InvalidInput(format!(
                "未找到 RapidOCR-json.exe，请把 RapidOCR-json 放到 {}（模型位于其 models/ 目录）",
                default_ocr_root_display()
            ))
        })?;
        *guard = Some(start_engine(&exe, lang)?);
        Ok(())
    }

    /// 抓图 BMP → 写临时文件（优先 `<ocr_dir>/.tmp_capture.bmp`，不可写则回退系统 temp）→ OCR。
    fn ocr_bgr(&self, bgr: &[u8], width: u32, height: u32) -> AppResult<String> {
        let lang = self.source_lang();
        let mut guard = lock(&self.engine);
        let mut last_err: Option<AppError> = None;
        for _attempt in 0..2 {
            self.ensure_engine_locked(&mut guard, &lang)?;
            let Some(engine) = guard.as_mut() else {
                return Err(AppError::Internal("RapidOCR 引擎尚未启动".into()));
            };
            let bmp = encode_bmp_24(bgr, width, height);
            let work_path = engine.work_dir.join(".tmp_capture.bmp");
            let image_path = match fs::write(&work_path, &bmp) {
                Ok(()) => work_path,
                Err(_) => {
                    let fallback = std::env::temp_dir().join("saku_ocr_capture.bmp");
                    fs::write(&fallback, &bmp).map_err(|err| {
                        AppError::Internal(format!("写入屏幕截图临时 BMP 失败: {err}"))
                    })?;
                    fallback
                }
            };
            match request_ocr(engine, &image_path) {
                Ok(text) => return Ok(text),
                Err(err) => {
                    // 子进程可能已崩溃：关掉后重建再试一次
                    last_err = Some(err);
                    if let Some(old) = guard.take() {
                        old.shutdown();
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| AppError::Internal("RapidOCR 识别失败".into())))
    }
}

// ---------------------------------------------------------------------------
// 对外服务
// ---------------------------------------------------------------------------

/// 屏幕 OCR 翻译服务（线程安全；内部共享 `Arc<OcrInner>`，供 `AppState` 持有）。
#[derive(Clone)]
pub struct OcrService {
    inner: Arc<OcrInner>,
}

impl Default for OcrService {
    fn default() -> Self {
        Self::new()
    }
}

impl OcrService {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(OcrInner::new()),
        }
    }

    pub fn status(&self) -> OcrStateSnapshot {
        self.inner.snapshot()
    }

    /// 打开屏幕翻译悬浮窗；已存在则显示并聚焦。Windows 上在后台线程创建窗口以规避 WebView2 死锁。
    pub fn open_overlay(&self, app: &AppHandle, db: Arc<Db>) -> AppResult<OcrStateSnapshot> {
        if let Some(win) = app.get_webview_window(OCR_OVERLAY_LABEL) {
            let _ = win.set_ignore_cursor_events(self.inner.is_click_through());
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
            self.inner.set_overlay_open(true);
            self.inner.start_hotkeys(app.clone(), db);
            let snapshot = self.status();
            let _ = app.emit(OCR_STATE_EVENT, &snapshot);
            return Ok(snapshot);
        }
        self.inner.set_overlay_open(true);
        self.inner.start_hotkeys(app.clone(), db);
        if self.inner.overlay_creating.swap(true, AtomicOrdering::SeqCst) {
            return Ok(self.status());
        }
        let app_clone = app.clone();
        let inner = Arc::clone(&self.inner);
        thread::spawn(move || {
            let result = build_overlay_window(&app_clone);
            inner.overlay_creating.store(false, AtomicOrdering::SeqCst);
            match result {
                Ok(win) => {
                    if !inner.is_overlay_open() {
                        // 创建期间悬浮窗已被关闭
                        let _ = win.close();
                        return;
                    }
                    let _ = win.set_ignore_cursor_events(inner.is_click_through());
                    let _ = win.show();
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                    let snapshot = inner.snapshot();
                    let _ = app_clone.emit(OCR_STATE_EVENT, &snapshot);
                }
                Err(err) => {
                    if app_clone.get_webview_window(OCR_OVERLAY_LABEL).is_none() {
                        inner.set_overlay_open(false);
                        inner.set_error(err.to_string());
                    }
                    crate::logger::warn("ocr", &format!("创建屏幕翻译悬浮窗失败: {err}"));
                    let snapshot = inner.snapshot();
                    let _ = app_clone.emit(OCR_STATE_EVENT, &snapshot);
                }
            }
        });
        Ok(self.status())
    }

    /// 关闭悬浮窗与选区，停止追翻/热键并释放 RapidOCR-json.exe 内存。
    pub fn close_overlay(&self, app: &AppHandle) -> AppResult<()> {
        {
            let mut state = lock(&self.inner.state);
            state.overlay_open = false;
            state.watching = false;
            state.cache_lang.clear();
            state.snip_mode.clear();
        }
        self.inner.stop_watch();
        self.inner.stop_hotkeys();
        for label in [OCR_OVERLAY_LABEL, OCR_SNIP_LABEL] {
            if let Some(win) = app.get_webview_window(label) {
                if win.close().is_err() {
                    let _ = win.hide();
                }
            }
        }
        self.inner.shutdown_engine();
        let snapshot = self.status();
        let _ = app.emit(OCR_STATE_EVENT, &snapshot);
        Ok(())
    }

    /// 打开（或复用）全屏无边框透明选区遮罩。`mode` 决定选区确认后的行为（`once` / `watch`）。
    pub fn start_snip(&self, app: &AppHandle, mode: String) -> AppResult<()> {
        let mode = normalize_snip_mode(&mode);
        if !self.inner.is_overlay_open() {
            return Err(AppError::InvalidInput("屏幕翻译悬浮窗未打开".into()));
        }
        let app_clone = app.clone();
        let inner = Arc::clone(&self.inner);
        // WebView2 下窗口 build 不能在命令线程同步执行，统一在后台线程创建/显示
        thread::spawn(move || {
            if !inner.is_overlay_open() {
                return;
            }
            if let Some(win) = app_clone.get_webview_window(OCR_SNIP_LABEL) {
                if inner.snip_mode() == mode {
                    apply_virtual_screen_bounds(&win);
                    let _ = win.show();
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                    return;
                }
                // 模式变化需要重建窗口以刷新 URL 里的 mode 参数
                let _ = win.hide();
                let _ = win.close();
                for _ in 0..40 {
                    thread::sleep(Duration::from_millis(25));
                    if app_clone.get_webview_window(OCR_SNIP_LABEL).is_none() {
                        break;
                    }
                }
            }
            if !inner.is_overlay_open() {
                return;
            }
            match build_snip_window(&app_clone, mode) {
                Ok(win) => {
                    inner.set_snip_mode(mode);
                    apply_virtual_screen_bounds(&win);
                    let _ = win.show();
                    let _ = win.set_focus();
                }
                Err(err) => {
                    if inner.is_overlay_open() {
                        inner.set_error(err.to_string());
                        let snapshot = inner.snapshot();
                        let _ = app_clone.emit(OCR_STATE_EVENT, &snapshot);
                    }
                    crate::logger::warn("ocr", &format!("打开屏幕框选窗口失败: {err}"));
                }
            }
        });
        Ok(())
    }

    /// 取消框选：关闭选区遮罩窗口。
    pub fn cancel_snip(&self, app: &AppHandle) -> AppResult<()> {
        if let Some(win) = app.get_webview_window(OCR_SNIP_LABEL) {
            if let Err(err) = win.close() {
                crate::logger::warn("ocr", &format!("关闭屏幕选区窗口失败: {err}"));
                let _ = win.hide();
            }
        }
        Ok(())
    }

    /// 选区确认：关闭遮罩 → 等待 120ms → 抓图 OCR → 翻译 → 推送 `ocr://state`；
    /// `mode == "watch"` 时启动自动追翻守护线程。
    pub fn submit_region(
        &self,
        app: &AppHandle,
        db: Arc<Db>,
        mode: String,
        region: OcrRegion,
    ) -> AppResult<OcrTranslateResult> {
        let _ = self.cancel_snip(app);
        // 等遮罩彻底消失，避免把选区框截进画面
        thread::sleep(Duration::from_millis(120));
        self.inner.set_last_region(Some(region.clone()));

        let result = self.recognize_and_translate(&db, &region);
        match result {
            Ok(result) => {
                if normalize_snip_mode(&mode) == "watch" {
                    lock(&self.inner.state).watching = true;
                    if self.inner.is_overlay_open() {
                        self.inner.spawn_watch_thread(app.clone(), Arc::clone(&db));
                    }
                }
                let snapshot = self.status();
                let _ = app.emit(OCR_STATE_EVENT, &snapshot);
                Ok(result)
            }
            Err(err) => {
                self.inner.set_error(err.to_string());
                let snapshot = self.status();
                let _ = app.emit(OCR_STATE_EVENT, &snapshot);
                Err(err)
            }
        }
    }

    /// 对最近一次选区立即重新识别并翻译一次。
    pub fn run_once_last_region(
        &self,
        app: &AppHandle,
        db: Arc<Db>,
    ) -> AppResult<OcrTranslateResult> {
        let Some(region) = self.inner.last_region() else {
            return Err(AppError::InvalidInput("尚无选区，请先框选屏幕区域".into()));
        };
        match self.recognize_and_translate(&db, &region) {
            Ok(result) => {
                let snapshot = self.status();
                let _ = app.emit(OCR_STATE_EVENT, &snapshot);
                Ok(result)
            }
            Err(err) => {
                self.inner.set_error(err.to_string());
                let snapshot = self.status();
                let _ = app.emit(OCR_STATE_EVENT, &snapshot);
                Err(err)
            }
        }
    }

    /// 暂停/恢复对 `last_region` 的自动追翻。
    pub fn set_watching(
        &self,
        app: &AppHandle,
        db: Arc<Db>,
        watching: bool,
    ) -> AppResult<OcrStateSnapshot> {
        lock(&self.inner.state).watching = watching;
        if watching {
            if self.inner.last_region().is_some() {
                self.inner.spawn_watch_thread(app.clone(), db);
            }
        } else {
            self.inner.stop_watch();
        }
        let snapshot = self.status();
        let _ = app.emit(OCR_STATE_EVENT, &snapshot);
        Ok(snapshot)
    }

    /// 更新源语言、刷新间隔（钳制 350..=5000ms）、鼠标穿透，并广播状态。
    pub fn set_config(
        &self,
        app: &AppHandle,
        source_lang: Option<String>,
        watch_interval_ms: Option<u64>,
        click_through: Option<bool>,
    ) -> AppResult<OcrStateSnapshot> {
        let mut lang_changed = false;
        {
            let mut state = lock(&self.inner.state);
            if let Some(lang) = source_lang {
                let lang = lang.trim().to_ascii_lowercase();
                if !lang.is_empty() && lang != state.source_lang {
                    state.source_lang = lang;
                    // 译文缓存失效；下次识别按新模型懒重启子进程
                    state.cache_lang.clear();
                    lang_changed = true;
                }
            }
            if let Some(interval) = watch_interval_ms {
                state.watch_interval_ms = interval.clamp(MIN_WATCH_INTERVAL_MS, MAX_WATCH_INTERVAL_MS);
            }
            if let Some(click_through) = click_through {
                state.click_through = click_through;
            }
        }
        if lang_changed {
            // 优雅关闭旧子进程，下次识别按新语种模型懒重启
            self.inner.shutdown_engine();
        }
        if click_through.is_some() {
            if let Some(win) = app.get_webview_window(OCR_OVERLAY_LABEL) {
                let _ = win.set_ignore_cursor_events(self.inner.is_click_through());
            }
        }
        let snapshot = self.status();
        let _ = app.emit(OCR_STATE_EVENT, &snapshot);
        Ok(snapshot)
    }

    // ---- 内部实现 ----

    fn report_error(&self, app: &AppHandle, message: String) {
        let changed = {
            let mut state = lock(&self.inner.state);
            let changed = state.last_error != message;
            state.last_error = message;
            changed
        };
        if changed {
            let snapshot = self.status();
            let _ = app.emit(OCR_STATE_EVENT, &snapshot);
        }
    }

    /// 抓图 → 识别 → 翻译（带同一画面文本的译文缓存）。
    fn recognize_and_translate(
        &self,
        db: &Db,
        region: &OcrRegion,
    ) -> AppResult<OcrTranslateResult> {
        let capture_started = Instant::now();
        let (bgr, width, height) =
            capture_region(region.x, region.y, region.width, region.height)?;
        let capture_ms = capture_started.elapsed().as_millis() as u64;
        let mut result = self.recognize_bgr_and_translate(db, &bgr, width, height)?;
        result.elapsed_ms += capture_ms;
        self.inner.touch_elapsed(result.elapsed_ms);
        Ok(result)
    }

    fn recognize_bgr_and_translate(
        &self,
        db: &Db,
        bgr: &[u8],
        width: u32,
        height: u32,
    ) -> AppResult<OcrTranslateResult> {
        let started = Instant::now();
        let lang = self.inner.source_lang();
        let source_text = self.inner.ocr_bgr(bgr, width, height)?;
        let line_count = source_text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();

        if source_text.trim().is_empty() {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let unchanged = {
                let state = lock(&self.inner.state);
                state.last_source.is_empty() && state.cache_lang == lang
            };
            if unchanged {
                self.inner.touch_elapsed(elapsed_ms);
                return Ok(OcrTranslateResult {
                    source_text: String::new(),
                    translated_text: String::new(),
                    elapsed_ms,
                    from_cache: true,
                    line_count: 0,
                });
            }
            self.inner.apply_result("", "", elapsed_ms, &lang);
            self.inner.set_error("未识别到文字".to_string());
            return Ok(OcrTranslateResult {
                source_text: String::new(),
                translated_text: String::new(),
                elapsed_ms,
                from_cache: false,
                line_count: 0,
            });
        }

        if let Some(translated) = self.inner.cached_translation(&source_text, &lang) {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            self.inner.clear_error();
            self.inner.touch_elapsed(elapsed_ms);
            return Ok(OcrTranslateResult {
                source_text,
                translated_text: translated,
                elapsed_ms,
                from_cache: true,
                line_count,
            });
        }

        let translated = crate::translation::translate_live_text(db, &source_text, &lang, "zh-CN")?;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        self.inner.apply_result(&source_text, &translated, elapsed_ms, &lang);
        Ok(OcrTranslateResult {
            source_text,
            translated_text: translated,
            elapsed_ms,
            from_cache: false,
            line_count,
        })
    }

    /// 自动追翻守护循环：像素级敏锐检测变化 + 打字机防半句稳帧等待，
    /// 仅当画面变化且 OCR 文本变化时才重新翻译并推送。
    fn watch_loop(&self, app: AppHandle, db: Arc<Db>, generation: u64) {
        let mut last_bgr: Option<(Vec<u8>, u32, u32)> = None;
        loop {
            if !self.inner.watch_generation_active(generation) {
                return;
            }
            let interval = self.inner.watch_interval_ms();
            if !self.sleep_watch_tick(generation, interval) {
                return;
            }
            if !self.inner.watch_generation_active(generation) || !self.inner.is_watching() {
                continue;
            }
            let Some(region) = self.inner.last_region() else {
                continue;
            };
            let (mut bgr, mut width, mut height) =
                match capture_region(region.x, region.y, region.width, region.height) {
                    Ok(captured) => captured,
                    Err(err) => {
                        self.report_error(&app, format!("追翻抓图失败: {err}"));
                        continue;
                    }
                };
            let unchanged = last_bgr
                .as_ref()
                .map(|(prev, pw, ph)| {
                    *pw == width
                        && *ph == height
                        && !frames_pixels_changed(prev, &bgr, width as usize, height as usize)
                })
                .unwrap_or(false);
            if unchanged {
                continue;
            }

            // 打字机防半句稳帧：检测到变化后短暂等待文字打印定格（最多等 2 拍约 420ms）。
            for _ in 0..2 {
                if !self.sleep_watch_tick(generation, 210) {
                    return;
                }
                if !self.inner.is_watching() {
                    break;
                }
                if let Ok((next_bgr, nw, nh)) =
                    capture_region(region.x, region.y, region.width, region.height)
                {
                    let still_changing = nw != width
                        || nh != height
                        || frames_pixels_changed(&bgr, &next_bgr, nw as usize, nh as usize);
                    bgr = next_bgr;
                    width = nw;
                    height = nh;
                    if !still_changing {
                        break;
                    }
                } else {
                    break;
                }
            }

            let result = match self.recognize_bgr_and_translate(&db, &bgr, width, height) {
                Ok(result) => result,
                Err(err) => {
                    self.report_error(&app, format!("追翻识别失败: {err}"));
                    continue;
                }
            };
            last_bgr = Some((bgr, width, height));
            if !self.inner.watch_generation_active(generation) {
                return;
            }
            if result.from_cache {
                // OCR 文本未变化：跳过翻译，也不推送
                continue;
            }
            let snapshot = self.status();
            let _ = app.emit(OCR_STATE_EVENT, &snapshot);
        }
    }

    fn sleep_watch_tick(&self, generation: u64, interval_ms: u64) -> bool {
        let mut remaining = interval_ms;
        while remaining > 0 {
            if !self.inner.watch_generation_active(generation) {
                return false;
            }
            let step = remaining.min(50);
            thread::sleep(Duration::from_millis(step));
            remaining -= step;
        }
        self.inner.watch_generation_active(generation)
    }
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn block(
        x_min: f64,
        y_min: f64,
        x_max: f64,
        y_max: f64,
        score: f64,
        text: &str,
    ) -> OcrBlock {
        OcrBlock {
            x_min,
            y_min,
            x_max,
            y_max,
            score,
            text: text.to_string(),
        }
    }

    #[test]
    fn merge_ocr_blocks_same_line_and_newlines() {
        let blocks = vec![
            block(120.0, 10.0, 200.0, 40.0, 0.99, "world"),
            block(10.0, 12.0, 100.0, 42.0, 0.98, "Hello"),
            block(10.0, 100.0, 120.0, 130.0, 0.97, "second line"),
        ];
        assert_eq!(merge_ocr_blocks(&blocks), "Hello world\nsecond line");
    }

    #[test]
    fn merge_ocr_blocks_filters_low_confidence_and_empty() {
        let blocks = vec![
            block(0.0, 0.0, 50.0, 20.0, 0.30, "noise"),
            block(0.0, 0.0, 50.0, 20.0, 0.99, "   "),
            block(0.0, 0.0, 50.0, 20.0, 0.60, "keep"),
            block(0.0, 40.0, 50.0, 60.0, 0.44, "drop"),
            block(0.0, 80.0, 50.0, 100.0, 0.45, "edge"),
        ];
        assert_eq!(merge_ocr_blocks(&blocks), "keep\nedge");
    }

    #[test]
    fn merge_ocr_blocks_cjk_joins_without_space() {
        let blocks = vec![
            block(0.0, 0.0, 50.0, 20.0, 0.9, "こんにちは"),
            block(55.0, 0.0, 120.0, 20.0, 0.9, "世界"),
        ];
        assert_eq!(merge_ocr_blocks(&blocks), "こんにちは世界");
    }

    #[test]
    fn bmp_header_and_row_alignment() {
        let width = 5usize;
        let height = 2usize;
        let bgr = vec![0u8; width * height * 3];
        let bmp = encode_bmp_24(&bgr, width as u32, height as u32);
        let stride = (width * 3 + 3) & !3usize;
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 54 + stride * height);
        assert_eq!(
            u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize,
            bmp.len()
        );
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(u32::from_le_bytes(bmp[14..18].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 5);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 24);
        assert_eq!(
            u32::from_le_bytes(bmp[34..38].try_into().unwrap()) as usize,
            stride * height
        );
        // 每行末尾 1 字节填充为 0
        assert_eq!(bmp[54 + stride - 1], 0);
        assert_eq!(bmp[54 + stride * 2 - 1], 0);
    }

    #[test]
    fn bmp_rows_are_written_bottom_up() {
        let width = 1usize;
        let height = 2usize;
        let bgr = vec![0x10, 0x10, 0x10, 0x20, 0x20, 0x20];
        let bmp = encode_bmp_24(&bgr, width as u32, height as u32);
        let stride = (width * 3 + 3) & !3usize;
        assert_eq!(&bmp[54..54 + 3], &[0x20, 0x20, 0x20]);
        assert_eq!(&bmp[54 + stride..54 + stride + 3], &[0x10, 0x10, 0x10]);
        assert_eq!(bmp[54 + stride - 1], 0);
        assert_eq!(bmp[54 + stride * 2 - 1], 0);
    }

    #[test]
    fn frames_similar_detects_same_and_changed() {
        let width = 32usize;
        let height = 32usize;
        let a = vec![20u8; width * height * 3];
        let b = vec![22u8; width * height * 3];
        let c = vec![90u8; width * height * 3];
        let fa = compute_frame_fingerprint(&a, width, height);
        let fb = compute_frame_fingerprint(&b, width, height);
        let fc = compute_frame_fingerprint(&c, width, height);
        assert_eq!(fa, [20u8; 64]);
        assert!(frames_similar(&fa, &fb));
        assert!(!frames_similar(&fa, &fc));
        // 空输入不 panic
        assert_eq!(compute_frame_fingerprint(&[], 0, 0), [0u8; 64]);

        // 模拟黑底细白字换句（仅 3% 像素变化，旧 8x8 均值会漏检，新像素级检测必须命中）
        let w = 200usize;
        let h = 40usize;
        let mut line1 = vec![15u8; w * h * 3];
        let mut line2 = vec![15u8; w * h * 3];
        for x in 10..50 {
            for y in 15..20 {
                let off1 = (y * w + x) * 3;
                line1[off1] = 240;
                line1[off1 + 1] = 240;
                line1[off1 + 2] = 240;
                let off2 = (y * w + x + 60) * 3;
                line2[off2] = 240;
                line2[off2 + 1] = 240;
                line2[off2 + 2] = 240;
            }
        }
        assert!(!frames_pixels_changed(&line1, &line1, w, h));
        assert!(frames_pixels_changed(&line1, &line2, w, h));
    }

    #[test]
    fn model_args_mapping() {
        let base_checks = |args: &[String]| {
            assert!(args.contains(&"--models=models".to_string()));
            assert!(args.contains(&"--cls=ch_ppocr_mobile_v2.0_cls_infer.onnx".to_string()));
            assert!(args.contains(&"--ensureAscii=0".to_string()));
        };

        let ja = model_args_for_lang("ja");
        base_checks(&ja);
        assert!(ja.contains(&"--det=ch_PP-OCRv3_det_infer.onnx".to_string()));
        assert!(ja.contains(&"--rec=rec_japan_PP-OCRv3_infer.onnx".to_string()));
        assert!(ja.contains(&"--keys=dict_japan.txt".to_string()));

        let en = model_args_for_lang("en");
        base_checks(&en);
        assert!(en.contains(&"--det=ch_PP-OCRv3_det_infer.onnx".to_string()));
        assert!(en.contains(&"--rec=rec_en_PP-OCRv3_infer.onnx".to_string()));
        assert!(en.contains(&"--keys=dict_chinese.txt".to_string()));

        let ko = model_args_for_lang("ko");
        base_checks(&ko);
        assert!(ko.contains(&"--det=ch_PP-OCRv3_det_infer.onnx".to_string()));
        assert!(ko.contains(&"--rec=rec_korean_PP-OCRv3_infer.onnx".to_string()));
        assert!(ko.contains(&"--keys=dict_korean.txt".to_string()));

        let ru = model_args_for_lang("ru");
        base_checks(&ru);
        assert!(ru.contains(&"--det=ch_PP-OCRv3_det_infer.onnx".to_string()));
        assert!(ru.contains(&"--rec=rec_cyrillic_PP-OCRv3_infer.onnx".to_string()));
        assert!(ru.contains(&"--keys=dict_cyrillic.txt".to_string()));

        let zh = model_args_for_lang("zh");
        base_checks(&zh);
        assert!(zh.contains(&"--det=ch_PP-OCRv4_det_infer.onnx".to_string()));
        assert!(zh.contains(&"--rec=rec_ch_PP-OCRv4_infer.onnx".to_string()));
        assert!(zh.contains(&"--keys=dict_chinese.txt".to_string()));

        // 未知语种与带地区后缀写法回落到中英混合 V4
        assert_eq!(model_args_for_lang("auto"), zh);
        assert_eq!(model_args_for_lang("zh-CN"), zh);
        assert_eq!(model_args_for_lang("ja-JP"), ja);
    }
}
