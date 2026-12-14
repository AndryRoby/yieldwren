// Small JSON parser and writer without external crates. Owned by the engine.
// Reading: depth is limited, invalid input returns None (never panics). Writing: string escaping only, callers build objects.
#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    /// A number whose text f64 would change (an integer above 2^53, trailing zeros): kept exactly as written, so saving the
    /// config never alters an unknown key.
    NumText(f64, String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

static NULL_VALUE: J = J::Null;

impl J {
    pub fn get(&self, k: &str) -> &J {
        match self {
            J::Obj(v) => v.iter().find(|(a, _)| a == k).map(|(_, b)| b).unwrap_or(&NULL_VALUE),
            _ => &NULL_VALUE,
        }
    }
    pub fn s(&self) -> Option<&str> {
        match self {
            J::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => &[],
        }
    }
    pub fn as_bool(&self) -> bool {
        matches!(self, J::Bool(true))
    }
    pub fn b(&self) -> Option<bool> {
        match self {
            J::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn n(&self) -> Option<f64> {
        match self {
            J::Num(n) | J::NumText(n, _) => Some(*n),
            _ => None,
        }
    }
    /// Non-negative integer (pid, creation time, bytes); fractional and negative = None.
    pub fn u(&self) -> Option<u64> {
        match self {
            J::NumText(_, t) if t.parse::<u64>().is_ok() => t.parse().ok(),
            J::Num(n) | J::NumText(n, _) if *n >= 0.0 && n.fract() == 0.0 && *n < 1.8e19 => Some(*n as u64),
            _ => None,
        }
    }
    /// Exact integer from a string (process creation time is above 2^53, f64 would round it); a number as fallback.
    pub fn exact(&self) -> Option<u64> {
        match self {
            J::Str(s) => s.parse().ok(),
            _ => self.u(),
        }
    }
    pub fn is_null_handle(&self) -> bool {
        matches!(self, J::Null)
    }
}

/// Deepest nesting the parser accepts (config, rules, journal and HTTP replies are flat; deeper input is refused).
pub const MAX_DEPTH: u32 = 64;
/// Largest input the parser accepts (1 MB); a bigger file is treated as invalid.
pub const MAX_BYTES: usize = 1 << 20;

/// Reads a file of at most `max` bytes without ever holding more than `max + 1` bytes in memory: a bigger file is an
/// InvalidData error (config, rules, journal and slot files are small; a huge or foreign file is not read whole).
pub fn read_limited(path: &std::path::Path, max: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path)?;
    let mut b = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut b)?;
    if b.len() > max {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("larger than {max} bytes")));
    }
    Ok(b)
}

pub fn parse(t: &str) -> Option<J> {
    if t.len() > MAX_BYTES {
        return None;
    }
    let mut p = Parser { b: t.as_bytes(), i: 0, depth: 0 };
    let v = p.value()?;
    p.skip_ws();
    (p.i == p.b.len()).then_some(v)
}

/// String as a JSON literal (with quotes).
pub fn string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// f32 number for output (without NaN and infinity, which JSON does not know).
pub fn number(x: f64) -> String {
    if x.is_finite() {
        let r = (x * 10.0).round() / 10.0;
        if r.fract() == 0.0 {
            format!("{}", r as i64)
        } else {
            format!("{r:.1}")
        }
    } else {
        "0".into()
    }
}

fn write_number(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else if n.is_finite() {
        format!("{n}")
    } else {
        "null".into()
    }
}

/// Value as indented JSON text (two spaces, LF line ends, final newline).
pub fn write(v: &J) -> String {
    let mut o = String::new();
    write_into(&mut o, v, 0);
    o.push('\n');
    o
}

