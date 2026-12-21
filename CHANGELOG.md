# Changelog

## Unreleased

### Added

- devtools commit runs the real commitpkg workflow (2026-12-04, `75f9746`)
- devtools chroot delegates to sigmaos-makechrootpkg (2026-12-04, `b8377f6`)
- real db-update — rebuild repo.db.tar.gz from staged packages (2026-12-03, `a807480`)
- add repackage command (pkgctl repackage equivalent) (2026-12-03, `87b7b65`)
- add repocheck command for batch PKGBUILD linting (2026-12-03, `da4406a`)
- real devtools CLI — checkpkg/signoff/commit subcommands (2026-12-03, `f8229ad`)
- add arch-signoff equivalent — package signoff store (2026-12-03, `810ac6a`)
- add checkpkg PKGBUILD linter (2026-12-03, `e02950f`)
- port archlinux/devtools to Rust — chroot/db-update/commitpkg (2026-11-22, `0cf95e0`)

### Fixed

- Fix state paths per XDG/FHS: .local/state for mutable state, expand ~ paths (2026-12-07, `3876982`)
