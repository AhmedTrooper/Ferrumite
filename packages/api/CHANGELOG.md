# Changelog

All notable changes to this project will be documented in this file.

## [0.1.0] - 2026-07-23
### Added
- Initial typescript bindings for Ferrumite API.
- Added `fonts.load()` for bundle-local `.woff2` and `.ttf` fonts rendered through Servo's web-font pipeline.

### Changed
- Replaced `any` with strong typing or `unknown` across all exported functions and namespaces to support `tsc --strict` compilation.
- Added strict typings for all core namespaces (`window`, `app`, `fs`, `os`, `process`, etc.).
