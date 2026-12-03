//! devtools — SigmaOS developer tools CLI.
//!
//! Commands:
//!   checkpkg <PKGBUILD>                    lint a PKGBUILD
//!   signoff <dir> list|sign|matrix ...     arch-signoff store ops
//!   commit <pkgbuild> <repo> <msg> [--signoff]   commitpkg plan
//!   chroot                                  makechrootpkg build plan
//!   dbupdate                                db-update plan

use sigmaos_devtools::{
    lint, parse_pkgbuild, plan_chroot_build, plan_commit, plan_db_update, signoff::SignoffStore,
    ChrootSpec, RepoName, RepoPackage, Severity,
};
use std::process::ExitCode;

fn usage() -> ! {
    eprintln!("usage: devtools <command> [args]");
    eprintln!("  checkpkg <PKGBUILD>");
    eprintln!("  signoff <dir> list");
    eprintln!("  signoff <dir> sign <pkg> <arch> <builder>");
    eprintln!("  signoff <dir> matrix");
    eprintln!("  commit <pkgbuild> <repo> <message> [--signoff]");
    eprintln!("  chroot");
    eprintln!("  dbupdate");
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
            let text = match std::fs::read_to_string(&rest[0]) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("cannot read {}: {e}", rest[0]);
                    return ExitCode::FAILURE;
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
            println!("{} diagnostics ({} errors)", diags.len(), errors);
            if errors > 0 {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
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
            if rest.len() < 3 {
                usage();
            }
            let signoff = rest.iter().any(|a| a == "--signoff");
            match plan_commit(&rest[0], &rest[1], &rest[2], signoff) {
                Ok(plan) => {
                    println!("{}\nsteps: {:?}", plan.summary, plan.steps);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            }
        }
        "chroot" => {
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
            let staged = vec![RepoPackage {
                filename: "foo-1.0-1-x86_64.pkg.tar.zst".into(),
                name: "foo".into(),
                version: "1.0-1".into(),
            }];
            let plan = plan_db_update(RepoName::Extra, &staged, &[]);
            println!("{}\noutputs: {:?}", plan.summary, plan.outputs);
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
