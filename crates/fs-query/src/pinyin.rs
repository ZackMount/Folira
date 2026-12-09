mod syllables;

use syllables::SYLLABLES;

const TABLE: &[u8] = include_bytes!("pinyin/table.bin");
const CJK_START: u32 = 0x4E00;
const CJK_END: u32 = 0x9FFF;
const MAX_TOKENS: usize = 256;
const MAX_QUERY_LEN: usize = 64;

/// Common polyphonic Chinese characters in filenames (sorted by `char` for binary search).
const POLYPHONES: &[(char, &[&str])] = &[
    ('乐', &["le", "yue"]),
    ('什', &["shen", "shi"]),
    ('会', &["hui", "kuai"]),
    ('传', &["chuan", "zhuan"]),
    ('供', &["gong"]),
    ('便', &["bian", "pian"]),
    ('倒', &["dao"]),
    ('假', &["jia"]),
    ('兴', &["xing"]),
    ('分', &["fen"]),
    ('切', &["qie"]),
    ('划', &["hua"]),
    ('区', &["qu", "ou"]),
    ('单', &["dan", "shan", "chan"]),
    ('卡', &["ka", "qia"]),
    ('厦', &["sha", "xia"]),
    ('参', &["can", "shen"]),
    ('发', &["fa"]),
    ('合', &["he", "ge"]),
    ('和', &["he", "huo"]),
    ('咖', &["ka", "ga"]),
    ('哪', &["na", "nei"]),
    ('圈', &["quan", "juan"]),
    ('地', &["di", "de"]),
    ('埋', &["mai", "man"]),
    ('塞', &["sai", "se"]),
    ('奇', &["qi", "ji"]),
    ('好', &["hao"]),
    ('宁', &["ning"]),
    ('宿', &["su", "xiu"]),
    ('将', &["jiang"]),
    ('屏', &["ping", "bing"]),
    ('差', &["cha", "chai", "ci"]),
    ('干', &["gan"]),
    ('度', &["du", "duo"]),
    ('弹', &["dan", "tan"]),
    ('强', &["qiang", "jiang"]),
    ('得', &["de", "dei"]),
    ('折', &["zhe", "she"]),
    ('提', &["ti", "di"]),
    ('数', &["shu"]),
    ('朝', &["chao", "zhao"]),
    ('查', &["cha", "zha"]),
    ('校', &["xiao", "jiao"]),
    ('核', &["he", "hu"]),
    ('模', &["mo", "mu"]),
    ('没', &["mei", "mo"]),
    ('漂', &["piao"]),
    ('率', &["lv", "shuai"]),
    ('盛', &["sheng", "cheng"]),
    ('省', &["sheng", "xing"]),
    ('着', &["zhe", "zhao", "zhuo"]),
    ('种', &["zhong"]),
    ('秘', &["mi", "bi"]),
    ('称', &["chen", "cheng"]),
    ('系', &["xi", "ji"]),
    ('结', &["jie"]),
    ('给', &["gei", "ji"]),
    ('舍', &["she"]),
    ('色', &["se", "shai"]),
    ('艾', &["ai", "yi"]),
    ('落', &["luo", "la"]),
    ('薄', &["bao", "bo"]),
    ('藏', &["cang", "zang"]),
    ('血', &["xue", "xie"]),
    ('行', &["xing", "hang"]),
    ('觉', &["jue", "jiao"]),
    ('角', &["jiao", "jue"]),
    ('解', &["jie", "xie"]),
    ('识', &["shi", "zhi"]),
    ('说', &["shuo", "shui"]),
    ('调', &["tiao", "diao"]),
    ('车', &["che", "ju"]),
    ('转', &["zhuan"]),
    ('载', &["zai"]),
    ('还', &["hai", "huan"]),
    ('都', &["dou", "du"]),
    ('重', &["zhong", "chong"]),
    ('量', &["liang"]),
    ('长', &["chang", "zhang"]),
    ('间', &["jian"]),
    ('阿', &["a", "e"]),
    ('降', &["jiang", "xiang"]),
    ('露', &["lu", "lou"]),
];

