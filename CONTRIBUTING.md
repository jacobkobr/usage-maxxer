# Contributing

Thanks for helping. This is a small, local-first utility, so the bar is reliability and restraint more than features.

## Setup

See [docs/development.md](docs/development.md). In short:

```powershell
npm install
npm run dev:mock      # simulation; spends no provider usage
npm run check         # what CI runs
```

## Guidelines

- Business logic, scheduling, provider integrations, persistence and analytics belong in `crates/core` (Rust), with tests. The UI presents.
- Inject time (`now` parameters or the `Clock` trait); no hidden `Utc::now()` in planning code.
- Missing data stays unknown. Never render or compute it as 0% or 100%.
- Use documented provider interfaces only. No scraping, credential access or undocumented endpoints. Record new findings in [docs/provider-research.md](docs/provider-research.md) with sources.
- Don't add dependencies for trivial functionality.
- Automated tests must never call paid inference.
- UI: follow the existing tokens and components; keep it dense, quiet and accessible (keyboard, contrast, reduced motion, light and dark).

## Pull requests

- Keep changes focused. Describe what changed and how you verified it, and say which platforms you actually tested on.
- `npm run check` must pass.
