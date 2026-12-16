<p align="center">
  <img src="assets/logo.svg" alt="rvpm — Rust-based Vim Plugin Manager" width="560">
</p>

# rvpm

> **R**ust-based **V**im **P**lugin **M**anager — a fast, pre-compiled plugin manager for Neovim

[![CI](https://github.com/yukimemi/rvpm/actions/workflows/ci.yml/badge.svg)](https://github.com/yukimemi/rvpm/actions/workflows/ci.yml)
[![Release](https://github.com/yukimemi/rvpm/actions/workflows/release.yml/badge.svg)](https://github.com/yukimemi/rvpm/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/yukimemi/rvpm)
[![View Code Wiki](https://img.shields.io/badge/View-Code_Wiki-4285F4?logo=google)](https://codewiki.google/github.com/yukimemi/rvpm)

rvpm clones plugins in parallel, links `merge = true` plugins into a single
runtime-path entry, and ahead-of-time compiles a static `loader.lua` that
sources everything without any runtime glob cost.

## Demo

**`init` → `add` → `list` → `b` browse → `Enter` add → `l` back → `S` sync**

![rvpm](vhs/demo.gif)

### Startup profile

**`rvpm profile`** — per-plugin phase breakdown in a TUI: banner + phase timeline + plugin table + selected-plugin file detail. Keys: `j/k` navigate · `g/G` top/bottom · `s` cycle sort · `h` hide groups · `f` require-tree threshold · `c` require-tree sort · `o` open repo in browser · `?` help · `q` quit.

Selecting the `[user config]` pseudo-plugin swaps the detail pane for a **require tree** of your `init.lua`: a stack-based tracer wraps `_G.require` for the run, captures `vim.uv.hrtime()` deltas per module, and renders the result depth-indented in the pane. Useful when `[user config]` is one of the heaviest rows and you want to find the offending `require(...)`.

![profile](vhs/profile.gif)

## Why rvpm?

- **CLI-first** — manage plugins from your terminal, not from inside Neovim
- **TOML config with Tera templates** — declarative, conditional, and shareable across machines
- **Pre-compiled loader** — `rvpm generate` walks plugin directories at CLI
  time and bakes file lists into `loader.lua`; Neovim startup is a fixed
  list of `dofile()` / `source` calls with zero runtime glob
- **Full lazy-loading** — `on_cmd`, `on_ft`, `on_map`, `on_event`, `on_path`,
  `on_source`, plus auto-detected `ColorSchemePre` and `depends`-aware loading
- **File-level merge** — `merge = true` plugins share a single rtp entry via
  per-file hard links; namespace collisions surface in a `first-wins` summary
- **Plugin discovery TUI** — `rvpm browse` walks the GitHub `neovim-plugin`
  topic with live README preview; `Enter` to install
- **Diagnostics & history** — `rvpm doctor` reports config / state / env in one
  shot; `rvpm log` shows what commits landed on the last sync, with `⚠ BREAKING`
  highlight and optional inline `--diff`
- **Pure-Rust git via `gix`** — clone, fetch, checkout, status, and diff all run
  in-process; no `git` binary required at runtime
- **Resilient** — cyclic dependencies, missing plugins, and config errors emit
  warnings, not crashes

## Installation

```sh
cargo install rvpm
```

Pre-built binaries are also on the
[Releases](https://github.com/yukimemi/rvpm/releases) page for Linux
(x86_64), macOS (Intel / Apple Silicon), and Windows (x86_64). Extract the
binary into any directory on your `PATH`.

## Quick start

```sh
# 1. One-time setup — creates config.toml + wires loader into init.lua
rvpm init --write

# 2. Add plugins
rvpm add folke/snacks.nvim
rvpm add nvim-telescope/telescope.nvim

# 3. Browse the GitHub "neovim-plugin" topic and install from the TUI
rvpm browse

# 4. Manage installed plugins interactively
rvpm list

# 5. Open config.toml to tweak settings (lazy, triggers, etc.)
rvpm config
```

Files end up under `~/.config/rvpm/<appname>/` and
`~/.cache/rvpm/<appname>/` (see [Directory layout](#directory-layout)).
`<appname>` resolves to `$RVPM_APPNAME` → `$NVIM_APPNAME` → `"nvim"`.

## Configuration

`~/.config/rvpm/<appname>/config.toml`:

```toml
[vars]
# Your own variables, referenced via Tera templates {{ vars.xxx }}
nvim_rc = "~/.config/nvim/rc"

[options]
# Parallel git operations limit (default: 13)
concurrency = 16

# Auto-prune plugin dirs no longer referenced by config.toml on every
# sync / generate. Default: false. Equivalent to always passing --prune.
# auto_clean = true

# Auto-generate helptags via `nvim --headless` after sync / generate.
# Default: true. Set to false to skip.
# auto_helptags = false

# Aggregate every non-Full plugin's doc/ into merged/doc/ so `:help <topic>`
# resolves their tags before the plugin loads. Default: false. The plugin's
# rtp entry routes through views/<plug>/ (a doc-stripped, hard-link tree of
# the clone) so :tselect shows no duplicate. Eager+merge=true (Full merge) is
# unaffected. Per-plugin override: [[plugins]] merge_doc = true|false.
# merge_doc = true

# How `rvpm add` records GitHub plugin URLs in config.toml.
# "short" (default) → owner/repo ; "full" → https://github.com/owner/repo
# url_style = "full"

[[plugins]]
name  = "snacks"
url   = "folke/snacks.nvim"
# No on_* triggers → eager (loaded at startup)

[[plugins]]
name      = "telescope"
url       = "nvim-telescope/telescope.nvim"
depends   = ["snacks.nvim"]
# on_cmd is set → lazy is auto-inferred as true
on_cmd    = ["Telescope"]
on_source = ["snacks.nvim"]

[[plugins]]
url      = "neovim/nvim-lspconfig"
# on_ft / on_event → auto lazy
on_ft    = ["rust", "toml", "lua"]
on_event = ["BufReadPre", "User LazyVimStarted"]

[[plugins]]
name = "which-key"
url  = "folke/which-key.nvim"
# on_map → auto lazy
on_map = [
  "<leader>?",
  { lhs = "<leader>v", mode = ["n", "x"], desc = "Visual leader" },
]

[[plugins]]
url      = "yukimemi/autocursor.nvim"
on_event = ["BufReadPre", "BufNewFile"]
# `opts` is present → rvpm calls require("autocursor").setup({}) for you,
# right before this plugin's after.lua. Same convention as lazy.nvim's `opts`:
# `opts = {}` means "call setup with no options"; omit the field entirely and
# rvpm never calls setup at all.
opts     = {}
# opts = { throttle = 500, cursorline = { enable = true } }
```

### `[options]` reference

rvpm mirrors Neovim's `$NVIM_APPNAME` convention, so
`NVIM_APPNAME=nvim-test nvim` pairs with `NVIM_APPNAME=nvim-test rvpm sync`
for fully isolated test configs.

| Key | Type | Default | Description |
|---|---|---|---|
| `config_root` | `string` | `~/.config/rvpm/<appname>` | Root for `config.toml`, global hooks, and per-plugin hooks. **Recommended: leave unset** |
| `cache_root` | `string` | `~/.cache/rvpm/<appname>` | Root for clones, merged rtp, generated loader, and browse cache. **Recommended: leave unset** |
| `concurrency` | `integer` | `13` | Max parallel git operations during `sync` / `update` |
| `chezmoi` | `boolean` | `false` | Route writes through chezmoi source state. See [Advanced → chezmoi integration](#advanced) |
| `auto_clean` | `boolean` | `false` | `sync` / `generate` auto-delete plugin dirs no longer in `config.toml` (= always `--prune`) |
| `auto_helptags` | `boolean` | `true` | `sync` / `generate` run `nvim --headless` once at the end to build helptags for every plugin's `doc/`. Skipped with a warning if `nvim` is missing |
| `merge_doc` | `boolean` | `false` | Aggregate every non-Full plugin's `doc/` into `merged/doc/` so `:help <topic>` resolves their tags before the plugin loads. The plugin's rtp entry routes through `views/<plug>/` (a doc-stripped hard-link tree of the clone) so `:tselect` shows no duplicate post-trigger. Eager + `merge = true` (Full merge) is unaffected. Per-plugin override: `[[plugins]] merge_doc = true` / `merge_doc = false`. Filename conflicts inside `doc/` are first-wins |
| `url_style` | `"short"` \| `"full"` | `"short"` | How `rvpm add` writes GitHub plugin URLs. Duplicate detection normalizes between styles |
| `theme` | table | built-in defaults | Customize colors across the `sync` / `update` / `list` / `browse` TUIs via `[options.theme]` (14 semantic fields: `foreground`, `background`, `success`, `error`, `accent`, …). Values accept color names, `"#RRGGBB"`, or 0-255 palette indices; invalid values warn on stderr and fall back per-field. Named presets (built-in + `[options.theme_presets.<name>]` custom ones) are selectable with live preview via `T` in `rvpm list`. Full field list, presets, and example in [docs/cli.md → TUI theme](docs/cli.md#tui-theme) |
| `fetch_interval` | duration string (`"6h"`, `"30m"`, `"45s"`, `"1d"`, `"0"`) | `"6h"` | Per-plugin fetch cache window. `sync` skips `git fetch` for plugins pulled within the last *fetch_interval*. Accepted units: `s` / `m` / `h` / `d`. Set to `"0"` to disable caching (pre-v3.19 behavior). Override per-run with `rvpm sync --refresh` / `--no-refresh` |
| `cooldown` | duration string (`"1d"`, `"12h"`, `"0"`) | `"1d"` (**on by default**) | **Supply-chain cooldown** (minimum release age): `rvpm update` won't advance a plugin to a commit until rvpm has *first observed* it for at least this long (or the commit itself is older than the window). Malicious commits are typically detected and reverted within hours-to-days, so even `"1d"` skips most attack windows — same idea as npm/pnpm `minimumReleaseAge` (pnpm 11 also defaults to 1 day). While the tip is too fresh, update advances to the newest already-matured observed commit instead, so active plugins still move forward (delayed by the cooldown). Set `"0"` to disable. Explicit `rev` pins, `dev` plugins, and first installs are exempt. Per-plugin override: `[[plugins]] cooldown = "..."` (`"0"` opts a plugin out). Bypass once with `rvpm update --no-cooldown`. See [Advanced → Supply-chain cooldown](#advanced) |
| `auto_lazy` | `"ask"` \| `"always"` \| `"never"` | `"ask"` | How `rvpm add` (and `rvpm browse → Enter`) handles the post-clone scan that looks for `nvim_create_user_command` / keymaps in the plugin's `plugin/` + `ftplugin/` + `after/plugin/` + `lua/` dirs. `"ask"` (default) prompts interactively on TTY and skips silently on non-TTY. `"always"` accepts the suggestion unconditionally. `"never"` skips the scan entirely. Per-call override via `--auto-lazy` / `--no-lazy` on `rvpm add`. Accepted suggestions cluster commands by 3-char LCP (3+ char shared prefix becomes `/^Prefix/` regex so future commands in that family auto-load) and enumerate keymaps (maps don't LCP well). **Ignored when `ai != "off"`** — the AI handles the design end-to-end |
| `ai` | `"off"` \| `"claude"` \| `"gemini"` \| `"agy"` \| `"codex"` \| `"opencode"` \| `"omp"` | `"off"` | Use an AI CLI to design the full `[[plugins]]` block (plus per-plugin hook files) on `rvpm add`. The chosen CLI must already be installed and authenticated (`claude login`, `agy` sign-in, etc.) — rvpm doesn't manage API keys. `"gemini"` is **deprecated** (Google retired Gemini CLI for personal accounts on 2026-06-18); use `"agy"` (Antigravity CLI, its successor). When set, the static-scan + auto-lazy path is skipped entirely. After the AI proposes, you can apply, refine via chat, hand off to the native CLI for free-form follow-up, or skip. Per-call override via `--ai <backend>` / `--no-ai` on `rvpm add` |
| `ai_language` | string | `"en"` | Natural language for the AI's `<rvpm:explanation>` body and chat replies. The XML tag structure itself is always English so parsing stays predictable. Accepts BCP-47-ish codes (`"en"`, `"ja"`, `"zh"`, `"de"`) or free-form names |
| `auto_update` | `"off"` \| `"notify"` \| `"install"` | `"install"` | Background self-update behaviour, run at the start of every command. `"install"` (default) silently downloads and swaps in a newer rvpm binary; the running process keeps the old binary and the new version takes effect on the next launch (a one-line `✓ rvpm X installed — restart to apply.` is printed to stderr when an update lands). `"notify"` only prints a banner pointing at `rvpm self-update` (never installs). `"off"` disables it entirely. Updates are serialised across processes by an OS advisory lock; dev builds are never overwritten; network failures / rate limits are silently swallowed (resilience). The env var `RVPM_NO_AUTOUPDATE=1` force-disables it regardless of config. **Deprecated:** the old `auto_update_check` boolean still works as an alias (`true` → `"notify"`, `false` → `"off"`) but emits a warning — migrate to `auto_update` |
| `auto_update_check` | `boolean` | *(deprecated)* | Deprecated alias for `auto_update`. `true` maps to `"notify"`, `false` maps to `"off"`. Ignored (with a warning) when `auto_update` is also set. Kept so configs that disabled updates don't silently flip to auto-installing |
| `update_check_interval` | duration string (`"24h"`, `"6h"`, `"1d"`) | `"24h"` | Minimum interval between consecutive auto-update checks. Last-check timestamp is persisted at `<cache_root>/last_update_check.json`. Uses humantime format (`s` / `m` / `h` / `d`). Invalid values fall back to `"24h"` |

> **💡 Leave `config_root` / `cache_root` unset.** Defaults are already
> `<appname>`-aware. Setting a literal path (e.g. `cache_root = "~/dotfiles/rvpm"`)
> breaks appname isolation — every `$NVIM_APPNAME` then shares the same
> cache. For a custom root *with* appname isolation, use a Tera template:
> `cache_root = "~/dotfiles/rvpm/{{ env.NVIM_APPNAME }}"`.

For everything beyond this minimal setup — full plugin field reference,
lazy trigger formats, hooks, conditional Tera templates, chezmoi
integration, and the external README renderer — see
[Advanced](#advanced).

## Commands

| Command | Description |
|---|---|
| `rvpm sync [--prune] [--frozen] [--no-lock] [--rebuild [QUERY]] [--refresh\|--no-refresh]` | Clone/pull plugins and regenerate `loader.lua`. `--prune` deletes unused plugin directories. `--frozen` errors out if any non-dev plugin is missing from `rvpm.lock` (CI reproducibility). `--no-lock` ignores the lockfile entirely. By default `build` commands are skipped when a pull is a no-op (saves time on configs with heavy `:TSUpdate`-style hooks); `--rebuild` forces every `build` to run regardless. `--rebuild <QUERY>` limits the forced rebuild to plugins whose `url` or `name` contains the substring (case-insensitive) — useful when iterating on a single plugin's `build` command. `--refresh` forces every plugin to `git fetch` ignoring `options.fetch_interval`; `--no-refresh` skips `git fetch` entirely (offline mode — errors out if the local checkout can't satisfy the pinned rev). `--refresh` and `--no-refresh` are mutually exclusive |
| `rvpm generate` | Regenerate `loader.lua` only (skip git operations) |
| `rvpm clean` | Delete plugin directories no longer referenced by `config.toml` (no git, faster than `sync --prune` on 200+ plugins) |
| `rvpm add <repo>` | Add a plugin and sync (records the new plugin's commit to `rvpm.lock`) |
| `rvpm tune [query] [--ai <backend>]` | Re-run the AI chat loop against an **already-configured** plugin to refine its `[[plugins]]` block + hook files. AI-only |
| `rvpm update [query] [--no-cooldown]` | `git pull` installed plugins and write new HEADs back to `rvpm.lock`. With `options.cooldown` set, commits younger than the cooldown window are held back (the summary lists them); `--no-cooldown` bypasses the gate for this run (e.g. to grab a security hotfix immediately) |
| `rvpm remove [query]` | Remove a plugin from `config.toml` and delete its directory |
| `rvpm edit [query] [--init\|--before\|--after] [--global]` | Edit per-plugin Lua hooks in `$EDITOR`. With `--global`: `--init` opens Neovim's own `init.lua`, `--before` / `--after` open `<config_root>/before.lua` / `after.lua` |
| `rvpm set [query] [flags]` | Tweak plugin options (`lazy`, `merge`, `on_*`, `rev`) interactively or via flags |
| `rvpm config` | Open `config.toml` in `$EDITOR` |
| `rvpm init [--write]` | Print (or write) the snippet to wire `loader.lua` into `init.lua` |
| `rvpm list [--no-tui]` | TUI plugin list with action keys; `--no-tui` for pipe-friendly plain text |
| `rvpm browse` | TUI plugin browser over the GitHub `neovim-plugin` topic |
| `rvpm doctor` | Diagnose config, state, Neovim wiring, and external tools. Exit codes: `0` ok / `1` error / `2` warn |
| `rvpm log [query] [--last N] [--full] [--diff]` | Show what commits landed on recent `sync` / `update` / `add`. `--diff` embeds README / CHANGELOG / `doc/` patches; `⚠ BREAKING` highlight for Conventional Commits |
| `rvpm profile [--runs N] [--top N] [--json] [--no-tui] [--no-merge] [--no-instrument]` | Profile Neovim startup per plugin. By default temporarily swaps in an instrumented `loader.lua` to emit phase markers (P3 before / P4 init / P5 rtp / P6 eager / P7 lazy-reg / P8 colorscheme / P9 after) and per-plugin init / trig boundaries. `--no-merge` forces every plugin out of `merged/` for per-plugin attribution; `--no-instrument` skips the swap (raw `--startuptime` only). Original `loader.lua` is always restored (RAII guard + crash recovery). `--runs` is `1..=20`; `--json` and `--no-tui` are mutually exclusive |
| `rvpm self-update [--yes] [--check]` | Update the rvpm binary to the latest GitHub release. Detects install method (cargo / direct binary / dev build) and dispatches accordingly. `--yes` skips confirmation; `--check` reports availability without installing. Auto-check banner runs daily (24h throttle) on every command end and points here when a new release exists |

Run `rvpm <command> --help` for flag-level details. TUI key bindings and
more example invocations are in [Advanced](#advanced).

## Directory layout

```text
~/.config/rvpm/<appname>/                    ← config_root
├── config.toml                              ← main configuration
├── rvpm.lock                                ← commit pins (commit alongside config.toml)
├── before.lua                               ← global before hook (phase 3)
├── after.lua                                ← global after hook (phase 9)
└── plugins/<host>/<owner>/<repo>/
    ├── init.lua                             ← per-plugin pre-rtp hook
    ├── before.lua                           ← per-plugin pre-source hook
    └── after.lua                            ← per-plugin post-source hook

~/.cache/rvpm/<appname>/                     ← cache_root
├── plugins/
│   ├── repos/<host>/<owner>/<repo>/         ← plugin clones (never on rtp)
│   ├── merged/                              ← Full merge target (eager + merge=true)
│   │   └── doc/                             ← also collects doc/ from `merge_doc=true` plugins
│   │       └── tags                         ← single :helptags pass covers all merged docs
│   ├── views/<host>/<owner>/<repo>/         ← per-plugin rtp view (everything except Full merge)
│   │   └── doc/tags                         ← helptags for plugins that opted out of doc-merge
│   └── loader.lua                           ← generated loader
├── browse/                                  ← `rvpm browse` cache (search + README)
├── update_log.json                          ← `rvpm log` history (last 20 runs)
└── merge_conflicts.json                     ← last sync's merge conflicts (read by `rvpm doctor`)
```

> **Note (3.31.0+)**: rtp is sourced from `merged/` (Full merge) or
> `views/<plug>/` (everything else) — never from `repos/<plug>/`. Upgrading
> from an earlier version regenerates these on the next `rvpm sync`; the
> `repos/` clones are unchanged.

Windows uses the same `.config` / `.cache` paths under `%USERPROFILE%`
(no `%APPDATA%`), so the same layout is portable across Linux / macOS /
WSL / Windows.

## Advanced

Everything below is folded by default — open only the topics relevant to
what you're doing.

<details>
<summary><b>Shell completion (<code>rvpm completion &lt;SHELL&gt;</code>)</b></summary>

Completion scripts are generated on the fly from the live CLI definition,
so new subcommands and flags are picked up the moment you upgrade rvpm.
Pipe the output into the right location for your shell:

```sh
# bash (user, no sudo)
mkdir -p ~/.local/share/bash-completion/completions
rvpm completion bash > ~/.local/share/bash-completion/completions/rvpm

# zsh — put it on $fpath, then `compinit`
mkdir -p ~/.zfunc
rvpm completion zsh > ~/.zfunc/_rvpm
# add `fpath=(~/.zfunc $fpath)` and `autoload -U compinit && compinit` to ~/.zshrc

# fish
rvpm completion fish > ~/.config/fish/completions/rvpm.fish

# PowerShell — append to your $PROFILE
rvpm completion powershell >> $PROFILE
```

Supported shells: `bash`, `zsh`, `fish`, `powershell`, `elvish`.

The Neovim-side `:Rvpm` completion (used inside `rvpm.nvim`) is a
separate, hand-maintained list and is not affected by this command.

</details>

<details>
<summary><b>Plugin spec — all <code>[[plugins]]</code> fields</b></summary>

| Key | Type | Default | Description |
|---|---|---|---|
| `url` | `string` | **(required)** | Plugin repository. `owner/repo` (GitHub shorthand), full URL, or local path |
| `name` | `string` | repo name from `url` (e.g. `telescope.nvim`) | Friendly name used in `rvpm_loaded_<name>` User autocmd, `on_source` chain, and log messages. Auto-derived by taking the last path component of the URL and stripping `.git` |
| `dst` | `string` | `{cache_root}/plugins/repos/<host>/<owner>/<repo>` | Custom clone destination (overrides the default path layout) |
| `lazy` | `bool` | auto | **Auto-inferred**: if any `on_*` trigger is set, defaults to `true`; otherwise `false`. Write `lazy = false` explicitly to force eager loading even with triggers |
| `merge` | `bool` | `true` | If `true` **and** the plugin loads eagerly, the plugin's runtime files are hard-linked into `{cache_root}/plugins/merged/` and share a single runtimepath entry. Otherwise the plugin gets a per-plugin view at `{cache_root}/plugins/views/<host>/<owner>/<repo>/` (also a hard-link tree of the clone) |
| `merge_doc` | `bool` | inherits `options.merge_doc` | Per-plugin override of the global `merge_doc`. `true` aggregates this plugin's `doc/` into `merged/doc/` and routes its rtp through a doc-stripped view (so `:help` works pre-trigger and `:tselect` doesn't dupe). `false` opts out even when the global default is `true`. Ignored for `Full` merge plugins (eager + `merge = true`) — those already include `doc/` in `merged/`. With `cond` set, an unset value is auto-forced `false` (only sweeps `cond` plugins out of the global default — explicit `true` is honored) |
| `rev` | `string` | HEAD | Branch, tag, or commit hash to check out after clone/pull |
| `cooldown` | `string` | inherits `options.cooldown` | Per-plugin supply-chain cooldown override (`"7d"` for stricter, `"0"` to opt this plugin out). Meaningless when `rev` pins an exact commit/tag — the pin already wins |
| `depends` | `string[]` | none | Plugins that must be loaded before this one. Accepts `display_name` (e.g. `"snacks.nvim"`) or `url` (e.g. `"folke/snacks.nvim"`). Eager → lazy dep auto-promotes the dep to eager (with a warning); lazy → lazy dep loads dep first inside the trigger callback |
| `opts` | `table` | none | Options handed to the plugin's `setup()`. **The presence of the field is the switch** — when it is set, rvpm emits `require("<main>").setup(<opts>)` for this plugin, and `opts = {}` means "call setup with no options" (the same convention as lazy.nvim's `opts`). Omit the field entirely and rvpm never calls setup (your `after.lua` stays in charge, as before). The value is converted to a **Lua table literal at `generate` time**, so it can only hold data — a Lua function / callback / `vim.*` call has no TOML representation and belongs in `after.lua`. Ordering is **setup → `after.lua`**, so `after.lua` is where you extend or override an already-set-up plugin. The module to require is resolved at generate time too; when resolution fails rvpm warns and skips only that setup call |
| `main` | `string` | auto | Explicit override of the module `opts` is passed to (`require("<main>").setup(...)`). Resolution normally happens at `generate` time from the plugin's `lua/` tree (lazy.nvim's `main` rules), so set this only when that resolution fails (rvpm warns and tells you) or picks the wrong module |
| `when` | `string` | none | **Compile-time** exclusion condition, evaluated at `generate` / `sync` after Tera rendering. If the rendered string is truthy (`"true"` / `"1"` / `"yes"` / `"on"`, case-insensitive) the plugin is kept; anything else (`"false"` / `"0"` / empty) removes it **entirely** — no clone, no merge, no `loader.lua`, not in dependency resolution. Use Tera to gate on OS / env / vars: `when = "{{ is_windows() }}"`, `when = "{{ env.RVPM_ENABLE_DEV }}"`, `when = "{{ vars.enable_custom }}"`. Contrast with `cond` (runtime). Both may be set: `when` is checked first, and if it passes, `cond` still wraps the generated Lua |
| `cond` | `string` | none | Lua expression. When set, the plugin's loader code is wrapped in `if <cond> then ... end` |
| `build` | `string` | none | Shell command to run after clone / update. Vim-style `:Cmd` is invoked via `nvim --headless` with the plugin and its transitive depends on `runtimepath`. 5-minute timeout. Failures are reported in the sync summary but don't stop other plugins (resilience) |
| `build_lua` | `string` | none | Lua snippet to run after clone / update, **after** the shell `build` if both are set. Invoked via `nvim --headless -u NONE -l <tmp.lua>` with the plugin and its transitive depends appended to `runtimepath`. `vim.fn.stdpath("data")` etc. resolve to the user's real data dir (no `--clean`), so plugins like `blink.cmp` that install native libs into `{stdpath('data')}/site/lib/` work as expected. Both `build_lua = "require('blink.cmp').build():wait(60000)"` (statement form) and `build_lua = "function() require('blink.cmp').build():wait(60000) end"` (lazy.nvim function form, auto-unwrapped) are accepted |
| `dev` | `bool` | `false` | When `true`, `sync` and `update` skip this plugin entirely (no clone/fetch/reset). Use for local development |

</details>

<details>
<summary><b>Supply-chain cooldown (<code>options.cooldown</code>)</b></summary>

Neovim plugins run arbitrary code in your editor (and `build` hooks run it
at install time), so a compromised upstream repo is an immediate code
execution path. Package managers across ecosystems converged on the same
practical mitigation after the 2025 npm worm attacks: **don't install
anything that was published less than N hours ago**. Malicious commits and
releases are typically detected and reverted within hours to a few days, so
a short delay skips most attack windows (npm/pnpm call this
`minimumReleaseAge`; pnpm 11 enables 1 day by default; the same idea is
proposed for lazy.nvim in folke/lazy.nvim#2141).

rvpm enables this **by default at `"1d"`** (matching pnpm 11). Tune or
disable it in `[options]`, and override per plugin:

```toml
[options]
# cooldown = "1d"        # the default — don't trust commits known for < 1 day
# cooldown = "0"         # opt out globally
cooldown = "3d"          # or go stricter

[[plugins]]
url = "owner/critical-thing"
cooldown = "7d"           # stricter for this one

[[plugins]]
url = "you/your-own-plugin"
cooldown = "0"            # opt out — you trust yourself
```

**How it decides.** Git has no trusted "publish time" (committer dates are
trivially backdatable by an attacker), so rvpm records when *it first saw*
each remote tip in `<cache_root>/cooldown_state.json` — both `sync` and
`update` record observations whenever they fetch. `rvpm update` then only
advances to a commit that has been **observed for longer than the
cooldown**, or whose committer date is itself older than the window (so a
dormant repo's months-old commit isn't pointlessly held; this committer-date
shortcut is the one deliberate trade-off — a backdating attacker can slip
through it, but `first_seen` cannot be forged). While the tip is too fresh,
update advances to the newest already-matured observed commit instead, so
active plugins keep moving forward, just delayed by the cooldown.

**What it does *not* gate.** Explicit `rev` pins (your choice wins), `dev`
plugins, and first installs (`rvpm add` / fresh clone — you have to start
somewhere). `rvpm sync` is also not gated: it already respects `rvpm.lock`
pins, which is exactly what blocks new upstream commits between updates.

Held-back plugins are listed in the update summary with their tip age, and
`rvpm update --no-cooldown` bypasses the gate for one run (e.g. when a
held-back commit *is* the security fix you want right now).

Defense in depth, not a silver bullet: pair it with `rvpm sync --frozen` in
CI, commit `rvpm.lock` to your dotfiles, and prefer `rev` pins for plugins
with `build` hooks.

</details>

<details>
<summary><b>Lazy triggers — <code>on_cmd</code> / <code>on_ft</code> / <code>on_map</code> / <code>on_event</code> / <code>on_path</code> / <code>on_source</code></b></summary>

All trigger fields are optional. When multiple triggers are set on the
same plugin they are OR-ed: **any one** firing loads the plugin.

| Key | Type | Accepts | Description |
|---|---|---|---|
| `on_cmd` | `string \| string[]` | `"Foo"`, `["Foo", "Bar"]`, or `"/^Foo/"` (regex) | Load when the user runs `:Foo`. Supports bang, range, count, completion. `/regex/` entries are expanded at `rvpm generate` time against commands rvpm statically scans from the plugin's `plugin/`, `ftplugin/`, `after/plugin/`, and `lua/` files — runtime cost matches exact-name listing, `:Prefix<Tab>` completion stays intact |
| `on_ft` | `string \| string[]` | `"rust"` or `["rust", "toml"]` | Load on `FileType`, then re-trigger so `ftplugin/` fires |
| `on_event` | `string \| string[]` | `"BufReadPre"`, `["BufReadPre", "User LazyDone"]`, or `"/^User Foo/"` (regex) | Load on Neovim event. `"User Xxx"` shorthand creates a User autocmd with `pattern = "Xxx"`. `/regex/` entries match against `"User <name>"` synthesized strings using the plugin's statically-fired User events (`nvim_exec_autocmds("User", { pattern = ... })` literals). Standard events (`BufRead` etc) are pass-through only |
| `on_path` | `string \| string[]` | `"*.rs"` or `["*.rs", "Cargo.toml"]` | Load on `BufRead` / `BufNewFile` matching the glob pattern |
| `on_source` | `string \| string[]` | `"snacks.nvim"` or `["snacks.nvim", "nui.nvim"]` | Load when the named plugin fires its `rvpm_loaded_<name>` User autocmd |
| `on_map` | `string \| MapSpec \| array` | see below | Load on keypress. Simple `"<leader>f"` or table form. `lhs` may be a `/regex/` that expands against the plugin's `<Plug>(...)` mappings — the original `mode` / `desc` are inherited by every expanded entry |

**`on_map` formats:**

```toml
# Simple string — normal mode, no desc
on_map = "<leader>f"

# Array of simple strings
on_map = ["<leader>f", "<leader>g"]

# Table form with mode and desc
on_map = [
  "<leader>f",
  { lhs = "<leader>v", mode = ["n", "x"] },
  { lhs = "<leader>g", mode = "n", desc = "Grep files" },
  # Regex form — expands against the plugin's <Plug>(...) mappings.
  # Mode/desc are inherited by every expanded entry.
  { lhs = "/^<Plug>\\(Chezmoi/", mode = ["n"] },
]
```

| MapSpec field | Type | Default | Description |
|---|---|---|---|
| `lhs` | `string` | **(required)** | Key sequence that triggers loading |
| `mode` | `string \| string[]` | `"n"` | Vim mode(s) for the keymap (`"n"`, `"x"`, `"i"`, etc.) |
| `desc` | `string` | none | Description shown in `:map` / which-key **before** the plugin is loaded |

</details>

<details>
<summary><b>AI-powered <code>rvpm add</code> (claude / agy / codex / opencode / omp)</b></summary>

Set `options.ai` to a CLI you have installed and authenticated, and `rvpm add`
delegates the design of the `[[plugins]]` entry to the AI:

```toml
[options]
ai = "claude"           # "off" (default) | "claude" | "agy" | "codex" | "opencode" | "omp" | "gemini" (deprecated)
ai_language = "en"      # explanation language; structural output stays English

# Applied when the effective backend is omp (including --ai omp).
# Checked on config load regardless of backend; invalid or unknown fields warn
# and are ignored. Unset fields defer to omp's own settings.
# [options.omp]
# model    = "opus"     # omp --model (fuzzy name or "provider/model")
# thinking = "high"     # omp --thinking: off|minimal|low|medium|high|xhigh|max|auto
```

> **`gemini` is deprecated.** Google retired Gemini CLI for Free / AI Pro /
> Ultra personal accounts on 2026-06-18 in favour of **Antigravity CLI**
> (`agy`). The backend is kept because paid Google Cloud API keys and
> Enterprise licences still work against it, but rvpm prints a one-time
> migration notice when you select it. Use `ai = "agy"` instead.

Or per-call: `rvpm add owner/repo --ai claude`. The flag overrides the config
value for that one invocation; `--no-ai` forces the static-scan path.

What it does:

1. Clones the plugin (same as the regular path).
2. Builds a prompt from rvpm's TOML schema, the plugin's `README` + `doc/`,
   your current `config.toml` + `plugins/` tree, and any **existing
   per-plugin hook files** already on disk.
3. Invokes the chosen CLI one-shot (`claude -p` / `codex exec` / `opencode run` / `omp -p --mode=json --no-session --no-tools`,
   all reading the prompt from stdin). `agy` is the exception: its `-p` takes the
   prompt as a flag value and never reads stdin, so rvpm writes the prompt to a
   temp file and passes `agy -p "@<path>"` (the prompt grows past the Windows
   32 KB command-line limit, so it can't be inlined as an argument).
4. Parses the response (XML tags `<rvpm:plugin_entry>`, `<rvpm:init_lua>`,
   `<rvpm:before_lua>`, `<rvpm:after_lua>`, `<rvpm:explanation>`, plus
   `<rvpm:..._merged>` variants when existing content was provided).
5. Shows you the proposal and asks: **Apply / Chat / Hand off / Skip**.

**Apply** writes the proposed entry to `config.toml` and creates/updates
hook files under `{config_root}/plugins/<host>/<owner>/<repo>/`. When
existing files are present, you get a per-section choice for each hook
file (and for the `[[plugins]]` entry under `tune`):

- **Use FRESH** — overwrite with the AI's clean greenfield proposal.
- **Use MERGED** — overwrite with the AI's conservative variant that
  preserves your existing edits and adds AI suggestions on top.
- **Keep existing** — leave the file (or entry) untouched.

If a section has no existing content, only **Use FRESH** vs **Skip** is
offered.

**Chat** lets you give one-line feedback ("also add depends on plenary",
"actually, I want this eager"); rvpm rebuilds the prompt with your message
and the previous proposal, fetches an updated proposal, and re-prompts.

**Hand off** saves the latest prompt (initial + any chat refinements you
made) to a temp file, announces the path, and spawns the chosen CLI in
interactive mode with stdio inherited from your terminal. **rvpm hands
control over to the CLI** — load the saved prompt with the CLI's own
file-reading mechanism (e.g. `cat <path>` in claude-code, or copy-paste).
Your subsequent conversation is between you and the CLI, and its own
file-editing tools (Edit / Write in claude-code, etc.) are responsible
for any further changes to `config.toml` or hook files. rvpm does not
re-import the result.

> **Why a saved file instead of stdin pipe?** Tools like `claude-code`
> exit immediately when stdin closes, so a piped prompt can't keep the
> session interactive. The temp-file approach gives you the full prompt
> *and* an interactive session.

**Skip** discards the proposal but leaves the stub `[[plugins]]` entry that
was written before the AI was invoked, so you can edit it manually.

Requirements:

- The chosen CLI must be on `PATH`.
- It must be authenticated (rvpm doesn't manage API keys — it uses your
  existing CLI session).
- Network access for the CLI to talk to its provider.

When AI mode is active, the `auto_lazy` setting and the `--auto-lazy` /
`--no-lazy` flags are ignored — the AI handles trigger selection.

### Tuning existing plugins (`rvpm tune`)

`rvpm add --ai` only fires when you first install a plugin. For plugins
**already in `config.toml`**, use `rvpm tune` to apply the same chat-loop
flow to an existing entry:

```bash
rvpm tune                       # interactive picker
rvpm tune telescope             # fuzzy match on URL
rvpm tune folke/snacks.nvim --ai agy
```

The AI sees your **current `[[plugins]]` block**, the cloned plugin's
README/doc, **and any existing per-plugin hook files** on disk. It
returns two parallel proposals per section: a **fresh** clean redesign
and a **merged** conservative variant that preserves your edits.

At Apply time you get a per-section choice for the `[[plugins]]` entry
and each hook file: **Use FRESH** (overwrite with the clean redesign),
**Use MERGED** (overwrite while preserving your edits), or **Keep
existing** (no change).

If you choose **Use FRESH** for the `[[plugins]]` entry, that variant
**fully replaces** the existing entry — any field the AI omits is
dropped. The **Use MERGED** variant is the AI's best-effort to keep
your custom fields intact while applying targeted improvements. If
neither variant is right, pick **Keep existing** and refine via **Chat**
("don't change `rev`", "drop the build_lua line") then re-Apply.

`tune` is AI-only — `--no-ai` errors out. Use `rvpm set` for
non-AI tweaks.

</details>

<details>
<summary><b>Hooks — global & per-plugin Lua files</b></summary>

Global hooks (`before.lua` / `after.lua` directly under `{config_root}/`)
and per-plugin hooks (under `{config_root}/plugins/<host>/<owner>/<repo>/`)
are auto-discovered — no config entries needed.

**Global hooks** — place Lua files directly under `{config_root}/`
(default: `~/.config/rvpm/<appname>/`):

| File | Phase | When it runs |
|---|---|---|
| `before.lua` | 3 | After `load_lazy` helper is defined, before any per-plugin `init.lua` |
| `after.lua`  | 9 | After all lazy trigger registrations |

Useful for setup that must happen before plugins are initialised
(e.g. `vim.g.*` globals) or post-load orchestration that doesn't belong
to any single plugin.

**Per-plugin hooks** — drop Lua files under
`{config_root}/plugins/<host>/<owner>/<repo>/`:

| File | When it runs |
|---|---|
| `init.lua`   | Before `runtimepath` is touched (pre-rtp phase) |
| `before.lua` | Right after the plugin's rtp is added, before `plugin/*` is sourced |
| `after.lua`  | After `plugin/*` is sourced (safe to call plugin APIs) |

Example: `~/.config/rvpm/<appname>/plugins/github.com/nvim-telescope/telescope.nvim/after.lua`

```lua
require("telescope").setup({
  defaults = { layout_strategy = "vertical" },
})
vim.keymap.set("n", "<leader>ff", "<cmd>Telescope find_files<cr>")
```

The `setup({ ... })` half of that example can move into the plugin's
`opts` field, since it is plain data; `after.lua` then only carries the
keymap. Rule of thumb: **data-only setup goes in `opts`, anything that
needs a Lua function stays in `after.lua`** — and because rvpm runs
`opts` setup *before* `after.lua`, the hook still sees a fully set-up
plugin.

</details>

<details>
<summary><b>Colorscheme lazy loading</b></summary>

Lazy plugins that ship a `colors/` directory (containing `.vim` or `.lua`
files) automatically gain a `ColorSchemePre` autocmd handler at generate
time. No extra config field is required.

When Neovim processes `:colorscheme <name>`, it fires `ColorSchemePre`
before switching the scheme. rvpm intercepts this event, loads the
matching lazy plugin, then lets the colorscheme apply normally.

Eager plugins are unaffected: their `colors/` directory is already on
the runtimepath and Neovim finds it without any handler.

**Recommendation:** if you have multiple colorscheme plugins, mark all
but your active one as `lazy = true`. rvpm registers the
`ColorSchemePre` handler for each so they remain switchable on demand
without adding startup cost.

```toml
[[plugins]]
url  = "folke/tokyonight.nvim"
lazy = true  # explicit — no on_* triggers to auto-infer from

[[plugins]]
url  = "catppuccin/nvim"
name = "catppuccin"
lazy = true
```

> Colorscheme plugins don't have `on_*` triggers, so `lazy = true` must
> be written explicitly. rvpm handles the rest (scanning `colors/` and
> registering `ColorSchemePre`).

</details>

<details>
<summary><b>Tera templates — vars, env, OS helpers, conditionals</b></summary>

rvpm resolves `[vars]` first, then renders the full `config.toml` with
[Tera](https://keats.github.io/tera/) before parsing it. Both passes support
these variables and functions:

| Variable or function | Type | Description |
|---|---|---|
| `vars.*` | any | User-defined variables from `[vars]` |
| `env.*` | string | Environment variables (e.g. `{{ env.HOME }}`) |
| `is_windows()`, `is_linux()`, `is_mac()` | bool | Whether rvpm is running on Windows, Linux, or macOS, respectively |
| `system.os`, `system.arch` | string | OS and CPU architecture (e.g. `linux` and `x86_64`) |
| `system.user`, `system.host`, `system.cwd` | string | Username, hostname, and rvpm's current working directory |

Prefer `is_windows()` in new configs. The legacy `is_windows` boolean still
works in both `{% if is_windows %}` and `{{ is_windows }}`. The `env.*` lookup
is unchanged.

**Variables referencing other variables** — including forward references:

```toml
[vars]
base = "~/.cache/rvpm"
full = "{{ vars.base }}/custom"   # → "~/.cache/rvpm/custom"
platform = "{% if is_windows() %}win{% else %}unix{% endif %}"
local_build = '{{ system.cwd }}/build'

# Forward reference works too
greeting = "Hello {{ vars.name }}"
name = "yukimemi"
# greeting → "Hello yukimemi"
```

When interpolating `{{ system.cwd }}` into a TOML value, use single quotes
as in `local_build` above. Double-quoted TOML strings interpret Windows
backslashes as escape sequences.

**Conditional plugin inclusion** — `{% if %}` excludes plugins from
`loader.lua` entirely at generate time:

```toml
[vars]
use_blink = true
use_cmp = false

[options]

# ── Completion: pick one ─────────────────────────
{% if vars.use_blink %}
[[plugins]]
url = "saghen/blink.cmp"
on_event = ["InsertEnter", "CmdlineEnter"]
{% endif %}

{% if vars.use_cmp %}
[[plugins]]
url = "hrsh7th/nvim-cmp"
on_event = "InsertEnter"
{% endif %}
```

**Platform-specific plugins and build hooks:**

```toml
{% if is_windows() %}
[[plugins]]
url = "thinca/vim-winenv"
{% endif %}

[[plugins]]
url = "folke/snacks.nvim"
cond = "{{ is_windows() }}"  # runtime cond: kept in loader but guarded

[[plugins]]
url = "owner/win-only.nvim"
when = "{{ is_windows() }}"  # compile-time: excluded entirely off Windows

[[plugins]]
url = "owner/native.nvim"
{% if is_windows() %}
build = "cmd /c build.bat"
{% elif is_linux() or is_mac() %}
build_lua = 'require("native").build()'
{% endif %}
```

Put conditions for `[vars]` inside TOML string values. To select a build
hook, put the condition around `build` or `build_lua` inside `[[plugins]]`.

> **`{% if %}` vs `when` vs `cond`**: `{% if %}` and `when` both remove
> the plugin entirely at generate time — no clone, no merge, not in
> `loader.lua`. `when` is the per-`[[plugins]]` field form (no need to
> wrap the whole block in template tags); it renders via Tera, then a
> truthy result (`"true"` / `"1"` / `"yes"` / `"on"`) keeps the plugin.
> `cond` instead keeps the plugin in `loader.lua` but wraps it in
> `if <expr> then ... end` for runtime evaluation. `when` and `cond` can
> be combined: `when` gates compile-time, `cond` gates runtime.

</details>

<details>
<summary><b>chezmoi integration</b></summary>

If you manage your dotfiles with [chezmoi](https://www.chezmoi.io/), set
`chezmoi = true` and rvpm routes every write through the chezmoi
**source state** instead of mutating the target file directly —
preserving chezmoi's "source is truth" model:

```toml
[options]
chezmoi = true
```

Every mutation that touches `config.toml`, a global hook, or a
per-plugin hook (`rvpm add` / `set` / `remove` / `edit` / `config` /
`init --write`, plus the `e` / `s` / `d` action keys in `rvpm list`)
follows this flow:

1. **Resolve the source path.** rvpm asks chezmoi via
   `chezmoi source-path <target>`. If the target itself isn't managed,
   rvpm walks its ancestors until it hits a managed directory. This is
   how newly created per-plugin hook files under a managed
   `plugins/<host>/<owner>/<repo>/` parent get picked up.
2. **Write to the source file.** rvpm writes the new content into the
   resolved source path. The target file is not touched at this step.
3. **Apply back.** rvpm runs `chezmoi apply --force <target>` to
   materialise the change. `--force` is intentional — rvpm is the
   authoritative writer of these files.

Files whose ancestors aren't managed by chezmoi are left alone, so
enabling the flag is safe even when only part of your rvpm tree lives
in chezmoi.

**Limitations:**

- `.tmpl` sources are rejected. rvpm has its own Tera engine; writing
  into a `.tmpl` would silently corrupt the chezmoi template. Falls
  back to writing the target directly with a warning.
- If `chezmoi` is missing from `PATH`, rvpm warns loudly and writes to
  the target directly. The primary operation always succeeds.

</details>

<details>
<summary><b>External README renderer for <code>rvpm browse</code></b></summary>

The built-in `tui-markdown` pipeline handles most READMEs reasonably,
but can't match dedicated renderers like `mdcat` or `glow` for tables,
task lists, or themed output. Configure an external command and rvpm
pipes the raw README through it, rendering the ANSI output:

```toml
[options.browse]
# Most common: mdcat reads from stdin by default
readme_command = ["mdcat"]

# Pass terminal width explicitly (Tera-style `{{ name }}` placeholders)
# readme_command = ["mdcat", "--columns", "{{ width }}"]

# glow wants a file path
# readme_command = ["glow", "-s", "dark", "-w", "{{ width }}", "{{ file_path }}"]

# bat can also pretty-print markdown
# readme_command = ["bat", "--language=markdown", "--color=always"]
```

**Placeholders** use the same `{{ name }}` syntax as elsewhere
(whitespace optional). Unknown names are left literal:

- `{{ width }}` / `{{ height }}` — inner size of the README pane in cells
- `{{ file_path }}` — absolute path to a temp file containing the raw
  README (the command receives empty stdin when any `{{ file_* }}` is used)
- `{{ file_dir }}` / `{{ file_name }}` / `{{ file_stem }}` / `{{ file_ext }}`

**Contract & safeguards:**

- raw markdown goes to stdin (unless `{{ file_path }}` is used)
- stdout is read and ANSI escapes parsed via `ansi-to-tui`
- 3-second hard timeout per render; exceeding falls back silently
- exit code ≠ 0, empty output, or spawn failure also falls back, with a
  one-line warning in the title bar
- leave `readme_command` unset to keep the offline built-in renderer

</details>

<details>
<summary><b><code>rvpm list</code> — TUI key bindings</b></summary>

| Key | Action |
|---|---|
| `j` / `k` / `↓` / `↑` | Move selection |
| `g` / `Home` | Go to top |
| `G` / `End` | Go to bottom |
| `Ctrl-d` / `Ctrl-u` | Half page down / up |
| `Ctrl-f` / `Ctrl-b` | Full page down / up |
| `/` | Incremental search |
| `n` / `N` | Next / previous search result |
| `b` | Switch to `rvpm browse` TUI |
| `c` | Open `config.toml` in `$EDITOR` |
| `e` | Edit hooks for the selected row. On `[ Global hooks ]` (top row) it opens the global selector (Neovim init.lua / global before / global after); on a plugin row it opens that plugin's per-plugin init / before / after.lua |
| `s` | Set plugin options (lazy, merge, on_cmd, …) |
| `t` | AI tune (refine) the selected plugin's config |
| `T` | Pick a theme preset with live preview (`Enter` asks to confirm, `Enter`/`y` again applies + persists, `Esc` cancels) — see [TUI theme](docs/cli.md#tui-theme) |
| `S` | Sync all plugins |
| `R` | Sync all plugins with `--rebuild` (force-run every `build` command, even no-op pulls) |
| `u` | Update selected plugin |
| `U` | Update all plugins |
| `d` | Remove selected plugin |
| `o` | Open selected plugin's repository in the default browser |
| `?` | Toggle help popup |
| `q` / `Esc` | Quit |

</details>

<details>
<summary><b><code>rvpm browse</code> — TUI key bindings & caching</b></summary>

`rvpm browse` fetches up to ~300 repositories tagged with the
`neovim-plugin` topic, displays them in a split-pane TUI with a
GitHub-flavored markdown preview, and installs the selected plugin into
your `config.toml` on `Enter`. Plugins already in `config.toml` are
marked with a green `✓`.

Navigation keys are **focus-aware** — press `Tab` to switch panes:

| Key | List focused | README focused |
|---|---|---|
| `j` / `k` / `↓` / `↑` | Move selection | Scroll line |
| `g` / `Home` | Go to top | Scroll to top |
| `G` / `End` | Go to bottom | Scroll to bottom |
| `Ctrl-d` / `Ctrl-u` | Half page down / up | Half page scroll |
| `Ctrl-f` / `Ctrl-b` | Full page down / up | Full page scroll |

| Key | Action |
|---|---|
| `Tab` | Switch focus between list and README |
| `/` | Local incremental search over `name + description + topics` |
| `n` / `N` | Jump to next / previous search match |
| `S` | GitHub API search (`topic:neovim-plugin <query>`, replaces list) |
| `Enter` | Add the selected plugin to `config.toml` (warns if already installed) |
| `l` | Switch to `rvpm list` TUI |
| `c` | Open `config.toml` in `$EDITOR` |
| `o` | Open the plugin's GitHub page in your default browser |
| `s` | Cycle sort mode (`stars` / `updated` / `name`) |
| `R` | Clear the search cache and re-fetch |
| `?` | Toggle help popup |
| `q` | Quit |
| `Esc` | Cancel active input (`/` or `S`); quit otherwise |

**Caching:** search results are cached for 24 hours under
`{cache_root}/browse/`; READMEs for 7 days. Press `R` to force-refresh
the search cache.

**Network:** browse needs network access to `api.github.com` and
`raw.githubusercontent.com`. Other commands work offline once plugins
are cloned.

</details>

<details>
<summary><b>Loader model — 9 phases</b></summary>

```text
Phase 1: vim.go.loadplugins = false         -- disable Neovim's auto-source
Phase 2: load_lazy helper                   -- runtime loader for lazy plugins
Phase 3: global before.lua                  -- ~/.config/rvpm/<appname>/before.lua
Phase 4: all init.lua (dependency order)    -- pre-rtp phase
Phase 5: rtp:append(merged_dir)             -- once, if any merge=true plugins
Phase 6: eager plugins in dependency order:
             if not merge: rtp:append(plugin_path)
             before.lua
             source plugin/**/*.{vim,lua}    -- pre-globbed at generate time
             source ftdetect/** in augroup filetypedetect
             source after/plugin/**
             require("<main>").setup(<opts>) -- only when `opts` is set
             after.lua
             User autocmd "rvpm_loaded_<name>"
Phase 7: lazy trigger registrations         -- on_cmd / on_ft / on_map / etc
Phase 8: ColorSchemePre handlers            -- auto-registered for lazy plugins
                                              --   whose colors/ dir was detected at
                                              --   generate time (no config needed)
Phase 9: global after.lua                   -- ~/.config/rvpm/<appname>/after.lua
```

Because file lists are baked in at `rvpm generate` time, the loader does
zero runtime glob work. `rvpm sync` (or `rvpm generate`) pays the I/O
cost; Neovim startup just sources a fixed list of files.

The same holds for `opts`: the module name and the Lua table literal are
resolved at generate time, so the setup call costs nothing to look up at
startup. For a lazy plugin it lives inside the trigger callback, in the
same slot — after `after/plugin/**`, before `after.lua`.

</details>

<details>
<summary><b>Lockfile — reproducible plugin versions</b></summary>

`rvpm sync` writes `<config_root>/rvpm.lock` alongside `config.toml`,
recording the resolved commit hash of every installed plugin. Commit it
to your dotfiles and any machine running `rvpm sync` reproduces the
exact plugin set — the same workflow `lazy.nvim` provides via
`lazy-lock.json`.

```toml
# rvpm.lock — generated by rvpm. Commit this alongside config.toml for reproducibility.
# Do not edit by hand; run `rvpm sync` or `rvpm update` to refresh.

version = 1

[[plugins]]
name = "snacks.nvim"
url = "folke/snacks.nvim"
commit = "abc123def456..."
```

**Priority per plugin:** `rev` (explicit, in `config.toml`) > lockfile
commit > branch HEAD. So `rev = "v1.2.3"` always wins; the lockfile
fills in for plugins without an explicit pin; the old "pull latest"
behaviour only kicks in when neither is set. `dev = true` plugins are
excluded (pinning local work-in-progress doesn't make sense).

**Command interactions:**

| Command | Lockfile behaviour |
|---|---|
| `rvpm sync` | Read `rvpm.lock` → check out locked commits → write new HEADs back → drop entries for plugins removed from `config.toml` |
| `rvpm sync --frozen` | Bail before syncing if any non-dev plugin is missing from `rvpm.lock` **or** has a URL mismatch (stale entry). For CI / fresh clones that require strict reproducibility |
| `rvpm sync --no-lock` | Skip `rvpm.lock` entirely. Existing file on disk is untouched |
| `rvpm update [query]` | Always pull latest, then upsert new HEADs. Partial updates preserve untouched entries |
| `rvpm add <repo>` | Write the freshly-installed plugin's HEAD into `rvpm.lock` |

The `--frozen` check also catches URL changes: if `config.toml` points
at `owner/foo.nvim` but the lockfile entry's `url` is for a different
repo, the run errors out cleanly instead of checking out a stale commit
against the wrong repository.

`--frozen` and `--no-lock` together is a contradiction (one demands
the lockfile, the other ignores it) and is rejected up-front so CI
operators notice the mistake.

</details>

<details>
<summary><b>Merge strategy — file-level hard links</b></summary>

When `merge = true`, the plugin's runtime files are **hard-linked at
the file level** into `{cache_root}/plugins/merged/`. All `merge = true`
plugins share a single `vim.opt.rtp:append(merged_dir)` call, keeping
`&runtimepath` lean even with many eager plugins.

File-level linking matters when multiple plugins place files under the
same directory (e.g., several cmp-related plugins dropping files into
`lua/cmp/`). The naive directory-link approach loses the later plugin's
contents; rvpm walks each plugin recursively and hard-links individual
files, surfacing any path collision in a `first-wins` summary at the
end of `sync` / `generate`.

Hard links work on Windows without admin rights (unlike symbolic links)
and on every Unix; they only require the source and target to be on the
same volume — and rvpm keeps both `repos/` and `merged/` under
`<cache_root>` for that reason. If a hard link fails (cross-volume,
non-NTFS quirks), the link falls back to a copy.

Plugin-root metadata (`README.md`, `LICENSE`, `Makefile`, `*.toml`,
`package.json`, etc.) is skipped — it's not on any runtimepath and
just adds noise. Dotfiles at any depth (`.gitignore`, `.luarc.json`)
are skipped for the same reason. Only the standard rtp directories
(`plugin/`, `lua/`, `doc/`, `ftplugin/`, `colors/`, `queries/`,
`tutor/`, …) plus `denops/` (for
[denops.vim](https://github.com/vim-denops/denops.vim) TypeScript
plugins) are walked.

</details>

<details>
<summary><b>Dependency ordering &amp; lazy→eager promotion</b></summary>

`depends` fields are topologically sorted. Cycles and missing
dependencies emit warnings instead of hard-failing (resilience
principle). Sort order is preserved through to the generated
`loader.lua`, so `before.lua` / `after.lua` hooks run in the correct
order relative to dependencies.

Beyond ordering, `depends` also affects **loading**:

- **Eager plugin → lazy dep**: a pre-pass during `generate_loader`
  detects this and auto-promotes the lazy dependency to eager,
  printing a note to stderr. This ensures the dep is unconditionally
  available before the eager plugin sources its files.
- **Lazy plugin → lazy dep**: the dependency is loaded on-demand. When
  the trigger fires, the generated callback calls `load_lazy` for each
  lazy dep (in dependency order) before loading the plugin itself. A
  double-load guard (`if _G["rvpm_loaded_" .. name] then return end`)
  prevents redundant sourcing when multiple plugins share the same dep.

</details>

<details>
<summary><b>More command examples</b></summary>

```sh
# ── Sync & generate ──────────────────────────────────────

# Clone/pull everything and regenerate loader.lua
rvpm sync

# Same, but also remove plugin dirs no longer in config.toml
rvpm sync --prune

# Only regenerate loader.lua (after editing init/before/after.lua)
rvpm generate

# ── Add / remove ─────────────────────────────────────────

rvpm add folke/snacks.nvim
rvpm add nvim-telescope/telescope.nvim --name telescope

# Remove interactively (fuzzy-select prompt)
rvpm remove

# Remove by name match
rvpm remove telescope

# ── Edit per-plugin hooks ────────────────────────────────

# Pick a plugin interactively, then pick which file to edit
rvpm edit

# Jump straight to a specific file (skips both selectors)
rvpm edit telescope --after
rvpm edit snacks --init
rvpm edit lspconfig --before

# ── Edit global hooks ────────────────────────────────────

rvpm edit --global             # interactive: pick init / before / after
rvpm edit --global --init      # Neovim's own init.lua (~/.config/<appname>/init.lua)
rvpm edit --global --before    # phase 3
rvpm edit --global --after     # phase 9

# ── Set plugin options ───────────────────────────────────

# Interactive mode (fuzzy-select plugin → pick option → edit)
rvpm set

# Non-interactive: set multiple flags at once
rvpm set telescope --lazy true --on-cmd "Telescope"
rvpm set nvim-cmp --on-event '["InsertEnter", "CmdlineEnter"]'

# on_map with full JSON object form (mode + desc)
rvpm set which-key --on-map '{"lhs":"<leader>?","mode":["n","x"],"desc":"Which Key"}'

# Pin to a specific tag
rvpm set telescope --rev "0.1.8"

# ── Diagnostics & history ────────────────────────────────

# Diagnose config / state / Neovim wiring / external tools
rvpm doctor

# Show what commits landed on the last sync / update
rvpm log

# Last 5 runs, with README/CHANGELOG/doc patches inline
rvpm log --last 5 --diff

# Filter by plugin name substring
rvpm log telescope

# ── List ─────────────────────────────────────────────────

# TUI with interactive actions
rvpm list

# Plain text for scripting / piping
rvpm list --no-tui
rvpm list --no-tui | grep Missing
```

</details>

<details>
<summary><b><code>rvpm profile --json</code> schema</b></summary>

```json
{
  "total_startup_ms": 761.8,
  "runs": 3,
  "nvim_version": "NVIM v0.13.0-dev-...",
  "no_merge": false,
  "no_instrument": false,
  "phase_timeline": [
    { "name": "phase-3", "duration_ms": 22.19 },
    { "name": "phase-6", "duration_ms": 387.92 }
  ],
  "plugins": [
    {
      "name": "[user config]",
      "total_self_ms": 111.97,
      "total_sourced_ms": 705.40,
      "init_ms": 0.0,
      "load_ms": 0.0,
      "trig_ms": 0.0,
      "file_count": 1,
      "is_managed": false,
      "lazy": false,
      "top_files": [
        { "path": "init.lua", "self_ms": 111.97, "sourced_ms": 705.40 }
      ],
      "require_trace": {
        "module": "(startup)",
        "self_ms": 112.0,
        "sourced_ms": 705.4,
        "children": [
          {
            "module": "user.plugins",
            "self_ms": 73.12,
            "sourced_ms": 425.12,
            "children": [
              { "module": "user.lsp.servers", "self_ms": 85.34, "sourced_ms": 85.34, "children": [] }
            ]
          },
          { "module": "user.keymaps", "self_ms": 42.11, "sourced_ms": 42.11, "children": [] }
        ]
      }
    }
  ]
}
```

**Key notes:**

- `phase_timeline` is present only when the run was instrumented (absent under `--no-instrument`).
- Every plugin has `top_files` (up to 10 heaviest `self_ms` files).
- `require_trace` is present only on the `[user config]` pseudo-plugin and only when the require tracer ran — `--no-instrument` suppresses it.
- `require_trace.sourced_ms` is wall-clock time including descendants; `self_ms = sourced_ms - Σ children.sourced_ms`, clamped to `0.0`.
- `require_trace.module == "(startup)"` at the root — the tracer is installed via `--cmd luafile`, so the root covers the whole span from Neovim process start to `VimLeavePre`, not just user `init.lua`. Plugin-table `total` for `[user config]` is a different scope (the sum of `--startuptime` `sourcing` entries for every file rvpm attributes to the config roots, typically `init.lua` plus the global `before.lua` / `after.lua` hooks), so the two numbers won't match and that's expected.
- All `*_ms` fields are f64 milliseconds averaged across `runs`.

</details>

## Development

```sh
# Build
cargo build

# Run the full test suite
cargo test

# Format check / lint
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings

# Inspect the generated loader from the sample fixture
cargo test dump_full_sample_loader -- --ignored --nocapture
```

rvpm is developed with **TDD**: tests come first, and new behaviors are
covered by either unit or integration tests before implementation.

## Companion plugin

[**rvpm.nvim**](https://github.com/yukimemi/rvpm.nvim) is a thin
Neovim Lua layer that exposes `rvpm` as `:Rvpm <sub>` — async
`vim.system` dispatch for non-interactive commands, a floating
terminal for the TUIs (`list` / `browse` / `edit` / …), completion
over `config.toml` plugin names, a BufWritePost auto-generate
autocmd (with chezmoi re-add routing when `options.chezmoi = true`),
and `:checkhealth rvpm` on top of `rvpm doctor`.

The CLI remains the source of truth. rvpm.nvim just shortens the
feedback loop when you'd rather not leave the editor.

```sh
rvpm add yukimemi/rvpm.nvim
```

## Acknowledgments

- **[lazy.nvim](https://github.com/folke/lazy.nvim)** — design inspiration
  for the plugin loading model and lazy trigger patterns.
- **[dvpm](https://github.com/yukimemi/dvpm)** — predecessor project (Deno-based).

## License

MIT — see [LICENSE](LICENSE).
