//! A small reader for the subset of RON that keymux's `config.ron` uses (and the board's settings file with it).
//!
//! The workspace has no `ron` or `serde` dependency and the calibration tool stays free of both, so this reads the
//! same rules itself: `//` and `/* */` comments, trailing commas, named struct fields `( name: value, ... )`,
//! `{ key: value }` maps, `[ ... ]` lists, tuples, `"strings"`, whole numbers (decimal or `0x` hex), decimals,
//! `true` / `false`, bare words (`KC_A`, `Neutral`, `None`) and calls (`MT(KC_A, KC_LGUI)`, `Some((a: 1))`).
//! Not read: characters (`'x'`), raw strings, `#[...]` attributes, escapes in strings other than `\"` and `\\`.

#[derive(Debug, Clone, PartialEq)]
pub enum V {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    /// A bare word: `KC_A`, `Neutral`, `None`.
    Ident(String),
    /// `Name(args...)`; a one-field struct inside keeps its fields as the single argument.
    Call(String, Vec<Node>),
    /// `(a, b)` without field names.
    Tuple(Vec<Node>),
    List(Vec<Node>),
    Map(Vec<(Node, Node)>),
    /// `( name: value, ... )`; the line is that of the field name.
    Struct(Vec<(String, Node, usize)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub v: V,
    /// 1-based line of the value's first character.
    pub line: usize,
}

impl Node {
    pub const fn kind(&self) -> &'static str {
        match self.v {
            V::Int(_) => "a whole number",
            V::Float(_) => "a number",
            V::Str(_) => "a \"string\"",
            V::Bool(_) => "true or false",
            V::Ident(_) => "a bare word",
            V::Call(..) => "a call like Name(...)",
            V::Tuple(_) => "a (tuple)",
            V::List(_) => "a [list]",
            V::Map(_) => "a { map }",
            V::Struct(_) => "a ( struct )",
        }
    }
}

