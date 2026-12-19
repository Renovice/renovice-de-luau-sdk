use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// On Windows, prefix paths >= 240 chars with `\\?\` so Rust file I/O never fails on MAX_PATH (260).
pub fn win_long_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if s.len() >= 240 && !s.starts_with(r"\\?\") {
            let norm = s.replace('/', "\\");
            if let Some(rest) = norm.strip_prefix(r"\\") {
                return PathBuf::from(format!(r"\\?\UNC\{rest}"));
            }
            if norm.as_bytes().get(1) == Some(&b':') {
                return PathBuf::from(format!(r"\\?\{norm}"));
            }
        }
    }
    p.to_path_buf()
}

/// DE Luau body-key FNV-1a-64 (exact RENOVICE / OpenWF basis & prime).
pub fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 1_469_598_103_934_665_603;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(1_099_511_628_211);
    }
    format!("{h:016x}")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let d = h.finalize();
    let mut out = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn is_valid_warframe_dir(dir: &Path) -> bool {
    dir.join("Cache.Windows").join("B.Font.toc").is_file()
        && dir.join("Cache.Windows").join("B.Font.cache").is_file()
}

/// Auto-detect common Warframe installation directories on Windows.
pub fn auto_detect_warframe_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env_wf) = std::env::var("WARFRAME_DIR") {
        candidates.push(PathBuf::from(env_wf));
    }
    if let Ok(user) = std::env::var("USERPROFILE") {
        let u = PathBuf::from(&user);
        candidates.push(u.join(r"OneDrive\Dokumenter\Warframe"));
        candidates.push(u.join(r"OneDrive\Documents\Warframe"));
        candidates.push(u.join(r"Documents\Warframe"));
        candidates.push(u.join(r"AppData\Local\Warframe\Downloaded\Public"));
    }
    for drive in ["C", "D", "E", "F", "G"] {
        candidates.push(PathBuf::from(format!(
            r"{drive}:\Program Files (x86)\Steam\steamapps\common\Warframe"
        )));
        candidates.push(PathBuf::from(format!(
            r"{drive}:\SteamLibrary\steamapps\common\Warframe"
        )));
        candidates.push(PathBuf::from(format!(
            r"{drive}:\Games\Steam\steamapps\common\Warframe"
        )));
        candidates.push(PathBuf::from(format!(
            r"{drive}:\Program Files\Epic Games\Warframe\Downloaded\Public"
        )));
        candidates.push(PathBuf::from(format!(r"{drive}:\Warframe")));
    }

    candidates.into_iter().find(|p| is_valid_warframe_dir(p))
}

struct TocEntry {
    cache_offset: u64,
    comp_size: u32,
    dec_size: u32,
    parent: u32,
    name: String,
}

fn read_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn read_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([
        b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7],
    ])
}

fn decode_toc(bytes: &[u8]) -> Vec<TocEntry> {
    let mut entries = Vec::new();
    let mut i = 8usize;
    while i + 96 <= bytes.len() {
        let cache_offset = read_u64(bytes, i);
        let comp_size = read_u32(bytes, i + 16);
        let dec_size = read_u32(bytes, i + 20);
        let parent = read_u32(bytes, i + 28);
        let name_slice = &bytes[i + 32..i + 96];
        let end = name_slice.iter().position(|&b| b == 0).unwrap_or(64);
        let name = String::from_utf8_lossy(&name_slice[..end]).into_owned();
        entries.push(TocEntry {
            cache_offset,
            comp_size,
            dec_size,
            parent,
            name,
        });
        i += 96;
    }
    entries
}

fn build_paths(entries: &[TocEntry]) -> Vec<String> {
    let mut cache: Vec<Option<String>> = vec![None; entries.len() + 1];
    cache[0] = Some(String::new());
    fn resolve(idx: usize, entries: &[TocEntry], cache: &mut [Option<String>]) -> String {
        if let Some(ref s) = cache[idx] {
            return s.clone();
        }
        let ent = &entries[idx - 1];
        let parent_path = resolve(ent.parent as usize, entries, cache);
        let full = format!("{parent_path}/{}", ent.name);
        cache[idx] = Some(full.clone());
        full
    }
    (1..=entries.len())
        .map(|i| resolve(i, entries, &mut cache))
        .collect()
}

