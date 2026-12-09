//! Zero-allocation bash-style glob matcher (`*`, `**`, `?`, `[a-z]`, `[!a-z]`, `\` escapes).

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Atom {
    Literal(char),
    AnyChar,
    Star,
    DoubleStar,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Glob {
    raw: String,
    atoms: Vec<Atom>,
    path_mode: bool,
    /// Fast-path for `*.suffix` / `*suffix` filename globs (zero loop overhead).
    pure_suffix: Option<Vec<u8>>,
    /// Fast-path for `prefix*` filename globs.
    pure_prefix: Option<Vec<u8>>,
}

/// Returns `true` when `s` contains an unescaped bash wildcard (`*`, `?`, or `[...]`).
#[must_use]
pub(crate) fn has_wildcard(s: &str) -> bool {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let _ = chars.next();
            }
            '*' | '?' => return true,
            '[' => {
                // Only treat `[` as a glob class if a matching closing `]` exists.
                let mut rest = chars.clone();
                if matches!(rest.peek(), Some('!' | '^')) {
                    rest.next();
                }
                if rest.peek() == Some(&']') {
                    rest.next();
                }
                if rest.any(|ch| ch == ']') {
                    return true;
                }
            }
            _ => (),
        }
    }
    false
}

impl Glob {
    #[must_use]
    pub(crate) fn compile(pattern: &str, path_mode: bool, case_sensitive: bool) -> Self {
        let normalized = if case_sensitive {
            String::from_utf8_lossy(&fs_index::nfc(pattern.as_bytes())).into_owned()
        } else {
            String::from_utf8_lossy(&fs_index::fold(pattern.as_bytes())).into_owned()
        };
        let mut atoms = Vec::new();
        // Relative path globs like `Desktop/*.png` match after any leading `/` directory.
        if path_mode && !normalized.starts_with('/') && !normalized.starts_with("**") {
            atoms.push(Atom::DoubleStar);
            atoms.push(Atom::Literal('/'));
        }
        let mut chars = normalized.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        atoms.push(Atom::Literal(escaped));
                    } else {
                        atoms.push(Atom::Literal('\\'));
                    }
                }
                '*' => {
                    let mut double = false;
                    while chars.peek() == Some(&'*') {
                        chars.next();
                        double = true;
                    }
                    let atom = if path_mode && double {
                        Atom::DoubleStar
                    } else {
                        Atom::Star
                    };
                    if atoms.last() != Some(&atom) {
                        atoms.push(atom);
                    }
                }
                '?' => atoms.push(Atom::AnyChar),
                '[' => {
                    if let Some((class, consumed)) = parse_class(&chars) {
                        for _ in 0..consumed {
                            chars.next();
                        }
                        atoms.push(class);
                    } else {
                        atoms.push(Atom::Literal('['));
                    }
                }
                lit => atoms.push(Atom::Literal(lit)),
            }
        }
        let pure_suffix = if !path_mode
            && atoms.first() == Some(&Atom::Star)
            && atoms.len() >= 2
            && atoms[1..].iter().all(|a| matches!(a, Atom::Literal(_)))
        {
            let mut s = String::new();
            for a in &atoms[1..] {
                if let Atom::Literal(c) = *a {
                    s.push(c);
                }
            }
            Some(s.into_bytes())
        } else {
            None
        };
        let pure_prefix = if !path_mode
            && atoms.last() == Some(&Atom::Star)
            && atoms.len() >= 2
            && atoms[..atoms.len() - 1]
                .iter()
                .all(|a| matches!(a, Atom::Literal(_)))
        {
            let mut s = String::new();
            for a in &atoms[..atoms.len() - 1] {
                if let Atom::Literal(c) = *a {
                    s.push(c);
                }
            }
            Some(s.into_bytes())
        } else {
            None
        };
        Self {
            raw: normalized,
            atoms,
            path_mode,
            pure_suffix,
            pure_prefix,
        }
    }

    #[must_use]
    pub(crate) fn matches_bytes(&self, bytes: &[u8]) -> bool {
        if let Some(suffix) = &self.pure_suffix {
            return bytes.ends_with(suffix);
        }
        if let Some(prefix) = &self.pure_prefix {
            return bytes.starts_with(prefix);
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            return false;
        };
        match_atoms(&self.atoms, text, self.path_mode)
    }

    /// Returns the longest contiguous literal substring that must appear in any matching path.
    /// Excludes a `/` immediately after `**` because `**/` may match zero leading directories.
    #[must_use]
    pub(crate) fn required_literal(&self) -> Option<Vec<u8>> {
        let mut best = String::new();
        let mut current = String::new();
        for (i, atom) in self.atoms.iter().enumerate() {
            let optional_slash =
                *atom == Atom::Literal('/') && i > 0 && self.atoms[i - 1] == Atom::DoubleStar;
            if let Atom::Literal(c) = *atom
                && !optional_slash
            {
                current.push(c);
                if current.len() > best.len() {
                    best.clone_from(&current);
                }
            } else {
                current.clear();
            }
        }
        (best.len() >= 2).then(|| best.into_bytes())
    }

    /// Build an anchored regex that captures only literal segments (never `*`/`?`/`[...]` wildcards)
    /// so `*.png` highlights only `.png` and `weed_*_4k.png` highlights `weed_` and `_4k.png`.
    pub(crate) fn highlight_regex(
        &self,
        case_sensitive: bool,
    ) -> Result<Option<regex::bytes::Regex>, regex::Error> {
        // Skip the synthetic leading `**/` prefix inserted for relative path globs so we don't
        // highlight the `/` separator that the user didn't type.
        let skip_synthetic = self.path_mode
            && !self.raw.starts_with('/')
            && !self.raw.starts_with("**")
            && self.atoms.len() >= 2
            && self.atoms[0] == Atom::DoubleStar
            && self.atoms[1] == Atom::Literal('/');
        let mut pat = String::from("^");
        let mut has_literal = false;
        let mut idx = 0;
        if skip_synthetic {
            pat.push_str("(?:.*/)?");
            idx = 2;
        }
        while idx < self.atoms.len() {
            if matches!(self.atoms[idx], Atom::Literal(_)) {
                has_literal = true;
                pat.push('(');
                while let Some(Atom::Literal(c)) = self.atoms.get(idx) {
                    pat.push_str(&regex::escape(&c.to_string()));
                    idx += 1;
                }
                pat.push(')');
                continue;
            }
            match &self.atoms[idx] {
                Atom::Literal(_) => unreachable!(),
                Atom::AnyChar => pat.push_str(if self.path_mode { "[^/]" } else { "." }),
                Atom::Star => pat.push_str(if self.path_mode { "[^/]*" } else { ".*" }),
                Atom::DoubleStar => pat.push_str(".*"),
                Atom::Class { negated, ranges } => {
                    pat.push('[');
                    if *negated {
                        pat.push('^');
                    }
                    for &(lo, hi) in ranges {
                        pat.push_str(&regex::escape(&lo.to_string()));
                        if lo != hi {
                            pat.push('-');
                            pat.push_str(&regex::escape(&hi.to_string()));
                        }
                    }
                    pat.push(']');
                }
            }
            idx += 1;
        }
        if !has_literal {
            return Ok(None);
        }
        pat.push('$');
        regex::bytes::RegexBuilder::new(&pat)
            .case_insensitive(!case_sensitive)
            .build()
            .map(Some)
    }
}