#[derive(Clone, Copy)]
enum Token {
    Cjk {
        readings: [&'static [u8]; 3],
        count: u8,
    },
    Ascii(u8),
}

/// Fast UTF-8 byte-range check: CJK Unified Ideographs (`U+4E00..=U+9FFF`) encode with lead byte
/// `0xE4..=0xE9`. Rejects pure ASCII filenames in ~1 ns without decoding UTF-8.
#[inline]
#[must_use]
pub(crate) fn has_cjk(bytes: &[u8]) -> bool {
    bytes.iter().any(|&b| (0xE4..=0xE9).contains(&b))
}

#[inline]
fn lookup_primary(ch: char) -> Option<&'static [u8]> {
    let cp = ch as u32;
    if !(CJK_START..=CJK_END).contains(&cp) {
        return None;
    }
    let pos = (cp - CJK_START) as usize * 2;
    let idx = u16::from_le_bytes([TABLE[pos], TABLE[pos + 1]]) as usize;
    (idx > 0).then(|| SYLLABLES[idx - 1].as_bytes())
}

fn cjk_token(ch: char) -> Option<Token> {
    let primary = lookup_primary(ch)?;
    let mut readings = [primary, &[][..], &[][..]];
    let mut count = 1u8;
    if let Ok(pos) = POLYPHONES.binary_search_by_key(&ch, |&(c, _)| c) {
        for &alt in POLYPHONES[pos].1 {
            let bytes = alt.as_bytes();
            if !readings[..count as usize].contains(&bytes) && (count as usize) < 3 {
                readings[count as usize] = bytes;
                count += 1;
            }
        }
    }
    Some(Token::Cjk { readings, count })
}

#[inline]
fn syl_byte_eq(syl_byte: u8, query_byte: u8) -> bool {
    syl_byte == query_byte || (syl_byte == b'v' && query_byte == b'u')
}

#[inline]
fn is_sep(b: u8) -> bool {
    matches!(b, b'_' | b'-' | b' ' | b'.' | b'/')
}

fn tokenize(name: &str, out: &mut [Token; MAX_TOKENS]) -> usize {
    let mut len = 0;
    for ch in name.chars() {
        if len == MAX_TOKENS {
            break;
        }
        if ch.is_ascii() {
            out[len] = Token::Ascii((ch as u8).to_ascii_lowercase());
            len += 1;
        } else if let Some(tok) = cjk_token(ch) {
            out[len] = tok;
            len += 1;
        } else {
            out[len] = Token::Ascii(b' ');
            len += 1;
        }
    }
    len
}

#[inline]
fn is_token_boundary(tokens: &[Token], i: usize) -> bool {
    i == 0
        || matches!(tokens[i], Token::Cjk { .. })
        || matches!(tokens[i - 1], Token::Cjk { .. })
        || matches!(tokens[i - 1], Token::Ascii(b) if is_sep(b))
        || matches!(
            (tokens[i - 1], tokens[i]),
            (Token::Ascii(a), Token::Ascii(b))
                if a.is_ascii_alphabetic() != b.is_ascii_alphabetic()
                    && a.is_ascii_alphanumeric()
                    && b.is_ascii_alphanumeric()
        )
}

