//! RPG Maker VX Ace（RGSS3）支持模块：纯 Rust、零外部工具依赖。
//!
//! 功能：
//! - `Game.rgss3a`（RGSSAD v3）只读解密；
//! - Ruby Marshal 4.8 保真 AST 编解码（对象表/符号表/IVar/UserDefined 原样保留）；
//! - VX Ace 文本提取、写回（散装 `Data/*.rvdata2` 覆盖加密包，绝不修改 `Game.rgss3a`）；
//! - `Scripts.rvdata2` 中 `SakuFontFix` 中文字体兜底脚本的幂等注入；
//! - 字节级无痕还原。

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::write::ZlibEncoder;
use flate2::Compression;

use crate::error::{AppError, AppResult};

const RGSSAD_MAGIC: &[u8; 8] = b"RGSSAD\0\x03";
const CREATED_FILES_JSON: &str = ".saku_created_files.json";
const ARCHIVE_BACKUP_DIR: &str = "archive_backup";
const ARCHIVE_NAME: &str = "Game.rgss3a";
const UNPACKED_FILES_JSON: &str = "unpacked_files.json";
const SCRIPTS_FILE: &str = "Scripts.rvdata2";
const SAKU_FONT_FIX_NAME: &str = "SakuFontFix";
const SAKU_FONT_FIX_ID: i32 = 990_001;
const SAKU_FONT_FIX_RUBY: &str = r#"# SakuGame Chinese Font Fallback (auto-managed)
begin
  _saku_fonts = ["Microsoft YaHei", "Microsoft JhengHei", "SimHei", "MS Gothic", "VL Gothic"]
  if Font.default_name.is_a?(Array)
    Font.default_name = (_saku_fonts + Font.default_name).uniq
  elsif Font.default_name.is_a?(String)
    Font.default_name = (_saku_fonts + [Font.default_name]).uniq
  else
    Font.default_name = _saku_fonts
  end
rescue Exception
end
"#;

const FIXED_EXTRACT_FILES: &[&str] = &[
    "Actors.rvdata2",
    "Classes.rvdata2",
    "Skills.rvdata2",
    "Items.rvdata2",
    "Weapons.rvdata2",
    "Armors.rvdata2",
    "Enemies.rvdata2",
    "States.rvdata2",
    "System.rvdata2",
    "CommonEvents.rvdata2",
    "Troops.rvdata2",
];

#[derive(Debug, Clone)]
pub struct VxAceTextEntry {
    pub file: String,
    pub pointer: String,
    pub source: String,
    pub kind: String,
}

/// 判断目录是否为 RPG Maker VX Ace 游戏根（含 `Game.rgss3a` 或 `Data/System.rvdata2`）。
pub fn is_vxace_root(root: &Path) -> bool {
    root.join("Game.rgss3a").is_file() || root.join("Data").join("System.rvdata2").is_file()
}

// ---------------------------------------------------------------------------
// RGSSAD v3（Game.rgss3a）只读解密
// ---------------------------------------------------------------------------

struct Rgss3aEntry {
    name: String,
    offset: u32,
    size: u32,
    key: u32,
}

struct Rgss3aArchive {
    bytes: Vec<u8>,
    entries: Vec<Rgss3aEntry>,
}

fn read_u32_le(bytes: &[u8], pos: &mut usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let slice = bytes.get(*pos..end)?;
    *pos = end;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn decrypt_rgss(key: u32, data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    let mut k = key;
    let mut i = 0usize;
    while i < out.len() {
        let block = (out.len() - i).min(4);
        for j in 0..block {
            let key_byte = ((k >> ((j % 4) * 8)) & 0xFF) as u8;
            out[i + j] ^= key_byte;
        }
        i += block;
        k = k.wrapping_mul(7).wrapping_add(3);
    }
    out
}

impl Rgss3aArchive {
    fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() < 8 || bytes.get(..8) != Some(&RGSSAD_MAGIC[..]) {
            return Err("RGSSAD v3 文件头非法".to_string());
        }
        let mut pos = 8usize;
        let seed = read_u32_le(&bytes, &mut pos).ok_or_else(|| "RGSSAD v3 缺少 seed".to_string())?;
        let dir_key = seed.wrapping_mul(9).wrapping_add(3);
        let mut entries = Vec::new();
        loop {
            let offset = read_u32_le(&bytes, &mut pos)
                .ok_or_else(|| "RGSSAD v3 目录意外结束".to_string())?
                ^ dir_key;
            if offset == 0 {
                break;
            }
            let size = read_u32_le(&bytes, &mut pos)
                .ok_or_else(|| "RGSSAD v3 目录意外结束".to_string())?
                ^ dir_key;
            let key = read_u32_le(&bytes, &mut pos)
                .ok_or_else(|| "RGSSAD v3 目录意外结束".to_string())?
                ^ dir_key;
            let name_len = read_u32_le(&bytes, &mut pos)
                .ok_or_else(|| "RGSSAD v3 目录意外结束".to_string())?
                ^ dir_key;
            let name_len = name_len as usize;
            let name_end = pos
                .checked_add(name_len)
                .ok_or_else(|| "RGSSAD v3 文件名长度溢出".to_string())?;
            let raw_name = bytes
                .get(pos..name_end)
                .ok_or_else(|| "RGSSAD v3 文件名越界".to_string())?;
            let mut name_bytes = raw_name.to_vec();
            pos = name_end;
            for (i, byte) in name_bytes.iter_mut().enumerate() {
                let key_byte = ((dir_key >> ((i % 4) * 8)) & 0xFF) as u8;
                *byte ^= key_byte;
            }
            let name = String::from_utf8_lossy(&name_bytes).replace('\\', "/");
            entries.push(Rgss3aEntry {
                name,
                offset,
                size,
                key,
            });
        }
        Ok(Self { bytes, entries })
    }

    fn find(&self, name: &str) -> Option<&Rgss3aEntry> {
        let normalized = name.replace('\\', "/");
        let wanted = normalized.trim_start_matches('/');
        self.entries
            .iter()
            .find(|entry| entry.name.trim_start_matches('/').eq_ignore_ascii_case(wanted))
    }

    fn read_entry(&self, entry: &Rgss3aEntry) -> Result<Vec<u8>, String> {
        let start = entry.offset as usize;
        let end = start
            .checked_add(entry.size as usize)
            .ok_or_else(|| "RGSSAD v3 条目偏移溢出".to_string())?;
        let raw = self
            .bytes
            .get(start..end)
            .ok_or_else(|| "RGSSAD v3 条目数据越界".to_string())?;
        Ok(decrypt_rgss(entry.key, raw))
    }

    fn read_data_file(&self, file: &str) -> Option<Vec<u8>> {
        let entry = self.find(&format!("Data/{file}"))?;
        self.read_entry(entry).ok()
    }

    fn data_file_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for entry in &self.entries {
            let name = entry.name.trim_start_matches('/');
            let rest = if let Some(rest) = name.strip_prefix("Data/") {
                Some(rest)
            } else if name
                .get(..5)
                .map(|prefix| prefix.eq_ignore_ascii_case("data/"))
                .unwrap_or(false)
            {
                name.get(5..)
            } else {
                None
            };
            let Some(rest) = rest else {
                continue;
            };
            if !rest.is_empty() && !rest.contains('/') {
                names.push(rest.to_string());
            }
        }
        names.sort();
        names.dedup();
        names
    }
}

fn open_archive(root: &Path) -> Option<Rgss3aArchive> {
    let bytes = fs::read(root.join("Game.rgss3a")).ok()?;
    Rgss3aArchive::parse(bytes).ok()
}

