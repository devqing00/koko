//! Pure-Rust SentencePiece Unigram tokenizer for `bpe.model` files (no `prost` dependency).
use anyhow::{bail, ensure, Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const SPACE_MARKER: char = '\u{2581}';
const UNK_ID: i32 = 2;

#[derive(Clone, Debug)]
pub struct UnigramTokenizer {
    by_piece: HashMap<String, (i32, f32)>,
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *bytes
            .get(*pos)
            .context("Unexpected EOF reading SentencePiece varint")?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        ensure!(shift < 64, "Malformed varint in SentencePiece model");
    }
}

fn iter_protobuf_fields(bytes: &[u8]) -> Result<Vec<(u64, u64, &[u8])>> {
    let mut pos = 0;
    let mut fields = Vec::new();
    while pos < bytes.len() {
        let tag = read_varint(bytes, &mut pos)?;
        let field_num = tag >> 3;
        let wire_type = tag & 7;
        match wire_type {
            0 => {
                let start = pos;
                let _ = read_varint(bytes, &mut pos)?;
                fields.push((field_num, wire_type, &bytes[start..pos]));
            }
            1 => {
                ensure!(pos + 8 <= bytes.len(), "Truncated 64-bit protobuf field");
                fields.push((field_num, wire_type, &bytes[pos..pos + 8]));
                pos += 8;
            }
            2 => {
                let len = read_varint(bytes, &mut pos)? as usize;
                ensure!(pos + len <= bytes.len(), "Truncated length-delimited field");
                fields.push((field_num, wire_type, &bytes[pos..pos + len]));
                pos += len;
            }
            5 => {
                ensure!(pos + 4 <= bytes.len(), "Truncated 32-bit protobuf field");
                fields.push((field_num, wire_type, &bytes[pos..pos + 4]));
                pos += 4;
            }
            other => bail!("Unsupported protobuf wire type {other} in SentencePiece model"),
        }
    }
    Ok(fields)
}

impl UnigramTokenizer {
    pub fn from_file(path: &Path) -> Result<Self> {
        let data = fs::read(path).with_context(|| format!("Reading {}", path.display()))?;
        Self::from_bytes(&data)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut count = 0i32;
        let mut by_piece = HashMap::new();
        for (field_num, wire_type, val) in iter_protobuf_fields(data)? {
            // ModelProto.pieces is field 1 (length-delimited SentencePiece message).
            if field_num == 1 && wire_type == 2 {
                let mut piece = String::new();
                let mut score = 0.0f32;
                let mut kind = 1u64; // NORMAL
                for (pfn, pwt, pval) in iter_protobuf_fields(val)? {
                    match (pfn, pwt) {
                        (1, 2) => {
                            piece = String::from_utf8(pval.to_vec())
                                .context("Non-UTF-8 token in SentencePiece model")?;
                        }
                        (2, 5) => {
                            score = f32::from_le_bytes(pval.try_into()?);
                        }
                        (3, 0) => {
                            let mut idx = 0;
                            kind = read_varint(pval, &mut idx)?;
                        }
                        _ => {}
                    }
                }
                let id = count;
                count += 1;
                if kind == 1 {
                    by_piece.insert(piece, (id, score));
                }
            }
        }
        ensure!(count > 0, "SentencePiece model contained no pieces");
        Ok(Self { by_piece })
    }

    pub fn encode(&self, phrase: &str) -> Vec<i32> {
        let cleaned: String = phrase
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '\'' {
                    c.to_ascii_uppercase()
                } else {
                    ' '
                }
            })
            .collect();
        let words: Vec<&str> = cleaned.split_whitespace().collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut normalized = String::new();
        for word in words {
            normalized.push(SPACE_MARKER);
            normalized.push_str(word);
        }

        let char_starts: Vec<usize> = normalized.char_indices().map(|(i, _)| i).collect();
        let n = char_starts.len();
        let mut boundaries = char_starts;
        boundaries.push(normalized.len());

        let mut best_score = vec![f32::NEG_INFINITY; n + 1];
        let mut back = vec![(0usize, UNK_ID); n + 1];
        best_score[0] = 0.0;

        for i in 0..n {
            if !best_score[i].is_finite() {
                continue;
            }
            let start = boundaries[i];
            let mut matched = false;
            for j in (i + 1)..=n {
                let piece = &normalized[start..boundaries[j]];
                if let Some(&(id, score)) = self.by_piece.get(piece) {
                    matched = true;
                    let candidate = best_score[i] + score;
                    if candidate > best_score[j] {
                        best_score[j] = candidate;
                        back[j] = (i, id);
                    }
                }
            }
            if !matched {
                let candidate = best_score[i] - 100.0;
                if candidate > best_score[i + 1] {
                    best_score[i + 1] = candidate;
                    back[i + 1] = (i, UNK_ID);
                }
            }
        }

        let mut ids = Vec::new();
        let mut cursor = n;
        while cursor > 0 {
            let (prev, id) = back[cursor];
            ids.push(id);
            cursor = prev;
        }
        ids.reverse();
        ids
    }
}

/// Expand `"koko"` wake/stop phrases into common acoustic BPE variants
/// (`"coco"`, `"cocoa"`, `"ko ko"`, `"co co"`, `"hay "` for `"hey "`)
/// while reporting the canonical display phrase.
pub fn expand_phrase_variants(phrase: &str) -> Vec<String> {
    let trimmed = phrase.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![trimmed.to_owned()];
    let push_unique = |list: &mut Vec<String>, cand: String| {
        if !list.iter().any(|e| e.eq_ignore_ascii_case(&cand)) {
            list.push(cand);
        }
    };

    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("koko") {
        for alt in ["coco", "cocoa", "ko ko", "co co"] {
            push_unique(&mut out, replace_case_insensitive(trimmed, "koko", alt));
        }
    }
    if lower.starts_with("hey ") {
        let base_snapshot = out.clone();
        for item in base_snapshot {
            if item.to_ascii_lowercase().starts_with("hey ") {
                push_unique(&mut out, format!("hay {}", &item[4..]));
            }
        }
    }
    out
}

fn replace_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len() + 4);
    let mut cursor = 0;
    while let Some(pos) = lower[cursor..].find(needle) {
        let abs = cursor + pos;
        out.push_str(&input[cursor..abs]);
        out.push_str(replacement);
        cursor = abs + needle.len();
    }
    out.push_str(&input[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_phrase_variants_includes_koko_pronunciations() {
        let vars = expand_phrase_variants("hey koko");
        assert!(vars.contains(&"hey koko".to_string()));
        assert!(vars.contains(&"hey coco".to_string()));
        assert!(vars.contains(&"hey cocoa".to_string()));
        assert!(vars.contains(&"hey ko ko".to_string()));
        assert!(vars.contains(&"hey co co".to_string()));
        assert!(vars.contains(&"hay koko".to_string()));
        assert!(vars.contains(&"hay coco".to_string()));
    }
}