fn write_into(o: &mut String, v: &J, depth: usize) {
    let pad = |o: &mut String, d: usize| o.push_str(&"  ".repeat(d));
    match v {
        J::Null => o.push_str("null"),
        J::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => o.push_str(&write_number(*n)),
        J::NumText(_, t) => o.push_str(t),
        J::Str(s) => o.push_str(&string(s)),
        J::Arr(a) if a.is_empty() => o.push_str("[]"),
        J::Obj(m) if m.is_empty() => o.push_str("{}"),
        J::Arr(a) => {
            o.push_str("[\n");
            for (i, x) in a.iter().enumerate() {
                pad(o, depth + 1);
                write_into(o, x, depth + 1);
                o.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
            }
            pad(o, depth);
            o.push(']');
        }
        J::Obj(m) => {
            o.push_str("{\n");
            for (i, (k, x)) in m.iter().enumerate() {
                pad(o, depth + 1);
                o.push_str(&string(k));
                o.push_str(": ");
                write_into(o, x, depth + 1);
                o.push_str(if i + 1 < m.len() { ",\n" } else { "\n" });
            }
            pad(o, depth);
            o.push('}');
        }
    }
}

/// Merges `new` into `old`: keys of `old` keep their order, known keys get the new value (objects recursively),
/// unknown keys of `old` stay, keys only in `new` are appended. Anything other than two objects gives `new`.
pub fn merge(old: &J, new: &J) -> J {
    match (old, new) {
        (J::Obj(a), J::Obj(b)) => {
            let mut out: Vec<(String, J)> = a
                .iter()
                .map(|(k, v)| match b.iter().find(|(kb, _)| kb == k) {
                    Some((_, vb)) => (k.clone(), merge(v, vb)),
                    None => (k.clone(), v.clone()),
                })
                .collect();
            for (k, v) in b {
                if !a.iter().any(|(ka, _)| ka == k) {
                    out.push((k.clone(), v.clone()));
                }
            }
            J::Obj(out)
        }
        _ => new.clone(),
    }
}

