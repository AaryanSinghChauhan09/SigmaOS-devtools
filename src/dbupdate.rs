//! Repo database update model — db-update / dbscripts semantics.
//!
//! Upstream `db-update` regenerates repo .db files from staged packages
//! and moves packages into the repo tree. This port plans the update:
//! which packages enter/leave each repo and the generated artifacts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::DevtoolsError;

/// A repository name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RepoName {
    /// Core.
    Core,
    /// Extra.
    Extra,
    /// Multilib.
    Multilib,
    /// Testing.
    Testing,
    /// Custom repo.
    Custom(&'static str),
}

impl RepoName {
    /// Repo db filename (e.g. `core.db`).
    pub fn db_file(&self) -> String {
        match self {
            Self::Core => "core.db".into(),
            Self::Extra => "extra.db".into(),
            Self::Multilib => "multilib.db".into(),
            Self::Testing => "testing.db".into(),
            Self::Custom(n) => format!("{n}.db"),
        }
    }
}

/// A package entering/leaving a repo.
#[derive(Debug, Clone)]
pub struct RepoPackage {
    /// Package filename.
    pub filename: String,
    /// Package name.
    pub name: String,
    /// Version.
    pub version: String,
}

/// A db-update plan for one repo.
#[derive(Debug)]
pub struct DbUpdatePlan {
    /// Repo.
    pub repo: RepoName,
    /// Packages to add/update.
    pub added: Vec<RepoPackage>,
    /// Packages to remove.
    pub removed: Vec<RepoPackage>,
    /// Output db files to regenerate.
    pub outputs: Vec<String>,
    /// Summary.
    pub summary: String,
}

/// Plan a db-update for repos given staged vs current package sets.
pub fn plan_db_update(
    repo: RepoName,
    staged: &[RepoPackage],
    current: &[RepoPackage],
) -> DbUpdatePlan {
    let staged_names: std::collections::BTreeSet<_> =
        staged.iter().map(|p| p.filename.clone()).collect();
    let current_names: std::collections::BTreeSet<_> =
        current.iter().map(|p| p.filename.clone()).collect();
    let added: Vec<_> = staged
        .iter()
        .filter(|p| !current_names.contains(&p.filename))
        .cloned()
        .collect();
    let removed: Vec<_> = current
        .iter()
        .filter(|p| !staged_names.contains(&p.filename))
        .cloned()
        .collect();
    let outputs = vec![repo.db_file(), format!("{}.files", repo.db_file())];
    let summary = format!(
        "{}: +{} added, -{} removed → {}",
        match repo {
            RepoName::Core => "core",
            RepoName::Extra => "extra",
            RepoName::Multilib => "multilib",
            RepoName::Testing => "testing",
            RepoName::Custom(n) => n,
        },
        added.len(),
        removed.len(),
        outputs.join(", ")
    );
    DbUpdatePlan {
        repo,
        added,
        removed,
        outputs,
        summary,
    }
}

// ── Real repo.db rebuild (pkgctl db-update) ────────────────────────────────