fn decompress_shcc_oodle(
    extractor: &mut oozextract::Extractor,
    src: &[u8],
    dec_size: usize,
) -> Result<Vec<u8>, String> {
    if src.len() == dec_size {
        return Ok(src.to_vec());
    }
    let mut dst = vec![0u8; dec_size];
    let n = extractor
        .read_from_slice(src, &mut dst)
        .map_err(|e| format!("Oodle decompress failed: {e:?}"))?;
    dst.truncate(n);
    Ok(dst)
}

fn extract_entry(
    cache_file: &mut File,
    extractor: &mut oozextract::Extractor,
    ent: &TocEntry,
) -> Result<Vec<u8>, String> {
    let comp = ent.comp_size as usize;
    let dec = ent.dec_size as usize;
    cache_file
        .seek(SeekFrom::Start(ent.cache_offset))
        .map_err(|e| format!("seek failed: {e}"))?;
    let mut raw = vec![0u8; comp];
    cache_file
        .read_exact(&mut raw)
        .map_err(|e| format!("read failed: {e}"))?;
    if comp == dec {
        raw.truncate(dec);
        return Ok(raw);
    }
    let mut out = Vec::with_capacity(dec);
    let mut i = 0usize;
    while out.len() < dec && i + 8 <= raw.len() {
        let bi = &raw[i..i + 8];
        i += 8;
        if bi[0] != 0x80 || (bi[7] & 0x0F) != 0x01 {
            return Err(format!("bad SHCC block header at {}", i - 8));
        }
        let w0 = u32::from_be_bytes([bi[0], bi[1], bi[2], bi[3]]);
        let w1 = u32::from_be_bytes([bi[4], bi[5], bi[6], bi[7]]);
        let bcs = ((w0 >> 2) & 0x00FF_FFFF) as usize;
        let bds = ((w1 >> 5) & 0x00FF_FFFF) as usize;
        if i + bcs > raw.len() {
            return Err("truncated SHCC block".into());
        }
        let chunk = decompress_shcc_oodle(extractor, &raw[i..i + bcs], bds)?;
        out.extend_from_slice(&chunk);
        i += bcs;
    }
    out.truncate(dec);
    Ok(out)
}

pub fn is_valid_de_container(body: &[u8]) -> bool {
    body.len() >= 3 && (body[0] == 0x09 || body[0] == 0x0e) && body[1] == 0x03
}

pub struct ExtractSummary {
    pub build_version: String,
    pub extracted: usize,
    pub v0e03: usize,
    pub v0903: usize,
    pub failed: usize,
    pub elapsed_ms: u128,
}