/// JSON number syntax: -?(0|[1-9][0-9]*)(.[0-9]+)?([eE][+-]?[0-9]+)?
fn strict_number(t: &str) -> bool {
    let b = t.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let z = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - z
    };
    let z = i;
    let n = digits(&mut i);
    if n == 0 || (n > 1 && b[z] == b'0') {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if digits(&mut i) == 0 {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: u32,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Option<J> {
        self.skip_ws();
        let c = *self.b.get(self.i)?;
        match c {
            b'{' => self.object(),
            b'[' => self.field(),
            b'"' => self.string().map(J::Str),
            b't' => self.word(b"true", J::Bool(true)),
            b'f' => self.word(b"false", J::Bool(false)),
            b'n' => self.word(b"null", J::Null),
            _ => self.number(),
        }
    }

    fn word(&mut self, s: &[u8], v: J) -> Option<J> {
        if self.b[self.i..].starts_with(s) {
            self.i += s.len();
            Some(v)
        } else {
            None
        }
    }

    fn number(&mut self) -> Option<J> {
        let z = self.i;
        while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.b[z..self.i]).ok()?;
        let n: f64 = text.parse().ok()?;
        if !n.is_finite() {
            return None;
        }
        // keep the text when writing the f64 back would give another text (only for strict JSON number syntax)
        Some(if write_number(n) != text && strict_number(text) { J::NumText(n, text.to_string()) } else { J::Num(n) })
    }

    fn object(&mut self) -> Option<J> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        self.i += 1;
        let mut v = Vec::new();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            self.depth -= 1;
            return Some(J::Obj(v));
        }
        loop {
            self.skip_ws();
            if self.b.get(self.i) != Some(&b'"') {
                return None;
            }
            let k = self.string()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return None;
            }
            self.i += 1;
            let h = self.value()?;
            v.push((k, h));
            self.skip_ws();
            match self.b.get(self.i)? {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(J::Obj(v));
                }
                _ => return None,
            }
        }
    }

    fn field(&mut self) -> Option<J> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        self.i += 1;
        let mut v = Vec::new();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            self.depth -= 1;
            return Some(J::Arr(v));
        }
        loop {
            v.push(self.value()?);
            self.skip_ws();
            match self.b.get(self.i)? {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(J::Arr(v));
                }
                _ => return None,
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let s = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(s, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let z = self.i;
            while self.i < self.b.len() && self.b[self.i] != b'"' && self.b[self.i] != b'\\' {
                self.i += 1;
            }
            out.extend_from_slice(&self.b[z..self.i]);
            match self.b.get(self.i)? {
                b'"' => {
                    self.i += 1;
                    return String::from_utf8(out).ok();
                }
                _ => {
                    self.i += 1;
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let a = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&a) && self.b.get(self.i..self.i + 2) == Some(b"\\u") {
                                self.i += 2;
                                let b = self.hex4()?;
                                if (0xDC00..0xE000).contains(&b) {
                                    0x10000 + ((a - 0xD800) << 10) + (b - 0xDC00)
                                } else {
                                    // a lone high surrogate: the next escape is its own character, read it again
                                    self.i -= 6;
                                    0xFFFD
                                }
                            } else {
                                a
                            };
                            char::from_u32(code).unwrap_or('\u{FFFD}')
                        }
                        _ => return None,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic() {
        let v = parse("{\"a\":[1,2.5,-3e2],\"b\":{\"c\":\"x\\\"y\\\\z\u{E1}\u{1F600}\"},\"d\":true,\"e\":null}").unwrap();
        assert_eq!(v.get("a").arr().len(), 3);
        assert_eq!(v.get("b").get("c").s(), Some("x\"y\\z\u{E1}\u{1F600}"));
        assert!(v.get("d").as_bool());
        assert_eq!(v.get("missing"), &J::Null);
        assert!(parse(r#"{"a":1"#).is_none(), "an incomplete line is refused");
        assert!(parse("[1,2] x").is_none());
        let deep = "[".repeat(500) + &"]".repeat(500);
        assert!(parse(&deep).is_none(), "too deep nesting does not crash");
    }

    #[test]
    fn write_and_merge_keep_unknown_keys() {
        let v = parse(r#"{"a":[1,2.5,{"x":"q\"\n"}],"b":{},"c":[],"d":null,"e":false,"f":-40}"#).unwrap();
        let t = write(&v);
        assert!(!t.contains('\r'));
        assert_eq!(parse(&t), Some(v));
        let old = parse(r#"{"z":1,"keep":{"u":[1]},"n":{"a":1,"mine":"x"}}"#).unwrap();
        let new = parse(r#"{"n":{"a":2},"z":3,"added":true}"#).unwrap();
        let m = merge(&old, &new);
        let J::Obj(keys) = &m else { panic!("object expected") };
        assert_eq!(keys.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["z", "keep", "n", "added"]);
        assert_eq!(m.get("z").n(), Some(3.0));
        assert_eq!(m.get("n").get("a").n(), Some(2.0));
        assert_eq!(m.get("n").get("mine").s(), Some("x"), "unknown key inside a known object stays");
        assert_eq!(m.get("keep").get("u").arr().len(), 1);
    }

    #[test]
    fn depth_and_size_limits() {
        let ok = format!("{}1{}", "[".repeat(64), "]".repeat(64));
        assert!(parse(&ok).is_some(), "depth 64 is accepted");
        let deep = format!("{}1{}", "[".repeat(65), "]".repeat(65));
        assert!(parse(&deep).is_none(), "depth 65 is refused");
        let very_deep = "[".repeat(20_000) + &"]".repeat(20_000);
        assert!(parse(&very_deep).is_none(), "20 000 levels do not overflow the stack");
        let big = string(&"a".repeat(MAX_BYTES));
        assert!(parse(&big).is_none(), "input over 1 MB is refused");
    }

    #[test]
    fn string_round_trip() {
        for s in ["", "a\"b", "c:\\x\\y", "line\nnext\t", "\u{1}", "a\tb\rc", "\u{13D}\u{161}\u{10D}\u{165}\u{17E}\u{FD}\u{E1}\u{ED}\u{E9}"] {
            let lit = string(s);
            // strict parsers (Python json, browsers) refuse raw control characters inside a string
            assert!(!lit.chars().any(|c| (c as u32) < 0x20), "no raw control character in {lit:?}");
            let j = parse(&lit).unwrap();
            assert_eq!(j.s(), Some(s));
        }
        assert_eq!(string("a\tb"), "\"a\\tb\"");
    }

    /// A lone high surrogate followed by an ordinary \u escape keeps the next character (U+FFFD and then that character).
    #[test]
    fn lone_high_surrogate_keeps_the_next_escape() {
        let s = |t: &str| parse(t).and_then(|j| j.s().map(String::from));
        assert_eq!(s("\"\\ud83d\\u0041\""), Some("\u{FFFD}A".into()));
        assert_eq!(s("\"\\ud83d\\ud83d\\ude00\""), Some("\u{FFFD}\u{1F600}".into()), "a high surrogate then a valid pair");
        assert_eq!(s("\"\\ud83dA\""), Some("\u{FFFD}A".into()));
        assert_eq!(s("\"\\ud83d\\ude00\""), Some("\u{1F600}".into()));
        assert_eq!(s("\"\\ude00x\""), Some("\u{FFFD}x".into()), "a lone low surrogate");
    }

    #[test]
    fn whole_numbers_large() {
        // Process creation time (FILETIME) is about 1.34e17, above 2^53, so f64 rounds it by at most tens; hence the test.
        let v = parse("{\"vznik\": 134123456789012345}").unwrap();
        let u = v.get("vznik").u().unwrap();
        assert!(u.abs_diff(134123456789012345) < 64, "FILETIME through f64 rounds by at most tens");
        assert_eq!(parse("-1").unwrap().u(), None);
        assert_eq!(parse("1.5").unwrap().u(), None);
        assert_eq!(number(f64::NAN), "0");
        assert_eq!(number(12.04), "12");
        assert_eq!(number(12.36), "12.4");
    }

    /// Unknown keys survive a save exactly: big integers, number texts f64 would change, control characters and
    /// characters outside the BMP written as surrogate pairs.
    #[test]
    fn unknown_values_survive_writing_exactly() {
        let src = r#"{"big": 12345678901234567890, "neg": -9007199254740993, "zeros": 5.50, "plain": 7, "c": "\u0001", "e": "\ud83d\ude00"}"#;
        let v = parse(src).unwrap();
        assert_eq!(v.get("big").u(), Some(12345678901234567890), "exact, not through f64");
        assert_eq!(v.get("plain"), &J::Num(7.0));
        assert_eq!(v.get("c").s(), Some("\u{1}"));
        assert_eq!(v.get("e").s(), Some("\u{1F600}"), "a surrogate pair is one character");
        let t = write(&v);
        for exact in ["12345678901234567890", "-9007199254740993", "5.50", "\"\\u0001\"", "\"plain\": 7,"] {
            assert!(t.contains(exact), "{exact} in {t}");
        }
        assert!(!t.chars().any(|c| (c as u32) < 0x20 && c != '\n'), "control characters are escaped: {t:?}");
        assert_eq!(parse(&t), Some(v), "reading the written text gives the same values");
        assert_eq!(string("\u{1}\u{1f}"), "\"\\u0001\\u001f\"");
        assert_eq!(parse("\"\\ud83d\"").and_then(|j| j.s().map(String::from)), Some("\u{FFFD}".into()), "a lone surrogate");
        for good in ["0", "-0", "12", "1.5", "1e5", "-2.5E-3"] {
            assert!(strict_number(good), "{good}");
        }
        for bad in ["", "-", "01", "1.", ".5", "+1", "1e", "1e+", "--1", "1.2.3"] {
            assert!(!strict_number(bad), "{bad}");
        }
        assert_eq!(write(&parse("+1").unwrap()), "1\n", "a number outside the JSON syntax is written the standard way");
    }
}