/// `.PKGINFO` (`key = value`) → sync-db `desc` (`%FIELD%` sections).
/// Mirrors the conversion used by `sigmaos-repo-add`.
pub fn pkginfo_to_desc(pkginfo: &str) -> String {
    const LIST_KEYS: &[&str] = &[
        "depend",
        "optdepend",
        "makedepend",
        "checkdepend",
        "conflict",
        "provides",
        "replaces",
        "backup",
        "group",
        "license",
        "arch",
    ];
    let mut scalars: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut lists: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();

    for raw in pkginfo.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if LIST_KEYS.contains(&key.as_str()) {
            lists.entry(key).or_default().push(val.to_string());
        } else {
            scalars.insert(key, val.to_string());
        }
    }

    let mut out = String::new();
    let mut emit_scalar = |tag: &str, key: &str, out: &mut String| {
        if let Some(v) = scalars.get(key) {
            if !v.is_empty() {
                out.push_str(&format!("%{tag}%\n{v}\n"));
            }
        }
    };
    emit_scalar("NAME", "pkgname", &mut out);
    emit_scalar("BASE", "pkgbase", &mut out);
    emit_scalar("VERSION", "pkgver", &mut out);
    emit_scalar("DESC", "pkgdesc", &mut out);
    emit_scalar("URL", "url", &mut out);
    emit_scalar("BUILDDATE", "builddate", &mut out);
    emit_scalar("PACKAGER", "packager", &mut out);
    emit_scalar("SIZE", "size", &mut out);
    if let Some(e) = scalars.get("epoch") {
        if e != "0" && !e.is_empty() {
            out.push_str(&format!("%EPOCH%\n{e}\n"));
        }
    }
    for (key, tag) in [
        ("arch", "ARCH"),
        ("license", "LICENSE"),
        ("replaces", "REPLACES"),
        ("group", "GROUPS"),
        ("conflict", "CONFLICTS"),
        ("depend", "DEPENDS"),
        ("optdepend", "OPTDEPENDS"),
        ("provides", "PROVIDES"),
        ("makedepend", "MAKEDEPENDS"),
        ("checkdepend", "CHECKDEPENDS"),
        ("backup", "BACKUP"),
    ] {
        if let Some(items) = lists.get(key) {
            if !items.is_empty() {
                out.push_str(&format!("%{tag}%\n"));
                for i in items {
                    out.push_str(i);
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// Decompress a `.pkg.tar.*` archive to a plain tar path.
fn decompress_pkg(archive: &Path, tmp: &Path) -> Result<PathBuf, DevtoolsError> {
    let tar_path = tmp.join("pkg.tar");
    let out = Command::new("sh")
        .arg("-c")
        .arg(
            "case \"$1\" in \
             *.zst) zstd -dc \"$1\" ;; \
             *.gz|*.gzip) gzip -dc \"$1\" ;; \
             *.xz) xz -dc \"$1\" ;; \
             *.bz2) bzip2 -dc \"$1\" ;; \
             *) cat \"$1\" ;; esac > \"$2\"",
        )
        .arg("sh")
        .arg(archive)
        .arg(&tar_path)
        .output()
        .map_err(|e| DevtoolsError::Other(format!("decompress failed: {e}")))?;
    if !out.status.success() {
        return Err(DevtoolsError::Other(format!(
            "decompress {} failed: {}",
            archive.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(tar_path)
}

/// Extract `.PKGINFO` text from a package archive.
pub fn extract_pkginfo(archive: &Path) -> Result<String, DevtoolsError> {
    let tmp = tempfile::tempdir()?;
    let tar_path = decompress_pkg(archive, tmp.path())?;
    // Locate the .PKGINFO member — archives may store it as
    // `.PKGINFO` or `./.PKGINFO` depending on how they were packed.
    let list = Command::new("tar")
        .args(["-tf"])
        .arg(&tar_path)
        .output()
        .map_err(|e| DevtoolsError::Other(format!("tar failed: {e}")))?;
    let member = String::from_utf8_lossy(&list.stdout)
        .lines()
        .map(str::trim)
        .find(|l| l.ends_with("/.PKGINFO") || *l == ".PKGINFO")
        .map(str::to_string)
        .ok_or_else(|| DevtoolsError::Other(format!("{}: no .PKGINFO", archive.display())))?;
    let out = Command::new("tar")
        .args(["-xOf"])
        .arg(&tar_path)
        .arg(&member)
        .output()
        .map_err(|e| DevtoolsError::Other(format!("tar failed: {e}")))?;
    if !out.status.success() {
        return Err(DevtoolsError::Other(format!(
            "{}: cannot read {}",
            archive.display(),
            member
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Rebuild `repo.db.tar.gz` in `repo_dir` from all `*.pkg.tar.*`
/// archives present (pkgctl `db-update` semantics).
///
/// Returns the number of packages written to the db.
pub fn rebuild_repo_db(repo_dir: &Path) -> Result<usize, DevtoolsError> {
    let mut archives: Vec<PathBuf> = fs::read_dir(repo_dir)
        .map_err(|e| DevtoolsError::Other(format!("cannot read {}: {e}", repo_dir.display())))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".pkg.tar."))
        })
        .collect();
    archives.sort();

    let staging = tempfile::tempdir()?;
    let mut count = 0usize;
    for archive in &archives {
        let pkginfo = match extract_pkginfo(archive) {
            Ok(t) => t,
            Err(_) => continue, // skip packages without .PKGINFO
        };
        let desc = pkginfo_to_desc(&pkginfo);
        let name = desc_name(&desc).unwrap_or_else(|| {
            archive
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
        let dir = staging.path().join(&name);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("desc"), desc)?;
        count += 1;
    }
    if count == 0 {
        return Err(DevtoolsError::Other(format!(
            "{}: no packages with .PKGINFO found",
            repo_dir.display()
        )));
    }

    let dbfile = repo_dir.join("repo.db.tar.gz");
    let status = Command::new("tar")
        .args(["-czf"])
        .arg(&dbfile)
        .arg("-C")
        .arg(staging.path())
        .arg(".")
        .status()?;
    if !status.success() {
        return Err(DevtoolsError::Other("tar failed".into()));
    }
    Ok(count)
}

/// Extract `%NAME%` from a desc-format string.
fn desc_name(desc: &str) -> Option<String> {
    let mut lines = desc.lines();
    while let Some(l) = lines.next() {
        if l == "%NAME%" {
            return lines.next().map(str::to_string);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str) -> RepoPackage {
        RepoPackage {
            filename: format!("{name}-1.0-1-x86_64.pkg.tar.zst"),
            name: name.into(),
            version: "1.0-1".into(),
        }
    }

    #[test]
    fn test_diff() {
        let staged = vec![pkg("a"), pkg("b")];
        let current = vec![pkg("a"), pkg("c")];
        let plan = plan_db_update(RepoName::Extra, &staged, &current);
        assert_eq!(plan.added.len(), 1); // b
        assert_eq!(plan.removed.len(), 1); // c
        assert_eq!(plan.outputs[0], "extra.db");
    }

    #[test]
    fn test_repo_db_names() {
        assert_eq!(RepoName::Core.db_file(), "core.db");
        assert_eq!(RepoName::Multilib.db_file(), "multilib.db");
    }

    #[test]
    fn test_pkginfo_to_desc() {
        let desc = pkginfo_to_desc(
            "pkgname = foo\npkgver = 1.0-1\npkgdesc = test\narch = x86_64\ndepend = bar\ndepend = baz\nlicense = MIT\n",
        );
        assert!(desc.contains("%NAME%\nfoo\n"));
        assert!(desc.contains("%VERSION%\n1.0-1\n"));
        assert!(desc.contains("%DEPENDS%\nbar\nbaz\n"));
        assert!(desc.contains("%LICENSE%\nMIT\n"));
    }

    #[test]
    fn test_rebuild_repo_db_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        // Build a minimal .pkg.tar.gz with .PKGINFO.
        let pkgroot = tmp.path().join("pkgroot");
        fs::create_dir_all(&pkgroot).unwrap();
        fs::write(
            pkgroot.join(".PKGINFO"),
            "pkgname = foo\npkgver = 1.0-1\narch = x86_64\ndesc = test pkg\n",
        )
        .unwrap();
        let tarpath = tmp.path().join("pkg.tar");
        assert!(Command::new("tar")
            .args(["-cf"])
            .arg(&tarpath)
            .arg("-C")
            .arg(&pkgroot)
            .arg(".")
            .status()
            .unwrap()
            .success());
        let archive = repo.join("foo-1.0-1-x86_64.pkg.tar.gz");
        let gz = Command::new("gzip")
            .args(["-c"])
            .arg(&tarpath)
            .output()
            .unwrap();
        fs::write(&archive, &gz.stdout).unwrap();

        let n = rebuild_repo_db(repo).unwrap();
        assert_eq!(n, 1);
        assert!(repo.join("repo.db.tar.gz").exists());

        // Inspect the db: extract foo/desc and check %NAME%.
        let dbtar = tmp.path().join("db.tar");
        let bytes = Command::new("gzip")
            .args(["-dc"])
            .arg(repo.join("repo.db.tar.gz"))
            .output()
            .unwrap()
            .stdout;
        fs::write(&dbtar, bytes).unwrap();
        let desc = Command::new("tar")
            .args(["-xOf"])
            .arg(&dbtar)
            .arg("./foo/desc")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&desc.stdout);
        assert!(text.contains("%NAME%\nfoo\n"), "desc was: {text}");
    }
}