fn match_from(
    tokens: &[Token],
    ti: usize,
    query: &[u8],
    qi: usize,
    visited: &mut [u64; MAX_TOKENS],
) -> bool {
    if qi == query.len() {
        return true;
    }
    if ti == tokens.len() {
        return false;
    }
    let bit = 1u64 << qi;
    if visited[ti] & bit != 0 {
        return false;
    }
    visited[ti] |= bit;

    let mut matched = false;
    match tokens[ti] {
        Token::Cjk { readings, count } => {
            let rem = &query[qi..];
            for &syl in &readings[..count as usize] {
                if rem.len() <= syl.len() && syl.iter().zip(rem).all(|(&s, &q)| syl_byte_eq(s, q)) {
                    return true;
                }
                if rem.len() > syl.len()
                    && syl.iter().zip(rem).all(|(&s, &q)| syl_byte_eq(s, q))
                    && match_from(tokens, ti + 1, query, qi + syl.len(), visited)
                {
                    return true;
                }
                if syl.len() >= 2
                    && matches!(&syl[..2], b"zh" | b"ch" | b"sh")
                    && rem.len() >= 2
                    && rem[0] == syl[0]
                    && rem[1] == syl[1]
                    && match_from(tokens, ti + 1, query, qi + 2, visited)
                {
                    return true;
                }
                if syl_byte_eq(syl[0], rem[0]) && match_from(tokens, ti + 1, query, qi + 1, visited)
                {
                    return true;
                }
            }
        }
        Token::Ascii(b) => {
            if b == query[qi] && match_from(tokens, ti + 1, query, qi + 1, visited) {
                matched = true;
            }
        }
    }
    if matched {
        return true;
    }
    // Once a match has started (`qi > 0`), allow skipping ahead to the next CJK character or
    // word boundary (e.g. `xm2026` matching `项目_报告2026.pdf`), never mid-word ASCII.
    if qi > 0 {
        for next in (ti + 1)..tokens.len() {
            if is_token_boundary(tokens, next) && match_from(tokens, next, query, qi, visited) {
                return true;
            }
        }
    }
    false
}

/// Zero-allocation Mandarin Pinyin matcher supporting full pinyin (`wenjian`), initials (`wj`),
/// digraph initials (`zhw`), mixed pinyin+ASCII (`xm2026`, `bg.pdf`), `v`/`u` equivalence
/// (`lvse`/`luse`), and common polyphones (`chongqing`/`zhongyao`, `yinhang`/`xingzou`).
#[must_use]
pub(crate) fn matches(name: &str, query_lower: &[u8]) -> bool {
    if query_lower.is_empty() || query_lower.len() > MAX_QUERY_LEN || !query_lower.is_ascii() {
        return false;
    }
    let mut tokens = [Token::Ascii(0); MAX_TOKENS];
    let len = tokenize(name, &mut tokens);
    let tokens = &tokens[..len];
    let mut visited = [0u64; MAX_TOKENS];

    for start in 0..len {
        let can_start = matches!(tokens[start], Token::Cjk { .. })
            || start == 0
            || matches!(tokens[start - 1], Token::Cjk { .. })
            || matches!(tokens[start - 1], Token::Ascii(b) if is_sep(b));
        if can_start && match_from(tokens, start, query_lower, 0, &mut visited) {
            return true;
        }
    }
    false
}

/// Compute UTF-8 byte ranges in `name` matched by `query_lower` for UI highlight rendering.
/// Runs only for visible table rows (~30 rows/frame).
pub(crate) fn highlight_ranges(
    name: &str,
    query_lower: &[u8],
    out: &mut Vec<std::ops::Range<usize>>,
) {
    if query_lower.is_empty() || query_lower.len() > MAX_QUERY_LEN || !query_lower.is_ascii() {
        return;
    }
    let mut tokens = [Token::Ascii(0); MAX_TOKENS];
    let mut spans = [(0usize, 0usize); MAX_TOKENS];
    let mut len = 0;
    for (byte_idx, ch) in name.char_indices() {
        if len == MAX_TOKENS {
            break;
        }
        let end = byte_idx + ch.len_utf8();
        spans[len] = (byte_idx, end);
        tokens[len] = if ch.is_ascii() {
            Token::Ascii((ch as u8).to_ascii_lowercase())
        } else {
            cjk_token(ch).unwrap_or(Token::Ascii(b' '))
        };
        len += 1;
    }
    let tokens = &tokens[..len];
    let mut visited = [0u64; MAX_TOKENS];
    let mut path = Vec::new();
    for start in 0..len {
        let can_start = matches!(tokens[start], Token::Cjk { .. })
            || start == 0
            || matches!(tokens[start - 1], Token::Cjk { .. })
            || matches!(tokens[start - 1], Token::Ascii(b) if is_sep(b));
        if can_start && trace_from(tokens, start, query_lower, 0, &mut visited, &mut path) {
            for &idx in &path {
                let (s, e) = spans[idx];
                if let Some(last) = out.last_mut()
                    && last.end == s
                {
                    last.end = e;
                } else {
                    out.push(s..e);
                }
            }
            return;
        }
        path.clear();
    }
}

