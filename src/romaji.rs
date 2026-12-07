#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KanaMode {
    Hiragana,
    Katakana,
}

impl KanaMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Hiragana => Self::Katakana,
            Self::Katakana => Self::Hiragana,
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Hiragana => "あ",
            Self::Katakana => "ア",
        }
    }
}

pub struct RomajiBuffer {
    pub kana: String,
    pub pending: String,
}

impl RomajiBuffer {
    pub fn new() -> Self {
        Self {
            kana: String::new(),
            pending: String::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.kana.is_empty() && self.pending.is_empty()
    }

    pub fn clear(&mut self) {
        self.kana.clear();
        self.pending.clear();
    }

    pub fn push(&mut self, ch: char, mode: KanaMode) {
        if let Some(punct) = map_punctuation(ch) {
            self.flush_pending_n(mode);
            if !self.pending.is_empty() {
                self.kana.push_str(&self.pending);
                self.pending.clear();
            }
            self.kana.push_str(punct);
            return;
        }

        if !ch.is_ascii_alphabetic() && ch != '\'' {
            self.flush_pending_n(mode);
            if !self.pending.is_empty() {
                self.kana.push_str(&self.pending);
                self.pending.clear();
            }
            self.kana.push(ch);
            return;
        }

        let lower = ch.to_ascii_lowercase();
        if self.pending == "n" {
            if lower == '\'' {
                self.kana.push_str(&convert_kana("ん", mode));
                self.pending.clear();
                return;
            }
            if lower == 'n' {
                self.kana.push_str(&convert_kana("ん", mode));
                self.pending.clear();
                return;
            }
            if !is_vowel_or_y(lower) {
                self.kana.push_str(&convert_kana("ん", mode));
                self.pending.clear();
            }
        }

        if self.pending.len() == 1 {
            let prev = self.pending.chars().next().unwrap();
            if prev == lower && is_sokuon_consonant(lower) {
                self.kana.push_str(&convert_kana("っ", mode));
                return;
            }
        }

        self.pending.push(lower);

        if let Some(hira) = lookup_romaji(&self.pending) {
            self.kana.push_str(&convert_kana(hira, mode));
            self.pending.clear();
        } else if !has_prefix(&self.pending) {
            while !self.pending.is_empty() && !has_prefix(&self.pending) {
                let first = self.pending.remove(0);
                self.kana.push(first);
                if let Some(hira) = lookup_romaji(&self.pending) {
                    self.kana.push_str(&convert_kana(hira, mode));
                    self.pending.clear();
                    break;
                }
            }
        }
    }

    pub fn backspace(&mut self) -> bool {
        if !self.pending.is_empty() {
            self.pending.pop();
            return true;
        }
        if !self.kana.is_empty() {
            self.kana.pop();
            return true;
        }
        false
    }

    pub fn flush(&mut self, mode: KanaMode) -> String {
        self.flush_pending_n(mode);
        let mut out = std::mem::take(&mut self.kana);
        if !self.pending.is_empty() {
            out.push_str(&self.pending);
            self.pending.clear();
        }
        out
    }

    pub fn toggle_mode(&mut self, new_mode: KanaMode) {
        self.kana = match new_mode {
            KanaMode::Hiragana => katakana_to_hiragana(&self.kana),
            KanaMode::Katakana => hiragana_to_katakana(&self.kana),
        };
    }

    pub fn display(&self) -> String {
        let mut s = String::with_capacity(self.kana.len() + self.pending.len());
        s.push_str(&self.kana);
        s.push_str(&self.pending);
        s
    }

    fn flush_pending_n(&mut self, mode: KanaMode) {
        if self.pending == "n" {
            self.kana.push_str(&convert_kana("ん", mode));
            self.pending.clear();
        }
    }
}

fn is_vowel_or_y(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o' | 'y')
}

fn is_sokuon_consonant(c: char) -> bool {
    c.is_ascii_lowercase() && !matches!(c, 'a' | 'i' | 'u' | 'e' | 'o' | 'n')
}

fn convert_kana(hira: &str, mode: KanaMode) -> String {
    match mode {
        KanaMode::Hiragana => hira.to_string(),
        KanaMode::Katakana => hiragana_to_katakana(hira),
    }
}

pub fn hiragana_to_katakana(s: &str) -> String {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x3041..=0x3096).contains(&u) {
                char::from_u32(u + 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

pub fn katakana_to_hiragana(s: &str) -> String {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x30A1..=0x30F6).contains(&u) {
                char::from_u32(u - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

fn map_punctuation(c: char) -> Option<&'static str> {
    match c {
        ',' => Some("、"),
        '.' => Some("。"),
        '-' => Some("ー"),
        '[' => Some("「"),
        ']' => Some("」"),
        '/' => Some("・"),
        _ => None,
    }
}

/// Terminal display width in cells (1 for ASCII/half-width, 2 for CJK/full-width).
pub fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

fn char_width(c: char) -> usize {
    let u = c as u32;
    if u < 0x80 {
        return if u < 0x20 || u == 0x7f { 0 } else { 1 };
    }
    if (0xFF61..=0xFF9F).contains(&u) {
        return 1;
    }
    if matches!(
        u,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    ) {
        return 2;
    }
    if matches!(c, '▽' | '▼') {
        // UISTPage treats non-ASCII symbols outside narrow ranges as 1 or 2;
        // check CJK/Ambiguous width conservatively: in UISTPage, DejaVu/JetBrainsMono
        // renders ▽/▼ as 1 cell, while CJK is 2 cells.
        return 1;
    }
    1
}

fn has_prefix(s: &str) -> bool {
    ROMAJI_TABLE.iter().any(|(k, _)| k.starts_with(s))
}

fn lookup_romaji(s: &str) -> Option<&'static str> {
    ROMAJI_TABLE
        .iter()
        .find(|(k, _)| *k == s)
        .map(|(_, v)| *v)
}

const ROMAJI_TABLE: &[(&str, &str)] = &[
    // Vowels
    ("a", "あ"),
    ("i", "い"),
    ("u", "う"),
    ("e", "え"),
    ("o", "お"),
    // K
    ("ka", "か"),
    ("ki", "き"),
    ("ku", "く"),
    ("ke", "け"),
    ("ko", "こ"),
    ("kya", "きゃ"),
    ("kyi", "きぃ"),
    ("kyu", "きゅ"),
    ("kye", "きぇ"),
    ("kyo", "きょ"),
    // G
    ("ga", "が"),
    ("gi", "ぎ"),
    ("gu", "ぐ"),
    ("ge", "げ"),
    ("go", "ご"),
    ("gya", "ぎゃ"),
    ("gyi", "ぎぃ"),
    ("gyu", "ぎゅ"),
    ("gye", "ぎぇ"),
    ("gyo", "ぎょ"),
    // S
    ("sa", "さ"),
    ("si", "し"),
    ("shi", "し"),
    ("su", "す"),
    ("se", "せ"),
    ("so", "そ"),
    ("sha", "しゃ"),
    ("shu", "しゅ"),
    ("she", "しぇ"),
    ("sho", "しょ"),
    ("sya", "しゃ"),
    ("syi", "しぃ"),
    ("syu", "しゅ"),
    ("sye", "しぇ"),
    ("syo", "しょ"),
    // Z / J
    ("za", "ざ"),
    ("zi", "じ"),
    ("ji", "じ"),
    ("zu", "ず"),
    ("ze", "ぜ"),
    ("zo", "ぞ"),
    ("ja", "じゃ"),
    ("ju", "じゅ"),
    ("je", "じぇ"),
    ("jo", "じょ"),
    ("jya", "じゃ"),
    ("jyi", "じぃ"),
    ("jyu", "じゅ"),
    ("jye", "じぇ"),
    ("jyo", "じょ"),
    ("zya", "じゃ"),
    ("zyi", "じぃ"),
    ("zyu", "じゅ"),
    ("zye", "じぇ"),
    ("zyo", "じょ"),
    // T / CH / TS
    ("ta", "た"),
    ("ti", "ち"),
    ("chi", "ち"),
    ("tu", "つ"),
    ("tsu", "つ"),
    ("te", "て"),
    ("to", "と"),
    ("cha", "ちゃ"),
    ("chu", "ちゅ"),
    ("che", "ちぇ"),
    ("cho", "ちょ"),
    ("tya", "ちゃ"),
    ("tyi", "ちぃ"),
    ("tyu", "ちゅ"),
    ("tye", "ちぇ"),
    ("tyo", "ちょ"),
    ("cya", "ちゃ"),
    ("cyi", "ちぃ"),
    ("cyu", "ちゅ"),
    ("cye", "ちぇ"),
    ("cyo", "ちょ"),
    ("tha", "てゃ"),
    ("thi", "てぃ"),
    ("thu", "てゅ"),
    ("the", "てぇ"),
    ("tho", "てょ"),
    ("tsa", "つぁ"),
    ("tsi", "つぃ"),
    ("tse", "つぇ"),
    ("tso", "つぉ"),
    // D
    ("da", "だ"),
    ("di", "ぢ"),
    ("du", "づ"),
    ("de", "で"),
    ("do", "ど"),
    ("dya", "ぢゃ"),
    ("dyi", "ぢぃ"),
    ("dyu", "ぢゅ"),
    ("dye", "ぢぇ"),
    ("dyo", "ぢょ"),
    ("dha", "でゃ"),
    ("dhi", "でぃ"),
    ("dhu", "でゅ"),
    ("dhe", "でぇ"),
    ("dho", "でょ"),
    ("dwa", "どぁ"),
    ("dwi", "どぃ"),
    ("dwu", "どぅ"),
    ("dwe", "どぇ"),
    ("dwo", "どぉ"),
    // N
    ("na", "な"),
    ("ni", "に"),
    ("nu", "ぬ"),
    ("ne", "ね"),
    ("no", "の"),
    ("nya", "にゃ"),
    ("nyi", "にぃ"),
    ("nyu", "にゅ"),
    ("nye", "にぇ"),
    ("nyo", "にょ"),
    // H / F
    ("ha", "は"),
    ("hi", "ひ"),
    ("hu", "ふ"),
    ("fu", "ふ"),
    ("he", "へ"),
    ("ho", "ほ"),
    ("hya", "ひゃ"),
    ("hyi", "ひぃ"),
    ("hyu", "ひゅ"),
    ("hye", "ひぇ"),
    ("hyo", "ひょ"),
    ("fa", "ふぁ"),
    ("fi", "ふぃ"),
    ("fe", "ふぇ"),
    ("fo", "ふぉ"),
    ("fya", "ふゃ"),
    ("fyu", "ふゅ"),
    ("fyo", "ふょ"),
    // B
    ("ba", "ば"),
    ("bi", "び"),
    ("bu", "ぶ"),
    ("be", "べ"),
    ("bo", "ぼ"),
    ("bya", "びゃ"),
    ("byi", "びぃ"),
    ("byu", "びゅ"),
    ("bye", "びぇ"),
    ("byo", "びょ"),
    // P
    ("pa", "ぱ"),
    ("pi", "ぴ"),
    ("pu", "ぷ"),
    ("pe", "ぺ"),
    ("po", "ぽ"),
    ("pya", "ぴゃ"),
    ("pyi", "ぴぃ"),
    ("pyu", "ぴゅ"),
    ("pye", "ぴぇ"),
    ("pyo", "ぴょ"),
    // M
    ("ma", "ま"),
    ("mi", "み"),
    ("mu", "む"),
    ("me", "め"),
    ("mo", "も"),
    ("mya", "みゃ"),
    ("myi", "みぃ"),
    ("myu", "みゅ"),
    ("mye", "みぇ"),
    ("myo", "みょ"),
    // Y
    ("ya", "や"),
    ("yu", "ゆ"),
    ("yo", "よ"),
    // R
    ("ra", "ら"),
    ("ri", "り"),
    ("ru", "る"),
    ("re", "れ"),
    ("ro", "ろ"),
    ("rya", "りゃ"),
    ("ryi", "りぃ"),
    ("ryu", "りゅ"),
    ("rye", "りぇ"),
    ("ryo", "りょ"),
    // W
    ("wa", "わ"),
    ("wi", "うぃ"),
    ("we", "うぇ"),
    ("wo", "を"),
    ("wha", "うぁ"),
    ("whi", "うぃ"),
    ("whu", "う"),
    ("whe", "うぇ"),
    ("who", "うぉ"),
    // V
    ("va", "ヴぁ"),
    ("vi", "ヴぃ"),
    ("vu", "ヴ"),
    ("ve", "ヴぇ"),
    ("vo", "ヴぉ"),
    // Small kana (x / l)
    ("xa", "ぁ"),
    ("xi", "ぃ"),
    ("xu", "ぅ"),
    ("xe", "ぇ"),
    ("xo", "ぉ"),
    ("la", "ぁ"),
    ("li", "ぃ"),
    ("lu", "ぅ"),
    ("le", "ぇ"),
    ("lo", "ぉ"),
    ("xya", "ゃ"),
    ("xyu", "ゅ"),
    ("xyo", "ょ"),
    ("lya", "ゃ"),
    ("lyu", "ゅ"),
    ("lyo", "ょ"),
    ("xtu", "っ"),
    ("xtsu", "っ"),
    ("ltu", "っ"),
    ("ltsu", "っ"),
    ("xwa", "ゎ"),
    ("lwa", "ゎ"),
    // C fallback
    ("ca", "か"),
    ("ci", "し"),
    ("cu", "く"),
    ("ce", "せ"),
    ("co", "こ"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn type_str(s: &str, mode: KanaMode) -> String {
        let mut buf = RomajiBuffer::new();
        for c in s.chars() {
            buf.push(c, mode);
        }
        buf.flush(mode)
    }

    #[test]
    fn test_basic_romaji() {
        assert_eq!(type_str("nihongo", KanaMode::Hiragana), "にほんご");
        assert_eq!(type_str("nyuuryoku", KanaMode::Hiragana), "にゅうりょく");
        assert_eq!(type_str("kitte", KanaMode::Hiragana), "きって");
        assert_eq!(type_str("konnnichiha", KanaMode::Hiragana), "こんにちは");
        assert_eq!(type_str("n'a", KanaMode::Hiragana), "んあ");
        assert_eq!(type_str("shinkansen", KanaMode::Hiragana), "しんかんせん");
        assert_eq!(type_str("a,i.u-e[o]", KanaMode::Hiragana), "あ、い。うーえ「お」");
    }

    #[test]
    fn test_katakana() {
        assert_eq!(type_str("ka-dopu-ta-", KanaMode::Katakana), "カードプーター");
        assert_eq!(hiragana_to_katakana("あいうえお"), "アイウエオ");
    }

    #[test]
    fn test_display_width() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("日本語"), 6);
        assert_eq!(display_width("あ(1/3)"), 7);
    }
}
