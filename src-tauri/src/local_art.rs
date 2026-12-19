//! 本地封面与样本图自动提取（RPG Maker MV / MZ 等目录结构）。
//!
//! 纯 Rust 实现：扫描游戏目录 → 打分排序 → 解密/缓存预览 → 导入 SakuMeta。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::error::{AppError, AppResult};
use crate::metadata;
use crate::models::MetaImageKind;
use crate::scanner;

const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
const PNG_IHDR_HEADER: [u8; 16] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
];
const RPGMV_HEADER: &[u8; 8] = b"RPGMV\0\0\0";

const SKIP_DIRS: [&str; 5] = [".saku", "node_modules", "save", "saves", "sakumeta"];
const MAX_SUBDIRS: usize = 32;
const MAX_PICTURE_SCAN: usize = 200;
const MAX_PICTURE_KEEP: usize = 16;

const TITLE_MIN_BYTES: u64 = 8 * 1024;
const ROOT_MIN_BYTES: u64 = 15 * 1024;
const PICTURE_MIN_BYTES: u64 = 25 * 1024;

// ---------------------------------------------------------------------------
// RPG Maker 加密图解密
// ---------------------------------------------------------------------------

/// 解析 32 位十六进制密钥为 16 字节。
fn parse_encryption_key(key_hex: &str) -> Option<[u8; 16]> {
    let hex = key_hex.trim();
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(key)
}

/// 解密 RPG Maker MV/MZ 的 `.rpgmvp` / `.png_` 加密图片。
///
/// - 校验 `RPGMV\0\0\0` 16 字节伪头；
/// - 有有效 32 位 hex 密钥时与 `out[0..16]` 逐字节 XOR；
/// - 未提供密钥或 XOR 后不是 PNG 魔数时，用标准 PNG+IHDR 头覆盖前 16 字节。
pub fn decrypt_rpgmaker_image(bytes: &[u8], key_hex: Option<&str>) -> Option<Vec<u8>> {
    if bytes.len() <= 32 || !bytes.starts_with(RPGMV_HEADER) {
        return None;
    }
    let mut out = bytes[16..].to_vec();
    if out.len() < 16 {
        return None;
    }
    let mut ok = false;
    if let Some(key) = key_hex.and_then(parse_encryption_key) {
        for (i, slot) in out.iter_mut().take(16).enumerate() {
            *slot ^= key[i];
        }
        ok = out.starts_with(&PNG_MAGIC);
    }
    if !ok {
        out[0..16].copy_from_slice(&PNG_IHDR_HEADER);
    }
    if out.starts_with(&PNG_MAGIC) {
        Some(out)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 编号 / System.json 解析
// ---------------------------------------------------------------------------

/// 从名称中提取 RJ / VJ / BJ 编号（转为大写）。
pub fn extract_code_from_name(name: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^A-Za-z0-9])((?:RJ|VJ|BJ)\d{6,8})(?:$|[^A-Za-z0-9])")
            .expect("valid code regex")
    });
    re.captures(name).map(|c| c[1].to_ascii_uppercase())
}

/// 读取 `data/System.json` 或 `www/data/System.json` 的 `title1Name` 与 `encryptionKey`。
pub(crate) fn read_rpgmaker_system_info(base: &Path) -> (Option<String>, Option<String>) {
    let candidates = [
        base.join("data").join("System.json"),
        base.join("www").join("data").join("System.json"),
    ];
    for path in candidates {
        let Ok(text) = fs::read_to_string(scanner::extend_path(&path)) else {
            continue;
        };
        let text = text.trim_start_matches('\u{feff}');
        let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
            continue;
        };
        let title = json
            .get("title1Name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let key = json
            .get("encryptionKey")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return (title, key);
    }
    (None, None)
}

// ---------------------------------------------------------------------------
// 扫描候选
// ---------------------------------------------------------------------------

/// 扫描得到的单个本地素材候选。
#[derive(Debug, Clone)]
pub struct ScannedCandidate {
    pub path: PathBuf,
    pub label: String,
    pub kind: String,
    pub encrypted: bool,
    pub key_hex: Option<String>,
    pub size_bytes: u64,
    pub score: i32,
}

fn image_ext(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "rpgmvp" | "png_" => Some(ext),
        _ => None,
    }
}

