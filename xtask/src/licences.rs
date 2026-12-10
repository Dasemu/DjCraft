//! Dependency licence check against DjCraft's allowlist
//! (first taken from `standards/licences.md` in storytold/craft-contrib).

use serde_json::Value;

/// SPDX identifiers every Craft repository may depend on.
const ALLOWED: &[&str] = &[
    "ISC",
    "MIT",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "Unicode-3.0",
    "Zlib",
    "BSL-1.0",
    "0BSD",
    "Unlicense",
    "IJG",
    "NCSA",
    "CDLA-Permissive-2.0",
    "CC0-1.0",
    "CC-BY-4.0",
    "CC-BY-SA-4.0",
    "OFL-1.1",
    "Ubuntu-font-1.0",
    "Bitstream-Vera",
    // Allowed for third-party dependencies used unmodified.
    "MPL-2.0",
    "MPL-2.0+",
];

/// A parsed SPDX licence expression.
#[derive(Debug, PartialEq)]
enum Expr {
    Id(String),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

impl Expr {
    /// Whether the expression can be satisfied using allowed licences only.
    fn allowed(&self) -> bool {
        match self {
            Expr::Id(id) => ALLOWED.contains(&id.as_str()),
            Expr::And(a, b) => a.allowed() && b.allowed(),
            Expr::Or(a, b) => a.allowed() || b.allowed(),
        }
    }
}

fn tokenize(text: &str) -> Vec<String> {
    // Cargo's legacy `MIT/Apache-2.0` form means OR.
    let spaced = text.replace('/', " OR ").replace('(', " ( ").replace(')', " ) ");
    spaced.split_whitespace().map(str::to_owned).collect()
}

struct Parser {
    tokens: Vec<String>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(String::as_str)
    }

    fn next(&mut self) -> Option<String> {
        let t = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    // expr := term ("OR" term)*
    fn expr(&mut self) -> Result<Expr, String> {
        let mut left = self.term()?;
        while self.peek().is_some_and(|t| t.eq_ignore_ascii_case("OR")) {
            self.pos += 1;
            left = Expr::Or(Box::new(left), Box::new(self.term()?));
        }
        Ok(left)
    }

    // term := factor ("AND" factor)*
    fn term(&mut self) -> Result<Expr, String> {
        let mut left = self.factor()?;
        while self.peek().is_some_and(|t| t.eq_ignore_ascii_case("AND")) {
            self.pos += 1;
            left = Expr::And(Box::new(left), Box::new(self.factor()?));
        }
        Ok(left)
    }

    // factor := "(" expr ")" | id ["WITH" id]
    fn factor(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(t) if t == "(" => {
                let inner = self.expr()?;
                match self.next() {
                    Some(close) if close == ")" => Ok(inner),
                    _ => Err("missing `)`".into()),
                }
            }
            Some(t) if t == ")" => Err("unexpected `)`".into()),
            Some(id) => {
                if self.peek().is_some_and(|t| t.eq_ignore_ascii_case("WITH")) {
                    self.pos += 1;
                    let exception = self.next().ok_or("missing exception after WITH")?;
                    Ok(Expr::Id(format!("{id} WITH {exception}")))
                } else {
                    Ok(Expr::Id(id))
                }
            }
            None => Err("empty expression".into()),
        }
    }
}

fn parse(text: &str) -> Result<Expr, String> {
    let mut parser = Parser { tokens: tokenize(text), pos: 0 };
    let expr = parser.expr()?;
    if parser.pos < parser.tokens.len() {
        return Err("trailing tokens".into());
    }
    Ok(expr)
}

fn is_allowed(expression: &str) -> bool {
    parse(expression).is_ok_and(|e| e.allowed())
}

/// Check every third-party package in the dependency graph.
pub fn check() -> Result<(), String> {
    let meta = crate::metadata()?;
    let packages = meta["packages"].as_array().ok_or("cargo metadata: no packages")?;
    let mut bad = Vec::new();
    let mut checked = 0usize;
    for pkg in packages {
        if pkg["source"].is_null() {
            continue;
        }
        checked += 1;
        let name = pkg["name"].as_str().unwrap_or_default();
        let version = pkg["version"].as_str().unwrap_or_default();
        match pkg["license"].as_str() {
            Some(expr) if is_allowed(expr) => {}
            Some(expr) => bad.push(format!("{name} {version}: `{expr}`")),
            None => bad.push(format!("{name} {version}: no licence expression ({})", licence_file(pkg))),
        }
    }
    if bad.is_empty() {
        println!("licences: ok ({checked} dependencies)");
        Ok(())
    } else {
        Err(format!(
            "dependencies whose licence is not on the allowlist (standards/licences.md):\n  {}",
            bad.join("\n  ")
        ))
    }
}

fn licence_file(pkg: &Value) -> String {
    pkg["license_file"].as_str().map_or_else(|| "no licence file".into(), |f| format!("file {f}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_licence_passes_when_one_side_is_allowed() {
        assert!(is_allowed("MIT OR GPL-3.0-only"));
        assert!(is_allowed("MIT/Apache-2.0"));
    }

    #[test]
    fn conjunction_needs_every_part() {
        assert!(is_allowed("(MIT OR Apache-2.0) AND Unicode-3.0"));
        assert!(!is_allowed("MIT AND LGPL-2.1-or-later"));
        assert!(!is_allowed("(MIT OR Apache-2.0) AND GPL-3.0-or-later"));
    }

    #[test]
    fn copyleft_alone_is_rejected() {
        for expr in ["GPL-3.0-or-later", "LGPL-2.1", "AGPL-3.0-only", "GPL-2.0 WITH Classpath-exception-2.0"]
        {
            assert!(!is_allowed(expr), "{expr}");
        }
    }

    #[test]
    fn with_exception_binds_to_its_licence() {
        assert!(is_allowed("Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"));
        assert!(is_allowed("Apache-2.0 WITH LLVM-exception"));
    }

    #[test]
    fn malformed_expressions_are_rejected() {
        for expr in ["", "(MIT", "MIT OR", "MIT )"] {
            assert!(!is_allowed(expr), "{expr:?}");
        }
    }
}