pub fn err(line: usize, msg: impl std::fmt::Display) -> String {
    format!("line {line}: {msg}")
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        if c == b'\n' {
            self.line += 1;
        }
        Some(c)
    }

    /// Skips white space and comments.
    fn ws(&mut self) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'/') => {
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.bump();
                    }
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'*') => {
                    let start = self.line;
                    self.bump();
                    self.bump();
                    let mut depth = 1;
                    while depth > 0 {
                        match (self.peek(), self.s.get(self.i + 1)) {
                            (None, _) => return Err(err(start, "a /* comment is never closed")),
                            (Some(b'*'), Some(b'/')) => {
                                self.bump();
                                self.bump();
                                depth -= 1;
                            }
                            (Some(b'/'), Some(b'*')) => {
                                self.bump();
                                self.bump();
                                depth += 1;
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn ident(&mut self) -> String {
        let st = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[st..self.i]).into_owned()
    }

    /// True when the next thing is `name:` (a field name), without consuming.
    fn at_field(&self) -> bool {
        let mut j = self.i;
        if !self
            .s
            .get(j)
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            return false;
        }
        while self
            .s
            .get(j)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            j += 1;
        }
        while self.s.get(j).is_some_and(|c| *c == b' ' || *c == b'\t') {
            j += 1;
        }
        self.s.get(j) == Some(&b':')
    }

    fn string(&mut self) -> Result<String, String> {
        let line = self.line;
        self.bump(); // the opening quote
        let mut out = Vec::new();
        loop {
            match self.bump() {
                None | Some(b'\n') => return Err(err(line, "a \"string\" is never closed")),
                Some(b'"') => break,
                Some(b'\\') => match self.bump() {
                    Some(b'"') => out.push(b'"'),
                    Some(b'\\') => out.push(b'\\'),
                    _ => return Err(err(self.line, "only \\\" and \\\\ are read in strings")),
                },
                Some(c) => out.push(c),
            }
        }
        String::from_utf8(out).map_err(|_| err(line, "a string is not valid text"))
    }

    fn number(&mut self) -> Result<V, String> {
        let line = self.line;
        let st = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_')
        {
            self.i += 1;
        }
        let t: String = String::from_utf8_lossy(&self.s[st..self.i]).replace('_', "");
        let (neg, body) = t
            .strip_prefix('-')
            .map_or((false, t.as_str()), |b| (true, b));
        let n = if let Some(h) = body.strip_prefix("0x") {
            i64::from_str_radix(h, 16).ok()
        } else if body.contains('.') {
            return t
                .parse::<f64>()
                .map(V::Float)
                .map_err(|_| err(line, format!("cannot read the number {t:?}")));
        } else {
            body.parse::<i64>().ok()
        };
        n.map(|n| V::Int(if neg { -n } else { n }))
            .ok_or_else(|| err(line, format!("cannot read the number {t:?}")))
    }

    fn items(&mut self, close: u8) -> Result<Vec<Node>, String> {
        let mut out = Vec::new();
        loop {
            self.ws()?;
            if self.peek() == Some(close) {
                self.bump();
                return Ok(out);
            }
            out.push(self.value()?);
            self.ws()?;
            match self.peek() {
                Some(b',') => {
                    self.bump();
                }
                Some(c) if c == close => {}
                _ => return Err(err(self.line, format!("expected , or {}", close as char))),
            }
        }
    }

    /// After the `(`: a struct with field names, or a tuple.
    fn paren(&mut self) -> Result<V, String> {
        self.ws()?;
        if self.at_field() {
            let mut fields: Vec<(String, Node, usize)> = Vec::new();
            loop {
                self.ws()?;
                if self.peek() == Some(b')') {
                    self.bump();
                    return Ok(V::Struct(fields));
                }
                if !self.at_field() {
                    return Err(err(self.line, "expected a field name like  name: value"));
                }
                let line = self.line;
                let name = self.ident();
                self.ws()?;
                self.bump(); // the colon
                self.ws()?;
                if fields.iter().any(|(n, _, _)| *n == name) {
                    return Err(err(line, format!("field {name} is written twice")));
                }
                let v = self.value()?;
                fields.push((name, v, line));
                self.ws()?;
                match self.peek() {
                    Some(b',') => {
                        self.bump();
                    }
                    Some(b')') => {}
                    _ => return Err(err(self.line, "expected , or ) after a field")),
                }
            }
        }
        let items = self.items(b')')?;
        Ok(if items.is_empty() {
            V::Struct(Vec::new())
        } else {
            V::Tuple(items)
        })
    }

    fn map(&mut self) -> Result<V, String> {
        let mut out = Vec::new();
        loop {
            self.ws()?;
            if self.peek() == Some(b'}') {
                self.bump();
                return Ok(V::Map(out));
            }
            let k = self.value()?;
            self.ws()?;
            if self.peek() != Some(b':') {
                return Err(err(self.line, "expected : after a map key"));
            }
            self.bump();
            self.ws()?;
            let v = self.value()?;
            out.push((k, v));
            self.ws()?;
            match self.peek() {
                Some(b',') => {
                    self.bump();
                }
                Some(b'}') => {}
                _ => return Err(err(self.line, "expected , or } after a map entry")),
            }
        }
    }

    fn value(&mut self) -> Result<Node, String> {
        self.ws()?;
        let line = self.line;
        let v = match self.peek() {
            None => return Err(err(line, "the file ends where a value was expected")),
            Some(b'"') => V::Str(self.string()?),
            Some(b'(') => {
                self.bump();
                self.paren()?
            }
            Some(b'[') => {
                self.bump();
                V::List(self.items(b']')?)
            }
            Some(b'{') => {
                self.bump();
                self.map()?
            }
            Some(c) if c.is_ascii_digit() || c == b'-' => self.number()?,
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let name = self.ident();
                if self.peek() == Some(b'(') {
                    self.bump();
                    let inner = self.paren()?;
                    let args = match inner {
                        V::Tuple(a) => a,
                        V::Struct(f) if f.is_empty() => Vec::new(),
                        other => vec![Node { v: other, line }],
                    };
                    V::Call(name, args)
                } else {
                    match name.as_str() {
                        "true" => V::Bool(true),
                        "false" => V::Bool(false),
                        _ => V::Ident(name),
                    }
                }
            }
            Some(c) => {
                return Err(err(line, format!("unexpected {:?}", c as char)));
            }
        };
        Ok(Node { v, line })
    }
}

/// Reads one value (the whole file is one `( ... )` struct); anything after it must be comments.
pub fn parse(text: &str) -> Result<Node, String> {
    let mut p = P {
        s: text.as_bytes(),
        i: 0,
        line: 1,
    };
    let v = p.value()?;
    p.ws()?;
    if p.peek().is_some() {
        return Err(err(p.line, "text after the closing )"));
    }
    Ok(v)
}

// ---- reading values out of a tree

impl Node {
    pub fn as_struct(&self, what: &str) -> Result<&[(String, Self, usize)], String> {
        match &self.v {
            V::Struct(f) => Ok(f),
            _ => Err(err(
                self.line,
                format!("{what} must be a ( struct ), not {}", self.kind()),
            )),
        }
    }

    pub fn as_map(&self, what: &str) -> Result<&[(Self, Self)], String> {
        match &self.v {
            V::Map(m) => Ok(m),
            _ => Err(err(
                self.line,
                format!("{what} must be a {{ map }}, not {}", self.kind()),
            )),
        }
    }