fn is_encrypted_ext(ext: &str) -> bool {
    matches!(ext, "rpgmvp" | "png_")
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn read_image_files(dir: &Path, limit: usize) -> Vec<(PathBuf, String, u64)> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(scanner::extend_path(dir)) else {
        return out;
    };
    for entry in rd.flatten() {
        if out.len() >= limit {
            break;
        }
        let path = dir.join(entry.file_name());
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(ext) = image_ext(&path) else {
            continue;
        };
        out.push((path, ext, meta.len()));
    }
    out
}

fn title_matches_file(path: &Path, title: &str) -> bool {
    let target = title.trim().to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if file_name == target {
        return true;
    }
    let stem = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let target_stem = Path::new(title.trim())
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or(title.trim())
        .to_ascii_lowercase();
    stem == target || stem == target_stem
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "title" => "标题图",
        "picture" => "图片",
        _ => "封面",
    }
}

fn push_candidate(
    found: &mut HashMap<String, ScannedCandidate>,
    game_root: &Path,
    path: PathBuf,
    kind: &str,
    score: i32,
    size_bytes: u64,
    encrypted: bool,
    key_hex: Option<String>,
) {
    let key = path_key(&path);
    if let Some(existing) = found.get(&key) {
        if existing.score >= score {
            return;
        }
    }
    let rel = path
        .strip_prefix(game_root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            path.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        });
    let label = format!("{}：{}", kind_label(kind), rel);
    found.insert(
        key,
        ScannedCandidate {
            path,
            label,
            kind: kind.to_string(),
            encrypted,
            key_hex: if encrypted { key_hex } else { None },
            size_bytes,
            score,
        },
    );
}

/// 收集 `game_root` 及其 1 级子目录（跳过 `.saku` / `node_modules` / `save` / `saves` / `SakuMeta`，
/// 最多 32 个子目录）。
fn collect_base_dirs(game_root: &Path) -> Vec<PathBuf> {
    let mut bases = vec![game_root.to_path_buf()];
    let Ok(rd) = fs::read_dir(scanner::extend_path(game_root)) else {
        return bases;
    };
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in rd.flatten() {
        let raw_path = entry.path();
        if !raw_path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if SKIP_DIRS.contains(&lower.as_str()) || name.starts_with('.') {
            continue;
        }
        subdirs.push(game_root.join(entry.file_name()));
        if subdirs.len() >= MAX_SUBDIRS {
            break;
        }
    }
    subdirs.sort();
    bases.extend(subdirs);
    bases
}

/// 扫描游戏目录下的本地素材候选，按优先级打分并降序返回（已按路径去重）。
pub fn scan_game_art_files(game_root: &Path) -> Vec<ScannedCandidate> {
    let mut found: HashMap<String, ScannedCandidate> = HashMap::new();
    if !game_root.is_dir() {
        return Vec::new();
    }

    for base in collect_base_dirs(game_root) {
        let (title1, key) = read_rpgmaker_system_info(&base);
        let key_for = |encrypted: bool| -> Option<String> {
            if encrypted {
                key.clone()
            } else {
                None
            }
        };

        // 1 / 2. 标题图目录
        for rel in ["img/titles1", "www/img/titles1", "Graphics/Titles1"] {
            let dir = base.join(rel);
            for (path, ext, size) in read_image_files(&dir, usize::MAX) {
                let encrypted = is_encrypted_ext(&ext);
                if let Some(title) = title1.as_deref() {
                    if title_matches_file(&path, title) {
                        push_candidate(
                            &mut found,
                            game_root,
                            path,
                            "title",
                            1000,
                            size,
                            encrypted,
                            key_for(encrypted),
                        );
                        continue;
                    }
                }
                if size >= TITLE_MIN_BYTES {
                    push_candidate(
                        &mut found,
                        game_root,
                        path,
                        "title",
                        800,
                        size,
                        encrypted,
                        key_for(encrypted),
                    );
                }
            }
        }

        // 3. 根目录 / 一级子目录下的图片
        for (path, ext, size) in read_image_files(&base, usize::MAX) {
            if size < ROOT_MIN_BYTES {
                continue;
            }
            let lower_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if lower_name.contains("icon")
                || lower_name.contains("cursor")
                || lower_name.contains("favicon")
            {
                continue;
            }
            let score = if ["cover", "title", "main", "pkg", "thumb"]
                .iter()
                .any(|k| lower_name.contains(k))
            {
                900
            } else {
                700
            };
            let encrypted = is_encrypted_ext(&ext);
            push_candidate(
                &mut found,
                game_root,
                path,
                "root",
                score,
                size,
                encrypted,
                key_for(encrypted),
            );
        }

        // 4. pictures 目录：最多扫描 200 张，取最大的前 16 张
        for rel in ["img/pictures", "www/img/pictures", "Graphics/Pictures"] {
            let dir = base.join(rel);
            let mut pics: Vec<(PathBuf, String, u64)> = read_image_files(&dir, MAX_PICTURE_SCAN)
                .into_iter()
                .filter(|(_, _, size)| *size >= PICTURE_MIN_BYTES)
                .collect();
            pics.sort_by(|a, b| b.2.cmp(&a.2));
            pics.truncate(MAX_PICTURE_KEEP);
            for (path, ext, size) in pics {
                let bump = ((size / (64 * 1024)) as i32).min(99);
                let encrypted = is_encrypted_ext(&ext);
                push_candidate(
                    &mut found,
                    game_root,
                    path,
                    "picture",
                    400 + bump,
                    size,
                    encrypted,
                    key_for(encrypted),
                );
            }
        }
    }

    let mut out: Vec<ScannedCandidate> = found.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });
    out
}

