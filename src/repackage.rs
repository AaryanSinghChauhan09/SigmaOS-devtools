//! `pkgctl repackage` equivalent: rebuild a `.pkg.tar.*` archive from
//! an installed package's localdb record and on-disk files.
//!
//! Reads `<localdb>/<pkg>/desc` + `files`, materialises the payload
//! under a staging dir, writes `.PKGINFO`, and packs with
//! `tar | zstd` (same toolchain as the repo scripts).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::DevtoolsError;

/// Parsed localdb `desc` fields needed to regenerate `.PKGINFO`.
#[derive(Debug, Clone)]
pub struct InstalledPkg {
    /// Package name (`%NAME%`).
    pub name: String,
    /// Full version string incl. pkgrel (`%VERSION%`, e.g. `1.0-1`).
    pub version: String,
    /// Architecture (`%ARCH%`).
    pub arch: String,
    /// Description (`%DESC%`).
    pub description: String,
    /// Project URL (`%URL%`).
    pub url: String,
    /// License list (`%LICENSE%` lines).
    pub licenses: Vec<String>,
    /// Dependency specs (`%DEPENDS%` lines).
    pub depends: Vec<String>,
    /// Optional dependency specs (`%OPTDEPENDS%` lines).
    pub opt_depends: Vec<String>,
    /// Installed size bytes (`%ISIZE%`).
    pub installed_size: u64,
}