fn parse_class(chars: &std::iter::Peekable<std::str::Chars<'_>>) -> Option<(Atom, usize)> {
    let mut iter = chars.clone();
    let mut consumed = 0;
    let negated = if matches!(iter.peek(), Some('!' | '^')) {
        iter.next();
        consumed += 1;
        true
    } else {
        false
    };
    let mut ranges = Vec::new();
    let mut first = true;
    while let Some(c) = iter.next() {
        consumed += 1;
        if c == ']' && !first {
            return Some((Atom::Class { negated, ranges }, consumed));
        }
        first = false;
        let lo = if c == '\\' {
            let escaped = iter.next()?;
            consumed += 1;
            escaped
        } else {
            c
        };
        if iter.peek() == Some(&'-') {
            let mut look = iter.clone();
            look.next();
            if let Some(next_ch) = look.next()
                && next_ch != ']'
            {
                iter.next();
                consumed += 1;
                let hi = if next_ch == '\\' {
                    let escaped = iter.next()?;
                    consumed += 1;
                    escaped
                } else {
                    iter.next()?;
                    consumed += 1;
                    next_ch
                };
                ranges.push(if lo <= hi { (lo, hi) } else { (hi, lo) });
                continue;
            }
        }
        ranges.push((lo, lo));
    }
    None
}

fn atom_matches_char(atom: &Atom, ch: char, path_mode: bool) -> bool {
    match atom {
        Atom::Literal(lit) => *lit == ch,
        Atom::AnyChar => !path_mode || ch != '/',
        Atom::Class { negated, ranges } => {
            if path_mode && ch == '/' {
                return false;
            }
            let hit = ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&ch));
            hit != *negated
        }
        Atom::Star | Atom::DoubleStar => false,
    }
}

/// Iterative two-pointer glob matcher with backtracking on the most recent wildcard.
/// Handles arbitrary UTF-8 without heap allocation or exponential blowup.
fn match_atoms(atoms: &[Atom], text: &str, path_mode: bool) -> bool {
    let mut pat_idx = 0;
    let mut txt_idx = 0;
    let bytes = text.as_bytes();
    let mut star_pat: Option<usize> = None;
    let mut star_txt = 0;
    let mut star_crosses_slash = false;

    while txt_idx < bytes.len() {
        let ch = text[txt_idx..].chars().next().expect("valid UTF-8 char");
        let ch_len = ch.len_utf8();
        if pat_idx < atoms.len() {
            match atoms[pat_idx] {
                Atom::Star => {
                    star_pat = Some(pat_idx);
                    star_txt = txt_idx;
                    star_crosses_slash = !path_mode;
                    pat_idx += 1;
                    continue;
                }
                Atom::DoubleStar => {
                    star_pat = Some(pat_idx);
                    star_txt = txt_idx;
                    star_crosses_slash = true;
                    pat_idx += 1;
                    // Allow `**/` to match zero directories too.
                    if pat_idx < atoms.len()
                        && atoms[pat_idx] == Atom::Literal('/')
                        && txt_idx == 0
                        && ch != '/'
                    {
                        pat_idx += 1;
                    }
                    continue;
                }
                _ if atom_matches_char(&atoms[pat_idx], ch, path_mode) => {
                    pat_idx += 1;
                    txt_idx += ch_len;
                    continue;
                }
                _ => (),
            }
        }
        if let Some(sp) = star_pat {
            let star_ch = text[star_txt..].chars().next().expect("valid UTF-8 char");
            if !star_crosses_slash && star_ch == '/' {
                return false;
            }
            star_txt += star_ch.len_utf8();
            txt_idx = star_txt;
            pat_idx = sp + 1;
        } else {
            return false;
        }
    }

    while pat_idx < atoms.len() && matches!(atoms[pat_idx], Atom::Star | Atom::DoubleStar) {
        pat_idx += 1;
    }
    pat_idx == atoms.len()
}