fn trace_from(
    tokens: &[Token],
    ti: usize,
    query: &[u8],
    qi: usize,
    visited: &mut [u64; MAX_TOKENS],
    path: &mut Vec<usize>,
) -> bool {
    if qi == query.len() {
        return true;
    }
    if ti == tokens.len() {
        return false;
    }
    let bit = 1u64 << qi;
    if visited[ti] & bit != 0 {
        return false;
    }
    visited[ti] |= bit;

    match tokens[ti] {
        Token::Cjk { readings, count } => {
            let rem = &query[qi..];
            for &syl in &readings[..count as usize] {
                if rem.len() <= syl.len() && syl.iter().zip(rem).all(|(&s, &q)| syl_byte_eq(s, q)) {
                    path.push(ti);
                    return true;
                }
                if rem.len() > syl.len() && syl.iter().zip(rem).all(|(&s, &q)| syl_byte_eq(s, q)) {
                    path.push(ti);
                    if trace_from(tokens, ti + 1, query, qi + syl.len(), visited, path) {
                        return true;
                    }
                    path.pop();
                }
                if syl.len() >= 2
                    && matches!(&syl[..2], b"zh" | b"ch" | b"sh")
                    && rem.len() >= 2
                    && rem[0] == syl[0]
                    && rem[1] == syl[1]
                {
                    path.push(ti);
                    if trace_from(tokens, ti + 1, query, qi + 2, visited, path) {
                        return true;
                    }
                    path.pop();
                }
                if syl_byte_eq(syl[0], rem[0]) {
                    path.push(ti);
                    if trace_from(tokens, ti + 1, query, qi + 1, visited, path) {
                        return true;
                    }
                    path.pop();
                }
            }
        }
        Token::Ascii(b) => {
            if b == query[qi] {
                path.push(ti);
                if trace_from(tokens, ti + 1, query, qi + 1, visited, path) {
                    return true;
                }
                path.pop();
            }
        }
    }
    if qi > 0 {
        for next in (ti + 1)..tokens.len() {
            if is_token_boundary(tokens, next) && trace_from(tokens, next, query, qi, visited, path)
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyphones_table_is_strictly_sorted() {
        for pair in POLYPHONES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "POLYPHONES unsorted: {:?} >= {:?}",
                pair[0].0,
                pair[1].0
            );
        }
    }

    #[test]
    fn matches_full_pinyin_initials_mixed_v_and_polyphones() {
        assert!(matches("文件.txt", b"wenjian"));
        assert!(matches("文件.txt", b"wenj"));
        assert!(matches("文件.txt", b"wj"));
        assert!(matches("配置文件.json", b"pzwj"));
        assert!(matches("配置文件.json", b"peizhiwj"));
        assert!(matches("项目_报告2026.pdf", b"xmbg"));
        assert!(matches("项目_报告2026.pdf", b"xm2026"));
        assert!(matches("项目报告.pdf", b"bg.pdf"));
        assert!(matches("中文测试.txt", b"zhw"));
        assert!(matches("绿色主题.json", b"lvse"));
        assert!(matches("绿色主题.json", b"luse"));
        assert!(matches("女孩.png", b"nv"));
        assert!(matches("女孩.png", b"nu"));
        assert!(matches("重庆火锅.jpg", b"chongqing"));
        assert!(matches("重要资料.txt", b"zhongyao"));
        assert!(matches("银行账单.pdf", b"yinhang"));
        assert!(matches("音乐合集.mp3", b"yinyue"));
        assert!(matches("快乐周末.txt", b"kuaile"));
        // Reject mid-syllable garbage.
        assert!(!matches("项目.txt", b"iang"));
        assert!(!matches("文件.txt", b"enji"));
    }
}
