# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [0.1.7](https://github.com/rvben/clihatch/compare/v0.1.6...v0.1.7) - 2026-12-26

### Added

- **audit**: add `clihatch audit` to check a repo against the fleet standards ([b3f727f](https://github.com/rvben/clihatch/commit/b3f727fd876b9d08e846705663aa7910f9964a75))
- **templates**: make every generated CI step a make target, add SECURITY.md, toolchain and MSRV ([882962b](https://github.com/rvben/clihatch/commit/882962b2dccc80555bf1a73f6ea5d09998b8acc5))
- **nix**: scaffold reproducible packages and native checks ([1551bd3](https://github.com/rvben/clihatch/commit/1551bd3fd2d7c7ea1081e8896a11f38d26d22a38))

### Fixed

- run generated and own macOS arm64 release jobs on macos-15 ([78eadc5](https://github.com/rvben/clihatch/commit/78eadc5270aabe43feff622b48f676dec78fc2ab))
- **lint**: separate module documentation paragraphs ([f68c88b](https://github.com/rvben/clihatch/commit/f68c88b5f1058d5a3d3c4d534537630daac68dca))
- **ci**: install pinned Rust components ([dfdbe7d](https://github.com/rvben/clihatch/commit/dfdbe7dfb609dce75f5b2628db22818860f999ee))
- **ci**: install published clispec scorer ([165bffd](https://github.com/rvben/clihatch/commit/165bffd05e5d8ee512b523d91a4e06ba2e9c7e0a))

## [0.1.5](https://github.com/rvben/clihatch/compare/v0.1.4...v0.1.5) - 2026-06-22

### Added

- isolate release-pipeline jobs, add --no-pypi and secrets --verify ([5619b92](https://github.com/rvben/clihatch/commit/5619b923ea80ad65948b7ebaf85e2c2e7feee8d5))

### Fixed

- **secrets**: default --tap to <owner>/homebrew-tap for owner consistency ([2052238](https://github.com/rvben/clihatch/commit/2052238a7a1fc854ee11cdfaa5eee94e57f2f631))

## [0.1.4](https://github.com/rvben/clihatch/compare/v0.1.3...v0.1.4) - 2026-06-21

### Added

- **new**: add --github to create+push the repo, and full-lifecycle next-steps ([976eb23](https://github.com/rvben/clihatch/commit/976eb23731a627f18efd0f29b2fdd3c6dd1a87a0))

### Fixed

- **new**: carry --owner into next-steps and force the initial branch to main ([8a68c62](https://github.com/rvben/clihatch/commit/8a68c625e59c0436ae6ae49e51ea1b3339515846))

## [0.1.3](https://github.com/rvben/clihatch/compare/v0.1.2...v0.1.3) - 2026-06-21

### Added

- **secrets**: read PyPI token from ~/.pypirc ([0caedd9](https://github.com/rvben/clihatch/commit/0caedd99bfe8a7b048671650990a59d3495c48aa))

## [0.1.2](https://github.com/rvben/clihatch/compare/v0.1.1...v0.1.2) - 2026-06-21

### Added

- **secrets**: add gh preflight, idempotent key rotation, and a CommandRunner test seam ([13c1fc2](https://github.com/rvben/clihatch/commit/13c1fc2a36ec33906b20cd2543984eda214cda07))

## [0.1.1](https://github.com/rvben/clihatch/compare/v0.1.0...v0.1.1) - 2026-06-21

### Added

- add secrets subcommand to bootstrap release secrets ([f62d3bd](https://github.com/rvben/clihatch/commit/f62d3bd23a1648282621c791d145b68b7cb70bd1))

## [0.1.0] - 2026-06-20

### Added

- clihatch - scaffold a clispec-compliant Rust CLI ([a6aabe2](https://github.com/rvben/clihatch/commit/a6aabe20e0d7d81c1fa0074d3d87fdf6bc7c1fbe))