// ---------------------------------------------------------------------------
// 预览缓存 / 导入
// ---------------------------------------------------------------------------

/// 生成可展示的预览路径：非加密图直接返回原路径；加密图解密后缓存到
/// `SakuMeta/<repo>/<uuid>/art_cache/<blake3前16位>.png`。
pub fn ensure_preview_path(
    repo_id: i64,
    game_uuid: &str,
    c: &ScannedCandidate,
) -> AppResult<String> {
    if !c.encrypted {
        return Ok(c.path.to_string_lossy().to_string());
    }
    let raw = fs::read(scanner::extend_path(&c.path))?;
    let png = decrypt_rpgmaker_image(&raw, c.key_hex.as_deref()).ok_or_else(|| {
        AppError::InvalidInput(format!("无法解密集成本地图片：{}", c.path.display()))
    })?;
    let hex = blake3::hash(&png).to_hex();
    let short = &hex.as_str()[..16];
    let dir = metadata::game_meta_dir(repo_id, game_uuid)?.join("art_cache");
    fs::create_dir_all(scanner::extend_path(&dir))?;
    let dest = dir.join(format!("{short}.png"));
    if !scanner::extend_path(&dest).exists() {
        fs::write(scanner::extend_path(&dest), &png)?;
    }
    Ok(dest.to_string_lossy().to_string())
}

