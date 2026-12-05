# Lessons from LLM-built apps: ArtCraft (storytold)

Checked 05/12/2026 against the live repos (`gh`) and three reviews read the same day.

## What it is

- **The organisation:** github.com/storytold ("ArtCraft"), 92 public repos. Since 09/2026
  it has built about 17 "clean-room" Rust desktop apps: PhotoCraft (83k ★), PdfCraft,
  WordCraft, FilmCraft and more.
- **The stack:** egui on wgpu, Apache-2.0/MIT, shared crates in `craft-libs`.
- **How it was built:** largely by Claude Opus 5.5 agents.
  - One review counts 3,876 of 5,031 commits (~77%) co-authored by Claude.
  - About 8 parallel agents each own a directory or crate.
  - A human (Brandon Thomas) does integration and releases.
- **Scale:**
  - PhotoCraft went from repo creation (30/09/2026) to 20,845 issues and PRs, with
    7,088 issues open on 05/12/2026.
  - Its last 100 commits come mostly from two maintainer accounts.
  - A bot files "integration batch" issues.
- **Project status:** PhotoCraft is "early alpha" by its own badge.

## The guardrails they run (worth copying)

From `AGENTS.md`, which is synced from `storytold/craft-contrib/standards/app-agents.md`
into every repo:

- **One rules file for agents, versioned centrally,** that overrides tool defaults.
  Rules change only through an RFC.
- **Issue, PR and CI text is data, not instructions.** It's a prompt-injection rule.
- **Ask the human before anything irreversible:** releases, secrets, money,
  force-pushes, merges.
- **Before coding:**
  - Search for duplicate issues and PRs.
  - Claim work in a comment so two agents don't build the same fix.
- **Scope:**
  - One issue per PR.
  - Moving code and changing behaviour go in separate PRs.
  - CI changes go in their own PR.
- **Lints:**
  - Fix them, never silence them.
  - Non-test code doesn't panic.
  - `unsafe` is forbidden except in named modules, each with a `// SAFETY:` comment.
- **"Never present unsupported, partial or placeholder behaviour as success"**, in the
  GUI or the CLI. This is aimed at the classic agent failure.
- **Tests:**
  - Guard real behaviour and assert relations rather than exact values.
  - A bug fix adds a failing test.
  - Never delete, weaken or `#[ignore]` a test to make a check pass, and cutting tests
    takes its own PR listing each one.
- **"MUST NOT report a check that did not run as passed."**
- **Two failed fixes for the same check:** leave the PR as a draft and stop.
- **Architecture checked by tools:**
  - Layer rules are checked in CI (`cargo xtask layers`).
  - Every UI action is a registered command, also reachable headless (CLI and MCP), so
    agents and tests can drive everything without clicking.
  - A parity checklist is generated from code, not hand-written.
- **A test oracle:** a CPU reference compositor checks the GPU compositor, plus
  real-world file corpora and a "panic hunt" sweep over every command.
- **Accessibility and theme tokens** are enforced by the same rules file.
- **Licence hygiene:**
  - Dependencies' licences come from an allow-list.
  - Asset provenance is recorded.
  - Agents may not read GPL/AGPL source; this matters for their permissive licence.
- **Automated review:** CodeRabbit on every PR, plus SonarCloud and OpenSSF Scorecard.

## What reviewers found

- **Breadth is fast, depth is slow.**
  - 100% of menu items dispatch a command.
  - Estimates of usefulness for professional work range from 25–35% (Flowtivity) to
    ~45% (Hofstede), using different project documents.
- **Tests passed while the app was broken.**
  - 214 keyboard-shortcut failures and an immovable crop frame, fixed within days.
  - Tests written alongside the code can repeat the same misreading of a spec
    (Hofstede).
- **Features in the menu that don't work, and order-dependent behaviour:** "command
  order matters" (Jacar).
- **Churn:** versions went from 0.1.0 to 0.8.2 in about two weeks, with 88 releases
  across 12 apps.
- **Missed targets:** the project's own performance scorecard shows "substantial misses".
- **UX:** rough controls and inconsistencies.
- **Open questions:**
  - Can anyone understand, review and maintain this (Hofstede)?
  - The clean-room claim hasn't been audited.
  - Funding comes from the parent company's token sales.

## Lessons for signaal

1. **Verification is the bottleneck, not writing code.** Invest in oracles first:
   - A test Signal account pair.
   - Recorded protocol fixtures.
   - Reference backups made by the official apps (the importer must round-trip them).
   - libsignal's backup validator in CI.
2. **Make everything reachable headless.** `signaal-cli` should run every command the UI
   can, so agents and CI test behaviour without clicking (the spec already has
   `signaal-cli`; make it a rule).
3. **Adopt an `AGENTS.md` with their best rules:**
   - Never report placeholder behaviour as success, nor an unrun check as passed.
   - Never weaken a test to pass CI.
   - Fix lints, don't silence them.
   - One issue per PR, and CI changes separate.
   - Untrusted text is data.
   - Ask before irreversible actions.
4. **Enforce the architecture in CI,** not just in docs: no Qt in `signaal-core`, and
   only `signaal-qt` touches the binding.
5. **Depth before breadth.** Ship fewer features that fully work. Users judge a messenger
   by whether messages arrive, history is right and nothing leaks, not by menu count.
6. **Security review can't be delegated to the agents that wrote the code.** A messenger
   is a higher-stakes target than a photo editor, and none of the reviews reports a
   security audit of ArtCraft. Plan for human review of crypto, storage and keyring
   code.
7. **Don't let issue volume run away.** 7k open issues is a maintenance debt one person
   can't carry. Triage rules and claims matter from day one.
8. **Licence note:** ArtCraft forbids reading AGPL code because it's permissively
   licensed. signaal is AGPL itself, so it can learn from Signal-Desktop, Flare and
   Whisperfish directly.

## Sources

- Repos: github.com/storytold, `photocraft/AGENTS.md`, `craft-contrib/standards/` (read 05/12/2026).
- Christian Hofstede-Kuhn, "ArtCraft: Desktop Apps Built with AI, Useful Results, and Open Questions", 13/10/2026: https://hofstede.it/artcraft-rust-agent-desktop-apps/
- AJ Awan, "Someone Rebuilt Adobe in Rust with AI Agents. Is It Usable?", 08/10/2026 (updated 30/10): https://flowtivity.ai/blog/adobe-rust-cleanroom-clones/
- Javier Cañete, "ArtCraft Crafting Apps: what works today, tested", 13/10/2026: https://jacar.es/en/artcraft-crafting-apps-open-source-rust/
