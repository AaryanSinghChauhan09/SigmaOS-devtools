//! SigmaOS-devtools component.
//!
//! Rust implementation of `archlinux/devtools`: SigmaOS developer
//! tools (makechrootpkg, commitpkg, extra-x86_64-build, db-update,
//! ldidd, ...).
//!
//! This port implements the orchestration cores: chroot build
//! environments (bind mounts, clean chroots), repo database updates,
//! and package commit/sign/push workflows — the logic upstream's
//! shell/Python scripts implement.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod checkpkg;
pub mod chroot;
pub mod commit;
pub mod dbupdate;
pub mod error;
pub mod repackage;
pub mod signoff;

pub use checkpkg::{check, lint, parse_pkgbuild, Diagnostic, Pkgbuild, Severity};
pub use chroot::{plan_chroot_build, BuildPlan, ChrootSpec, ChrootStep};
pub use commit::{plan_commit, CommitPlan, CommitStep};
pub use dbupdate::{
    extract_pkginfo, pkginfo_to_desc, plan_db_update, rebuild_repo_db, DbUpdatePlan, RepoName,
    RepoPackage,
};
pub use error::DevtoolsError;
pub use repackage::{parse_localdb_desc, render_pkginfo, repackage, InstalledPkg};
