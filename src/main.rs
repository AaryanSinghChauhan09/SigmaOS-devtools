#![forbid(unsafe_code)]

//! devtools — SigmaOS developer tools CLI.
//!
//! Commands:
//!   checkpkg <PKGBUILD>                    lint a PKGBUILD
//!   signoff <dir> list|sign|matrix ...     arch-signoff store ops
//!   commit <PKGBUILD> <repo> <msg> [--signoff] [--push]  commitpkg
//!   chroot [chroot build-dir ...]        makechrootpkg build (delegates to sigmaos-makechrootpkg)
//!   dbupdate                                db-update plan

use sigmaos_devtools::{
    lint, parse_pkgbuild, plan_chroot_build, plan_db_update, signoff::SignoffStore, ChrootSpec,
    RepoName, RepoPackage, Severity,
};
use std::process::ExitCode;

fn usage() -> ! {
    eprintln!("usage: devtools <command> [args]");
    eprintln!("  checkpkg <PKGBUILD>");
    eprintln!("  repocheck <dir>");
    eprintln!("  repackage <pkg> [--root <dir>] [--localdb <dir>] [--out <dir>]");
    eprintln!("  signoff <dir> list");
    eprintln!("  signoff <dir> sign <pkg> <arch> <builder>");
    eprintln!("  signoff <dir> matrix");
    eprintln!("  commit <PKGBUILD> <repo> <message> [--signoff] [--push]");
    eprintln!("  chroot");
    eprintln!("  dbupdate [repo-dir]   rebuild repo.db.tar.gz (pkgctl db-update)");
    std::process::exit(2);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        usage();
    };
    let rest = &args[1..];

    match cmd {
        "checkpkg" => {
            if rest.len() != 1 {
                usage();
            }
            ExitCode::from(lint_path(std::path::Path::new(&rest[0])) as u8)
        }
        "repocheck" => {
            // repocheck <dir>: lint every PKGBUILD under <dir>.
            if rest.len() != 1 {
                usage();
            }
            let root = std::path::Path::new(&rest[0]);
            let mut files = Vec::new();
            collect_pkgbuilds(root, &mut files);
            if files.is_empty() {
                eprintln!("repocheck: no PKGBUILD files under {}", root.display());
                return ExitCode::FAILURE;
            }
            files.sort();
            let mut total_errors = 0usize;
            let mut total_diags = 0usize;
            for f in &files {
                let (errors, diags) = lint_file(f);
                total_errors += errors;
                total_diags += diags;
                println!("{}: {} diagnostics ({} errors)", f.display(), diags, errors);
            }
            println!(
                "{} PKGBUILDs checked: {} diagnostics, {} errors",
                files.len(),
                total_diags,
                total_errors
            );
            if total_errors > 0 {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        "repackage" => {
            // repackage <pkg> [--root <dir>] [--localdb <dir>] [--out <dir>]
            let mut pkg: Option<String> = None;
            let mut root = std::path::PathBuf::from("/");
            let mut localdb = std::path::PathBuf::from("/var/lib/sigmaos/pacman/local");
            let mut out = std::path::PathBuf::from(".");
            let mut i = 0;
            while i < rest.len() {
                let flag_val = |i: usize| -> &str {
                    rest.get(i).map(|s| s.as_str()).unwrap_or_else(|| usage())
                };
                match rest[i].as_str() {
                    "--root" => {
                        i += 1;
                        root = std::path::PathBuf::from(flag_val(i));
                    }
                    "--localdb" => {
                        i += 1;
                        localdb = std::path::PathBuf::from(flag_val(i));
                    }
                    "--out" => {
                        i += 1;
                        out = std::path::PathBuf::from(flag_val(i));
                    }
                    p => pkg = Some(p.to_string()),
                }
                i += 1;
            }
            let Some(pkg) = pkg else {
                usage();
            };
            match sigmaos_devtools::repackage(&pkg, &root, &localdb, &out) {
                Ok(path) => {
                    println!("Repackaged {} → {}", pkg, path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("repackage: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "signoff" => {
            if rest.len() < 2 {
                usage();
            }
            let store = SignoffStore::new(&rest[0]);
            match rest[1].as_str() {
                "list" => match store.packages() {
                    Ok(pkgs) => {
                        for p in pkgs {
                            println!("{p}");
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("signoff list failed: {e}");
                        ExitCode::FAILURE
                    }
                },
                "sign" => {
                    if rest.len() != 5 {
                        usage();
                    }
                    match store.sign(&rest[2], &rest[3], &rest[4]) {
                        Ok(true) => {
                            println!("signoff recorded: {} {} {}", rest[2], rest[3], rest[4]);
                            ExitCode::SUCCESS
                        }
                        Ok(false) => {
                            println!("signoff already present");
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("signoff failed: {e}");
                            ExitCode::FAILURE
                        }
                    }
                }
                "matrix" => match store.matrix() {
                    Ok(m) => {
                        for (pkg, arches) in &m {
                            for (arch, builders) in arches {
                                println!("{pkg} {arch}: {}", builders.join(", "));
                            }
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("signoff matrix failed: {e}");
                        ExitCode::FAILURE
                    }
                },
                other => {
                    eprintln!("unknown signoff subcommand: {other}");
                    usage();
                }
            }
        }
        "commit" => {
            // commit <PKGBUILD> <repo> <msg> [--signoff] [--push]
            if rest.len() < 3 {
                usage();
            }
            let signoff = rest.iter().any(|a| a == "--signoff");
            let push = rest.iter().any(|a| a == "--push");
            match execute_commit(&rest[0], &rest[1], &rest[2], signoff, push) {
                Ok(msg) => {
                    println!("{msg}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("commit: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "chroot" => {
            // With args, delegate to the makechrootpkg binary when it is
            // on PATH (upstream `devtools` chrootbuild semantics).
            if !rest.is_empty() {
                if let Ok(path) = std::env::var("PATH") {
                    for dir in std::env::split_paths(&path) {
                        let cand = dir.join("sigmaos-makechrootpkg");
                        if cand.is_file() {
                            let status = std::process::Command::new(&cand).args(rest).status();
                            return match status {
                                Ok(s) if s.success() => ExitCode::SUCCESS,
                                _ => ExitCode::FAILURE,
                            };
                        }
                    }
                }
                eprintln!("devtools: sigmaos-makechrootpkg not found on PATH");
                return ExitCode::FAILURE;
            }
            let plan = match plan_chroot_build(&ChrootSpec::default()) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            println!("{}\nsteps: {:?}", plan.summary, plan.steps);
            ExitCode::SUCCESS
        }
        "dbupdate" => {
            if let Some(dir) = rest.first() {
                // Real mode: rebuild repo.db.tar.gz from staged packages.
                match sigmaos_devtools::rebuild_repo_db(std::path::Path::new(dir)) {
                    Ok(n) => {
                        println!("repo.db.tar.gz rebuilt: {} package(s)", n);
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("dbupdate: {e}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                let staged = vec![RepoPackage {
                    filename: "foo-1.0-1-x86_64.pkg.tar.zst".into(),
                    name: "foo".into(),
                    version: "1.0-1".into(),
                }];
                let plan = plan_db_update(RepoName::Extra, &staged, &[]);
                println!("{}\noutputs: {:?}", plan.summary, plan.outputs);
                ExitCode::SUCCESS
            }
        }
        _ => usage(),
    }
}

/// Lint a PKGBUILD file; prints diagnostics. Returns 0/1 for exit code.
fn lint_path(path: &std::path::Path) -> u8 {
    let (errors, diags) = lint_file(path);
    println!("{} diagnostics ({} errors)", diags, errors);
    u8::from(errors > 0)
}

/// Lint a single PKGBUILD; returns (errors, total diagnostics).
fn lint_file(path: &std::path::Path) -> (usize, usize) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", path.display());
            return (1, 0);
        }
    };
    // Parse once for structured diagnostics via lint(), which
    // shares the checkpkg rules.
    let pkg = parse_pkgbuild(&text);
    let diags = lint(&pkg);
    let mut errors = 0usize;
    for d in &diags {
        if d.severity == Severity::Error {
            errors += 1;
        }
        println!("{:?} {}: {}", d.severity, d.rule, d.message);
    }
    (errors, diags.len())
}

/// Recursively collect files named `PKGBUILD` under `dir`,
/// skipping VCS/build dirs.
fn collect_pkgbuilds(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if !matches!(name.as_ref(), ".git" | "target" | "src" | "pkg") {
                collect_pkgbuilds(&path, out);
            }
        } else if name == "PKGBUILD" {
            out.push(path);
        }
    }
}

/// Run the commitpkg workflow for real: lint → git add/commit →
/// optional signoff → optional push. Does not build the source
/// package (upstream `makepkg --source` is left to the caller).
fn execute_commit(
    pkgbuild: &str,
    repo: &str,
    message: &str,
    signoff: bool,
    push: bool,
) -> Result<String, String> {
    let path = std::path::Path::new(pkgbuild);
    if !path.is_file() {
        return Err(format!("PKGBUILD not found: {pkgbuild}"));
    }
    // 1. Lint.
    let text = std::fs::read_to_string(path).map_err(|e| format!("read {pkgbuild}: {e}"))?;
    let pkg = parse_pkgbuild(&text);
    let errors = lint(&pkg)
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    if errors > 0 {
        return Err(format!(
            "PKGBUILD has {errors} lint error(s); fix before committing"
        ));
    }
    // 2. Git commit in the PKGBUILD's directory.
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let git = |args: &[&str]| -> Result<String, String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    };
    git(&["rev-parse", "--is-inside-work-tree"])?;
    let status = git(&["status", "--porcelain"])?;
    if status.is_empty() {
        return Err("nothing to commit".into());
    }
    git(&["add", "-A"])?;
    let msg = format!("[{repo}] {message}");
    git(&["commit", "-m", &msg])?;
    let mut report = format!("committed: {msg}");
    // 3. Optional signoff.
    if signoff {
        let pkgname = pkg
            .get("pkgname")
            .map(str::to_string)
            .or_else(|| pkg.list("pkgname").first().cloned())
            .ok_or("PKGBUILD has no pkgname")?;
        let arch = pkg
            .get("arch")
            .unwrap_or(std::env::consts::ARCH)
            .to_string();
        let builder = std::env::var("SIGMAOS_BUILDER")
            .ok()
            .or_else(|| std::env::var("USER").ok())
            .unwrap_or_else(|| "unknown".into());
        let store_dir = std::env::var("SIGMAOS_SIGNOFF_DIR")
            .ok()
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var("XDG_DATA_HOME")
                    .ok()
                    .map(|d| std::path::PathBuf::from(d).join("sigmaos/signoffs"))
                    .or_else(|| {
                        std::env::var("HOME").ok().map(|h| {
                            std::path::PathBuf::from(h).join(".local/share/sigmaos/signoffs")
                        })
                    })
            })
            .ok_or("cannot determine signoff dir (set SIGMAOS_SIGNOFF_DIR)")?;
        let store = SignoffStore::new(&store_dir);
        let added = store
            .sign(&pkgname, &arch, &builder)
            .map_err(|e| format!("signoff: {e}"))?;
        report.push_str(&format!(
            "\nsignoff {} {} by {}: {}",
            pkgname,
            arch,
            builder,
            if added { "added" } else { "already present" }
        ));
    }
    // 4. Optional push.
    if push {
        git(&["push"])?;
        report.push_str("\npushed");
    }
    Ok(report)
}