/// 导入一个本地素材候选到 SakuMeta。加密图先解密再按 PNG 字节导入。
pub fn import_art_candidate_file(
    repo_id: i64,
    game_uuid: &str,
    source_path: &Path,
    kind: MetaImageKind,
    key_hex: Option<&str>,
) -> AppResult<String> {
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "rpgmvp" | "png_") {
        let raw = fs::read(scanner::extend_path(source_path))?;
        let png = decrypt_rpgmaker_image(&raw, key_hex).ok_or_else(|| {
            AppError::InvalidInput(format!("无法解密集成本地图片：{}", source_path.display()))
        })?;
        metadata::import_meta_image_bytes(repo_id, game_uuid, &png, "png", kind)
    } else {
        metadata::import_meta_image(repo_id, game_uuid, source_path, kind)
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEY_HEX: &str = "00112233445566778899aabbccddeeff";

    fn key_bytes() -> [u8; 16] {
        parse_encryption_key(TEST_KEY_HEX).expect("valid key")
    }

    fn make_encrypted(plain: &[u8], key: Option<&str>) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + plain.len());
        out.extend_from_slice(RPGMV_HEADER);
        out.extend_from_slice(&[0u8; 8]); // 伪头剩余 8 字节
        let mut head = [0u8; 16];
        head.copy_from_slice(&plain[..16]);
        if let Some(k) = key.and_then(parse_encryption_key) {
            for i in 0..16 {
                head[i] ^= k[i];
            }
        }
        out.extend_from_slice(&head);
        out.extend_from_slice(&plain[16..]);
        out
    }

    fn png_plain() -> Vec<u8> {
        let mut plain = Vec::new();
        plain.extend_from_slice(&PNG_IHDR_HEADER);
        plain.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        plain.extend_from_slice(&[0u8; 20]);
        plain
    }

    #[test]
    fn decrypt_with_key_recovers_png() {
        let plain = png_plain();
        let enc = make_encrypted(&plain, Some(TEST_KEY_HEX));
        let out = decrypt_rpgmaker_image(&enc, Some(TEST_KEY_HEX)).expect("should decrypt");
        assert_eq!(out, plain);
        assert!(out.starts_with(&PNG_MAGIC));
    }

    #[test]
    fn decrypt_without_key_rewrites_png_header() {
        let plain = png_plain();
        let enc = make_encrypted(&plain, Some(TEST_KEY_HEX));
        let out = decrypt_rpgmaker_image(&enc, None).expect("should decrypt with header fallback");
        assert_eq!(&out[..16], &PNG_IHDR_HEADER);
        assert!(out.starts_with(&PNG_MAGIC));
        assert_eq!(&out[16..], &plain[16..]);
    }

    #[test]
    fn decrypt_rejects_invalid_input() {
        assert!(decrypt_rpgmaker_image(b"not an image", None).is_none());
        let mut short = RPGMV_HEADER.to_vec();
        short.extend_from_slice(&[0u8; 8]);
        assert!(decrypt_rpgmaker_image(&short, None).is_none());
    }

    #[test]
    fn extract_code_from_name_finds_codes() {
        assert_eq!(
            extract_code_from_name("【RJ123456】某作品").as_deref(),
            Some("RJ123456")
        );
        assert_eq!(
            extract_code_from_name("abc VJ1234567_def").as_deref(),
            Some("VJ1234567")
        );
        assert_eq!(
            extract_code_from_name("bj01234567").as_deref(),
            Some("BJ01234567")
        );
        assert_eq!(extract_code_from_name("RJ12345"), None);
        assert_eq!(extract_code_from_name("没有编号"), None);
    }

    #[test]
    fn scan_game_art_files_ranks_title_root_and_pictures() {
        let root = std::env::temp_dir().join(format!(
            "sakugame_local_art_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let www = root.join("www");
        let data = www.join("data");
        let titles = www.join("img").join("titles1");
        let pictures = www.join("img").join("pictures");
        for dir in [&data, &titles, &pictures] {
            fs::create_dir_all(dir).unwrap();
        }
        let system = serde_json::json!({
            "title1Name": "Title1",
            "encryptionKey": TEST_KEY_HEX
        });
        fs::write(data.join("System.json"), system.to_string()).unwrap();
        // 精确命中的标题图（>8KB）
        let title_path = titles.join("Title1.png");
        fs::write(&title_path, vec![7u8; 12 * 1024]).unwrap();
        // 未命名的标题图（>8KB，score 800）
        fs::write(titles.join("Other.png"), vec![7u8; 9 * 1024]).unwrap();
        // 根目录图（>15KB，名字含 cover → 900）
        let cover_path = www.join("cover.png");
        fs::write(&cover_path, vec![1u8; 16 * 1024]).unwrap();
        // pictures：两张够大 + 一张过小
        fs::write(pictures.join("pic1.png"), vec![2u8; 40 * 1024]).unwrap();
        fs::write(pictures.join("pic2.png"), vec![2u8; 30 * 1024]).unwrap();
        fs::write(pictures.join("small.png"), vec![2u8; 1 * 1024]).unwrap();

        let candidates = scan_game_art_files(&root);

        let first = candidates.first().expect("应至少命中标题图");
        assert_eq!(first.path, title_path);
        assert_eq!(first.kind, "title");
        assert_eq!(first.score, 1000);

        let cover = candidates
            .iter()
            .find(|c| c.path == cover_path)
            .expect("根目录封面应命中");
        assert_eq!(cover.kind, "root");
        assert_eq!(cover.score, 900);

        let pics: Vec<_> = candidates.iter().filter(|c| c.kind == "picture").collect();
        assert_eq!(pics.len(), 2, "过小的 pictures 图应被过滤");
        assert!(pics[0].size_bytes >= pics[1].size_bytes);

        // 分数降序
        for pair in candidates.windows(2) {
            assert!(pair[0].score >= pair[1].score);
        }
        // 去重（同一路径只出现一次）
        let mut keys: Vec<String> = candidates.iter().map(|c| path_key(&c.path)).collect();
        let total = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), total);

        let _ = fs::remove_dir_all(&root);
    }
}