/// Parse a pacman localdb `desc` file (`%FIELD%` section format).
pub fn parse_localdb_desc(text: &str) -> Option<InstalledPkg> {
    // Collect %TAG% -> raw body pairs first.
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut cur_tag: Option<String> = None;
    let mut cur_val = String::new();
    for line in text.lines() {
        if line.starts_with('%') && line.ends_with('%') && line.len() > 2 {
            if let Some(t) = cur_tag.take() {
                pairs.push((t, cur_val.trim_end().to_string()));
            }
            cur_tag = Some(line[1..line.len() - 1].to_string());
            cur_val.clear();
        } else if cur_tag.is_some() {
            cur_val.push_str(line);
            cur_val.push('\n');
        }
    }
    if let Some(t) = cur_tag.take() {
        pairs.push((t, cur_val.trim_end().to_string()));
    }

    let get = |key: &str| -> Option<&str> {
        pairs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    };
    let get_list = |key: &str| -> Vec<String> {
        get(key)
            .map(|v| {
                v.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    let name = get("NAME")?.to_string();
    let version = get("VERSION")?.to_string();
    let arch = get("ARCH").unwrap_or("any").to_string();
    Some(InstalledPkg {
        name,
        version,
        arch,
        description: get("DESC").unwrap_or("").to_string(),
        url: get("URL").unwrap_or("").to_string(),
        licenses: get_list("LICENSE"),
        depends: get_list("DEPENDS"),
        opt_depends: get_list("OPTDEPENDS"),
        installed_size: get("ISIZE").and_then(|v| v.parse().ok()).unwrap_or(0),
    })
}

/// Render `.PKGINFO` content for the package.
pub fn render_pkginfo(pkg: &InstalledPkg) -> String {
    let mut out = String::new();
    out.push_str(&format!("pkgname = {}\n", pkg.name));
    out.push_str(&format!("pkgver = {}\n", pkg.version));
    if !pkg.description.is_empty() {
        out.push_str(&format!("pkgdesc = {}\n", pkg.description));
    }
    if !pkg.url.is_empty() {
        out.push_str(&format!("url = {}\n", pkg.url));
    }
    out.push_str(&format!("builddate = {}\n", unix_now()));
    out.push_str("packager = SigmaOS repackage\n");
    out.push_str(&format!("size = {}\n", pkg.installed_size));
    out.push_str(&format!("arch = {}\n", pkg.arch));
    for l in &pkg.licenses {
        out.push_str(&format!("license = {}\n", l));
    }
    for d in &pkg.depends {
        out.push_str(&format!("depend = {}\n", d));
    }
    for d in &pkg.opt_depends {
        out.push_str(&format!("optdepend = {}\n", d));
    }
    out
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Load an installed package's localdb record and payload file list.
pub fn load_installed(
    localdb: &Path,
    pkg: &str,
) -> Result<(InstalledPkg, Vec<PathBuf>), DevtoolsError> {
    let dir = localdb.join(pkg);
    let desc = fs::read_to_string(dir.join("desc")).map_err(|e| {
        DevtoolsError::Other(format!("cannot read {}: {e}", dir.join("desc").display()))
    })?;
    let info = parse_localdb_desc(&desc)
        .ok_or_else(|| DevtoolsError::Other(format!("{}: unparseable desc", dir.display())))?;
    let files = payload_files(localdb, pkg)?;
    Ok((info, files))
}

/// Read the `files` list for an installed package.
pub fn payload_files(localdb: &Path, pkg: &str) -> Result<Vec<PathBuf>, DevtoolsError> {
    let text = fs::read_to_string(localdb.join(pkg).join("files")).map_err(|e| {
        DevtoolsError::Other(format!(
            "cannot read {}: {e}",
            localdb.join(pkg).join("files").display()
        ))
    })?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        // Localdb paths may carry a leading `/`; strip it so they
        // stay relative to the payload root.
        .map(|l| PathBuf::from(l.trim_start_matches('/')))
        .collect())
}

/// Repackage `pkg` into `<out_dir>/<name>-<version>-<arch>.pkg.tar.zst`.
///
/// `root` is the filesystem root the payload paths are relative to
/// (normally `/`). `localdb` defaults to the SigmaOS pacman localdb.
pub fn repackage(
    pkg: &str,
    root: &Path,
    localdb: &Path,
    out_dir: &Path,
) -> Result<PathBuf, DevtoolsError> {
    let (info, files) = load_installed(localdb, pkg)?;
    if files.is_empty() {
        return Err(DevtoolsError::Other(format!("{pkg}: no files recorded")));
    }

    let staging = out_dir.join(format!(".repackage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)
        .map_err(|e| DevtoolsError::Other(format!("cannot create {}: {e}", staging.display())))?;
    let result = repackage_inner(&info, &files, root, &staging, out_dir);
    let _ = fs::remove_dir_all(&staging);
    result
}

fn repackage_inner(
    info: &InstalledPkg,
    files: &[PathBuf],
    root: &Path,
    staging: &Path,
    out_dir: &Path,
) -> Result<PathBuf, DevtoolsError> {
    fs::write(staging.join(".PKGINFO"), render_pkginfo(info))
        .map_err(|e| DevtoolsError::Other(format!("cannot write .PKGINFO: {e}")))?;

    // Materialise payload preserving relative layout.
    for rel in files {
        let src = root.join(rel);
        let dst = staging.join(rel);
        let Some(parent) = dst.parent() else {
            continue;
        };
        fs::create_dir_all(parent).map_err(|e| {
            DevtoolsError::Other(format!("cannot create {}: {e}", parent.display()))
        })?;
        if src.is_dir() {
            continue; // dirs are implied by their files
        }
        fs::copy(&src, &dst)
            .map_err(|e| DevtoolsError::Other(format!("cannot copy {}: {e}", src.display())))?;
        // Preserve the mode so scripts stay executable.
        #[cfg(unix)]
        if let Ok(meta) = fs::metadata(&src) {
            let _ = fs::set_permissions(&dst, meta.permissions());
        }
    }

    let out_name = format!("{}-{}-{}.pkg.tar.zst", info.name, info.version, info.arch);
    let out_path = out_dir.join(&out_name);
    let tar_path = out_dir.join(format!(".{}.tar", out_name));

    let status = Command::new("tar")
        .args(["-cf"])
        .arg(&tar_path)
        .arg("-C")
        .arg(staging)
        .arg(".")
        .status()
        .map_err(|e| DevtoolsError::Other(format!("tar failed: {e}")))?;
    if !status.success() {
        return Err(DevtoolsError::Other("tar failed".into()));
    }
    let status = Command::new("zstd")
        .args(["-q", "-f", "-o"])
        .arg(&out_path)
        .arg(&tar_path)
        .status()
        .map_err(|e| DevtoolsError::Other(format!("zstd failed: {e}")))?;
    let _ = fs::remove_file(&tar_path);
    if !status.success() {
        return Err(DevtoolsError::Other("zstd failed".into()));
    }
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: &str = "%NAME%\nfoo\n%VERSION%\n1.2-3\n%ARCH%\nx86_64\n%DESC%\nA foo\n%URL%\nhttps://example.com\n%LICENSE%\nMIT\nGPL\n%DEPENDS%\nbar>=1\nbaz\n%OPTDEPENDS%\nqux: for extra\n%ISIZE%\n1234\n";

    #[test]
    fn test_parse_localdb_desc() {
        let p = parse_localdb_desc(DESC).unwrap();
        assert_eq!(p.name, "foo");
        assert_eq!(p.version, "1.2-3");
        assert_eq!(p.arch, "x86_64");
        assert_eq!(p.description, "A foo");
        assert_eq!(p.licenses, vec!["MIT", "GPL"]);
        assert_eq!(p.depends, vec!["bar>=1", "baz"]);
        assert_eq!(p.opt_depends, vec!["qux: for extra"]);
        assert_eq!(p.installed_size, 1234);
    }

    #[test]
    fn test_parse_localdb_desc_rejects_empty() {
        assert!(parse_localdb_desc("garbage\n").is_none());
    }

    #[test]
    fn test_render_pkginfo_roundtrip_fields() {
        let p = parse_localdb_desc(DESC).unwrap();
        let text = render_pkginfo(&p);
        assert!(text.contains("pkgname = foo"));
        assert!(text.contains("pkgver = 1.2-3"));
        assert!(text.contains("depend = bar>=1"));
        assert!(text.contains("license = MIT"));
        assert!(text.contains("arch = x86_64"));
    }

    #[test]
    fn test_repackage_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let localdb = tmp.path().join("local");
        let out = tmp.path().join("out");
        fs::create_dir_all(root.join("usr/bin")).unwrap();
        fs::create_dir_all(localdb.join("foo")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(root.join("usr/bin/foo"), "#!/bin/sh\necho foo\n").unwrap();
        fs::write(localdb.join("foo/desc"), DESC).unwrap();
        fs::write(localdb.join("foo/files"), "/usr/bin/foo\n").unwrap();

        let archive = repackage("foo", &root, &localdb, &out).unwrap();
        assert!(archive.exists());
        assert_eq!(archive.file_name().unwrap(), "foo-1.2-3-x86_64.pkg.tar.zst");

        // Verify .PKGINFO inside the archive.
        let listing = Command::new("tar")
            .args(["-tf"])
            .arg(&archive)
            .output()
            .unwrap();
        // zstd-compressed tar isn't listable by tar directly; use zstd -d.
        let _ = listing;
        let plain = tmp.path().join("plain.tar");
        let st = Command::new("zstd")
            .args(["-d", "-q", "-f", "-o"])
            .arg(&plain)
            .arg(&archive)
            .status()
            .unwrap();
        assert!(st.success());
        let out_txt = Command::new("tar")
            .args(["-xOf"])
            .arg(&plain)
            .arg("./.PKGINFO")
            .output()
            .unwrap();
        let pkginfo = String::from_utf8_lossy(&out_txt.stdout);
        assert!(pkginfo.contains("pkgname = foo"));
        assert!(pkginfo.contains("pkgver = 1.2-3"));
    }
}
