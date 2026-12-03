//! checkpkg model — Arch devtools' PKGBUILD linter.
//!
//! Parses the variable assignments of a PKGBUILD and emits diagnostics
//! for the rules upstream `checkpkg` enforces: required fields, name
//! and version format, architecture coverage, dependency syntax,
//! source/checksum pairing, and common packaging mistakes.

/// Diagnostic severity, ordered Error < Warning < Info.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Must fix — package would be rejected or broken.
    Error,
    /// Should fix — violates packaging policy.
    Warning,
    /// Informational.
    Info,
}

/// A single lint finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Severity of the finding.
    pub severity: Severity,
    /// PKGBUILD variable or rule that triggered it.
    pub rule: &'static str,
    /// Human-readable message.
    pub message: String,
}

/// Parsed PKGBUILD variable assignments (scalar and list forms).
#[derive(Debug, Clone, Default)]
pub struct Pkgbuild {
    /// Scalar variables: pkgname, pkgver, pkgrel, pkgdesc, arch, url, ...
    pub vars: Vec<(String, String)>,
    /// List variables: depends, makedepends, optdepends, conflicts,
    /// provides, replaces, source, sha256sums, backup, options, ...
    pub lists: Vec<(String, Vec<String>)>,
}

impl Pkgbuild {
    /// First value of a scalar variable.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Entries of a list variable.
    pub fn list(&self, key: &str) -> &[String] {
        self.lists
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }

    /// Whether a list variable is present (even if empty).
    pub fn has_list(&self, key: &str) -> bool {
        self.lists.iter().any(|(k, _)| k == key)
    }
}

/// Parse the variable-assignment portion of a PKGBUILD.
///
/// Handles `key=value`, `key=(a b c)`, `key=('a' "b")`, line
/// continuations with `\`, and comments. Function bodies (`build()`,
/// `package()`, ...) are skipped entirely.
pub fn parse_pkgbuild(text: &str) -> Pkgbuild {
    let mut out = Pkgbuild::default();
    // Join continuation lines, strip comments (naive but sufficient
    // for the assignment section before the first function).
    let mut logical = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_suffix('\\')
            .map(|l| format!("{} ", l))
            .unwrap_or_else(|| line.to_string());
        logical.push_str(&line);
        logical.push('\n');
    }
    // Truncate at the first function definition — assignments end there.
    let cut = logical
        .find("() {")
        .or_else(|| logical.find("()\n{"))
        .unwrap_or(logical.len());
    let head = &logical[..cut];

    for stmt in head.split('\n') {
        let stmt = strip_comment(stmt.trim());
        if stmt.is_empty() {
            continue;
        }
        let Some(eq) = stmt.find('=') else { continue };
        let key = stmt[..eq].trim().to_string();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let mut value = stmt[eq + 1..].trim().to_string();
        if value.starts_with('(') {
            if let Some(end) = value.rfind(')') {
                value.truncate(end + 1);
            }
        }
        if value.starts_with('(') && value.ends_with(')') {
            let inner = &value[1..value.len() - 1];
            let items = split_words(inner);
            out.lists.push((key, items));
        } else {
            // strip surrounding quotes
            let v = value.trim_matches(|c| c == '"' || c == '\'').to_string();
            out.vars.push((key, v));
        }
    }
    out
}

/// Remove a trailing `#` comment outside quotes.
fn strip_comment(s: &str) -> &str {
    let mut quote = None;
    let mut cut = s.len();
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '#') if i == 0 || s.as_bytes()[i - 1].is_ascii_whitespace() => {
                cut = i;
                break;
            }
            _ => {}
        }
    }
    s[..cut].trim_end()
}

