//! A tiny JSON value for the tool's output (no dependency), a text rendering of it, and CSV tables.

use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Int(i64),
    Num(f64),
    Str(String),
    Bool(bool),
    Arr(Vec<Self>),
    Obj(Vec<(String, Self)>),
}

pub fn obj<const N: usize>(pairs: [(&str, J); N]) -> J {
    J::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub fn s(v: &str) -> J {
    J::Str(v.to_owned())
}

pub const fn n(v: f64) -> J {
    J::Num(v)
}

pub const fn i(v: i64) -> J {
    J::Int(v)
}

fn esc(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn num(v: f64) -> String {
    if !v.is_finite() {
        return "null".into();
    }
    let t = format!("{v:.6}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t.is_empty() || t == "-" || t == "-0" {
        "0".into()
    } else {
        t.to_owned()
    }
}

impl J {
    pub fn render(&self) -> String {
        match self {
            Self::Int(v) => v.to_string(),
            Self::Num(v) => num(*v),
            Self::Str(v) => esc(v),
            Self::Bool(v) => v.to_string(),
            Self::Arr(a) => format!(
                "[{}]",
                a.iter().map(Self::render).collect::<Vec<_>>().join(",")
            ),
            Self::Obj(o) => format!(
                "{{{}}}",
                o.iter()
                    .map(|(k, v)| format!("{}:{}", esc(k), v.render()))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }

    /// Human-readable form: `key: value` lines, nested objects and arrays indented.
    pub fn text(&self) -> String {
        let mut o = String::new();
        self.text_into(&mut o, 0);
        o
    }

    fn scalar(&self) -> Option<String> {
        Some(match self {
            Self::Int(v) => v.to_string(),
            Self::Num(v) => num(*v),
            Self::Str(v) => v.clone(),
            Self::Bool(v) => v.to_string(),
            _ => return None,
        })
    }

    fn text_into(&self, o: &mut String, depth: usize) {
        let pad = "  ".repeat(depth);
        match self {
            Self::Obj(fields) => {
                for (k, v) in fields {
                    if let Some(sc) = v.scalar() {
                        let _ = writeln!(o, "{pad}{k}: {sc}");
                    } else {
                        let _ = writeln!(o, "{pad}{k}:");
                        v.text_into(o, depth + 1);
                    }
                }
            }
            Self::Arr(items) => {
                for (n, v) in items.iter().enumerate() {
                    if let Some(sc) = v.scalar() {
                        let _ = writeln!(o, "{pad}- {sc}");
                    } else {
                        let _ = writeln!(o, "{pad}[{n}]");
                        v.text_into(o, depth + 1);
                    }
                }
            }
            sc => {
                let _ = writeln!(o, "{pad}{}", sc.scalar().unwrap_or_default());
            }
        }
    }

    /// Field of an object, for tests and the self-test.
    pub fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Obj(f) => f.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Num(v) => Some(*v),
            _ => None,
        }
    }
}

/// A CSV table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new(header: &[&str]) -> Self {
        Self {
            header: header.iter().map(|h| (*h).to_owned()).collect(),
            rows: Vec::new(),
        }
    }

    pub fn push(&mut self, row: Vec<String>) {
        self.rows.push(row);
    }

    pub fn to_csv(&self) -> String {
        let mut o = self.header.join(",");
        o.push('\n');
        for r in &self.rows {
            o.push_str(&r.join(","));
            o.push('\n');
        }
        o
    }
}

/// What an analysis returns: the summary (JSON / text) and the underlying data (CSV).
#[derive(Clone, Debug)]
pub struct Analysis {
    pub summary: J,
    pub table: Table,
}
