# Contributing to BTB Finance

We're looking for **developers, designers, testers, and AI enthusiasts** who want to help improve BTB Finance.

If you enjoy building with AI tools and can spend some time improving our products, we'd love your help.

GitHub: https://github.com/btb-finance/BTBFrontend

## What we're offering

- **BTB token rewards** for valuable contributions
- **Weekly recognition** of contributors
- The opportunity to help **shape the future of the ecosystem**
- Contributors may receive a **share of rewards over time** based on the impact of their work

> There is no fixed payment schedule or guaranteed amount. Rewards are based on contribution quality, usefulness, and long-term value to the project.

## Ways to contribute

Every meaningful contribution matters:

- **Fixing bugs**
- **Improving UI/UX**
- **Adding features**
- **Writing documentation**
- **Testing** the app and reporting issues
- **Suggesting ideas** via GitHub issues

## Getting started

1. **Fork** the repo and clone your fork:

   ```bash
   git clone https://github.com/<your-username>/BTBFrontend.git
   cd BTBFrontend
   ```

2. **Run the site** (it needs [Rust](https://rustup.rs)):

   ```bash
   cd api-rs
   PORT=8080 cargo run
   ```

   Open [http://localhost:8080](http://localhost:8080).

3. **Create a branch**, make your changes, and **submit a pull request** against `main`.

4. Before pushing, make sure `cargo test` passes in `api-rs`.

## Project structure

Everything runs from one Rust program in `api-rs/`: the site, the public API and the MCP server.

```
api-rs/src/          tools, protocols, prices, wallets, rewards
api-rs/src/web/      the pages; shared styles and parts live in ui.rs and nav.rs
registry/protocols/  one JSON file per protocol (rules in registry/SCHEMA.md)
```

- **A page needs a style, a button or a list?** Use what `ui.rs` has. If something is missing, add it there once.
- **A page needs a number?** It comes from an API tool, so agents get the same answer as people.
- **Adding a protocol to the registry?** Add its file, then run `node scripts/registry.mjs index`.

## Pull request guidelines

- Keep PRs **focused**: one fix or feature per PR.
- Describe **what** you changed and **why** in the PR description (screenshots for UI changes help a lot).
- Follow the project structure above.
- Make sure `cargo test` passes.
- Be responsive to review feedback: we review regularly and recognize contributors weekly.

## Questions or ideas?

Open a [GitHub issue](https://github.com/btb-finance/BTBFrontend/issues) or start a discussion. Whether it's a bug report, a design suggestion, or a new protocol idea: all contributions are welcome.

**Fork the repo, submit a pull request, and start building with us.** 