    pub fn as_list(&self, what: &str) -> Result<&[Self], String> {
        match &self.v {
            V::List(l) => Ok(l),
            _ => Err(err(
                self.line,
                format!("{what} must be a [list], not {}", self.kind()),
            )),
        }
    }

    pub fn as_bool(&self, what: &str) -> Result<bool, String> {
        match self.v {
            V::Bool(b) => Ok(b),
            _ => Err(err(
                self.line,
                format!("{what} must be true or false, not {}", self.kind()),
            )),
        }
    }

    pub fn as_int(&self, what: &str, min: i64, max: i64) -> Result<i64, String> {
        match self.v {
            V::Int(i) if (min..=max).contains(&i) => Ok(i),
            _ => Err(err(
                self.line,
                format!("{what} must be a whole number from {min} to {max}"),
            )),
        }
    }

    /// A depth: a whole number is thousandths of the key's travel (older files), a decimal is millimetres of the
    /// 3.50 mm travel (`1.40` = 400 thousandths), rounded to the nearest thousandth.
    pub fn as_depth(&self, what: &str, min: i64, max: i64) -> Result<i64, String> {
        let v = match self.v {
            V::Int(i) => Some(i),
            V::Float(mm) if mm.is_finite() && mm >= 0.0 => Some(
                (mm * f64::from(steno_common::settings::TRAVEL_FULL)
                    / (f64::from(steno_common::settings::TRAVEL_MM100) / 100.0))
                    .round() as i64,
            ),
            _ => None,
        };
        match v {
            Some(i) if (min..=max).contains(&i) => Ok(i),
            _ => Err(err(
                self.line,
                format!(
                    "{what} must be millimetres (a decimal, 0.00 to 3.50) or thousandths of the travel (a whole number from {min} to {max})"
                ),
            )),
        }
    }

    pub fn as_str(&self, what: &str) -> Result<&str, String> {
        match &self.v {
            V::Str(s) => Ok(s),
            _ => Err(err(
                self.line,
                format!("{what} must be a \"string\", not {}", self.kind()),
            )),
        }
    }

    pub fn as_ident(&self, what: &str) -> Result<&str, String> {
        match &self.v {
            V::Ident(s) => Ok(s),
            _ => Err(err(
                self.line,
                format!("{what} must be a bare word, not {}", self.kind()),
            )),
        }
    }

    /// `None` or `Some(x)`.
    pub fn as_option(&self, what: &str) -> Result<Option<&Self>, String> {
        match &self.v {
            V::Ident(s) if s == "None" => Ok(None),
            V::Call(n, a) if n == "Some" && a.len() == 1 => Ok(Some(&a[0])),
            _ => Err(err(self.line, format!("{what} must be None or Some(...)"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_keymux_subset() {
        let t = "// c\n(\n  a: 1, /* x */ b: [KC_A, MT(KC_A, KC_LGUI),],\n  m: { KC_A: Some((x: -2, y: 0.5)), \"s\": None },\n  h: 0x1F, t: (1, \"a\"),\n)\n// end";
        let n = parse(t).unwrap();
        let f = n.as_struct("top").unwrap();
        assert_eq!(f.len(), 5);
        assert_eq!(f[0].1.v, V::Int(1));
        assert!(matches!(&f[1].1.v, V::List(l) if l.len() == 2));
        let V::Map(m) = &f[2].1.v else { panic!() };
        assert_eq!(m.len(), 2);
        assert!(m[0].1.as_option("x").unwrap().is_some());
        assert!(m[1].1.as_option("x").unwrap().is_none());
        assert_eq!(f[3].1.v, V::Int(31));
        assert!(matches!(&f[4].1.v, V::Tuple(t) if t.len() == 2));
        assert_eq!(f[1].0, "b");
        assert_eq!(f[1].2, 3);
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        for bad in [
            "(a: 1",
            "(a: 1, a: 2)",
            "(a 1)",
            "(a: )",
            "(a: 1) x",
            "(a: \"x)",
            "(a: 'x')",
            "/* open",
            "(a: {1 2})",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse("(\n\n  a: ?)").unwrap_err().starts_with("line 3:"));
    }

    #[test]
    fn depths_are_thousandths_or_millimetres() {
        let d = |t: &str| parse(t).unwrap().as_depth("actuation", 0, 1000);
        assert_eq!(d("400"), Ok(400));
        assert_eq!(d("1.40"), Ok(400));
        assert_eq!(d("0.21"), Ok(60));
        assert_eq!(d("3.50"), Ok(1000));
        assert!(d("3.6").is_err() && d("1001").is_err() && d("\"1.4\"").is_err());
    }
}
