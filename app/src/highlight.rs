use eframe::egui;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};

const COL_DEFAULT: Color32 = Color32::from_rgb(214, 222, 235);
const COL_KEYWORD: Color32 = Color32::from_rgb(199, 146, 234); // purple
const COL_BUILTIN: Color32 = Color32::from_rgb(130, 170, 255); // blue
const COL_SDK: Color32 = Color32::from_rgb(56, 189, 248); // bright cyan
const COL_TOKEN: Color32 = Color32::from_rgb(251, 191, 36); // gold (Name__...)
const COL_METHOD: Color32 = Color32::from_rgb(125, 211, 252); // sky
const COL_STRING: Color32 = Color32::from_rgb(173, 219, 103); // green
const COL_NUMBER: Color32 = Color32::from_rgb(247, 140, 108); // orange
const COL_COMMENT: Color32 = Color32::from_rgb(105, 119, 140); // muted slate
const COL_PUNCT: Color32 = Color32::from_rgb(137, 221, 255); // light teal

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "and" | "break" | "continue" | "do" | "else" | "elseif" | "end" | "false" | "for"
            | "function" | "if" | "in" | "local" | "nil" | "not" | "or" | "repeat" | "return"
            | "then" | "true" | "until" | "while"
    )
}

fn is_builtin(word: &str) -> bool {
    matches!(
        word,
        "require" | "type" | "pcall" | "pairs" | "ipairs" | "tostring" | "tonumber" | "table"
            | "math" | "string" | "IsNull" | "Symbol" | "WeakResource" | "Sleep" | "gRegion"
            | "gGameRules" | "Engine" | "Lotus_Game" | "_T" | "ZERO_VECTOR" | "ZERO_ROTATION"
            | "EMPTY_SYMBOL" | "gLotusNpcAvatarType" | "gBaseAvatarType"
    )
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Fast, zero-dependency Luau syntax highlighter for egui `TextEdit::layouter`.
pub fn highlight_luau(text: &str, font_size: f32, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let font = FontId::monospace(font_size);

    let push = |job: &mut LayoutJob, slice: &str, color: Color32| {
        if !slice.is_empty() {
            job.append(
                slice,
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color,
                    ..Default::default()
                },
            );
        }
    };

    for line in text.split_inclusive('\n') {
        let bytes = line.as_bytes();
        let len = bytes.len();
        let mut i = 0usize;
        let mut prev_was_colon = false;

        while i < len {
            let b = bytes[i];

            if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                push(&mut job, &line[i..], COL_COMMENT);
                break;
            }

            if b == b'"' || b == b'\'' {
                let quote = b;
                let start = i;
                i += 1;
                let mut escaped = false;
                while i < len {
                    let c = bytes[i];
                    if escaped {
                        escaped = false;
                    } else if c == b'\\' {
                        escaped = true;
                    } else if c == quote {
                        i += 1;
                        break;
                    } else if c == b'\n' {
                        break;
                    }
                    i += 1;
                }
                push(&mut job, &line[start..i], COL_STRING);
                prev_was_colon = false;
                continue;
            }

            if b.is_ascii_digit()
                || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit())
            {
                let start = i;
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_hexdigit()
                        || bytes[i] == b'.'
                        || bytes[i] == b'x'
                        || bytes[i] == b'X'
                        || bytes[i] == b'e'
                        || bytes[i] == b'E')
                {
                    i += 1;
                }
                push(&mut job, &line[start..i], COL_NUMBER);
                prev_was_colon = false;
                continue;
            }

            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                i += 1;
                while i < len && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                let word = &line[start..i];
                let color = if word == "RenoviceSDK" {
                    COL_SDK
                } else if word.starts_with("Name__") || word.starts_with("__RENOVICE_") {
                    COL_TOKEN
                } else if is_keyword(word) {
                    COL_KEYWORD
                } else if is_builtin(word) {
                    COL_BUILTIN
                } else if prev_was_colon {
                    COL_METHOD
                } else {
                    COL_DEFAULT
                };
                push(&mut job, word, color);
                prev_was_colon = false;
                continue;
            }

            let start = i;
            if b == b':' {
                i += 1;
                push(&mut job, &line[start..i], COL_PUNCT);
                prev_was_colon = true;
            } else if matches!(
                b,
                b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'=' | b',' | b'.' | b'+' | b'-'
                    | b'*' | b'/' | b'<' | b'>' | b'~' | b'#'
            ) {
                i += 1;
                push(&mut job, &line[start..i], COL_PUNCT);
                prev_was_colon = false;
            } else {
                let ch_len = line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                i += ch_len;
                push(&mut job, &line[start..i], COL_DEFAULT);
                prev_was_colon = false;
            }
        }
    }

    job
}