/// Split a PKGBUILD list body into words, honoring single/double quotes.
fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Lint a parsed PKGBUILD, returning diagnostics sorted by severity.
pub fn lint(pkg: &Pkgbuild) -> Vec<Diagnostic> {
    let mut d = Vec::new();
    let err = |rule: &'static str, msg: String| Diagnostic {
        severity: Severity::Error,
        rule,
        message: msg,
    };
    let warn = |rule: &'static str, msg: String| Diagnostic {
        severity: Severity::Warning,
        rule,
        message: msg,
    };

    // Required scalar fields.
    for field in ["pkgname", "pkgver", "pkgrel"] {
        if pkg.get(field).is_none() {
            d.push(err(
                "required-field",
                format!("missing required variable `{field}`"),
            ));
        }
    }
    if pkg.get("arch").is_none() && !pkg.has_list("arch") {
        d.push(err(
            "required-field",
            "missing required variable `arch`".into(),
        ));
    }

    // pkgname rules: lowercase, no spaces, valid charset.
    if let Some(name) = pkg.get("pkgname") {
        if name.is_empty() {
            d.push(err("pkgname", "pkgname is empty".into()));
        } else {
            if name != name.to_lowercase() {
                d.push(warn(
                    "pkgname",
                    format!("pkgname `{name}` should be lowercase"),
                ));
            }
            if !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "@._+-".contains(c))
            {
                d.push(err(
                    "pkgname",
                    format!("pkgname `{name}` contains invalid characters"),
                ));
            }
            if name.starts_with('-') || name.ends_with('-') {
                d.push(warn(
                    "pkgname",
                    format!("pkgname `{name}` starts/ends with `-`"),
                ));
            }
        }
    }

    // pkgver: must not contain '-', must start with alnum.
    if let Some(ver) = pkg.get("pkgver") {
        if ver.contains('-') {
            d.push(err(
                "pkgver",
                format!("pkgver `{ver}` must not contain `-` (use pkgrel for revisions)"),
            ));
        }
        if ver.is_empty()
            || !ver
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            d.push(err(
                "pkgver",
                format!("pkgver `{ver}` must start with alphanumeric"),
            ));
        }
    }

    // pkgrel: positive integer, no leading zeros.
    if let Some(rel) = pkg.get("pkgrel") {
        if rel.parse::<u32>().is_err() || rel.starts_with('0') && rel.len() > 1 {
            d.push(err(
                "pkgrel",
                format!("pkgrel `{rel}` must be a positive integer without leading zeros"),
            ));
        }
    }

    // arch: scalar `arch=x86_64` or list `arch=('x86_64' 'any')`.
    let arch_ok = pkg
        .get("arch")
        .map(|a| {
            a.split_whitespace()
                .any(|x| x == "any" || x.contains("86_64") || x.contains("aarch64"))
        })
        .unwrap_or_else(|| {
            !pkg.list("arch").is_empty()
                && pkg
                    .list("arch")
                    .iter()
                    .any(|a| a == "any" || a.contains("86_64") || a.contains("aarch64"))
        });
    if pkg.get("arch").is_some() || pkg.has_list("arch") {
        if !arch_ok {
            d.push(warn(
                "arch",
                "arch has no `x86_64`, `aarch64`, or `any` entry".into(),
            ));
        }
        if pkg.has_list("arch") && pkg.list("arch").is_empty() {
            d.push(err("arch", "arch list is empty".into()));
        }
    }

    // license: required by policy, 'custom' should have license file.
    match pkg.list("license").first() {
        None => d.push(warn("license", "missing `license` array".into())),
        Some(l) if l.eq_ignore_ascii_case("custom") => {
            d.push(warn(
                "license",
                "license=custom requires a `license` file shipped in the package".into(),
            ));
        }
        _ => {}
    }

    // source/checksum pairing: every non-SKIP source should have a sum.
    let sources = pkg.list("source");
    let sums = pkg.list("sha256sums");
    if !sources.is_empty() && sums.is_empty() {
        d.push(warn(
            "checksums",
            "source defined but no sha256sums — integrity unverifiable".into(),
        ));
    }
    if !sums.is_empty() && sums.len() != sources.len() {
        d.push(warn(
            "checksums",
            format!(
                "sha256sums has {} entries for {} sources",
                sums.len(),
                sources.len()
            ),
        ));
    }
    for (i, s) in sums.iter().enumerate() {
        if s != "SKIP" && (s.len() != 64 || !s.chars().all(|c| c.is_ascii_hexdigit())) {
            d.push(err(
                "checksums",
                format!("sha256sums[{}] `{}` is not 64 hex chars or SKIP", i, s),
            ));
        }
    }

    // http:// sources warn (https preferred).
    for s in sources {
        if s.starts_with("http://") {
            d.push(warn(
                "source",
                format!("source `{s}` uses plaintext http://"),
            ));
        }
    }

    // Dependency syntax: `name`, `name>=ver`, `name=ver`, `name<ver`,
    // epoch `name>1:2.0`. Reject spaces inside an entry and empty names.
    for list in ["depends", "makedepends", "checkdepends", "optdepends"] {
        for dep in pkg.list(list) {
            let dep = dep.split(':').next().unwrap_or(dep); // strip `: description` suffix
            let dep = dep.trim();
            if dep.is_empty() {
                d.push(err(list, format!("{list} contains an empty entry")));
                continue;
            }
            let name_end = dep.find(|c: char| "<>=!~".contains(c)).unwrap_or(dep.len());
            let name = &dep[..name_end];
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))
            {
                d.push(err(
                    list,
                    format!("{list} entry `{dep}` has invalid package name"),
                ));
            }
            // versioned dep must have an operator.
            let rest = &dep[name_end..];
            if !rest.is_empty() && !rest.starts_with(['<', '>', '=', '!']) {
                d.push(warn(
                    list,
                    format!("{list} entry `{dep}` has a version without a constraint operator"),
                ));
            }
        }
    }

    // optdepends entries should include a description after ':'.
    for dep in pkg.list("optdepends") {
        if !dep.contains(':') {
            d.push(warn(
                "optdepends",
                format!("optdepend `{dep}` lacks a `: description`"),
            ));
        }
    }

    // conflicts/provides/replaces: bare names or name=version.
    for list in ["conflicts", "provides", "replaces"] {
        for entry in pkg.list(list) {
            let name = entry.split('=').next().unwrap_or(entry);
            if name.trim().is_empty() {
                d.push(err(list, format!("{list} contains an empty entry")));
            }
        }
    }

    // options: only known values.
    const KNOWN_OPTIONS: &[&str] = &[
        "!strip",
        "!debug",
        "debug",
        "lto",
        "emptydirs",
        "zipman",
        "!zipman",
        "docs",
        "!docs",
        "staticlibs",
        "!staticlibs",
        "libtool",
        "!libtool",
        "ccache",
        "!ccache",
        "buildflags",
        "check",
        "!check",
    ];
    for opt in pkg.list("options") {
        if !KNOWN_OPTIONS.contains(&opt.as_str()) {
            d.push(warn("options", format!("unknown option `{opt}`")));
        }
    }

    // backup entries should be absolute paths.
    for b in pkg.list("backup") {
        if !b.starts_with('/') {
            d.push(warn(
                "backup",
                format!("backup entry `{b}` is not an absolute path"),
            ));
        }
    }

    d.sort_by_key(|x| x.severity);
    d
}

