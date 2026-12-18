//! Writes results as JSON, for the dashboard.

use std::fmt;
use std::path::PathBuf;
use std::sync::OnceLock;

pub enum Json {
    Null,
    Text(String),
    Number(f64),
    Bool(bool),
    List(Vec<Json>),
    Object(Vec<(&'static str, Json)>),
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Number(n) if !n.is_finite() => f.write_str("null"),
            Json::Number(n) => write!(f, "{n}"),
            Json::Bool(b) => write!(f, "{b}"),
            Json::Text(s) => write_text(f, s),
            Json::List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    write!(f, "{}{item}", if i > 0 { "," } else { "" })?;
                }
                f.write_str("]")
            }
            Json::Object(fields) => {
                f.write_str("{")?;
                for (i, (name, value)) in fields.iter().enumerate() {
                    write!(f, "{}\"{name}\":{value}", if i > 0 { "," } else { "" })?;
                }
                f.write_str("}")
            }
        }
    }
}

fn write_text(f: &mut fmt::Formatter, s: &str) -> fmt::Result {
    f.write_str("\"")?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            c if (c as u32) < 0x20 => write!(f, "\\u{:04x}", c as u32)?,
            c => write!(f, "{c}")?,
        }
    }
    f.write_str("\"")
}

impl From<&str> for Json {
    fn from(s: &str) -> Self {
        Json::Text(s.into())
    }
}
impl From<String> for Json {
    fn from(s: String) -> Self {
        Json::Text(s)
    }
}
impl From<f64> for Json {
    fn from(n: f64) -> Self {
        Json::Number(n)
    }
}
impl From<bool> for Json {
    fn from(b: bool) -> Self {
        Json::Bool(b)
    }
}
impl<T: Into<Json> + Clone> From<&[T]> for Json {
    fn from(items: &[T]) -> Self {
        Json::List(items.iter().cloned().map(Into::into).collect())
    }
}

/// Where the dashboard wants the result.
static RESULT: OnceLock<Option<PathBuf>> = OnceLock::new();
pub const RESULT_VARIABLE: &str = "SLOWFINDER_RESULT";

/// Call first in `main`: the measured program must not inherit the setting.
pub fn take_result_path() {
    let _ = RESULT.set(std::env::var_os(RESULT_VARIABLE).map(PathBuf::from));
    std::env::remove_var(RESULT_VARIABLE);
}

pub fn save_result(fields: Vec<(&'static str, Json)>) {
    if let Some(Some(path)) = RESULT.get() {
        if let Err(e) = std::fs::write(path, Json::Object(fields).to_string()) {
            eprintln!("slowfinder: could not save the result for the dashboard: {e}");
        }
    }
}

/// One thing that was found, with the code around it as it is now.
pub fn finding(title: &str, place: Option<(&str, usize)>, callers: &[String], why: &[String], fix: &str, share: f64) -> Json {
    let (file, line) = place.unwrap_or(("", 0));
    Json::Object(vec![
        ("title", title.into()),
        ("file", file.into()),
        ("line", (line as f64).into()),
        ("code", code_around(file, line)),
        ("callers", callers.into()),
        ("why", why.into()),
        ("fix", fix.into()),
        ("share", share.into()),
    ])
}

fn code_around(file: &str, line: usize) -> Json {
    if file.is_empty() || line == 0 {
        return Json::List(Vec::new());
    }
    let source = std::fs::read(file).unwrap_or_default();
    let source = String::from_utf8_lossy(&source);
    let rows = source.lines().enumerate().skip(line.saturating_sub(5)).take_while(|(i, _)| *i < line + 4);
    let row = |(i, text): (usize, &str)| {
        Json::Object(vec![("n", ((i + 1) as f64).into()), ("text", text.chars().take(300).collect::<String>().into())])
    };
    Json::List(rows.map(row).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_safe_json() {
        let value = Json::Object(vec![("a", "x\"\\\n\u{1}é".into()), ("b", Json::List(vec![1.5.into(), true.into(), f64::NAN.into()]))]);
        assert_eq!(value.to_string(), "{\"a\":\"x\\\"\\\\\\n\\u0001é\",\"b\":[1.5,true,null]}");
    }
}