// ---------------------------------------------------------------------------
// Ruby Marshal 4.8 保真 AST
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum MarshalValue {
    Nil,
    True,
    False,
    Fixnum(i32),
    Symbol(usize),
    ObjRef(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum MarshalObj {
    Float {
        text: Vec<u8>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Bignum {
        negative: bool,
        words: Vec<u16>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    String {
        bytes: Vec<u8>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Regexp {
        bytes: Vec<u8>,
        flags: u8,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Array {
        items: Vec<MarshalValue>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Hash {
        entries: Vec<(MarshalValue, MarshalValue)>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    HashDefault {
        entries: Vec<(MarshalValue, MarshalValue)>,
        default: MarshalValue,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Object {
        class: usize,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Struct {
        name: usize,
        members: Vec<(usize, MarshalValue)>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    UserDefined {
        class: usize,
        bytes: Vec<u8>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    UserMarshal {
        class: usize,
        value: MarshalValue,
        ivars: Vec<(usize, MarshalValue)>,
    },
    UserClass {
        class: usize,
        inner: Box<MarshalObj>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Class {
        name: Vec<u8>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Module {
        name: Vec<u8>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    ModuleOld {
        name: Vec<u8>,
        ivars: Vec<(usize, MarshalValue)>,
    },
    Extended {
        modules: Vec<usize>,
        inner: Box<MarshalObj>,
        ivars: Vec<(usize, MarshalValue)>,
    },
}

impl MarshalObj {
    fn ivars(&self) -> &[(usize, MarshalValue)] {
        match self {
            MarshalObj::Float { ivars, .. }
            | MarshalObj::Bignum { ivars, .. }
            | MarshalObj::String { ivars, .. }
            | MarshalObj::Regexp { ivars, .. }
            | MarshalObj::Array { ivars, .. }
            | MarshalObj::Hash { ivars, .. }
            | MarshalObj::HashDefault { ivars, .. }
            | MarshalObj::Object { ivars, .. }
            | MarshalObj::Struct { ivars, .. }
            | MarshalObj::UserDefined { ivars, .. }
            | MarshalObj::UserMarshal { ivars, .. }
            | MarshalObj::UserClass { ivars, .. }
            | MarshalObj::Class { ivars, .. }
            | MarshalObj::Module { ivars, .. }
            | MarshalObj::ModuleOld { ivars, .. }
            | MarshalObj::Extended { ivars, .. } => ivars,
        }
    }

    fn ivars_mut(&mut self) -> &mut Vec<(usize, MarshalValue)> {
        match self {
            MarshalObj::Float { ivars, .. }
            | MarshalObj::Bignum { ivars, .. }
            | MarshalObj::String { ivars, .. }
            | MarshalObj::Regexp { ivars, .. }
            | MarshalObj::Array { ivars, .. }
            | MarshalObj::Hash { ivars, .. }
            | MarshalObj::HashDefault { ivars, .. }
            | MarshalObj::Object { ivars, .. }
            | MarshalObj::Struct { ivars, .. }
            | MarshalObj::UserDefined { ivars, .. }
            | MarshalObj::UserMarshal { ivars, .. }
            | MarshalObj::UserClass { ivars, .. }
            | MarshalObj::Class { ivars, .. }
            | MarshalObj::Module { ivars, .. }
            | MarshalObj::ModuleOld { ivars, .. }
            | MarshalObj::Extended { ivars, .. } => ivars,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MarshalDoc {
    pub symbols: Vec<Vec<u8>>,
    pub objects: Vec<MarshalObj>,
    pub root: MarshalValue,
}

impl MarshalDoc {
    pub fn parse(bytes: &[u8]) -> Result<MarshalDoc, String> {
        if bytes.len() < 2 || bytes[0] != 4 || bytes[1] != 8 {
            return Err("不支持的 Ruby Marshal 版本（预期 4.8）".to_string());
        }
        MarshalParser {
            reader: MarshalReader { bytes, pos: 2 },
            symbols: Vec::new(),
            objects: Vec::new(),
        }
        .parse()
    }

    pub fn serialize(&self) -> Result<Vec<u8>, String> {
        let mut writer = MarshalWriter::new(self);
        writer.write_value(&self.root)?;
        Ok(writer.finish())
    }

    fn ensure_symbol(&mut self, name: &str) -> usize {
        if let Some(index) = self
            .symbols
            .iter()
            .position(|bytes| bytes.as_slice() == name.as_bytes())
        {
            return index;
        }
        self.symbols.push(name.as_bytes().to_vec());
        self.symbols.len() - 1
    }

    fn obj(&self, value: &MarshalValue) -> Option<&MarshalObj> {
        match value {
            MarshalValue::ObjRef(id) => self.objects.get(*id),
            _ => None,
        }
    }

    fn array_items(&self, value: &MarshalValue) -> Option<&[MarshalValue]> {
        match self.obj(value)? {
            MarshalObj::Array { items, .. } => Some(items.as_slice()),
            _ => None,
        }
    }

    fn hash_entries(&self, value: &MarshalValue) -> Option<&[(MarshalValue, MarshalValue)]> {
        match self.obj(value)? {
            MarshalObj::Hash { entries, .. } | MarshalObj::HashDefault { entries, .. } => {
                Some(entries.as_slice())
            }
            _ => None,
        }
    }

    fn string_value(&self, value: &MarshalValue) -> Option<String> {
        match self.obj(value)? {
            MarshalObj::String { bytes, .. } => String::from_utf8(bytes.clone()).ok(),
            _ => None,
        }
    }

    fn fixnum_value(&self, value: &MarshalValue) -> Option<i32> {
        match value {
            MarshalValue::Fixnum(number) => Some(*number),
            _ => None,
        }
    }

    fn ivar_index_by_name(&self, obj: &MarshalObj, name: &str) -> Option<usize> {
        let wanted = name.as_bytes();
        obj.ivars().iter().position(|(symbol, _)| {
            self.symbols
                .get(*symbol)
                .map(|bytes| bytes.as_slice())
                == Some(wanted)
        })
    }

    fn ivar_by_name<'a>(&'a self, obj: &'a MarshalObj, name: &str) -> Option<&'a MarshalValue> {
        let index = self.ivar_index_by_name(obj, name)?;
        obj.ivars().get(index).map(|(_, value)| value)
    }

    fn get_ivar<'a>(&'a self, value: &MarshalValue, name: &str) -> Option<&'a MarshalValue> {
        let obj = self.obj(value)?;
        self.ivar_by_name(obj, name)
    }
}

fn write_fixnum(out: &mut Vec<u8>, value: i32) {
    if value == 0 {
        out.push(0);
        return;
    }
    if value > 0 && value < 123 {
        out.push((value + 5) as u8);
        return;
    }
    if value < 0 && value >= -123 {
        out.push((value - 5) as i8 as u8);
        return;
    }
    let bits = value as u32;
    if value > 0 {
        let mut len = 4usize;
        while len > 1 && ((bits >> (8 * (len - 1) as u32)) & 0xFF) == 0 {
            len -= 1;
        }
        out.push(len as u8);
        for i in 0..len {
            out.push(((bits >> (8 * i as u32)) & 0xFF) as u8);
        }
    } else {
        let mut len = 4usize;
        while len > 1
            && ((bits >> (8 * (len - 1) as u32)) & 0xFF) == 0xFF
            && ((bits >> (8 * (len - 2) as u32)) & 0x80) != 0
        {
            len -= 1;
        }
        out.push((-(len as i32)) as i8 as u8);
        for i in 0..len {
            out.push(((bits >> (8 * i as u32)) & 0xFF) as u8);
        }
    }
}

struct MarshalReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> MarshalReader<'a> {
    fn byte(&mut self) -> Result<u8, String> {
        let byte = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| "Marshal 数据意外结束".to_string())?;
        self.pos += 1;
        Ok(byte)
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "Marshal 长度溢出".to_string())?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "Marshal 数据意外结束".to_string())?;
        self.pos = end;
        Ok(slice)
    }

    fn long(&mut self) -> Result<i32, String> {
        let first = self.byte()? as i8;
        if first == 0 {
            return Ok(0);
        }
        if first > 4 {
            return Ok(first as i32 - 5);
        }
        if first < -4 {
            return Ok(first as i32 + 5);
        }
        // first ∈ {-4,-3,-2,-1,1,2,3,4}：后跟 |first| 个小端字节（负数为补码）。
        let mut value: u32 = if first < 0 { 0xFFFF_FFFF } else { 0 };
        for i in 0..first.unsigned_abs() as u32 {
            let byte = self.byte()? as u32;
            let shift = i * 8;
            value = (value & !(0xFFu32 << shift)) | (byte << shift);
        }
        Ok(value as i32)
    }

    fn long_len(&mut self) -> Result<usize, String> {
        let len = self.long()?;
        if len < 0 {
            return Err("Marshal 长度为负".to_string());
        }
        Ok(len as usize)
    }

    fn raw_bytes(&mut self) -> Result<Vec<u8>, String> {
        let len = self.long_len()?;
        Ok(self.take(len)?.to_vec())
    }
}

fn placeholder_obj() -> MarshalObj {
    MarshalObj::Array {
        items: Vec::new(),
        ivars: Vec::new(),
    }
}

struct MarshalParser<'a> {
    reader: MarshalReader<'a>,
    symbols: Vec<Vec<u8>>,
    objects: Vec<MarshalObj>,
}

impl<'a> MarshalParser<'a> {
    fn parse(mut self) -> Result<MarshalDoc, String> {
        let root = self.value()?;
        Ok(MarshalDoc {
            symbols: self.symbols,
            objects: self.objects,
            root,
        })
    }

    /// 为新对象占位分配 obj_id（在解析其子元素之前调用）。
    fn alloc(&mut self) -> usize {
        let id = self.objects.len();
        self.objects.push(placeholder_obj());
        id
    }

    fn symbol_ref(&mut self) -> Result<usize, String> {
        match self.value()? {
            MarshalValue::Symbol(index) => Ok(index),
            other => Err(format!("Marshal 预期符号，实际为 {other:?}")),
        }
    }

    /// `C`（UserClass）的类名在 4.8 中为 unique 原始字符串；这里兼容符号写法。
    fn class_ref(&mut self) -> Result<usize, String> {
        let next = self.reader.bytes.get(self.reader.pos).copied();
        if matches!(next, Some(b':') | Some(b';')) {
            return self.symbol_ref();
        }
        let raw = self.reader.raw_bytes()?;
        if let Some(index) = self.symbols.iter().position(|bytes| bytes == &raw) {
            return Ok(index);
        }
        self.symbols.push(raw);
        Ok(self.symbols.len() - 1)
    }

    fn ivar_pairs(&mut self) -> Result<Vec<(usize, MarshalValue)>, String> {
        let count = self.reader.long()?;
        if count < 0 || count > 10_000_000 {
            return Err(format!("Marshal 实例变量数量非法：{count}"));
        }
        let mut ivars = Vec::with_capacity((count as usize).min(4096));
        for _ in 0..count {
            let name = self.symbol_ref()?;
            let value = self.value()?;
            ivars.push((name, value));
        }
        Ok(ivars)
    }

    fn object_id(value: MarshalValue) -> Result<usize, String> {
        match value {
            MarshalValue::ObjRef(id) => Ok(id),
            other => Err(format!("Marshal 预期对象引用，实际为 {other:?}")),
        }
    }

    fn value(&mut self) -> Result<MarshalValue, String> {
        let token = self.reader.byte()?;
        match token {
            b'0' => Ok(MarshalValue::Nil),
            b'T' => Ok(MarshalValue::True),
            b'F' => Ok(MarshalValue::False),
            b'i' => Ok(MarshalValue::Fixnum(self.reader.long()?)),
            b':' => {
                let bytes = self.reader.raw_bytes()?;
                self.symbols.push(bytes);
                Ok(MarshalValue::Symbol(self.symbols.len() - 1))
            }
            b';' => {
                let index = self.reader.long()?;
                if index < 0 || index as usize >= self.symbols.len() {
                    return Err(format!("Marshal 符号链接越界：{index}"));
                }
                Ok(MarshalValue::Symbol(index as usize))
            }
            b'@' => {
                let index = self.reader.long()?;
                if index < 0 || index as usize >= self.objects.len() {
                    return Err(format!("Marshal 对象链接越界：{index}"));
                }
                Ok(MarshalValue::ObjRef(index as usize))
            }
            // IVar 包装（Ruby Marshal 4.8 规范：'I' <inner_obj> <ivar_count> (<sym> <val>)*）
            b'I' => {
                let inner = self.value()?;
                let ivars = self.ivar_pairs()?;
                match &inner {
                    MarshalValue::ObjRef(id) => {
                        let obj = self
                            .objects
                            .get_mut(*id)
                            .ok_or_else(|| format!("Marshal 对象索引越界：{id}"))?;
                        obj.ivars_mut().extend(ivars);
                        Ok(inner)
                    }
                    // Ruby 1.9+ 非 ASCII 符号也可能以 `I:<sym><ivars>` 编码，保留符号本体。
                    MarshalValue::Symbol(_) => Ok(inner),
                    other => Err(format!("Marshal IVar 包装的目标不是对象：{other:?}")),
                }
            }
            // Extended 与 UserClass/Z 的包装本身不占额外槽位：对象索引归属于被包裹对象。
            b'e' => {
                let module = self.symbol_ref()?;
                let inner = self.value()?;
                let id = Self::object_id(inner)?;
                let old = std::mem::replace(
                    self.objects
                        .get_mut(id)
                        .ok_or_else(|| format!("Marshal 对象索引越界：{id}"))?,
                    placeholder_obj(),
                );
                self.objects[id] = MarshalObj::Extended {
                    modules: vec![module],
                    inner: Box::new(old),
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'C' => {
                let class = self.class_ref()?;
                let inner = self.value()?;
                let id = Self::object_id(inner)?;
                let old = std::mem::replace(
                    self.objects
                        .get_mut(id)
                        .ok_or_else(|| format!("Marshal 对象索引越界：{id}"))?,
                    placeholder_obj(),
                );
                self.objects[id] = MarshalObj::UserClass {
                    class,
                    inner: Box::new(old),
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'"' => {
                let id = self.alloc();
                let bytes = self.reader.raw_bytes()?;
                self.objects[id] = MarshalObj::String {
                    bytes,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'/' => {
                let id = self.alloc();
                let bytes = self.reader.raw_bytes()?;
                let flags = self.reader.byte()?;
                self.objects[id] = MarshalObj::Regexp {
                    bytes,
                    flags,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'f' => {
                let id = self.alloc();
                let text = self.reader.raw_bytes()?;
                self.objects[id] = MarshalObj::Float {
                    text,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'l' => {
                let id = self.alloc();
                let sign = self.reader.byte()?;
                if sign != b'+' && sign != b'-' {
                    return Err(format!("Marshal Bignum 符号非法：{sign:#x}"));
                }
                let count = self.reader.long_len()?;
                if count > 10_000_000 {
                    return Err("Marshal Bignum 长度过大".to_string());
                }
                let raw_words = self.reader.take(count.checked_mul(2).ok_or_else(|| "Marshal Bignum 字节数溢出".to_string())?)?;
                let mut words = Vec::with_capacity(count.min(4096));
                for chunk in raw_words.chunks_exact(2) {
                    words.push(u16::from_le_bytes([chunk[0], chunk[1]]));
                }
                self.objects[id] = MarshalObj::Bignum {
                    negative: sign == b'-',
                    words,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'[' => {
                let id = self.alloc();
                let len = self.reader.long_len()?;
                if len > 50_000_000 {
                    return Err("Marshal 数组长度过大".to_string());
                }
                let mut items = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    items.push(self.value()?);
                }
                self.objects[id] = MarshalObj::Array {
                    items,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'{' | b'}' => {
                let id = self.alloc();
                let len = self.reader.long_len()?;
                if len > 50_000_000 {
                    return Err("Marshal 哈希长度过大".to_string());
                }
                let mut entries = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    let key = self.value()?;
                    let value = self.value()?;
                    entries.push((key, value));
                }
                self.objects[id] = if token == b'}' {
                    let default = self.value()?;
                    MarshalObj::HashDefault {
                        entries,
                        default,
                        ivars: Vec::new(),
                    }
                } else {
                    MarshalObj::Hash {
                        entries,
                        ivars: Vec::new(),
                    }
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'o' => {
                let id = self.alloc();
                let class = self.symbol_ref()?;
                let ivars = self.ivar_pairs()?;
                self.objects[id] = MarshalObj::Object { class, ivars };
                Ok(MarshalValue::ObjRef(id))
            }
            b'S' => {
                let id = self.alloc();
                let name = self.symbol_ref()?;
                let count = self.reader.long_len()?;
                if count > 10_000_000 {
                    return Err("Marshal Struct 成员数量过大".to_string());
                }
                let mut members = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    let member_name = self.symbol_ref()?;
                    let member_value = self.value()?;
                    members.push((member_name, member_value));
                }
                self.objects[id] = MarshalObj::Struct {
                    name,
                    members,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            // Ruby Marshal 4.8: 小写 'u' 为 TYPE_USERDEF（_dump 原始字节，如 RPG Maker Table/Color/Tone）
            b'u' => {
                let id = self.alloc();
                let class = self.symbol_ref()?;
                let bytes = self.reader.raw_bytes()?;
                self.objects[id] = MarshalObj::UserDefined {
                    class,
                    bytes,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            // Ruby Marshal 4.8: 大写 'U' 为 TYPE_USRMARSHAL（marshal_dump 嵌套值）
            b'U' => {
                let id = self.alloc();
                let class = self.symbol_ref()?;
                let value = self.value()?;
                self.objects[id] = MarshalObj::UserMarshal {
                    class,
                    value,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'c' => {
                let id = self.alloc();
                let name = self.reader.raw_bytes()?;
                self.objects[id] = MarshalObj::Class {
                    name,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'm' => {
                let id = self.alloc();
                let name = self.reader.raw_bytes()?;
                self.objects[id] = MarshalObj::Module {
                    name,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            b'M' => {
                let id = self.alloc();
                let name = self.reader.raw_bytes()?;
                self.objects[id] = MarshalObj::ModuleOld {
                    name,
                    ivars: Vec::new(),
                };
                Ok(MarshalValue::ObjRef(id))
            }
            other => Err(format!("Marshal 类型标记不支持：{other:#x}")),
        }
    }
}

struct MarshalWriter<'a> {
    doc: &'a MarshalDoc,
    out: Vec<u8>,
    sym_map: HashMap<usize, usize>,
    obj_map: HashMap<usize, usize>,
    next_obj: usize,
}

impl<'a> MarshalWriter<'a> {
    fn new(doc: &'a MarshalDoc) -> Self {
        Self {
            doc,
            out: vec![4, 8],
            sym_map: HashMap::new(),
            obj_map: HashMap::new(),
            next_obj: 0,
        }
    }

    fn finish(self) -> Vec<u8> {
        self.out
    }

    fn write_len(&mut self, len: usize) {
        write_fixnum(&mut self.out, len as i32);
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_len(bytes.len());
        self.out.extend_from_slice(bytes);
    }

    fn write_symbol(&mut self, old: usize) -> Result<(), String> {
        if let Some(&index) = self.sym_map.get(&old) {
            self.out.push(b';');
            write_fixnum(&mut self.out, index as i32);
            return Ok(());
        }
        let doc = self.doc;
        let bytes = doc
            .symbols
            .get(old)
            .ok_or_else(|| format!("Marshal 符号索引越界：{old}"))?;
        self.out.push(b':');
        self.write_bytes(bytes);
        let index = self.sym_map.len();
        self.sym_map.insert(old, index);
        Ok(())
    }

    fn write_value(&mut self, value: &MarshalValue) -> Result<(), String> {
        match value {
            MarshalValue::Nil => {
                self.out.push(b'0');
                Ok(())
            }
            MarshalValue::True => {
                self.out.push(b'T');
                Ok(())
            }
            MarshalValue::False => {
                self.out.push(b'F');
                Ok(())
            }
            MarshalValue::Fixnum(number) => {
                self.out.push(b'i');
                write_fixnum(&mut self.out, *number);
                Ok(())
            }
            MarshalValue::Symbol(symbol) => self.write_symbol(*symbol),
            MarshalValue::ObjRef(id) => self.write_object(*id),
        }
    }

    fn write_object(&mut self, id: usize) -> Result<(), String> {
        if let Some(&index) = self.obj_map.get(&id) {
            self.out.push(b'@');
            write_fixnum(&mut self.out, index as i32);
            return Ok(());
        }
        let doc = self.doc;
        let obj = doc
            .objects
            .get(id)
            .ok_or_else(|| format!("Marshal 对象索引越界：{id}"))?;
        let index = self.next_obj;
        self.next_obj += 1;
        self.obj_map.insert(id, index);
        self.write_object_data(obj)
    }

    fn write_ivar_tail(&mut self, ivars: &[(usize, MarshalValue)]) -> Result<(), String> {
        if ivars.is_empty() {
            return Ok(());
        }
        self.write_len(ivars.len());
        for (name, value) in ivars {
            self.write_symbol(*name)?;
            self.write_value(value)?;
        }
        Ok(())
    }

    fn write_object_data(&mut self, obj: &MarshalObj) -> Result<(), String> {
        match obj {
            MarshalObj::Float { text, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'f');
                self.write_bytes(text);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Bignum {
                negative,
                words,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'l');
                self.out.push(if *negative { b'-' } else { b'+' });
                self.write_len(words.len());
                for word in words {
                    self.out.extend_from_slice(&word.to_le_bytes());
                }
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::String { bytes, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'"');
                self.write_bytes(bytes);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Regexp {
                bytes,
                flags,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'/');
                self.write_bytes(bytes);
                self.out.push(*flags);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Array { items, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'[');
                self.write_len(items.len());
                for item in items {
                    self.write_value(item)?;
                }
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Hash { entries, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'{');
                self.write_len(entries.len());
                for (key, value) in entries {
                    self.write_value(key)?;
                    self.write_value(value)?;
                }
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::HashDefault {
                entries,
                default,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'}');
                self.write_len(entries.len());
                for (key, value) in entries {
                    self.write_value(key)?;
                    self.write_value(value)?;
                }
                self.write_value(default)?;
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Object { class, ivars } => {
                self.out.push(b'o');
                self.write_symbol(*class)?;
                self.write_len(ivars.len());
                for (name, value) in ivars {
                    self.write_symbol(*name)?;
                    self.write_value(value)?;
                }
            }
            MarshalObj::Struct {
                name,
                members,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'S');
                self.write_symbol(*name)?;
                self.write_len(members.len());
                for (member_name, member_value) in members {
                    self.write_symbol(*member_name)?;
                    self.write_value(member_value)?;
                }
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::UserDefined {
                class,
                bytes,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'u');
                self.write_symbol(*class)?;
                self.write_bytes(bytes);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::UserMarshal {
                class,
                value,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'U');
                self.write_symbol(*class)?;
                self.write_value(value)?;
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::UserClass {
                class,
                inner,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'C');
                self.write_symbol(*class)?;
                self.write_object_data(inner)?;
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Class { name, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'c');
                self.write_bytes(name);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Module { name, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'm');
                self.write_bytes(name);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::ModuleOld { name, ivars } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'M');
                self.write_bytes(name);
                self.write_ivar_tail(ivars)?;
            }
            MarshalObj::Extended {
                modules,
                inner,
                ivars,
            } => {
                if !ivars.is_empty() {
                    self.out.push(b'I');
                }
                for module in modules {
                    self.out.push(b'e');
                    self.write_symbol(*module)?;
                }
                self.write_object_data(inner)?;
                self.write_ivar_tail(ivars)?;
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// VX Ace 文本提取
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VxFileKind {
    Actors,
    Classes,
    Skills,
    Items,
    Weapons,
    Armors,
    Enemies,
    States,
    System,
    CommonEvents,
    Troops,
    Map,
}

fn is_map_rvdata2(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("map")
        .and_then(|rest| rest.strip_suffix(".rvdata2"))
    else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit())
}

fn vx_file_kind(name: &str) -> Option<VxFileKind> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "actors.rvdata2" => Some(VxFileKind::Actors),
        "classes.rvdata2" => Some(VxFileKind::Classes),
        "skills.rvdata2" => Some(VxFileKind::Skills),
        "items.rvdata2" => Some(VxFileKind::Items),
        "weapons.rvdata2" => Some(VxFileKind::Weapons),
        "armors.rvdata2" => Some(VxFileKind::Armors),
        "enemies.rvdata2" => Some(VxFileKind::Enemies),
        "states.rvdata2" => Some(VxFileKind::States),
        "system.rvdata2" => Some(VxFileKind::System),
        "commonevents.rvdata2" => Some(VxFileKind::CommonEvents),
        "troops.rvdata2" => Some(VxFileKind::Troops),
        _ if is_map_rvdata2(&lower) => Some(VxFileKind::Map),
        _ => None,
    }
}

fn database_fields(kind: VxFileKind) -> &'static [&'static str] {
    match kind {
        VxFileKind::Actors => &["@name", "@nickname", "@description", "@profile"],
        VxFileKind::Classes => &["@name"],
        VxFileKind::Skills => &["@name", "@description", "@message1", "@message2"],
        VxFileKind::Items | VxFileKind::Weapons | VxFileKind::Armors => {
            &["@name", "@description"]
        }
        VxFileKind::Enemies => &["@name"],
        VxFileKind::States => &[
            "@name",
            "@message1",
            "@message2",
            "@message3",
            "@message4",
        ],
        _ => &[],
    }
}

fn push_text(
    out: &mut Vec<VxAceTextEntry>,
    doc: &MarshalDoc,
    file: &str,
    pointer: String,
    value: &MarshalValue,
    kind: &str,
    filter: fn(&str) -> bool,
) {
    let Some(text) = doc.string_value(value) else {
        return;
    };
    if text.is_empty() || !filter(&text) {
        return;
    }
    out.push(VxAceTextEntry {
        file: file.to_string(),
        pointer,
        source: text,
        kind: kind.to_string(),
    });
}

fn collect_strings(
    out: &mut Vec<VxAceTextEntry>,
    doc: &MarshalDoc,
    file: &str,
    base: &str,
    value: &MarshalValue,
    kind: &str,
    filter: fn(&str) -> bool,
) {
    if let Some(items) = doc.array_items(value) {
        for (index, item) in items.iter().enumerate() {
            collect_strings(
                out,
                doc,
                file,
                &format!("{base}/a/{index}"),
                item,
                kind,
                filter,
            );
        }
        return;
    }
    push_text(out, doc, file, base.to_string(), value, kind, filter);
}

fn extract_commands(
    out: &mut Vec<VxAceTextEntry>,
    doc: &MarshalDoc,
    file: &str,
    list_base: &str,
    list: &MarshalValue,
    filter: fn(&str) -> bool,
) {
    let Some(commands) = doc.array_items(list) else {
        return;
    };
    for (index, command) in commands.iter().enumerate() {
        let Some(code) = doc
            .get_ivar(command, "@code")
            .and_then(|value| doc.fixnum_value(value))
        else {
            continue;
        };
        let Some(params) = doc.get_ivar(command, "@parameters") else {
            continue;
        };
        let Some(params_items) = doc.array_items(params) else {
            continue;
        };
        let params_base = format!("{list_base}/a/{index}/v/@parameters");
        match code {
            // VX Ace 的 101 中 parameters[0] 是脸图文件名，绝不翻译。
            401 | 405 => {
                if let Some(value) = params_items.first() {
                    push_text(
                        out,
                        doc,
                        file,
                        format!("{params_base}/a/0"),
                        value,
                        "dialogue",
                        filter,
                    );
                }
            }
            102 => {
                if let Some(choices) = params_items.first().and_then(|v| doc.array_items(v)) {
                    for (choice_index, choice) in choices.iter().enumerate() {
                        push_text(
                            out,
                            doc,
                            file,
                            format!("{params_base}/a/0/a/{choice_index}"),
                            choice,
                            "choice",
                            filter,
                        );
                    }
                }
            }
            320 | 324 | 325 => {
                if let Some(value) = params_items.get(1) {
                    push_text(
                        out,
                        doc,
                        file,
                        format!("{params_base}/a/1"),
                        value,
                        "name",
                        filter,
                    );
                }
            }
            _ => {}
        }
    }
}

fn extract_document(
    doc: &MarshalDoc,
    file: &str,
    kind: VxFileKind,
    filter: fn(&str) -> bool,
    out: &mut Vec<VxAceTextEntry>,
) {
    match kind {
        VxFileKind::Actors
        | VxFileKind::Classes
        | VxFileKind::Skills
        | VxFileKind::Items
        | VxFileKind::Weapons
        | VxFileKind::Armors
        | VxFileKind::Enemies
        | VxFileKind::States => {
            let fields = database_fields(kind);
            let Some(items) = doc.array_items(&doc.root) else {
                return;
            };
            for (index, item) in items.iter().enumerate() {
                if matches!(item, MarshalValue::Nil) {
                    continue;
                }
                let Some(obj) = doc.obj(item) else {
                    continue;
                };
                for field in fields {
                    if let Some(value) = doc.ivar_by_name(obj, field) {
                        push_text(
                            out,
                            doc,
                            file,
                            format!("/a/{index}/v/{field}"),
                            value,
                            "field",
                            filter,
                        );
                    }
                }
            }
        }
        VxFileKind::System => {
            let Some(obj) = doc.obj(&doc.root) else {
                return;
            };
            for field in ["@game_title", "@currency_unit"] {
                if let Some(value) = doc.ivar_by_name(obj, field) {
                    push_text(
                        out,
                        doc,
                        file,
                        format!("/v/{field}"),
                        value,
                        "system",
                        filter,
                    );
                }
            }
            for field in ["@elements", "@skill_types", "@weapon_types", "@armor_types"] {
                if let Some(value) = doc.ivar_by_name(obj, field) {
                    collect_strings(
                        out,
                        doc,
                        file,
                        &format!("/v/{field}"),
                        value,
                        "system",
                        filter,
                    );
                }
            }
            if let Some(terms) = doc.ivar_by_name(obj, "@terms") {
                if let Some(terms_obj) = doc.obj(terms) {
                    for field in ["@basic", "@params", "@etypes", "@commands"] {
                        if let Some(value) = doc.ivar_by_name(terms_obj, field) {
                            collect_strings(
                                out,
                                doc,
                                file,
                                &format!("/v/@terms/v/{field}"),
                                value,
                                "system",
                                filter,
                            );
                        }
                    }
                }
            }
        }
        VxFileKind::CommonEvents => {
            let Some(items) = doc.array_items(&doc.root) else {
                return;
            };
            for (index, item) in items.iter().enumerate() {
                if let Some(list) = doc.get_ivar(item, "@list") {
                    extract_commands(
                        out,
                        doc,
                        file,
                        &format!("/a/{index}/v/@list"),
                        list,
                        filter,
                    );
                }
            }
        }
        VxFileKind::Troops => {
            let Some(items) = doc.array_items(&doc.root) else {
                return;
            };
            for (index, item) in items.iter().enumerate() {
                let Some(pages) = doc.get_ivar(item, "@pages").and_then(|v| doc.array_items(v))
                else {
                    continue;
                };
                for (page_index, page) in pages.iter().enumerate() {
                    if let Some(list) = doc.get_ivar(page, "@list") {
                        extract_commands(
                            out,
                            doc,
                            file,
                            &format!("/a/{index}/v/@pages/a/{page_index}/v/@list"),
                            list,
                            filter,
                        );
                    }
                }
            }
        }
        VxFileKind::Map => {
            if let Some(obj) = doc.obj(&doc.root) {
                if let Some(value) = doc.ivar_by_name(obj, "@display_name") {
                    push_text(
                        out,
                        doc,
                        file,
                        "/v/@display_name".to_string(),
                        value,
                        "map",
                        filter,
                    );
                }
            }
            let Some(events_value) = doc.get_ivar(&doc.root, "@events") else {
                return;
            };
            let Some(entries) = doc.hash_entries(events_value) else {
                return;
            };
            let mut events: Vec<(i32, &MarshalValue)> = Vec::new();
            for (key, value) in entries {
                if let MarshalValue::Fixnum(event_id) = key {
                    events.push((*event_id, value));
                }
            }
            // 按事件 ID 升序，保证提取结果确定。
            events.sort_by_key(|(event_id, _)| *event_id);
            for (event_id, event) in events {
                let Some(pages) = doc.get_ivar(event, "@pages").and_then(|v| doc.array_items(v))
                else {
                    continue;
                };
                for (page_index, page) in pages.iter().enumerate() {
                    if let Some(list) = doc.get_ivar(page, "@list") {
                        extract_commands(
                            out,
                            doc,
                            file,
                            &format!(
                                "/v/@events/h/{event_id}/v/@pages/a/{page_index}/v/@list"
                            ),
                            list,
                            filter,
                        );
                    }
                }
            }
        }
    }
}

fn collect_rvdata2_names(dir: &Path, names: &mut BTreeMap<String, String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".rvdata2") {
            continue;
        }
        names.entry(lower).or_insert(name);
    }
}

fn load_data_source(
    root: &Path,
    backup_dir: &Path,
    archive: Option<&Rgss3aArchive>,
    created: &[String],
    file: &str,
) -> AppResult<Option<Vec<u8>>> {
    let backup = backup_dir.join(file);
    if backup.is_file() {
        return Ok(Some(fs::read(backup)?));
    }
    let loose = root.join("Data").join(file);
    let is_created = created
        .iter()
        .any(|name| name.eq_ignore_ascii_case(file));
    // SakuGame 自己从 Game.rgss3a 新建的散装文件不是原始数据：优先回到加密包读取原始字节。
    if !is_created && loose.is_file() {
        return Ok(Some(fs::read(loose)?));
    }
    if let Some(bytes) = archive.and_then(|archive| archive.read_data_file(file)) {
        return Ok(Some(bytes));
    }
    if loose.is_file() {
        return Ok(Some(fs::read(loose)?));
    }
    Ok(None)
}

/// 提取 VX Ace 所有可翻译文本。
///
/// 数据来源优先级：`backup_dir/<file>` → 散装 `root/Data/<file>`（SakuGame 自己新建的散装文件除外）
/// → `Game.rgss3a` 中 `Data/<file>`。`filter` 由 `translation.rs` 传入 `is_translatable_text`。
pub fn extract_vxace_entries(
    root: &Path,
    backup_dir: &Path,
    filter: fn(&str) -> bool,
) -> AppResult<Vec<VxAceTextEntry>> {
    let archive = open_archive(root);
    let created = load_created_files(backup_dir).unwrap_or_default();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for fixed in FIXED_EXTRACT_FILES {
        names
            .entry(fixed.to_ascii_lowercase())
            .or_insert_with(|| (*fixed).to_string());
    }
    collect_rvdata2_names(backup_dir, &mut names);
    collect_rvdata2_names(&root.join("Data"), &mut names);
    if let Some(archive) = &archive {
        for name in archive.data_file_names() {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".rvdata2") {
                names.entry(lower).or_insert(name);
            }
        }
    }

    let mut out = Vec::new();
    for file in names.values() {
        let Some(kind) = vx_file_kind(file) else {
            continue;
        };
        let Some(bytes) =
            load_data_source(root, backup_dir, archive.as_ref(), &created, file)?
        else {
            continue;
        };
        let doc = MarshalDoc::parse(&bytes)
            .map_err(|e| AppError::InvalidInput(format!("无法解析 VX Ace 数据文件 {file}：{e}")))?;
        extract_document(&doc, file, kind, filter, &mut out);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 写回（Copy-on-Write、原子写盘、字体脚本注入）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum SlotRef {
    ArrayItem { obj: usize, index: usize },
    Ivar { obj: usize, index: usize },
    HashValue { obj: usize, index: usize },
}

fn resolve_slot(doc: &MarshalDoc, pointer: &str) -> Option<SlotRef> {
    let segments: Vec<&str> = pointer.split('/').filter(|part| !part.is_empty()).collect();
    if segments.is_empty() || segments.len() % 2 != 0 {
        return None;
    }
    let mut current = doc.root.clone();
    let mut last = None;
    let mut i = 0;
    while i < segments.len() {
        let kind = segments[i];
        let key = segments[i + 1];
        let MarshalValue::ObjRef(id) = current else {
            return None;
        };
        let obj = doc.objects.get(id)?;
        match kind {
            "a" => {
                let index: usize = key.parse().ok()?;
                let MarshalObj::Array { items, .. } = obj else {
                    return None;
                };
                current = items.get(index)?.clone();
                last = Some(SlotRef::ArrayItem { obj: id, index });
            }
            "v" => {
                let index = doc.ivar_index_by_name(obj, key)?;
                current = obj.ivars().get(index)?.1.clone();
                last = Some(SlotRef::Ivar { obj: id, index });
            }
            "h" => {
                let wanted: i32 = key.parse().ok()?;
                let entries = match obj {
                    MarshalObj::Hash { entries, .. }
                    | MarshalObj::HashDefault { entries, .. } => entries,
                    _ => return None,
                };
                let index = entries.iter().position(
                    |(entry_key, _)| matches!(entry_key, MarshalValue::Fixnum(number) if *number == wanted),
                )?;
                current = entries.get(index)?.1.clone();
                last = Some(SlotRef::HashValue { obj: id, index });
            }
            _ => return None,
        }
        i += 2;
    }
    last
}

fn slot_value<'a>(doc: &'a MarshalDoc, slot: &SlotRef) -> Option<&'a MarshalValue> {
    match slot {
        SlotRef::ArrayItem { obj, index } => match doc.objects.get(*obj)? {
            MarshalObj::Array { items, .. } => items.get(*index),
            _ => None,
        },
        SlotRef::Ivar { obj, index } => doc
            .objects
            .get(*obj)?
            .ivars()
            .get(*index)
            .map(|(_, value)| value),
        SlotRef::HashValue { obj, index } => match doc.objects.get(*obj)? {
            MarshalObj::Hash { entries, .. } | MarshalObj::HashDefault { entries, .. } => {
                entries.get(*index).map(|(_, value)| value)
            }
            _ => None,
        },
    }
}

fn slot_value_mut<'a>(doc: &'a mut MarshalDoc, slot: &SlotRef) -> Option<&'a mut MarshalValue> {
    match slot {
        SlotRef::ArrayItem { obj, index } => match doc.objects.get_mut(*obj)? {
            MarshalObj::Array { items, .. } => items.get_mut(*index),
            _ => None,
        },
        SlotRef::Ivar { obj, index } => doc
            .objects
            .get_mut(*obj)?
            .ivars_mut()
            .get_mut(*index)
            .map(|(_, value)| value),
        SlotRef::HashValue { obj, index } => match doc.objects.get_mut(*obj)? {
            MarshalObj::Hash { entries, .. } | MarshalObj::HashDefault { entries, .. } => {
                entries.get_mut(*index).map(|(_, value)| value)
            }
            _ => None,
        },
    }
}

/// 按 pointer 将字符串修改为 `target`，采用 Copy-on-Write：追加新的 UTF-8 字符串对象，
/// 只把目标槽位的 `ObjRef` 指向新对象，不污染可能被 `@` 共享的旧字符串。
fn set_pointer(doc: &mut MarshalDoc, pointer: &str, target: &str) -> bool {
    let Some(slot) = resolve_slot(doc, pointer) else {
        return false;
    };
    let Some(current) = slot_value(doc, &slot) else {
        return false;
    };
    if !matches!(doc.obj(current), Some(MarshalObj::String { .. })) {
        return false;
    }
    let sym_e = doc.ensure_symbol("E");
    let new_id = doc.objects.len();
    doc.objects.push(MarshalObj::String {
        bytes: target.as_bytes().to_vec(),
        ivars: vec![(sym_e, MarshalValue::True)],
    });
    let Some(slot) = slot_value_mut(doc, &slot) else {
        return false;
    };
    *slot = MarshalValue::ObjRef(new_id);
    true
}

fn compress_ruby(code: &str) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(code.as_bytes())
        .map_err(|e| format!("zlib 压缩失败：{e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("zlib 压缩失败：{e}"))
}

fn script_entry_name(doc: &MarshalDoc, item: &MarshalValue) -> Option<String> {
    let MarshalObj::Array { items, .. } = doc.obj(item)? else {
        return None;
    };
    doc.string_value(items.get(1)?)
}

/// 将 `(id, name, ruby)` 脚本幂等写入 `Scripts.rvdata2` 的根数组：
/// 若已存在同名项则原地更新；否则插在最后一个 `"Main"` 之前（找不到则追加到末尾）。
fn upsert_script(
    doc: &mut MarshalDoc,
    id: i32,
    name: &str,
    ruby: &str,
) -> Result<(), String> {
    let root_id = match doc.root {
        MarshalValue::ObjRef(id) => id,
        _ => return Err("Scripts.rvdata2 根节点不是数组".to_string()),
    };
    let items_len = match doc.objects.get(root_id) {
        Some(MarshalObj::Array { items, .. }) => items.len(),
        _ => return Err("Scripts.rvdata2 根节点不是数组".to_string()),
    };

    let mut existing: Option<usize> = None;
    let mut last_main: Option<usize> = None;
    for index in 0..items_len {
        let item = match doc.objects.get(root_id) {
            Some(MarshalObj::Array { items, .. }) => items[index].clone(),
            _ => return Err("Scripts.rvdata2 根节点不是数组".to_string()),
        };
        let Some(entry_name) = script_entry_name(doc, &item) else {
            continue;
        };
        if entry_name == name {
            existing = Some(index);
        }
        if entry_name == "Main" {
            last_main = Some(index);
        }
    }

    let compressed = compress_ruby(ruby)?;
    let sym_e = doc.ensure_symbol("E");
    let name_id = doc.objects.len();
    doc.objects.push(MarshalObj::String {
        bytes: name.as_bytes().to_vec(),
        ivars: vec![(sym_e, MarshalValue::True)],
    });
    let zlib_id = doc.objects.len();
    doc.objects.push(MarshalObj::String {
        bytes: compressed,
        ivars: Vec::new(),
    });
    let new_item_id = doc.objects.len();
    doc.objects.push(MarshalObj::Array {
        items: vec![
            MarshalValue::Fixnum(id),
            MarshalValue::ObjRef(name_id),
            MarshalValue::ObjRef(zlib_id),
        ],
        ivars: Vec::new(),
    });

    if let Some(index) = existing {
        let item_id = match doc.objects.get(root_id) {
            Some(MarshalObj::Array { items, .. }) => match items.get(index) {
                Some(MarshalValue::ObjRef(id)) => *id,
                _ => return Err(format!("{name} 脚本项格式异常")),
            },
            _ => return Err("Scripts.rvdata2 根节点不是数组".to_string()),
        };
        match doc.objects.get_mut(item_id) {
            Some(MarshalObj::Array { items, .. }) => {
                if items.len() < 3 {
                    items.resize(3, MarshalValue::Nil);
                }
                items[0] = MarshalValue::Fixnum(id);
                items[1] = MarshalValue::ObjRef(name_id);
                items[2] = MarshalValue::ObjRef(zlib_id);
            }
            _ => return Err(format!("{name} 脚本项不是数组")),
        }
        return Ok(());
    }

    let insert_at = last_main.unwrap_or(items_len);
    match doc.objects.get_mut(root_id) {
        Some(MarshalObj::Array { items, .. }) => {
            let index = insert_at.min(items.len());
            items.insert(index, MarshalValue::ObjRef(new_item_id));
        }
        _ => return Err("Scripts.rvdata2 根节点不是数组".to_string()),
    }
    Ok(())
}

/// 将 `SakuFontFix` 脚本幂等写入 `Scripts.rvdata2` 的根数组。
fn inject_font_fix(doc: &mut MarshalDoc) -> Result<(), String> {
    upsert_script(doc, SAKU_FONT_FIX_ID, SAKU_FONT_FIX_NAME, SAKU_FONT_FIX_RUBY)
}

fn build_font_fix_scripts(
    root: &Path,
    backup_dir: &Path,
    archive: Option<&Rgss3aArchive>,
    created: &[String],
    original_backups: &mut Vec<String>,
    created_new: &mut Vec<String>,
) -> AppResult<Option<Vec<u8>>> {
    let backup_path = backup_dir.join(SCRIPTS_FILE);
    let loose_path = root.join("Data").join(SCRIPTS_FILE);
    let is_created = created
        .iter()
        .chain(created_new.iter())
        .any(|name| name.eq_ignore_ascii_case(SCRIPTS_FILE));
    let base = if backup_path.is_file() {
        fs::read(&backup_path)?
    } else if !is_created && loose_path.is_file() {
        let bytes = fs::read(&loose_path)?;
        original_backups.push(SCRIPTS_FILE.to_string());
        bytes
    } else if let Some(bytes) = archive.and_then(|archive| archive.read_data_file(SCRIPTS_FILE)) {
        if !is_created && !loose_path.is_file() {
            created_new.push(SCRIPTS_FILE.to_string());
        }
        bytes
    } else if loose_path.is_file() {
        fs::read(&loose_path)?
    } else {
        return Ok(None);
    };

    let mut doc = MarshalDoc::parse(&base).map_err(|e| {
        AppError::InvalidInput(format!("无法解析 VX Ace 脚本文件 {SCRIPTS_FILE}：{e}"))
    })?;
    inject_font_fix(&mut doc).map_err(|e| AppError::InvalidInput(format!("注入 SakuFontFix 脚本失败：{e}")))?;
    let bytes = doc
        .serialize()
        .map_err(|e| AppError::Internal(format!("序列化 {SCRIPTS_FILE} 失败：{e}")))?;
    Ok(Some(bytes))
}

/// 从散装 `Data/Scripts.rvdata2` 或加密包 `Game.rgss3a` 读取原始脚本包，
/// 将 `extra_scripts`（每项 `(id, name, ruby_source)`）幂等注入/更新到最后一个 `Main` 之前（无 `Main` 则末尾），
/// 返回序列化后的 `.rvdata2` 字节（绝不修改原文件）。
pub fn build_injected_scripts_rvdata2(
    root: &Path,
    extra_scripts: &[(i32, &str, &str)],
) -> AppResult<Vec<u8>> {
    let loose = root.join("Data").join(SCRIPTS_FILE);
    let base = if loose.is_file() {
        fs::read(&loose)?
    } else if let Some(bytes) =
        open_archive(root).and_then(|archive| archive.read_data_file(SCRIPTS_FILE))
    {
        bytes
    } else {
        return Err(AppError::InvalidInput(format!(
            "未找到 VX Ace 脚本数据：Data/{SCRIPTS_FILE} 与 Game.rgss3a 均不可用"
        )));
    };
    let mut doc = MarshalDoc::parse(&base).map_err(|e| {
        AppError::InvalidInput(format!("无法解析 VX Ace 脚本文件 {SCRIPTS_FILE}：{e}"))
    })?;
    for (id, name, ruby) in extra_scripts {
        upsert_script(&mut doc, *id, name, ruby)
            .map_err(|e| AppError::InvalidInput(format!("注入 {name} 脚本失败：{e}")))?;
    }
    doc.serialize()
        .map_err(|e| AppError::Internal(format!("序列化 {SCRIPTS_FILE} 失败：{e}")))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    let temp = path.with_file_name(format!(".{name}.saku-tmp-{}", std::process::id()));
    fs::write(&temp, bytes)?;
    if let Err(first_error) = fs::rename(&temp, path) {
        if path.exists() {
            fs::remove_file(path)?;
            fs::rename(&temp, path).map_err(|_| AppError::Io(first_error))?;
        } else {
            let _ = fs::remove_file(&temp);
            return Err(AppError::Io(first_error));
        }
    }
    Ok(())
}

fn load_created_files(backup_dir: &Path) -> AppResult<Vec<String>> {
    let path = backup_dir.join(CREATED_FILES_JSON);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&path)?;
    let mut list: Vec<String> = serde_json::from_str(&text).map_err(|e| {
        AppError::InvalidInput(format!(
            "SakuGame 新建文件清单损坏 {}：{e}",
            path.display()
        ))
    })?;
    list.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
    list.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(list)
}

fn save_created_files(backup_dir: &Path, created: &[String]) -> AppResult<()> {
    let path = backup_dir.join(CREATED_FILES_JSON);
    let bytes = serde_json::to_vec(created)
        .map_err(|e| AppError::Internal(format!("序列化 SakuGame 新建文件清单失败：{e}")))?;
    write_atomic(&path, &bytes)
}

/// 将译文写回 `root/Data/<file>`（优先以 `backup_dir` 原始文件为基准，否则以散装或
/// `Game.rgss3a` 为基准），并同步注入 `SakuFontFix` 脚本。绝不修改 `Game.rgss3a`。
pub fn apply_vxace_translations(
    root: &Path,
    backup_dir: &Path,
    grouped: &BTreeMap<String, Vec<(String, String)>>,
) -> AppResult<()> {
    fs::create_dir_all(backup_dir)?;
    let data_dir = root.join("Data");
    fs::create_dir_all(&data_dir)?;
    let created = load_created_files(backup_dir)?;
    let archive = open_archive(root);

    let mut original_backups: Vec<String> = Vec::new();
    let mut created_new: Vec<String> = Vec::new();
    let mut writes: Vec<(PathBuf, Vec<u8>)> = Vec::new();

    for (file, translations) in grouped {
        // Scripts.rvdata2 由下面的字体脚本注入流程统一处理。
        if file.eq_ignore_ascii_case(SCRIPTS_FILE) {
            continue;
        }
        let backup_path = backup_dir.join(file);
        let loose_path = data_dir.join(file);
        let is_created = created.iter().any(|name| name.eq_ignore_ascii_case(file));
        let base = if backup_path.is_file() {
            fs::read(&backup_path)?
        } else if !is_created && loose_path.is_file() {
            original_backups.push(file.clone());
            fs::read(&loose_path)?
        } else if let Some(bytes) = archive
            .as_ref()
            .and_then(|archive| archive.read_data_file(file))
        {
            if !is_created && !loose_path.is_file() {
                created_new.push(file.clone());
            }
            bytes
        } else if loose_path.is_file() {
            fs::read(&loose_path)?
        } else {
            return Err(AppError::InvalidInput(format!(
                "游戏数据文件不存在：{}",
                loose_path.display()
            )));
        };

        let mut doc = MarshalDoc::parse(&base)
            .map_err(|e| AppError::InvalidInput(format!("无法解析 VX Ace 数据文件 {file}：{e}")))?;
        for (pointer, target) in translations {
            if !set_pointer(&mut doc, pointer, target) {
                return Err(AppError::InvalidInput(format!(
                    "翻译工程中的文本位置已失效：{file} {pointer}；请重新提取文本"
                )));
            }
        }
        let bytes = doc
            .serialize()
            .map_err(|e| AppError::Internal(format!("序列化 VX Ace 数据失败（{file}）：{e}")))?;
        writes.push((loose_path, bytes));
    }

    if let Some(bytes) = build_font_fix_scripts(
        root,
        backup_dir,
        archive.as_ref(),
        &created,
        &mut original_backups,
        &mut created_new,
    )? {
        writes.push((data_dir.join(SCRIPTS_FILE), bytes));
    }

    // 首次写入前备份原本存在的散装数据文件（已存在的备份绝不覆盖）。
    for file in &original_backups {
        let backup_path = backup_dir.join(file);
        if backup_path.is_file() {
            continue;
        }
        let loose_path = data_dir.join(file);
        if loose_path.is_file() {
            fs::copy(&loose_path, &backup_path)?;
        }
    }

    // 先登记由 SakuGame 新建的散装文件，再落盘（便于异常时仍可无痕清理）。
    let mut created_final = created.clone();
    let mut created_changed = false;
    for name in &created_new {
        if !created_final
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            created_final.push(name.clone());
            created_changed = true;
        }
    }
    if created_changed {
        created_final.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
        save_created_files(backup_dir, &created_final)?;
    }

    for (path, bytes) in writes {
        write_atomic(&path, &bytes)?;
    }
    Ok(())
}

/// 还原 VX Ace 游戏：恢复 `backup_dir` 中所有原始 `.rvdata2` 备份，删除新建散装文件
/// （含新建的 `Scripts.rvdata2`），并移除 `.saku_created_files.json`。
pub fn restore_vxace_translations(root: &Path, backup_dir: &Path) -> AppResult<usize> {
    if !backup_dir.is_dir() {
        return Err(AppError::InvalidInput(
            "没有可还原的原始数据备份".into(),
        ));
    }
    let data_dir = root.join("Data");
    let created = load_created_files(backup_dir)?;
    let mut restored: Vec<String> = Vec::new();
    let mut count = 0usize;

    for entry in fs::read_dir(backup_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name == CREATED_FILES_JSON {
            continue;
        }
        if !name.to_ascii_lowercase().ends_with(".rvdata2") {
            continue;
        }
        let bytes = fs::read(entry.path())?;
        write_atomic(&data_dir.join(&name), &bytes)?;
        restored.push(name.to_ascii_lowercase());
        count += 1;
    }

    for name in &created {
        if restored
            .iter()
            .any(|restored_name| restored_name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let path = data_dir.join(name);
        if path.is_file() {
            fs::remove_file(&path)?;
            count += 1;
        }
    }

    let created_list_path = backup_dir.join(CREATED_FILES_JSON);
    if created_list_path.is_file() {
        fs::remove_file(&created_list_path)?;
    }

    if count == 0 {
        return Err(AppError::InvalidInput(
            "没有可还原的原始数据备份".into(),
        ));
    }
    Ok(count)
}

// ---------------------------------------------------------------------------
// Game.rgss3a 解包（散装化）与还原
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VxAceArchiveStatus {
    pub is_vxace: bool,
    pub has_rgss3a: bool,
    pub has_backup: bool,
    pub archive_size: u64,
    pub can_unpack: bool,
    pub can_restore: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VxAceUnpackResult {
    pub unpacked_files: usize,
    pub skipped_existing: usize,
    pub archive_backup_path: String,
    pub status: VxAceArchiveStatus,
}

fn archive_backup_dir(root: &Path) -> PathBuf {
    root.join(".saku").join(ARCHIVE_BACKUP_DIR)
}

fn backup_archive_path(root: &Path) -> PathBuf {
    archive_backup_dir(root).join(ARCHIVE_NAME)
}

fn unpacked_files_manifest_path(root: &Path) -> PathBuf {
    archive_backup_dir(root).join(UNPACKED_FILES_JSON)
}

pub fn vxace_archive_status(root: &Path) -> VxAceArchiveStatus {
    let is_vxace = is_vxace_root(root);
    let archive_path = root.join(ARCHIVE_NAME);
    let backup_path = backup_archive_path(root);
    let has_rgss3a = archive_path.is_file();
    let has_backup = backup_path.is_file();
    let archive_size = if has_rgss3a {
        fs::metadata(&archive_path).map(|meta| meta.len()).unwrap_or(0)
    } else if has_backup {
        fs::metadata(&backup_path).map(|meta| meta.len()).unwrap_or(0)
    } else {
        0
    };
    VxAceArchiveStatus {
        is_vxace,
        has_rgss3a,
        has_backup,
        archive_size,
        can_unpack: is_vxace && has_rgss3a,
        can_restore: has_backup && !has_rgss3a,
    }
}

/// 将加密包条目名规范化为安全的相对路径（`/` 分隔）；非法条目返回 `None`。
fn safe_archive_rel_path(name: &str) -> Option<String> {
    let normalized = name.replace('\\', "/");
    // 拒绝 UNC/绝对网络路径。
    if normalized.starts_with("//") {
        return None;
    }
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains(':') || trimmed.contains('\0') {
        return None;
    }
    if !trimmed
        .split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn load_string_list(path: &Path) -> AppResult<Vec<String>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path)?;
    let list: Vec<String> = serde_json::from_str(&text).map_err(|e| {
        AppError::InvalidInput(format!("SakuGame 文件清单损坏 {}：{e}", path.display()))
    })?;
    Ok(list)
}

fn save_string_list(path: &Path, list: &[String]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(list)
        .map_err(|e| AppError::Internal(format!("序列化 SakuGame 文件清单失败：{e}")))?;
    write_atomic(path, &bytes)
}

fn merge_string_lists(mut base: Vec<String>, extra: &[String]) -> Vec<String> {
    for item in extra {
        if !base.iter().any(|existing| existing.eq_ignore_ascii_case(item)) {
            base.push(item.clone());
        }
    }
    base.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
    base.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    base
}

fn remove_empty_parents(root: &Path, start: Option<&Path>) {
    let mut current = start;
    while let Some(dir) = current {
        if dir == root || !dir.starts_with(root) || !dir.is_dir() {
            break;
        }
        let empty = fs::read_dir(dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !empty {
            break;
        }
        if fs::remove_dir(dir).is_err() {
            break;
        }
        current = dir.parent();
    }
}

/// 解包 `Game.rgss3a` 为散装文件：先完整校验加密包，绝不覆盖已存在的散装文件，
/// 登记本次新建文件清单，再把加密包移入 `.saku/archive_backup/` 作为原始备份。
pub fn unpack_rgss3a_with_backup(root: &Path) -> AppResult<VxAceUnpackResult> {
    let archive_path = root.join(ARCHIVE_NAME);
    if !archive_path.is_file() {
        return Err(AppError::InvalidInput(
            "该游戏目录不存在 Game.rgss3a 加密包".into(),
        ));
    }
    let bytes = fs::read(&archive_path)?;
    let archive = Rgss3aArchive::parse(bytes)
        .map_err(|e| AppError::InvalidInput(format!("Game.rgss3a 加密包非法：{e}")))?;
    let backup_dir = archive_backup_dir(root);
    fs::create_dir_all(&backup_dir)?;

    let mut unpacked_files = 0usize;
    let mut skipped_existing = 0usize;
    let mut created_files: Vec<String> = Vec::new();
    for entry in &archive.entries {
        let Some(rel) = safe_archive_rel_path(&entry.name) else {
            continue;
        };
        let dest = root.join(&rel);
        if dest.exists() {
            skipped_existing += 1;
            continue;
        }
        let data = archive
            .read_entry(entry)
            .map_err(|e| AppError::InvalidInput(format!("解密 {rel} 失败：{e}")))?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, &data)?;
        created_files.push(rel);
        unpacked_files += 1;
    }

    let manifest_path = unpacked_files_manifest_path(root);
    let existing = load_string_list(&manifest_path)?;
    let merged = merge_string_lists(existing, &created_files);
    save_string_list(&manifest_path, &merged)?;

    let backup_path = backup_archive_path(root);
    if backup_path.exists() {
        // 已有真正原始备份，绝不覆盖；当前加密包视为多余副本。
        fs::remove_file(&archive_path)?;
    } else {
        fs::rename(&archive_path, &backup_path)?;
    }

    Ok(VxAceUnpackResult {
        unpacked_files,
        skipped_existing,
        archive_backup_path: backup_path.to_string_lossy().to_string(),
        status: vxace_archive_status(root),
    })
}

/// 从 `.saku/archive_backup/Game.rgss3a` 还原加密包，并清理解包时新建的散装文件与空目录。
pub fn restore_rgss3a_from_backup(root: &Path) -> AppResult<VxAceArchiveStatus> {
    let backup_path = backup_archive_path(root);
    if !backup_path.is_file() {
        return Err(AppError::InvalidInput(
            "未找到 Game.rgss3a 原始备份，无法还原".into(),
        ));
    }
    let archive_path = root.join(ARCHIVE_NAME);
    if archive_path.is_file() {
        return Err(AppError::InvalidInput(
            "游戏目录已存在 Game.rgss3a，无法还原".into(),
        ));
    }
    fs::rename(&backup_path, &archive_path)?;

    let backup_dir = archive_backup_dir(root);
    let manifest_path = unpacked_files_manifest_path(root);
    if manifest_path.is_file() {
        let files = load_string_list(&manifest_path)?;
        for rel in &files {
            let Some(rel) = safe_archive_rel_path(rel) else {
                continue;
            };
            let path = root.join(&rel);
            if path.is_file() {
                fs::remove_file(&path)?;
                remove_empty_parents(root, path.parent());
            }
        }
        fs::remove_file(&manifest_path)?;
    }

    if backup_dir.is_dir() {
        let empty = fs::read_dir(&backup_dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if empty {
            let _ = fs::remove_dir(&backup_dir);
        }
    }

    Ok(vxace_archive_status(root))
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "saku-rgss3-{}-{}-{}",
            std::process::id(),
            label,
            stamp
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_rgss3a(seed: u32, files: &[(&str, &[u8])]) -> Vec<u8> {
        let dir_key = seed.wrapping_mul(9).wrapping_add(3);
        let entries_len: u32 = files
            .iter()
            .map(|(name, _)| 16u32 + name.len() as u32)
            .sum();
        let mut offset: u32 = 8 + 4 + 4 + entries_len;
        let mut entries: Vec<(u32, u32, u32, Vec<u8>)> = Vec::new();
        for (index, (name, data)) in files.iter().enumerate() {
            let key = 0x0BAD_F00Du32.wrapping_add((index as u32).wrapping_mul(0x9E37_79B9));
            entries.push((offset, data.len() as u32, key, name.as_bytes().to_vec()));
            offset = offset.wrapping_add(data.len() as u32);
        }

        let mut out = Vec::new();
        out.extend_from_slice(RGSSAD_MAGIC);
        out.extend_from_slice(&seed.to_le_bytes());
        for (entry_offset, size, key, name) in &entries {
            out.extend_from_slice(&(*entry_offset ^ dir_key).to_le_bytes());
            out.extend_from_slice(&(*size ^ dir_key).to_le_bytes());
            out.extend_from_slice(&(*key ^ dir_key).to_le_bytes());
            out.extend_from_slice(&((name.len() as u32) ^ dir_key).to_le_bytes());
            for (i, byte) in name.iter().enumerate() {
                let key_byte = ((dir_key >> ((i % 4) * 8)) & 0xFF) as u8;
                out.push(byte ^ key_byte);
            }
        }
        // 目录终止符：偏移 0（按 RGSSAD v3 规范同样与 dir_key 异或）。
        out.extend_from_slice(&(0u32 ^ dir_key).to_le_bytes());
        for (index, (_, data)) in files.iter().enumerate() {
            out.extend_from_slice(&decrypt_rgss(entries[index].2, data));
        }
        out
    }

    #[test]
    fn rgss3a_archive_decrypts_entries() {
        let seed = 0x1234_5678u32;
        let actors: &[u8] = b"actor-payload-bytes";
        let map: Vec<u8> = (0u8..97).collect();
        let archive_bytes = build_rgss3a(
            seed,
            &[
                ("Data/Actors.rvdata2", actors),
                ("Data/Map001.rvdata2", map.as_slice()),
            ],
        );
        let archive = Rgss3aArchive::parse(archive_bytes).unwrap();
        assert_eq!(archive.read_data_file("Actors.rvdata2").unwrap(), actors);
        // 路径匹配忽略大小写。
        assert_eq!(archive.read_data_file("actors.RVDATA2").unwrap(), actors);
        assert_eq!(archive.read_data_file("Map001.rvdata2").unwrap(), map);
        assert!(archive.read_data_file("Scripts.rvdata2").is_none());
        assert!(Rgss3aArchive::parse(b"not-an-archive".to_vec()).is_err());
    }

    fn empty_doc() -> MarshalDoc {
        MarshalDoc {
            symbols: Vec::new(),
            objects: Vec::new(),
            root: MarshalValue::Nil,
        }
    }

    fn sym(doc: &mut MarshalDoc, name: &str) -> usize {
        if let Some(index) = doc
            .symbols
            .iter()
            .position(|bytes| bytes.as_slice() == name.as_bytes())
        {
            return index;
        }
        doc.symbols.push(name.as_bytes().to_vec());
        doc.symbols.len() - 1
    }

    fn push_string(doc: &mut MarshalDoc, text: &str) -> usize {
        let e = sym(doc, "E");
        let id = doc.objects.len();
        doc.objects.push(MarshalObj::String {
            bytes: text.as_bytes().to_vec(),
            ivars: vec![(e, MarshalValue::True)],
        });
        id
    }

    fn push_str_val(doc: &mut MarshalDoc, text: &str) -> MarshalValue {
        MarshalValue::ObjRef(push_string(doc, text))
    }

    fn push_array(doc: &mut MarshalDoc, items: Vec<MarshalValue>) -> usize {
        let id = doc.objects.len();
        doc.objects.push(MarshalObj::Array {
            items,
            ivars: Vec::new(),
        });
        id
    }

    fn push_hash(doc: &mut MarshalDoc, entries: Vec<(MarshalValue, MarshalValue)>) -> usize {
        let id = doc.objects.len();
        doc.objects.push(MarshalObj::Hash {
            entries,
            ivars: Vec::new(),
        });
        id
    }

    fn push_object(
        doc: &mut MarshalDoc,
        class: &str,
        ivars: Vec<(usize, MarshalValue)>,
    ) -> usize {
        let class_id = sym(doc, class);
        let id = doc.objects.len();
        doc.objects.push(MarshalObj::Object {
            class: class_id,
            ivars,
        });
        id
    }

    fn string_at(doc: &MarshalDoc, pointer: &str) -> Option<String> {
        let slot = resolve_slot(doc, pointer)?;
        let value = slot_value(doc, &slot)?;
        doc.string_value(value)
    }

    #[test]
    fn marshal_roundtrips_objects_links_and_userdef() {
        // 与 Ruby Marshal 4.8 输出一致的字节流：Array[I"a"(E=true), 1]
        let ruby_stream: &[u8] =
            b"\x04\x08[\x07I\"\x06a\x06:\x06ETi\x06";
        let parsed = MarshalDoc::parse(ruby_stream).unwrap();
        assert_eq!(parsed.serialize().unwrap(), ruby_stream);

        let mut doc = empty_doc();
        let e = sym(&mut doc, "E");
        let name_id = doc.objects.len();
        doc.objects.push(MarshalObj::String {
            bytes: "勇者".as_bytes().to_vec(),
            ivars: vec![(e, MarshalValue::True)],
        });
        let table_class = sym(&mut doc, "Table");
        let table_id = doc.objects.len();
        doc.objects.push(MarshalObj::UserDefined {
            class: table_class,
            bytes: vec![0, 1, 2, 250, 251, 252],
            ivars: Vec::new(),
        });
        let name_sym = sym(&mut doc, "@name");
        let desc_sym = sym(&mut doc, "@desc");
        let table_sym = sym(&mut doc, "@table");
        let actor_class = sym(&mut doc, "RPG::Actor");
        let actor_id = doc.objects.len();
        doc.objects.push(MarshalObj::Object {
            class: actor_class,
            ivars: vec![
                (name_sym, MarshalValue::ObjRef(name_id)),
                (desc_sym, MarshalValue::ObjRef(name_id)),
                (table_sym, MarshalValue::ObjRef(table_id)),
            ],
        });
        let root_id = doc.objects.len();
        doc.objects.push(MarshalObj::Array {
            items: vec![
                MarshalValue::ObjRef(actor_id),
                MarshalValue::ObjRef(actor_id),
                MarshalValue::Symbol(name_sym),
                MarshalValue::Symbol(name_sym),
            ],
            ivars: Vec::new(),
        });
        doc.root = MarshalValue::ObjRef(root_id);

        let bytes = doc.serialize().unwrap();
        let reparsed = MarshalDoc::parse(&bytes).unwrap();
        assert_eq!(reparsed.serialize().unwrap(), bytes);

        let items = reparsed.array_items(&reparsed.root).unwrap();
        let first_id = match items[0] {
            MarshalValue::ObjRef(id) => id,
            _ => panic!("root[0] 应为对象引用"),
        };
        let second_id = match items[1] {
            MarshalValue::ObjRef(id) => id,
            _ => panic!("root[1] 应为对象引用"),
        };
        // ObjectLink：同一对象两次出现必须共享同一个 obj_id。
        assert_eq!(first_id, second_id);
        // SymbolLink：重复符号仍指向同一符号槽位。
        assert_eq!(items[2], items[3]);
        assert!(matches!(items[2], MarshalValue::Symbol(_)));

        let actor = reparsed.objects.get(first_id).unwrap();
        let name_val = reparsed.ivar_by_name(actor, "@name").unwrap();
        let desc_val = reparsed.ivar_by_name(actor, "@desc").unwrap();
        // 共享字符串引用保留。
        assert_eq!(name_val, desc_val);
        assert_eq!(reparsed.string_value(name_val).as_deref(), Some("勇者"));
        let string_obj = reparsed.obj(name_val).unwrap();
        let (string_bytes, string_ivars) = match string_obj {
            MarshalObj::String { bytes, ivars } => (bytes, ivars),
            _ => panic!("@name 应为字符串"),
        };
        assert_eq!(string_bytes.as_slice(), "勇者".as_bytes());
        assert!(string_ivars.iter().any(|(symbol, value)| {
            reparsed.symbols.get(*symbol).map(|b| b.as_slice()) == Some(b"E".as_slice())
                && matches!(value, MarshalValue::True)
        }));
        let table_val = reparsed.ivar_by_name(actor, "@table").unwrap();
        match reparsed.obj(table_val).unwrap() {
            MarshalObj::UserDefined { bytes, .. } => {
                assert_eq!(bytes, &vec![0, 1, 2, 250, 251, 252])
            }
            _ => panic!("@table 应为 UserDefined"),
        }

        // Copy-on-Write：只重指向命中的槽位，共享的旧字符串对象保持原样。
        let mut cow_doc = MarshalDoc::parse(&bytes).unwrap();
        let cow_items = cow_doc.array_items(&cow_doc.root).unwrap();
        let cow_actor_id = match cow_items[0] {
            MarshalValue::ObjRef(id) => id,
            _ => panic!("root[0] 应为对象引用"),
        };
        let old_name_id = match cow_doc
            .ivar_by_name(cow_doc.objects.get(cow_actor_id).unwrap(), "@name")
            .unwrap()
        {
            MarshalValue::ObjRef(id) => *id,
            _ => panic!("@name 应为字符串对象"),
        };
        assert!(set_pointer(&mut cow_doc, "/a/0/v/@name", "英雄"));
        let actor = cow_doc.objects.get(cow_actor_id).unwrap();
        let new_name_val = cow_doc.ivar_by_name(actor, "@name").unwrap();
        let new_name_id = match new_name_val {
            MarshalValue::ObjRef(id) => *id,
            _ => panic!("@name 应为字符串对象"),
        };
        assert_ne!(new_name_id, old_name_id);
        assert_eq!(cow_doc.string_value(new_name_val).as_deref(), Some("英雄"));
        // 共享同一旧字符串的 @desc 不受影响。
        assert_eq!(
            cow_doc
                .string_value(cow_doc.ivar_by_name(actor, "@desc").unwrap())
                .as_deref(),
            Some("勇者")
        );
        match cow_doc.objects.get(old_name_id).unwrap() {
            MarshalObj::String { bytes, .. } => assert_eq!(bytes.as_slice(), "勇者".as_bytes()),
            _ => panic!("旧字符串对象应保持为 String"),
        }
        // root[0] 与 root[1] 仍指向同一对象（对象链接未被 COW 破坏）。
        let cow_bytes = cow_doc.serialize().unwrap();
        let cow_again = MarshalDoc::parse(&cow_bytes).unwrap();
        let again_items = cow_again.array_items(&cow_again.root).unwrap();
        let again_first = match again_items[0] {
            MarshalValue::ObjRef(id) => id,
            _ => panic!("root[0] 应为对象引用"),
        };
        let again_second = match again_items[1] {
            MarshalValue::ObjRef(id) => id,
            _ => panic!("root[1] 应为对象引用"),
        };
        assert_eq!(again_first, again_second);
        let again_actor = cow_again.objects.get(again_first).unwrap();
        let again_name_id = match cow_again.ivar_by_name(again_actor, "@name").unwrap() {
            MarshalValue::ObjRef(id) => *id,
            _ => panic!("@name 应为字符串对象"),
        };
        let again_desc_id = match cow_again.ivar_by_name(again_actor, "@desc").unwrap() {
            MarshalValue::ObjRef(id) => *id,
            _ => panic!("@desc 应为字符串对象"),
        };
        assert_ne!(again_name_id, again_desc_id);
        assert_eq!(
            cow_again
                .string_value(cow_again.ivar_by_name(again_actor, "@name").unwrap())
                .as_deref(),
            Some("英雄")
        );

        // 真实 Ruby 1.9 Marshal.dump("hello") 字节级校验：'I' '"' <len> "hello" <ivar_cnt=1> ':' <len=1> "E" 'T'
        let ruby_utf8_hello: &[u8] = &[
            4, 8, b'I', b'"', 10, b'h', b'e', b'l', b'l', b'o', 6, b':', 6, b'E', b'T',
        ];
        let parsed_hello = MarshalDoc::parse(ruby_utf8_hello).unwrap();
        assert_eq!(parsed_hello.string_value(&parsed_hello.root).as_deref(), Some("hello"));
        assert_eq!(parsed_hello.serialize().unwrap(), ruby_utf8_hello);

        // 真实 Ruby 1.9 TYPE_USERDEF ('u') Table 字节级校验：'u' ':' <len=5> "Table" <len=4> <raw4>
        let ruby_userdef_table: &[u8] = &[
            4, 8, b'u', b':', 10, b'T', b'a', b'b', b'l', b'e', 9, 1, 2, 3, 4,
        ];
        let parsed_table = MarshalDoc::parse(ruby_userdef_table).unwrap();
        assert_eq!(parsed_table.serialize().unwrap(), ruby_userdef_table);
    }

    fn push_command(doc: &mut MarshalDoc, code: i32, params: Vec<MarshalValue>) -> MarshalValue {
        let params_id = push_array(doc, params);
        let code_sym = sym(doc, "@code");
        let params_sym = sym(doc, "@parameters");
        let id = push_object(
            doc,
            "RPG::EventCommand",
            vec![
                (code_sym, MarshalValue::Fixnum(code)),
                (params_sym, MarshalValue::ObjRef(params_id)),
            ],
        );
        MarshalValue::ObjRef(id)
    }

    fn build_actors_fixture() -> Vec<u8> {
        let mut doc = empty_doc();
        let name = push_str_val(&mut doc, "勇者");
        let desc = push_str_val(&mut doc, "说明");
        let id_sym = sym(&mut doc, "@id");
        let name_sym = sym(&mut doc, "@name");
        let desc_sym = sym(&mut doc, "@description");
        let actor_id = push_object(
            &mut doc,
            "RPG::Actor",
            vec![
                (id_sym, MarshalValue::Fixnum(1)),
                (name_sym, name),
                (desc_sym, desc),
            ],
        );
        let root_id = push_array(
            &mut doc,
            vec![MarshalValue::Nil, MarshalValue::ObjRef(actor_id)],
        );
        doc.root = MarshalValue::ObjRef(root_id);
        doc.serialize().unwrap()
    }

    fn build_system_fixture() -> Vec<u8> {
        let mut doc = empty_doc();
        let title = push_str_val(&mut doc, "测试游戏");
        let currency = push_str_val(&mut doc, "G");
        let element = push_str_val(&mut doc, "物理");
        let elements_id = push_array(&mut doc, vec![element]);
        let basic = push_str_val(&mut doc, "攻击");
        let basic_id = push_array(&mut doc, vec![basic]);
        let basic_sym = sym(&mut doc, "@basic");
        let terms_id = push_object(
            &mut doc,
            "RPG::System::Terms",
            vec![(basic_sym, MarshalValue::ObjRef(basic_id))],
        );
        let title_sym = sym(&mut doc, "@game_title");
        let currency_sym = sym(&mut doc, "@currency_unit");
        let elements_sym = sym(&mut doc, "@elements");
        let terms_sym = sym(&mut doc, "@terms");
        let system_id = push_object(
            &mut doc,
            "RPG::System",
            vec![
                (title_sym, title),
                (currency_sym, currency),
                (elements_sym, MarshalValue::ObjRef(elements_id)),
                (terms_sym, MarshalValue::ObjRef(terms_id)),
            ],
        );
        doc.root = MarshalValue::ObjRef(system_id);
        doc.serialize().unwrap()
    }

    fn build_map_fixture() -> Vec<u8> {
        let mut doc = empty_doc();
        let hello = push_str_val(&mut doc, "你好");
        let cmd401 = push_command(&mut doc, 401, vec![hello]);
        let yes = push_str_val(&mut doc, "是");
        let no = push_str_val(&mut doc, "否");
        let choices_id = push_array(&mut doc, vec![yes, no]);
        let cmd_choice = push_command(&mut doc, 102, vec![MarshalValue::ObjRef(choices_id)]);
        let hero = push_str_val(&mut doc, "勇者");
        let cmd_name =
            push_command(&mut doc, 320, vec![MarshalValue::Fixnum(1), hero]);
        let face = push_str_val(&mut doc, "face.png");
        let cmd_face = push_command(&mut doc, 101, vec![face]);
        let list_id = push_array(
            &mut doc,
            vec![cmd401, cmd_choice, cmd_name, cmd_face],
        );
        let list_sym = sym(&mut doc, "@list");
        let pages_sym = sym(&mut doc, "@pages");
        let page_id = push_object(
            &mut doc,
            "RPG::Event::Page",
            vec![(list_sym, MarshalValue::ObjRef(list_id))],
        );
        let pages_id = push_array(&mut doc, vec![MarshalValue::ObjRef(page_id)]);
        let event5_id = push_object(
            &mut doc,
            "RPG::Event",
            vec![(pages_sym, MarshalValue::ObjRef(pages_id))],
        );

        let second = push_str_val(&mut doc, "第二事件");
        let cmd_second = push_command(&mut doc, 401, vec![second]);
        let second_list_id = push_array(&mut doc, vec![cmd_second]);
        let page2_id = push_object(
            &mut doc,
            "RPG::Event::Page",
            vec![(list_sym, MarshalValue::ObjRef(second_list_id))],
        );
        let pages2_id = push_array(&mut doc, vec![MarshalValue::ObjRef(page2_id)]);
        let event2_id = push_object(
            &mut doc,
            "RPG::Event",
            vec![(pages_sym, MarshalValue::ObjRef(pages2_id))],
        );

        // Hash 中事件 id=5 排在 id=2 前面：提取时必须按 id 升序输出（2 先于 5）。
        let events_id = push_hash(
            &mut doc,
            vec![
                (MarshalValue::Fixnum(5), MarshalValue::ObjRef(event5_id)),
                (MarshalValue::Fixnum(2), MarshalValue::ObjRef(event2_id)),
            ],
        );
        let display = push_str_val(&mut doc, "村庄");
        let display_sym = sym(&mut doc, "@display_name");
        let events_sym = sym(&mut doc, "@events");
        let map_id = push_object(
            &mut doc,
            "RPG::Map",
            vec![
                (display_sym, display),
                (events_sym, MarshalValue::ObjRef(events_id)),
            ],
        );
        doc.root = MarshalValue::ObjRef(map_id);
        doc.serialize().unwrap()
    }

    fn build_scripts_fixture() -> Vec<u8> {
        let mut doc = empty_doc();
        let mut items = Vec::new();
        for (id, name, code) in [(1i32, "初始化", "p 1"), (2, "Main", "Main")] {
            let name_val = push_str_val(&mut doc, name);
            let compressed = compress_ruby(code).unwrap();
            let zlib_id = doc.objects.len();
            doc.objects.push(MarshalObj::String {
                bytes: compressed,
                ivars: Vec::new(),
            });
            let item_id = push_array(
                &mut doc,
                vec![
                    MarshalValue::Fixnum(id),
                    name_val,
                    MarshalValue::ObjRef(zlib_id),
                ],
            );
            items.push(MarshalValue::ObjRef(item_id));
        }
        let root_id = push_array(&mut doc, items);
        doc.root = MarshalValue::ObjRef(root_id);
        doc.serialize().unwrap()
    }

    fn script_entries(doc: &MarshalDoc) -> Vec<(i32, String, Vec<u8>)> {
        let mut out = Vec::new();
        for item in doc.array_items(&doc.root).unwrap_or(&[]) {
            let Some(entry) = doc.array_items(item) else {
                continue;
            };
            let id = match entry.first() {
                Some(MarshalValue::Fixnum(number)) => *number,
                _ => -1,
            };
            let name = entry.get(1).and_then(|v| doc.string_value(v)).unwrap_or_default();
            let data = match entry.get(2).and_then(|v| doc.obj(v)) {
                Some(MarshalObj::String { bytes, .. }) => bytes.clone(),
                _ => Vec::new(),
            };
            out.push((id, name, data));
        }
        out
    }

    fn inflate_ruby(data: &[u8]) -> String {
        let mut decoder = ZlibDecoder::new(data);
        let mut out = String::new();
        decoder.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn extracts_applies_and_restores_vxace_from_rgss3a_and_loose() {
        let filter: fn(&str) -> bool = |text| !text.trim().is_empty();
        let actors_fixture = build_actors_fixture();
        let system_fixture = build_system_fixture();
        let map_fixture = build_map_fixture();
        let scripts_fixture = build_scripts_fixture();

        let mut grouped: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        grouped.insert(
            "Actors.rvdata2".to_string(),
            vec![("/a/1/v/@name".to_string(), "英雄".to_string())],
        );
        grouped.insert(
            "Map001.rvdata2".to_string(),
            vec![
                ("/v/@display_name".to_string(), "新村庄".to_string()),
                (
                    "/v/@events/h/5/v/@pages/a/0/v/@list/a/0/v/@parameters/a/0".to_string(),
                    "你好啊".to_string(),
                ),
                (
                    "/v/@events/h/5/v/@pages/a/0/v/@list/a/2/v/@parameters/a/1".to_string(),
                    "英雄".to_string(),
                ),
            ],
        );

        // ---------------- 场景 A：仅加密包 Game.rgss3a ----------------
        let base_a = unique_temp_dir("archive");
        let root_a = base_a.join("game");
        fs::create_dir_all(&root_a).unwrap();
        let backup_a = root_a.join(".saku").join("backups").join("zh");
        let archive_bytes = build_rgss3a(
            0x0A0B_0C0D,
            &[
                ("Data/Actors.rvdata2", actors_fixture.as_slice()),
                ("Data/System.rvdata2", system_fixture.as_slice()),
                ("Data/Map001.rvdata2", map_fixture.as_slice()),
                ("Data/Scripts.rvdata2", scripts_fixture.as_slice()),
            ],
        );
        let archive_path = root_a.join("Game.rgss3a");
        fs::write(&archive_path, &archive_bytes).unwrap();
        assert!(is_vxace_root(&root_a));

        let entries = extract_vxace_entries(&root_a, &backup_a, filter).unwrap();
        let actor_entry = entries
            .iter()
            .find(|entry| entry.file == "Actors.rvdata2" && entry.pointer == "/a/1/v/@name")
            .expect("应提取到 Actors 的 @name");
        assert_eq!(actor_entry.source, "勇者");
        assert_eq!(actor_entry.kind, "field");
        let title_entry = entries
            .iter()
            .find(|entry| entry.file == "System.rvdata2" && entry.pointer == "/v/@game_title")
            .expect("应提取到 System 的 @game_title");
        assert_eq!(title_entry.source, "测试游戏");
        assert_eq!(title_entry.kind, "system");
        let basic_entry = entries
            .iter()
            .find(|entry| {
                entry.file == "System.rvdata2" && entry.pointer == "/v/@terms/v/@basic/a/0"
            })
            .expect("应提取到 System @terms 的 @basic");
        assert_eq!(basic_entry.source, "攻击");
        let display_entry = entries
            .iter()
            .find(|entry| entry.file == "Map001.rvdata2" && entry.pointer == "/v/@display_name")
            .expect("应提取到地图 @display_name");
        assert_eq!(display_entry.source, "村庄");
        assert_eq!(display_entry.kind, "map");
        let dialogue_entry = entries
            .iter()
            .find(|entry| {
                entry.file == "Map001.rvdata2"
                    && entry.pointer
                        == "/v/@events/h/5/v/@pages/a/0/v/@list/a/0/v/@parameters/a/0"
            })
            .expect("应提取到事件对话");
        assert_eq!(dialogue_entry.source, "你好");
        assert_eq!(dialogue_entry.kind, "dialogue");
        let choice_entry = entries
            .iter()
            .find(|entry| {
                entry.file == "Map001.rvdata2"
                    && entry.pointer
                        == "/v/@events/h/5/v/@pages/a/0/v/@list/a/1/v/@parameters/a/0/a/1"
            })
            .expect("应提取到选项文本");
        assert_eq!(choice_entry.source, "否");
        assert_eq!(choice_entry.kind, "choice");
        let name_entry = entries
            .iter()
            .find(|entry| {
                entry.file == "Map001.rvdata2"
                    && entry.pointer
                        == "/v/@events/h/5/v/@pages/a/0/v/@list/a/2/v/@parameters/a/1"
            })
            .expect("应提取到姓名变更指令");
        assert_eq!(name_entry.source, "勇者");
        assert_eq!(name_entry.kind, "name");
        // 101 的脸图文件名与 Scripts 不参与提取。
        assert!(!entries.iter().any(|entry| entry.source == "face.png"));
        assert!(!entries.iter().any(|entry| entry.file == "Scripts.rvdata2"));
        // 事件按 event_id 升序：id=2 先于 id=5。
        let event2_pos = entries
            .iter()
            .position(|entry| {
                entry.file == "Map001.rvdata2"
                    && entry.pointer
                        == "/v/@events/h/2/v/@pages/a/0/v/@list/a/0/v/@parameters/a/0"
            })
            .expect("应提取到 id=2 的事件");
        let event5_pos = entries
            .iter()
            .position(|entry| {
                entry.file == "Map001.rvdata2"
                    && entry.pointer
                        == "/v/@events/h/5/v/@pages/a/0/v/@list/a/0/v/@parameters/a/0"
            })
            .expect("应提取到 id=5 的事件");
        assert!(event2_pos < event5_pos);

        apply_vxace_translations(&root_a, &backup_a, &grouped).unwrap();
        // 加密包绝不被修改。
        assert_eq!(fs::read(&archive_path).unwrap(), archive_bytes);
        let actors_out = fs::read(root_a.join("Data").join("Actors.rvdata2")).unwrap();
        let actors_doc = MarshalDoc::parse(&actors_out).unwrap();
        assert_eq!(
            string_at(&actors_doc, "/a/1/v/@name").as_deref(),
            Some("英雄")
        );
        assert_eq!(
            string_at(&actors_doc, "/a/1/v/@description").as_deref(),
            Some("说明")
        );
        let map_out = fs::read(root_a.join("Data").join("Map001.rvdata2")).unwrap();
        let map_doc = MarshalDoc::parse(&map_out).unwrap();
        assert_eq!(
            string_at(&map_doc, "/v/@display_name").as_deref(),
            Some("新村庄")
        );
        assert_eq!(
            string_at(
                &map_doc,
                "/v/@events/h/5/v/@pages/a/0/v/@list/a/0/v/@parameters/a/0"
            )
            .as_deref(),
            Some("你好啊")
        );
        assert_eq!(
            string_at(
                &map_doc,
                "/v/@events/h/5/v/@pages/a/0/v/@list/a/1/v/@parameters/a/0/a/1"
            )
            .as_deref(),
            Some("否")
        );
        assert_eq!(
            string_at(
                &map_doc,
                "/v/@events/h/5/v/@pages/a/0/v/@list/a/2/v/@parameters/a/1"
            )
            .as_deref(),
            Some("英雄")
        );
        assert_eq!(
            string_at(
                &map_doc,
                "/v/@events/h/2/v/@pages/a/0/v/@list/a/0/v/@parameters/a/0"
            )
            .as_deref(),
            Some("第二事件")
        );
        // 来自加密包的文件：不产生原始备份，登记为 SakuGame 新建。
        assert!(!backup_a.join("Actors.rvdata2").exists());
        let created_a = load_created_files(&backup_a).unwrap();
        assert!(created_a.iter().any(|name| name == "Actors.rvdata2"));
        assert!(created_a.iter().any(|name| name == "Map001.rvdata2"));
        assert!(created_a.iter().any(|name| name == "Scripts.rvdata2"));
        assert!(!created_a.iter().any(|name| name == "System.rvdata2"));

        // Scripts.rvdata2 注入 SakuFontFix：插在最后一个 Main 之前，且可解压为 Ruby 源码。
        let scripts_out = fs::read(root_a.join("Data").join("Scripts.rvdata2")).unwrap();
        let scripts_doc = MarshalDoc::parse(&scripts_out).unwrap();
        let script_list = script_entries(&scripts_doc);
        let font_index = script_list
            .iter()
            .position(|(_, name, _)| name == SAKU_FONT_FIX_NAME)
            .expect("应注入 SakuFontFix");
        let main_index = script_list
            .iter()
            .position(|(_, name, _)| name == "Main")
            .expect("应保留 Main");
        assert_eq!(font_index + 1, main_index);
        assert_eq!(script_list[font_index].0, SAKU_FONT_FIX_ID);
        let ruby_code = inflate_ruby(&script_list[font_index].2);
        assert!(ruby_code.contains("Microsoft YaHei"));
        assert!(ruby_code.contains("Font.default_name"));

        // 再次提取应仍以原始数据为源（不把译文当原文）。
        let re_entries = extract_vxace_entries(&root_a, &backup_a, filter).unwrap();
        assert!(re_entries.iter().any(|entry| {
            entry.file == "Actors.rvdata2"
                && entry.pointer == "/a/1/v/@name"
                && entry.source == "勇者"
        }));
        assert!(!re_entries.iter().any(|entry| entry.source == "英雄"));

        // 幂等：重复应用输出字节一致。
        apply_vxace_translations(&root_a, &backup_a, &grouped).unwrap();
        assert_eq!(
            fs::read(root_a.join("Data").join("Actors.rvdata2")).unwrap(),
            actors_out
        );
        assert_eq!(
            fs::read(root_a.join("Data").join("Scripts.rvdata2")).unwrap(),
            scripts_out
        );
        assert_eq!(fs::read(&archive_path).unwrap(), archive_bytes);

        // 无痕还原：新建的散装文件全部删除，加密包保持原样。
        let restored = restore_vxace_translations(&root_a, &backup_a).unwrap();
        assert_eq!(restored, 3);
        assert!(!root_a.join("Data").join("Actors.rvdata2").exists());
        assert!(!root_a.join("Data").join("Map001.rvdata2").exists());
        assert!(!root_a.join("Data").join("Scripts.rvdata2").exists());
        assert!(!backup_a.join(CREATED_FILES_JSON).exists());
        assert_eq!(fs::read(&archive_path).unwrap(), archive_bytes);
        match restore_vxace_translations(&root_a, &backup_a) {
            Err(AppError::InvalidInput(message)) => {
                assert!(message.contains("没有可还原"));
            }
            other => panic!("二次还原应返回 InvalidInput，实际为 {other:?}"),
        }
        let _ = fs::remove_dir_all(&base_a);

        // ---------------- 场景 B：散装 Data/*.rvdata2 ----------------
        let base_b = unique_temp_dir("loose");
        let root_b = base_b.join("game");
        let data_b = root_b.join("Data");
        fs::create_dir_all(&data_b).unwrap();
        let backup_b = root_b.join(".saku").join("backups").join("zh");
        fs::write(data_b.join("Actors.rvdata2"), &actors_fixture).unwrap();
        fs::write(data_b.join("System.rvdata2"), &system_fixture).unwrap();
        fs::write(data_b.join("Map001.rvdata2"), &map_fixture).unwrap();
        fs::write(data_b.join("Scripts.rvdata2"), &scripts_fixture).unwrap();
        assert!(is_vxace_root(&root_b));

        let entries_b = extract_vxace_entries(&root_b, &backup_b, filter).unwrap();
        assert!(entries_b.iter().any(|entry| {
            entry.file == "Actors.rvdata2"
                && entry.pointer == "/a/1/v/@name"
                && entry.source == "勇者"
        }));

        apply_vxace_translations(&root_b, &backup_b, &grouped).unwrap();
        // 原本存在的散装文件：首次写入前备份，字节级保留原件。
        assert_eq!(
            fs::read(backup_b.join("Actors.rvdata2")).unwrap(),
            actors_fixture
        );
        assert_eq!(
            fs::read(backup_b.join("Map001.rvdata2")).unwrap(),
            map_fixture
        );
        assert_eq!(
            fs::read(backup_b.join("Scripts.rvdata2")).unwrap(),
            scripts_fixture
        );
        assert!(!backup_b.join("System.rvdata2").exists());
        assert!(!backup_b.join(CREATED_FILES_JSON).exists());

        let actors_doc_b =
            MarshalDoc::parse(&fs::read(data_b.join("Actors.rvdata2")).unwrap()).unwrap();
        assert_eq!(
            string_at(&actors_doc_b, "/a/1/v/@name").as_deref(),
            Some("英雄")
        );
        let scripts_doc_b =
            MarshalDoc::parse(&fs::read(data_b.join("Scripts.rvdata2")).unwrap()).unwrap();
        let scripts_b = script_entries(&scripts_doc_b);
        let font_index_b = scripts_b
            .iter()
            .position(|(_, name, _)| name == SAKU_FONT_FIX_NAME)
            .expect("应注入 SakuFontFix");
        let main_index_b = scripts_b
            .iter()
            .position(|(_, name, _)| name == "Main")
            .expect("应保留 Main");
        assert_eq!(font_index_b + 1, main_index_b);

        // 应用后再次提取：优先读取 backup 中的原始文件。
        let entries_after_b = extract_vxace_entries(&root_b, &backup_b, filter).unwrap();
        assert!(entries_after_b.iter().any(|entry| {
            entry.file == "Actors.rvdata2"
                && entry.pointer == "/a/1/v/@name"
                && entry.source == "勇者"
        }));
        assert!(!entries_after_b.iter().any(|entry| entry.source == "英雄"));

        // 还原：散装原件逐字节恢复，未触碰的 System 保持原样。
        let restored_b = restore_vxace_translations(&root_b, &backup_b).unwrap();
        assert_eq!(restored_b, 3);
        assert_eq!(
            fs::read(data_b.join("Actors.rvdata2")).unwrap(),
            actors_fixture
        );
        assert_eq!(
            fs::read(data_b.join("Map001.rvdata2")).unwrap(),
            map_fixture
        );
        assert_eq!(
            fs::read(data_b.join("Scripts.rvdata2")).unwrap(),
            scripts_fixture
        );
        assert_eq!(
            fs::read(data_b.join("System.rvdata2")).unwrap(),
            system_fixture
        );
        let _ = fs::remove_dir_all(&base_b);
    }

    #[test]
    fn unpacks_and_restores_rgss3a_preserving_existing_loose_files() {
        let base = unique_temp_dir("unpack");
        let root = base.join("game");
        fs::create_dir_all(root.join("Data")).unwrap();

        let actors_archive: &[u8] = b"archive-actors-bytes";
        let scripts_archive: &[u8] = b"archive-scripts-bytes";
        let window_archive: &[u8] = b"archive-window-png-bytes";
        let archive_bytes = build_rgss3a(
            0x1122_3344,
            &[
                ("Data/Actors.rvdata2", actors_archive),
                ("Data/Scripts.rvdata2", scripts_archive),
                ("Graphics/System/Window.png", window_archive),
            ],
        );
        let archive_path = root.join("Game.rgss3a");
        fs::write(&archive_path, &archive_bytes).unwrap();
        let loose_actors = root.join("Data").join("Actors.rvdata2");
        let loose_actors_bytes: &[u8] = b"existing-translated-actors";
        fs::write(&loose_actors, loose_actors_bytes).unwrap();

        let status_before = vxace_archive_status(&root);
        assert!(status_before.is_vxace);
        assert!(status_before.has_rgss3a);
        assert!(!status_before.has_backup);
        assert_eq!(status_before.archive_size, archive_bytes.len() as u64);
        assert!(status_before.can_unpack);
        assert!(!status_before.can_restore);

        let result = unpack_rgss3a_with_backup(&root).unwrap();
        assert_eq!(result.unpacked_files, 2);
        assert_eq!(result.skipped_existing, 1);
        let backup_path = root
            .join(".saku")
            .join("archive_backup")
            .join("Game.rgss3a");
        assert_eq!(
            result.archive_backup_path.as_str(),
            backup_path.to_string_lossy().as_ref()
        );
        assert!(!archive_path.exists());
        assert_eq!(fs::read(&backup_path).unwrap(), archive_bytes);
        assert_eq!(fs::read(&loose_actors).unwrap(), loose_actors_bytes);
        assert_eq!(
            fs::read(root.join("Data").join("Scripts.rvdata2")).unwrap(),
            scripts_archive
        );
        assert_eq!(
            fs::read(root.join("Graphics").join("System").join("Window.png")).unwrap(),
            window_archive
        );
        let manifest_path = root
            .join(".saku")
            .join("archive_backup")
            .join("unpacked_files.json");
        let manifest: Vec<String> =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(
            manifest,
            vec![
                "Data/Scripts.rvdata2".to_string(),
                "Graphics/System/Window.png".to_string()
            ]
        );
        assert!(result.status.has_backup);
        assert!(!result.status.has_rgss3a);
        assert!(result.status.can_restore);
        assert!(!result.status.can_unpack);

        let restored = restore_rgss3a_from_backup(&root).unwrap();
        assert_eq!(fs::read(&archive_path).unwrap(), archive_bytes);
        assert!(restored.is_vxace);
        assert!(restored.has_rgss3a);
        assert!(!restored.has_backup);
        assert_eq!(restored.archive_size, archive_bytes.len() as u64);
        assert!(restored.can_unpack);
        assert!(!restored.can_restore);
        assert!(!root.join("Data").join("Scripts.rvdata2").exists());
        assert!(!root.join("Graphics").join("System").join("Window.png").exists());
        assert!(!root.join("Graphics").exists());
        assert_eq!(fs::read(&loose_actors).unwrap(), loose_actors_bytes);
        assert!(!manifest_path.exists());
        let _ = fs::remove_dir_all(&base);
    }
}