/// Convenience: parse and lint text in one call.
pub fn check(text: &str) -> Vec<Diagnostic> {
    lint(&parse_pkgbuild(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
pkgname=foo
pkgver=1.2.3
pkgrel=1
pkgdesc="A test package"
arch=('x86_64')
url="https://example.com"
license=('MIT')
depends=('bar>=1.0' 'baz')
makedepends=('cmake')
optdepends=('qt5: for GUI')
source=("https://example.com/foo-1.2.3.tar.gz")
sha256sums=('SKIP')
"#;

    #[test]
    fn good_pkgbuild_has_no_errors() {
        let diags = check(GOOD);
        assert!(!diags.iter().any(|d| d.severity == Severity::Error));
    }

    #[test]
    fn missing_required_fields_error() {
        let diags = check("pkgname=foo\n");
        let rules: Vec<_> = diags.iter().map(|d| d.rule).collect();
        assert!(rules.contains(&"required-field"));
    }

    #[test]
    fn bad_pkgver_with_dash() {
        let diags = check("pkgname=foo\npkgver=1.0-2\npkgrel=1\narch=('x86_64')\n");
        assert!(diags
            .iter()
            .any(|d| d.rule == "pkgver" && d.severity == Severity::Error));
    }

    #[test]
    fn uppercase_pkgname_warns() {
        let diags = check("pkgname=Foo\npkgver=1.0\npkgrel=1\narch=('x86_64')\nlicense=('MIT')\n");
        assert!(diags
            .iter()
            .any(|d| d.rule == "pkgname" && d.severity == Severity::Warning));
    }

    #[test]
    fn checksum_count_mismatch_warns() {
        let text = "pkgname=foo\npkgver=1.0\npkgrel=1\narch=('x86_64')\nlicense=('MIT')\nsource=('a.tar.gz' 'b.tar.gz')\nsha256sums=('abc')\n";
        let diags = check(text);
        assert!(diags.iter().any(|d| d.rule == "checksums"));
    }

    #[test]
    fn invalid_sha256_errors() {
        let text = "pkgname=foo\npkgver=1.0\npkgrel=1\narch=('x86_64')\nlicense=('MIT')\nsource=('a')\nsha256sums=('xyz')\n";
        let diags = check(text);
        assert!(diags
            .iter()
            .any(|d| d.rule == "checksums" && d.severity == Severity::Error));
    }

    #[test]
    fn http_source_warns() {
        let text = "pkgname=foo\npkgver=1.0\npkgrel=1\narch=('x86_64')\nlicense=('MIT')\nsource=('http://x/y.tar.gz')\nsha256sums=('SKIP')\n";
        let diags = check(text);
        assert!(diags.iter().any(|d| d.rule == "source"));
    }

    #[test]
    fn dep_with_space_in_name_errors() {
        let text = "pkgname=foo\npkgver=1.0\npkgrel=1\narch=('x86_64')\nlicense=('MIT')\ndepends=('bar >=1.0')\n";
        let diags = check(text);
        assert!(diags
            .iter()
            .any(|d| d.rule == "depends" && d.severity == Severity::Error));
    }

    #[test]
    fn optdepend_without_description_warns() {
        let text = "pkgname=foo\npkgver=1.0\npkgrel=1\narch=('x86_64')\nlicense=('MIT')\noptdepends=('qt5')\n";
        let diags = check(text);
        assert!(diags.iter().any(|d| d.rule == "optdepends"));
    }

    #[test]
    fn parse_quoted_list_and_comments() {
        let pkg = parse_pkgbuild("# comment\ndepends=('a b' \"c\") # trailing\n");
        assert_eq!(pkg.list("depends"), &["a b".to_string(), "c".to_string()]);
    }

    #[test]
    fn functions_are_not_parsed_as_vars() {
        let pkg = parse_pkgbuild("pkgname=foo\nbuild() {\n  pkgver=hack\n}\n");
        assert_eq!(pkg.get("pkgver"), None);
        assert_eq!(pkg.vars.iter().filter(|(k, _)| k == "pkgver").count(), 0);
    }
}
