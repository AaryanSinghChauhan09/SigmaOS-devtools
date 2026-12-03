//! arch-signoff model — package signoff tracking.
//!
//! Upstream `arch-signoff` records "I have built and tested this package
//! for this architecture" entries per packager, and `devtools` uses
//! them to decide when a package is ready to move from [testing] to
//! [extra]. This module models signoff files: one file per package,
//! one line per `arch builder` pair, stored in a directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A single signoff entry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Signoff {
    /// Target architecture (`x86_64`, `aarch64`, ...).
    pub arch: String,
    /// Packager/builder identity.
    pub builder: String,
}

/// Signoff state for one package.
#[derive(Debug, Clone, Default)]
pub struct PackageSignoffs {
    /// All recorded signoffs, sorted.
    pub signoffs: Vec<Signoff>,
}

impl PackageSignoffs {
    /// Number of distinct builders who signed off for `arch`.
    pub fn count_for_arch(&self, arch: &str) -> usize {
        self.signoffs
            .iter()
            .filter(|s| s.arch == arch)
            .map(|s| &s.builder)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    /// Whether `builder` already signed off for `arch`.
    pub fn has(&self, arch: &str, builder: &str) -> bool {
        self.signoffs
            .iter()
            .any(|s| s.arch == arch && s.builder == builder)
    }

    /// Add a signoff; returns false if it already existed.
    pub fn add(&mut self, arch: &str, builder: &str) -> bool {
        let s = Signoff {
            arch: arch.to_string(),
            builder: builder.to_string(),
        };
        if self.signoffs.contains(&s) {
            return false;
        }
        self.signoffs.push(s);
        self.signoffs.sort();
        true
    }
}

/// Directory-backed signoff store.
#[derive(Debug, Clone)]
pub struct SignoffStore {
    /// Root directory; each package has `<pkgname>` file.
    pub dir: PathBuf,
}

impl SignoffStore {
    /// Open (or conceptually open) a store at `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path_for(&self, pkg: &str) -> PathBuf {
        self.dir.join(pkg)
    }

    /// Load signoffs for a package; missing file → empty set.
    pub fn load(&self, pkg: &str) -> std::io::Result<PackageSignoffs> {
        let mut out = PackageSignoffs::default();
        let path = self.path_for(pkg);
        if !path.exists() {
            return Ok(out);
        }
        for line in std::fs::read_to_string(path)?.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // Format: `<arch> <builder>` — builder may contain spaces? No:
            // upstream uses `arch<TAB>builder`; accept any whitespace split
            // into exactly two fields, builder = rest of line trimmed.
            let mut parts = line.splitn(2, char::is_whitespace);
            if let (Some(arch), Some(builder)) = (parts.next(), parts.next()) {
                let builder = builder.trim();
                if !arch.is_empty() && !builder.is_empty() {
                    out.add(arch, builder);
                }
            }
        }
        Ok(out)
    }

    /// Record a signoff for `pkg`, creating the file if needed.
    /// Returns false when the identical entry already existed.
    pub fn sign(&self, pkg: &str, arch: &str, builder: &str) -> std::io::Result<bool> {
        let mut state = self.load(pkg)?;
        if !state.add(arch, builder) {
            return Ok(false);
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut text = String::new();
        for s in &state.signoffs {
            text.push_str(&format!("{} {}\n", s.arch, s.builder));
        }
        std::fs::write(self.path_for(pkg), text)?;
        Ok(true)
    }

    /// All packages with at least one signoff.
    pub fn packages(&self) -> std::io::Result<Vec<String>> {
        let mut out = Vec::new();
        if self.dir.is_dir() {
            for e in std::fs::read_dir(&self.dir)? {
                let e = e?;
                if e.file_type()?.is_file() {
                    out.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Signoff matrix: package → arch → builders.
    pub fn matrix(&self) -> std::io::Result<BTreeMap<String, BTreeMap<String, Vec<String>>>> {
        let mut out = BTreeMap::new();
        for pkg in self.packages()? {
            let state = self.load(&pkg)?;
            let mut arches: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for s in state.signoffs {
                arches.entry(s.arch).or_default().push(s.builder);
            }
            out.insert(pkg, arches);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_load_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SignoffStore::new(tmp.path());
        assert!(store.sign("foo", "x86_64", "alice").unwrap());
        assert!(store.sign("foo", "x86_64", "bob").unwrap());
        assert!(store.sign("foo", "aarch64", "alice").unwrap());
        // duplicate rejected
        assert!(!store.sign("foo", "x86_64", "alice").unwrap());

        let state = store.load("foo").unwrap();
        assert_eq!(state.count_for_arch("x86_64"), 2);
        assert_eq!(state.count_for_arch("aarch64"), 1);
        assert!(state.has("x86_64", "bob"));
    }

    #[test]
    fn missing_package_loads_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SignoffStore::new(tmp.path());
        assert!(store.load("nope").unwrap().signoffs.is_empty());
    }

    #[test]
    fn matrix_groups_by_arch() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SignoffStore::new(tmp.path());
        store.sign("foo", "x86_64", "alice").unwrap();
        store.sign("foo", "aarch64", "bob").unwrap();
        store.sign("bar", "x86_64", "carol").unwrap();

        let m = store.matrix().unwrap();
        assert_eq!(m["foo"]["x86_64"], vec!["alice"]);
        assert_eq!(m["foo"]["aarch64"], vec!["bob"]);
        assert_eq!(m["bar"]["x86_64"], vec!["carol"]);
    }

    #[test]
    fn comments_and_blank_lines_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path()).unwrap();
        std::fs::write(tmp.path().join("foo"), "# header\n\nx86_64 alice\n").unwrap();
        let store = SignoffStore::new(tmp.path());
        let state = store.load("foo").unwrap();
        assert_eq!(state.signoffs.len(), 1);
        assert_eq!(state.signoffs[0].builder, "alice");
    }
}