/// Pure-Rust extraction of all Warframe `.lua_B` stock modules from `Cache.Windows\B.Font.{toc,cache}`.
pub fn extract_stock_from_warframe(
    warframe_dir: &Path,
    out_stock_dir: &Path,
    progress_done: &Arc<AtomicUsize>,
    progress_total: &Arc<AtomicUsize>,
) -> Result<ExtractSummary, String> {
    let started = Instant::now();
    let cache_dir = warframe_dir.join("Cache.Windows");
    let toc_path = cache_dir.join("B.Font.toc");
    let cache_path = cache_dir.join("B.Font.cache");
    if !toc_path.is_file() || !cache_path.is_file() {
        return Err(format!(
            "Warframe Cache.Windows\\B.Font.toc/.cache not found in {}",
            warframe_dir.display()
        ));
    }

    let toc_bytes = fs::read(&toc_path)
        .map_err(|e| format!("Failed reading {}: {e}", toc_path.display()))?;
    let toc_sha = sha256_hex(&toc_bytes);
    let entries = decode_toc(&toc_bytes);
    let paths = build_paths(&entries);

    let mut lua_map: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, p) in paths.iter().enumerate() {
        if p.ends_with(".lua") && entries[idx].dec_size > 0 {
            lua_map.insert(p.clone(), idx);
        }
    }

    progress_done.store(0, Ordering::Relaxed);
    progress_total.store(lua_map.len(), Ordering::Relaxed);

    fs::create_dir_all(out_stock_dir)
        .map_err(|e| format!("Failed creating {}: {e}", out_stock_dir.display()))?;
    let mut cache_file = File::open(&cache_path)
        .map_err(|e| format!("Failed opening {}: {e}", cache_path.display()))?;
    let mut extractor = oozextract::Extractor::new();

    let mut ok_count = 0usize;
    let mut v09_count = 0usize;
    let mut v0e_count = 0usize;
    let mut bad_count = 0usize;
    let mut manifest_rows = Vec::with_capacity(lua_map.len());

    for (p, idx) in &lua_map {
        let ent = &entries[*idx];
        match extract_entry(&mut cache_file, &mut extractor, ent) {
            Ok(body) => {
                let fname = format!("{}_B", p.trim_start_matches('/').replace('/', "_"));
                let dst = win_long_path(&out_stock_dir.join(&fname));
                fs::write(&dst, &body)
                    .map_err(|e| format!("Failed writing {}: {e}", dst.display()))?;
                if is_valid_de_container(&body) {
                    ok_count += 1;
                    if body[0] == 0x0e {
                        v0e_count += 1;
                    } else {
                        v09_count += 1;
                    }
                } else {
                    bad_count += 1;
                }
                manifest_rows.push(serde_json::json!({
                    "path": p,
                    "file": fname,
                    "key": fnv1a64_hex(&body),
                    "size": body.len(),
                    "sha256": sha256_hex(&body),
                    "head": if body.len() >= 2 { format!("{:02x}{:02x}", body[0], body[1]) } else { String::new() }
                }));
            }
            Err(e) => {
                bad_count += 1;
                manifest_rows.push(serde_json::json!({
                    "path": p,
                    "error": e
                }));
            }
        }
        progress_done.fetch_add(1, Ordering::Relaxed);
    }

    let exe_bytes = warframe_dir
        .join("Warframe.x64.exe")
        .is_file()
        .then(|| fs::read(warframe_dir.join("Warframe.x64.exe")).ok())
        .flatten();
    let exe_sha = exe_bytes.as_deref().map(sha256_hex).unwrap_or_default();
    let build_version = exe_bytes
        .as_deref()
        .and_then(extract_build_version_from_exe)
        .unwrap_or_default();
    let dominant_head = if v0e_count >= v09_count && v0e_count > 0 {
        "0e03"
    } else {
        "0903"
    };
    let fnv_seed = if dominant_head == "0e03" {
        "aed008b8"
    } else {
        "768e5ed0"
    };

    let manifest = serde_json::json!({
        "buildVersion": build_version,
        "toc": toc_path.display().to_string(),
        "tocSha256": toc_sha,
        "exeSha256": exe_sha,
        "fnvSeed": fnv_seed,
        "formatHead": dominant_head,
        "extracted": ok_count,
        "v0e03": v0e_count,
        "v0903": v09_count,
        "failedOrUnknown": bad_count,
        "modules": manifest_rows,
    });
    fs::write(
        out_stock_dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Failed writing manifest.json: {e}"))?;

    Ok(ExtractSummary {
        build_version,
        extracted: ok_count,
        v0e03: v0e_count,
        v0903: v09_count,
        failed: bad_count,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

fn extract_build_version_from_exe(bytes: &[u8]) -> Option<String> {
    fn is_build_str(s: &str) -> bool {
        let b = s.as_bytes();
        if b.len() != 16 || b[0] != b'2' || b[1] != b'0' {
            return false;
        }
        b.iter().enumerate().all(|(idx, &ch)| {
            if matches!(idx, 4 | 7 | 10 | 13) {
                ch == b'.'
            } else {
                ch.is_ascii_digit()
            }
        })
    }
    let needle: Vec<u8> = "FileVersion\0"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let mut pos = 0usize;
    while pos + needle.len() <= bytes.len() {
        let Some(rel) = bytes[pos..]
            .windows(needle.len())
            .position(|w| w == needle.as_slice())
        else {
            break;
        };
        let start = pos + rel + needle.len();
        let mut cursor = start;
        let limit = (start + 12).min(bytes.len());
        while cursor + 1 < limit && bytes[cursor] == 0 && bytes[cursor + 1] == 0 {
            cursor += 2;
        }
        let mut utf16 = Vec::new();
        while cursor + 1 < bytes.len() && utf16.len() < 40 {
            let code = u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]);
            if code == 0 {
                break;
            }
            utf16.push(code);
            cursor += 2;
        }
        if let Ok(s) = String::from_utf16(&utf16) {
            let trimmed = s.trim();
            if is_build_str(trimmed) {
                return Some(trimmed.to_string());
            }
        }
        pos = start;
    }
    None
}
