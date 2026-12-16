use anyhow::Result;
use serde::Deserialize;
use std::hash::{BuildHasher, RandomState};
use teravars::{Context, Engine};

// `Plugin.setup` が `toml::Value` (中に f64 を含みうる) を持つため `Eq` は付けられない。
// 比較は test の `assert_eq!` 用途しかないので `PartialEq` で足りる。
#[derive(Debug, Deserialize, PartialEq)]
pub struct Config {
    pub vars: Option<serde_json::Value>,
    pub options: Options,
    #[serde(default)]
    pub plugins: Vec<Plugin>,
}

/// TUI で使用するアイコンスタイル。
#[derive(Debug, Deserialize, PartialEq, Eq, Clone, Copy, Default)]
#[serde(rename_all = "lowercase")]
pub enum IconStyle {
    /// Nerd Font アイコン (デフォルト)
    #[default]
    Nerd,
    /// 標準 Unicode 記号 (○ ↻ ✓ ✗ 等)
    Unicode,
    /// ASCII のみ (. * + x 等)
    Ascii,
}

/// `rvpm add` が `config.toml` に書き込む URL の表記スタイル。
#[derive(Debug, Deserialize, PartialEq, Eq, Clone, Copy, Default)]
#[serde(rename_all = "lowercase")]
pub enum UrlStyle {
    /// `owner/repo` (GitHub 省略形、デフォルト)
    #[default]
    Short,
    /// `https://github.com/owner/repo` (full URL)
    Full,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Clone)]
pub struct Options {
    /// per-plugin init/before/after.lua の置き場。
    /// 未指定なら `~/.config/rvpm/<appname>/plugins`。
    pub config_root: Option<String>,
    /// git 並列実行数 (default: 13)。
    pub concurrency: Option<usize>,
    /// rvpm のキャッシュ root。
    /// 未指定なら `~/.cache/rvpm/<appname>`。
    /// `repos/`, `merged/`, `loader.lua` がこの配下に配置される。
    pub cache_root: Option<String>,
    /// TUI アイコンスタイル: "nerd" (default), "unicode", "ascii"
    #[serde(default)]
    pub icons: IconStyle,
    #[serde(default)]
    pub theme: crate::theme::Theme,
    /// 直近に `rvpm list` の theme picker (`T` キー) で選んだ preset 名。
    /// 純粋に情報用途 — 実際に描画で使われる色は常に `theme` (上記) が持つ。
    /// picker が再度開かれたとき、どの行を選択済み表示するかにだけ使う。
    #[serde(default)]
    pub theme_preset: Option<String>,
    /// user 定義の named theme preset。`[options.theme_presets.<name>]` は
    /// `[options.theme]` と同じ緩やかな per-field parsing (`Theme` の
    /// `Deserialize`) を使う。`rvpm list` の theme picker (`T` キー) で
    /// 組み込み preset (`crate::theme::builtin_presets()`) と並んで選択肢に
    /// 出る。同名の組み込み preset があれば custom 側が勝つ
    /// (`Config::theme_preset_list` 参照)。
    #[serde(default)]
    pub theme_presets: std::collections::BTreeMap<String, crate::theme::Theme>,
    /// chezmoi 連携を有効にするか。`true` なら rvpm が `config.toml` や
    /// per-plugin hook を書き換えた後に `chezmoi re-add` / `chezmoi add` を
    /// 自動実行して source 側へ同期する。`chezmoi` コマンドが無い環境では
    /// 静かにスキップ。デフォルト `false`。
    #[serde(default)]
    pub chezmoi: bool,
    /// `true` なら `sync` / `generate` 完了時に自動で `rvpm clean` 相当の処理
    /// (config.toml に無いプラグインディレクトリの削除) を実行する。
    /// `sync --prune` を毎回明示しなくてよくなる。デフォルト `false`。
    #[serde(default)]
    pub auto_clean: bool,
    /// `true` (デフォルト) なら `sync` / `generate` 完了時に `nvim --headless` を
    /// 起動して helptags を自動生成する。lazy プラグインは runtimepath に載らない
    /// ため、rvpm 側で対象 `doc/` ディレクトリを列挙して `:helptags <path>` を
    /// 個別実行する。`nvim` が PATH に無い場合は警告して skip (resilience)。
    #[serde(default = "default_auto_helptags")]
    pub auto_helptags: bool,
    /// `true` なら "Full merge" 対象 (eager + merge=true) **以外** の全プラグインで
    /// `doc/` を `merged/doc/` に hard-link 集約し、 rtp は doc 抜きの
    /// `views/<plug>/` 経由で投入する (#119)。デフォルト `false`。
    ///
    /// 効果:
    /// - lazy plugin でも trigger 発火**前**から `:help <topic>` が引ける
    ///   (元々 trigger 後にしか引けなかったやつが起動時から見える)
    /// - lazy / eager+merge=false 問わず `:tselect` で重複候補が出ない
    ///   (rtp 投入が doc を持たない view 経由になるため、`<plugin>/doc/` が
    ///   rtp と重ならない)
    /// - 集約された `merged/doc/tags` を 1 回の `:helptags` で生成できる
    ///
    /// トレードオフ: 未ロードプラグインの help も引けるようになる (人による)。
    /// `doc/` 同名ファイルの衝突は first-wins (`merge_conflicts.json` で記録)。
    ///
    /// per-plugin override は `[[plugins]] merge_doc = true|false` で。
    /// `cond` が指定された plugin では未指定 (None) の場合のみ自動で `false` 化される。
    #[serde(default)]
    pub merge_doc: bool,
    /// `rvpm add` が `config.toml` に書き込む URL の形式。
    /// - `"short"` (デフォルト): `owner/repo`
    /// - `"full"`: `https://github.com/owner/repo`
    ///
    /// GitHub 以外の URL (gitlab 等) はこの設定に関わらずそのまま保存される。
    #[serde(default)]
    pub url_style: UrlStyle,
    /// `rvpm browse` の README preview 用オプション。
    #[serde(default)]
    pub browse: BrowseOptions,
    /// `rvpm sync` の fetch staleness window。humantime-lite 書式
    /// (`"6h" / "30m" / "1d" / "45s" / "0"`)。
    ///
    /// - 未指定 → デフォルト `"6h"`
    /// - `"0"` → cache 無効 (毎回 fetch、v3.18 以前の挙動)
    /// - 不正な値 → warn を出して `"6h"` にフォールバック (resilience)
    ///
    /// プラグイン単位で「前回 fetch から window 以内」なら sync 時の
    /// `git fetch` をスキップする。CLI からは `rvpm sync --refresh` / `--no-refresh`
    /// で上書き可能。
    pub fetch_interval: Option<String>,
    /// Supply-chain cooldown (minimum release age)。humantime-lite 書式
    /// (`"1d" / "12h" / "0"`)。
    ///
    /// `rvpm update` は remote の新しい commit を**最初に観測してから**この期間が
    /// 経過するまで、その commit へ進まない (npm / pnpm の `minimumReleaseAge`、
    /// lazy.nvim#2141 と同じ発想)。悪性 commit は大抵数時間〜数日で検出・撤去
    /// されるため、「新しすぎる commit を掴まない」だけで攻撃ウィンドウの大半を
    /// 回避できる。tip が若い間は、観測済みで熟成済みの直近 commit へ代わりに
    /// 前進する (アクティブな plugin でも cooldown ぶん遅れで追従し続ける)。
    ///
    /// - 未指定 → **デフォルト ON** で `"1d"` (pnpm 11 と同じ既定)
    /// - `"0"` → 明示的に無効化
    /// - 不正な値 → warn を出して **1d にフォールバック** (安全機構なので
    ///   fail-open にしない; fetch_interval と逆方向の倒し方)
    ///
    /// per-plugin override は `[[plugins]] cooldown = "..."` (`"0"` で個別
    /// opt-out)。明示 `rev` ピン / dev plugin / 初回インストールは対象外。
    /// CLI からは `rvpm update --no-cooldown` で 1 回だけバイパスできる。
    pub cooldown: Option<String>,
    /// `rvpm add` のスキャン後 auto-lazy 提案ポリシー (#87)。
    ///
    /// - `"ask"` (default): TTY なら対話プロンプトを出す、非 TTY なら skip。
    /// - `"always"`: scan で何か見つかれば無条件で採用 (非 TTY script 向け)。
    /// - `"never"`: scan 自体を skip、eager add。
    ///
    /// CLI の `--auto-lazy` / `--no-lazy` で per-call 上書き可能。
    #[serde(default)]
    pub auto_lazy: AutoLazyPolicy,
    /// AI-assisted `rvpm add` の backend (#93)。
    ///
    /// - `"off"` (default): 静的 scan + auto_lazy 路を従来通り使う。
    /// - `"claude"` / `"gemini"` / `"codex"`: 該当 CLI を subprocess 起動して
    ///   `[[plugins]]` 全体 + 必要な hook を設計させる。**`auto_lazy` は無視**
    ///   される (AI が end-to-end で構成する)。
    ///
    /// CLI の `--ai <backend>` / `--no-ai` で per-call 上書き可能。
    /// 該当 CLI が PATH に無ければ `rvpm add` はエラーで停止する (静的 scan に
    /// 自動 fallback はしない — user の意図 = AI を使うが明示的なため)。
    #[serde(default)]
    pub ai: AiBackend,
    /// `[options.omp]` — model / thinking-level overrides, used only when the
    /// effective AI backend is `omp`. Unset fields defer to omp's own settings.
    #[serde(default)]
    pub omp: OmpOptions,
    /// AI 出力の自然言語 (#93)。`<rvpm:explanation>` の本文や、対話モードでの
    /// 応答言語に反映される。XML tag 構造そのものは英語固定。
    ///
    /// デフォルト `"en"`。`"ja"` 等の BCP-47 風コード or 自由文字列を許す
    /// (AI が自然言語名で受け付けてくれるので)。
    #[serde(default = "default_ai_language")]
    pub ai_language: String,
    /// バックグラウンド self-update の挙動 (`off` / `notify` / `install`)。
    /// 既定は `install` (opt-out): `rvpm <subcommand>` 実行時にバックグラウンドで
    /// GitHub releases を確認し、新版があれば**静かにダウンロードして差し替える**。
    /// 走行中プロセスは旧バイナリのまま動き、新版は次回起動で反映される。
    /// `notify` は旧来の「banner で案内するだけ・install しない」挙動。
    /// `off` で完全無効。 ネットワーク失敗 / rate limit は silent skip。
    /// 環境変数 `RVPM_NO_AUTOUPDATE=1` でも (config より優先して) 無効化できる。
    ///
    /// 未指定時は下の deprecated な `auto_update_check` を見て解決する
    /// ([`Options::update_mode`])。
    #[serde(default)]
    pub auto_update: Option<AutoUpdateMode>,
    /// **Deprecated**: `auto_update` の旧名 (bool)。`true` → `notify`、
    /// `false` → `off` に写像される。`auto_update` が明示されていれば無視される。
    /// 残してあるのは、 更新を切っていた既存 config (`auto_update_check = false`)
    /// が新既定の `install` に化けて勝手に更新されてしまう事故を防ぐため。
    #[serde(default)]
    pub auto_update_check: Option<bool>,
    /// 自動 update check の throttle 間隔 (humantime 書式: `"24h"` / `"1d"` 等)。
    /// 未指定なら `"24h"`、 不正値は warn 後 default に fallback。
    pub update_check_interval: Option<String>,
}

/// `options.auto_update` が取る 3 値。 既定は `install` (opt-out)。
#[derive(Debug, Deserialize, PartialEq, Eq, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum AutoUpdateMode {
    /// 自動更新チェックを一切しない。
    Off,
    /// 新版があれば banner で案内するだけ (install はしない)。
    Notify,
    /// 新版を静かにダウンロード + 差し替え、 次回起動で反映する (既定)。
    #[default]
    Install,
}

impl Options {
    /// 実効的な [`AutoUpdateMode`] を解決する。 `auto_update` が明示されていれば
    /// それを、 無ければ deprecated な `auto_update_check` (`true`→`notify` /
    /// `false`→`off`) を、 どちらも無ければ既定 (`install`) を返す。
    pub fn update_mode(&self) -> AutoUpdateMode {
        if let Some(mode) = self.auto_update {
            return mode;
        }
        match self.auto_update_check {
            Some(true) => AutoUpdateMode::Notify,
            Some(false) => AutoUpdateMode::Off,
            None => AutoUpdateMode::default(),
        }
    }

    /// 組み込み preset (`crate::theme::builtin_presets()`) と
    /// `[options.theme_presets]` の custom preset をマージして、
    /// `rvpm list` の theme picker (`T` キー) に出す選択肢を返す。
    /// アルファベット順、同名なら custom 側が組み込みを上書きする
    /// (`(name, theme, is_custom)` の `is_custom` で picker がラベル付けできる)。
    pub fn theme_preset_list(&self) -> Vec<(String, crate::theme::Theme, bool)> {
        let mut presets: std::collections::BTreeMap<String, (crate::theme::Theme, bool)> =
            crate::theme::builtin_presets()
                .into_iter()
                .map(|(name, theme)| (name.to_string(), (theme, false)))
                .collect();
        for (name, theme) in &self.theme_presets {
            presets.insert(name.clone(), (*theme, true));
        }
        presets
            .into_iter()
            .map(|(name, (theme, is_custom))| (name, theme, is_custom))
            .collect()
    }
}

fn default_ai_language() -> String {
    "en".to_string()
}

/// `options.auto_lazy` が取る 3 値。
#[derive(Debug, Deserialize, PartialEq, Eq, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum AutoLazyPolicy {
    /// TTY なら対話プロンプト、非 TTY なら skip (default)。
    #[default]
    Ask,
    /// scan 結果があれば無条件で採用。
    Always,
    /// scan 自体を skip。
    Never,
}

/// `options.ai` が取る値。`"off"` 以外を指定すると `rvpm add` は AI subprocess 路に
/// 切り替わる (静的 scan + `auto_lazy` の路は完全に bypass)。
#[derive(Debug, Deserialize, PartialEq, Eq, Default, Clone, Copy, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum AiBackend {
    /// Use the static scan + auto_lazy flow (default).
    #[default]
    Off,
    /// Spawn the `claude` CLI as a subprocess.
    Claude,
    /// Spawn the `gemini` CLI as a subprocess (deprecated — see `agy`).
    ///
    /// Google retired Gemini CLI for Free / AI Pro / Ultra personal accounts on
    /// 2026-06-18 in favour of Antigravity CLI (`agy`). Kept because paid Google
    /// Cloud API keys and Enterprise licences still work against it.
    Gemini,
    /// Spawn the `agy` (Antigravity) CLI as a subprocess — the Gemini CLI successor.
    Agy,
    /// Spawn the `codex` CLI as a subprocess.
    Codex,
    /// Spawn the `opencode` CLI as a subprocess.
    Opencode,
    /// Spawn the `omp` (Oh My Pi) CLI as a subprocess.
    Omp,
}

impl Default for Options {
    /// `Options::default()` は serde の `#[serde(default = ...)]` と一致させる。
    /// 特に `auto_helptags` は serde では `true` がデフォルトなので、derive Default
    /// を使うと `false` になり parse 経由 vs 直接構築で挙動が分かれる。
    fn default() -> Self {
        Self {
            config_root: None,
            concurrency: None,
            cache_root: None,
            icons: IconStyle::default(),
            theme: crate::theme::Theme::default(),
            theme_preset: None,
            theme_presets: std::collections::BTreeMap::new(),
            chezmoi: false,
            auto_clean: false,
            auto_helptags: default_auto_helptags(),
            merge_doc: false,
            url_style: UrlStyle::default(),
            browse: BrowseOptions::default(),
            fetch_interval: None,
            cooldown: None,
            auto_lazy: AutoLazyPolicy::default(),
            ai: AiBackend::default(),
            omp: OmpOptions::default(),
            ai_language: default_ai_language(),
            auto_update: None,
            auto_update_check: None,
            update_check_interval: None,
        }
    }
}

/// `[options.omp]`: how rvpm drives the `omp` CLI when `ai = "omp"`.
#[derive(Debug, PartialEq, Eq, Default, Clone)]
pub struct OmpOptions {
    /// Passed as `--model` (fuzzy `"opus"` or exact `"provider/model"`).
    pub model: Option<String>,
    /// Passed as `--thinking`.
    pub thinking: Option<OmpThinking>,
}

impl<'de> Deserialize<'de> for OmpOptions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut options = Self::default();
        for (key, value) in toml::Table::deserialize(deserializer)? {
            let result = match key.as_str() {
                "model" => value.try_into().map(|model| options.model = Some(model)),
                "thinking" => value
                    .try_into()
                    .map(|thinking| options.thinking = Some(thinking)),
                _ => {
                    eprintln!("Warning: unknown [options.omp] key `{key}`; ignoring");
                    continue;
                }
            };
            if let Err(err) = result {
                eprintln!("Warning: invalid options.omp.{key}: {err}; ignoring");
            }
        }
        Ok(options)
    }
}

/// Accepted `omp --thinking` levels.
#[derive(Debug, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum OmpThinking {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Auto,
}

impl OmpThinking {
    pub fn as_str(self) -> &'static str {
        match self {
            OmpThinking::Off => "off",
            OmpThinking::Minimal => "minimal",
            OmpThinking::Low => "low",
            OmpThinking::Medium => "medium",
            OmpThinking::High => "high",
            OmpThinking::Xhigh => "xhigh",
            OmpThinking::Max => "max",
            OmpThinking::Auto => "auto",
        }
    }
}

/// `[options.browse]` 以下に置く、`rvpm browse` TUI 固有の設定。
#[derive(Debug, Deserialize, PartialEq, Eq, Default, Clone)]
pub struct BrowseOptions {
    /// README 表示を整形する外部コマンド。未設定/空なら内蔵 `tui-markdown`
    /// パイプラインを使う (offline fallback)。
    ///
    /// 受け渡し規約:
    /// - 生 README markdown は **stdin** に渡る。
    /// - コマンドの **stdout** を取り込んで、ANSI エスケープを
    ///   `ansi-to-tui` 経由で解釈して描画する。ANSI 対応の renderer
    ///   (`mdcat`, `glow -s dark`, `bat --language=markdown --color=always`
    ///   等) を想定。
    /// - 実行タイムアウトは 3 秒。超過した場合は fallback。
    /// - 各引数内で **Tera 風の `{{ name }}` 記法** の placeholder が展開される
    ///   (rvpm 他箇所の `[vars]` / テンプレートと統一、空白有無は任意):
    ///   - `{{ width }}` — README pane の内側幅 (列数)
    ///   - `{{ height }}` — 内側高さ
    ///   - `{{ file_path }}` — 生 markdown を書き出した tempfile 絶対パス
    ///     (使った場合 stdin 経由では渡さない)
    ///   - `{{ file_dir }}` — `{{ file_path }}` の親ディレクトリ
    ///   - `{{ file_name }}` — `{{ file_path }}` のファイル名部分
    ///   - `{{ file_stem }}` — `{{ file_name }}` から拡張子を除いた部分
    ///   - `{{ file_ext }}` — 拡張子 (dot 無し、例: `md`)
    ///
    /// 例:
    /// ```toml
    /// [options.browse]
    /// readme_command = ["mdcat"]
    /// # readme_command = ["mdcat", "--columns", "{{ width }}"]
    /// # readme_command = ["glow", "-s", "dark", "-w", "{{ width }}", "{{ file_path }}"]
    /// # readme_command = ["bat", "--language=markdown", "--color=always"]
    /// ```
    #[serde(default)]
    pub readme_command: Option<Vec<String>>,
}

/// Keymap 仕様. TOML では文字列 (`"<leader>f"`) またはテーブル
/// (`{ lhs = "<leader>f", mode = ["n", "x"], desc = "..." }`) で記述可能。
#[derive(Debug, PartialEq, Eq, Clone, Default)]
pub struct MapSpec {
    pub lhs: String,
    /// 空の場合は normal mode (`"n"`) として扱う。
    pub mode: Vec<String>,
    pub desc: Option<String>,
}

impl MapSpec {
    /// 空 mode を `["n"]` に正規化した Vec を返す。
    pub fn modes_or_default(&self) -> Vec<String> {
        if self.mode.is_empty() {
            vec!["n".to_string()]
        } else {
            self.mode.clone()
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Default, Clone)]
pub struct Plugin {
    pub name: Option<String>,
    pub url: String,
    pub dst: Option<String>,
    /// None = 未指定 (on_* があれば自動 true), Some(false) = 明示 eager, Some(true) = 明示 lazy
    #[serde(default, rename = "lazy")]
    pub lazy_raw: Option<bool>,
    /// parse 後に解決された値。コード上はこちらを参照する。
    #[serde(skip)]
    pub lazy: bool,
    #[serde(default = "default_merge")]
    pub merge: bool,
    /// `merge_doc` の per-plugin override (#119)。
    /// - `Some(true)` → `merge=true && eager` (=Full merge) でない限り、
    ///   `doc/` を `merged/doc/` に集約し rtp は `views/<plug>/` 経由
    /// - `Some(false)` → 集約しない (たとえ `options.merge_doc=true` でも)
    /// - `None` → `options.merge_doc` の値を継承 (`cond` 指定時はこの場合のみ
    ///   自動 false 化される)
    #[serde(default)]
    pub merge_doc: Option<bool>,
    /// この plugin の `setup()` 呼び出し指定。
    ///
    /// **フィールドの存在そのものがスイッチ** — 書けば rvpm が
    /// `require("<module>").setup(<opts>)` を生成し、書かなければ setup は
    /// 一切呼ばない (hook 任せ)。書ける形は 3 つ:
    ///
    /// ```toml
    /// setup = {}                                  # 引数なしで setup を呼ぶ
    /// setup = { notify = true }                   # table 全体が setup() の引数
    /// setup = { main = "mini.pick", opts = {} }   # require 先 module を明示
    /// ```
    ///
    /// 値は generate 時に Lua の table literal へ変換されて loader.lua に焼き込まれる。
    /// TOML で表現できない値 (Lua 関数など) は書けないので、callback を渡す設定は
    /// `after.lua` に書く。
    #[serde(default)]
    pub setup: Option<toml::Value>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub on_cmd: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub on_ft: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_map_specs")]
    pub on_map: Option<Vec<MapSpec>>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub on_event: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub on_path: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub on_source: Option<Vec<String>>,
    pub depends: Option<Vec<String>>,
    pub build: Option<String>,
    /// Lua callable build step (#97). 例: blink.cmp v2 の native fuzzy 用
    /// `require('blink.cmp').build():wait(60000)`。
    ///
    /// `build` (shell コマンド) と併用可能 — 両方セットされていれば shell を
    /// 先に走らせてから Lua を実行する。
    ///
    /// 実行は `nvim --headless -u NONE -l <tmp.lua>` で行い、rtp に **対象
    /// プラグイン + transitive depends** を append してから user の Lua を呼ぶ。
    /// `-u NONE` で user init.lua を読まないが、`stdpath("data")` 等の real env
    /// は維持されるので `~/.local/share/nvim/site/lib/...` 等への install も
    /// 期待どおりの場所に届く。
    pub build_lua: Option<String>,
    pub rev: Option<String>,
    /// per-plugin の supply-chain cooldown override (`options.cooldown` 参照)。
    /// `"0"` でこの plugin だけ opt-out、長め (`"7d"` 等) で個別に厳しくも
    /// できる。明示 `rev` ピンがあるときは無意味 (ピンが優先)。
    pub cooldown: Option<String>,
    pub cond: Option<String>,
    /// コンパイル時 (`rvpm generate` / `rvpm sync`) に評価される除外条件 (#140)。
    /// Tera でレンダリングされた後の文字列が truthy (`"true"` / `"1"` / `"yes"` /
    /// `"on"`、いずれも大小文字無視・前後空白許容) なら plugin を残し、それ以外
    /// (`"false"` / `"0"` / 空文字列など) なら **config から完全に除外**する。
    ///
    /// `cond` (runtime に loader.lua へ埋め込む Lua 式) との違いは評価タイミング:
    /// `when=false` の plugin は clone も link も loader.lua 生成も依存解決も
    /// 一切行われない。両方指定した場合、`when` が先 (compile-time) に評価され、
    /// 通過したら `cond` が従来どおり runtime guard として残る。
    ///
    /// 例: `when = "{{ is_windows() }}"` / `when = "{{ env.RVPM_ENABLE_DEV }}"` /
    /// `when = "{{ vars.enable_custom }}"`。
    pub when: Option<String>,
    /// dev = true のプラグインは sync/update をスキップする。
    /// ローカル開発中のプラグインに使う。
    #[serde(default)]
    pub dev: bool,
}

/// TOML 上で `on_cmd = "Foo"` (単一文字列) または `on_cmd = ["Foo", "Bar"]` (配列)
/// のどちらの形式でも受け付け、内部的には `Vec<String>` に正規化する。
fn deserialize_string_or_vec<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        String(String),
        Vec(Vec<String>),
    }

    let opt = Option::<StringOrVec>::deserialize(deserializer)?;
    Ok(opt.map(|v| match v {
        StringOrVec::String(s) => vec![s],
        StringOrVec::Vec(v) => v,
    }))
}

/// `[[plugins]] setup` の解釈結果。
#[derive(Debug, PartialEq)]
pub struct SetupField {
    /// descriptor 形で明示された require 先 module。`None` なら generate 時に
    /// plugin の `lua/` から解決する。
    pub main: Option<String>,
    /// `setup()` に渡す値 (Lua table literal に変換される)。
    pub opts: toml::Value,
    /// plain opts 形なのに `main` キーを含んでいた = descriptor の書き間違いっぽい。
    /// 呼び出し側が warn するためのフラグ (解釈自体は plain opts として続行)。
    pub mixed_main: bool,
}

/// `setup` の値を「require 先 module」と「setup() の引数」に解釈する。
///
/// - キーが `main` / `opts` だけ → descriptor
///   (`setup = { main = "mini.pick", opts = { … } }`)
/// - それ以外のキーを含む → table 全体が setup() の引数 (`setup = { notify = true }`)
/// - `setup = {}` は「引数なしで呼べ」— どちらの解釈でも結果は同じ
/// - table 以外 (`setup = true` 等) → `None`。呼び出し側が warn して setup を諦める
///
/// plugin 自身のオプションに `main` / `opts` というキーがある場合は descriptor 形で
/// 包めば渡せる (`setup = { opts = { main = … } }`)。
pub fn interpret_setup(value: &toml::Value) -> Option<SetupField> {
    let table = value.as_table()?;
    let descriptor = table.keys().all(|k| k == "main" || k == "opts");
    if descriptor {
        return Some(SetupField {
            main: table
                .get("main")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            opts: table
                .get("opts")
                .cloned()
                .unwrap_or_else(|| toml::Value::Table(toml::map::Map::new())),
            mixed_main: false,
        });
    }
    Some(SetupField {
        main: None,
        opts: value.clone(),
        mixed_main: table.contains_key("main"),
    })
}

/// Vec<String> を文字列形式 ("n") または配列形式 (["n", "x"]) で受ける。
fn deserialize_string_or_vec_vec<'de, D>(
    deserializer: D,
) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SV {
        S(String),
        V(Vec<String>),
    }
    let sv: SV = Deserialize::deserialize(deserializer)?;
    Ok(match sv {
        SV::S(s) => vec![s],
        SV::V(v) => v,
    })
}

/// on_map の各要素を文字列 (`"<leader>f"`) またはテーブル (`{ lhs = "...", mode = ..., desc = "..." }`) で受け付ける。
fn deserialize_map_specs<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Vec<MapSpec>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    struct MapSpecFull {
        lhs: String,
        #[serde(default, deserialize_with = "deserialize_string_or_vec_vec")]
        mode: Vec<String>,
        desc: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum MapSpecRaw {
        Simple(String),
        Full(MapSpecFull),
    }

    let opt = Option::<Vec<MapSpecRaw>>::deserialize(deserializer)?;
    Ok(opt.map(|v| {
        v.into_iter()
            .map(|raw| match raw {
                MapSpecRaw::Simple(lhs) => MapSpec {
                    lhs,
                    mode: Vec::new(),
                    desc: None,
                },
                MapSpecRaw::Full(full) => MapSpec {
                    lhs: full.lhs,
                    mode: full.mode,
                    desc: full.desc,
                },
            })
            .collect()
    }))
}

/// `when` フィールドの Tera レンダリング結果を真偽値として解釈する (#140)。
/// 前後空白を除き大小文字を無視したうえで `"true"` / `"1"` / `"yes"` / `"on"`
/// を truthy とみなす。env var フラグ (`RVPM_ENABLE_DEV=1` 等) を素直に扱える
/// よう `"1"` 系も許容する。それ以外 (`"false"` / `"0"` / 空文字列など) は falsy。
fn when_passes(rendered: &str) -> bool {
    // 軽量性のため `to_ascii_lowercase()` のヒープ確保を避け、trim 済み slice に
    // 直接 `eq_ignore_ascii_case` をかける (plugin ごとに呼ばれる)。
    let trimmed = rendered.trim();
    trimmed.eq_ignore_ascii_case("true")
        || trimmed == "1"
        || trimmed.eq_ignore_ascii_case("yes")
        || trimmed.eq_ignore_ascii_case("on")
}

fn default_merge() -> bool {
    true
}

fn default_auto_helptags() -> bool {
    true
}

impl Plugin {
    pub fn canonical_path(&self) -> String {
        let url = self.url.trim_end_matches(".git");
        if url.contains("://") {
            let parts: Vec<&str> = url.split("://").collect();
            let path = parts[1];
            path.to_string()
        } else if url.contains("@") {
            let parts: Vec<&str> = url.split("@").collect();
            let path = parts[1].replace(":", "/");
            path.to_string()
        } else {
            // owner/repo 形式とみなす
            if url.contains("/") {
                format!("github.com/{}", url)
            } else {
                url.to_string()
            }
        }
    }

    /// URL からリポジトリ名を抽出してデフォルトの name として返す。
    /// `.git` suffix は除去。パスの最後のコンポーネントを使う。
    ///
    /// - `owner/repo`                       → `repo`
    /// - `https://github.com/owner/repo`    → `repo`
    /// - `https://github.com/owner/repo.git`→ `repo`
    /// - `git@github.com:owner/repo.git`    → `repo`
    pub fn default_name(&self) -> String {
        let url = self.url.trim_end_matches(".git");
        // SSH の `:` を `/` に正規化してからスラッシュで split
        let normalized = url.replace(':', "/");
        normalized.rsplit('/').next().unwrap_or(url).to_string()
    }

    /// `name` が明示されていればそれを、なければ `default_name()` を返す。
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.default_name())
    }
}

/// vars 内の相互参照を解決する最大反復回数。
const MAX_VARS_RESOLVE_ITERATIONS: usize = 10;

/// `options.browse.readme_command` 内で使える placeholder 名。`parse_config`
/// の Tera レンダリング時に自己射影 (value = `{{ name }}` リテラル) させ、
/// 実行時の `external_render::substitute` が展開するまで生き残らせる。
/// `src/external_render.rs` の `expand_args` と同期。
///
/// 注意: これらは **config.toml 全体の Tera context** に差し込まれるので、
/// `readme_command` 以外の文字列値 (例: `dst = "/tmp/{{ width }}"`) でも同じ
/// リテラルとして保持される。つまりここで挙げた名前については、未定義変数
/// エラーが出ない代わりに意図しない場所でリテラルとして残る可能性がある。
/// 実運用では `readme_command` 内以外で同じトークンを使う動機は薄いので妥協。
const README_COMMAND_PLACEHOLDERS: &[&str] = &[
    "width",
    "height",
    "file_path",
    "file_dir",
    "file_name",
    "file_stem",
    "file_ext",
];

/// [vars] セクションを TOML 全体パースなしでテキストから抽出する。
/// `{% if %}` 等の Tera 構文が含まれていても安全。
/// `[vars.sub]` のようなサブテーブルも正しく含める。
pub(crate) fn extract_vars_section(toml_str: &str) -> String {
    let mut in_vars = false;
    let mut vars_lines = vec!["[vars]".to_string()];
    for line in toml_str.lines() {
        let trimmed = line.trim();
        // [vars] セクション開始を検出 (空白やコメント付きにも対応)
        if !in_vars {
            let stripped = trimmed
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .replace(' ', "");
            if stripped == "[vars]" {
                in_vars = true;
                continue;
            }
            continue;
        }
        // [vars] or [vars.xxx] のサブテーブルは含める
        // それ以外のセクション ([options], [[plugins]] 等) or Tera ブロックタグで終了
        if trimmed.starts_with('[') {
            let section_name = trimmed
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .replace(' ', "");
            if section_name.starts_with("[vars.") || section_name.starts_with("[vars]") {
                vars_lines.push(line.to_string());
                continue;
            }
            break;
        }
        if trimmed.starts_with("{%") {
            break;
        }
        vars_lines.push(line.to_string());
    }
    vars_lines.join("\n")
}

fn write_vars_template(value: &serde_json::Value, boundary: &str, template: &mut String) {
    use serde_json::Value;

    fn write_string(text: &str, boundary: &str, template: &mut String) {
        template.push_str(boundary);
        template.push_str(text);
        template.push_str(boundary);
    }

    match value {
        Value::String(text) => write_string(text, boundary, template),
        Value::Array(items) => {
            template.push('[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    template.push(',');
                }
                write_vars_template(item, boundary, template);
            }
            template.push(']');
        }
        Value::Object(table) => {
            template.push('{');
            for (index, (key, item)) in table.iter().enumerate() {
                if index != 0 {
                    template.push(',');
                }
                write_string(key, boundary, template);
                template.push(':');
                write_vars_template(item, boundary, template);
            }
            template.push('}');
        }
        scalar => template.push_str(&scalar.to_string()),
    }
}

fn render_vars(
    vars: &serde_json::Value,
    engine: &mut Engine,
    context: &Context,
) -> Result<serde_json::Value> {
    // One template preserves Tera state across entries. A fresh boundary marks
    // string spans so JSON escaping happens only after the template has run.
    let boundary = format!("\0{:016x}\0", RandomState::new().hash_one(()));
    let mut template = String::new();
    write_vars_template(vars, &boundary, &mut template);
    let rendered = engine.render(&template, context)?;

    let mut json = Vec::with_capacity(rendered.len());
    for (index, span) in rendered.split(&boundary).enumerate() {
        if index % 2 == 0 {
            json.extend_from_slice(span.as_bytes());
        } else {
            serde_json::to_writer(&mut json, span)?;
        }
    }
    Ok(serde_json::from_slice(&json)?)
}

pub(crate) fn render_config(toml_str: &str) -> Result<String> {
    // 1. [vars] セクションをテキストベースで抽出 (TOML パーサー不要)
    let vars_toml = extract_vars_section(toml_str);

    // 2. 抽出した TOML から [vars] の初期値を取得する。
    #[derive(Deserialize)]
    struct VarsOnly {
        vars: Option<serde_json::Value>,
    }
    let parsed: VarsOnly = toml::from_str(&vars_toml)
        .map_err(|e| anyhow::anyhow!("Failed to parse [vars] section: {}", e))?;
    let mut vars = parsed
        .vars
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

    // 3. system.* と既存の env.* / is_windows を共通コンテキストに登録する。
    let mut context = teravars::system_context();
    let env_map: std::collections::HashMap<_, _> = std::env::vars().collect();
    context.insert("env", &env_map);
    context.insert("is_windows", &cfg!(windows));

    // 4. 各反復で [vars] 全体を展開する。
    let mut engine = Engine::new();
    context.insert("vars", &vars);
    for iteration in 1..=MAX_VARS_RESOLVE_ITERATIONS {
        let next = render_vars(&vars, &mut engine, &context)?;
        if next == vars {
            break;
        }
        vars = next;
        context.insert("vars", &vars);
        if iteration == MAX_VARS_RESOLVE_ITERATIONS {
            eprintln!(
                "Warning: [vars] cross-references did not converge after {iteration} iterations"
            );
        }
    }

    // 6. `options.browse.readme_command` 用 placeholder (`{{ width }}` 等) を
    //    自己参照の literal 値として context に登録する。こうしないと Tera が
    //    未定義変数扱いで空文字列に置換してしまい、外部 renderer に
    //    `--columns ""` のような壊れた引数を渡してしまう。`{{ width }}` を
    //    評価した結果が `{{ width }}` になるように、リテラル値を自己射影する。
    for key in README_COMMAND_PLACEHOLDERS {
        let literal = format!("{{{{ {} }}}}", key);
        context.insert(*key, &literal);
    }

    // 7. 全体を Tera でレンダリング ({% if %} 等が動く)。`render_toml` は raw
    //    TOML の `#` コメントを事前に取り除いてから渡すため、コメント中に
    //    書いた `{{ ... }}` / `{% ... %}` サンプルが誤って評価されない
    //    (`render` だとコメントも生テキストとして Tera に渡り、未定義
    //    変数参照などがそのままレンダーエラーになっていた)。
    Ok(engine.render_toml(toml_str, &context)?)
}

pub fn parse_config(toml_str: &str) -> Result<Config> {
    let rendered = render_config(toml_str)?;

    // 8. 旧 `[options.store]` は v3.10 で `[options.browse]` に改名された。
    //    serde は未知のフィールドを黙って無視するので、そのままだと
    //    `readme_command` が無効になっていることに気付けない。明示的に
    //    warning を出してユーザーに migration を促す。
    if rendered.lines().any(|line| {
        line.split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<String>()
            == "[options.store]"
    }) {
        eprintln!("\u{26a0} [options.store] is no longer supported; rename it to [options.browse]");
    }

    // 9. TOML パース
    let mut config: Config = toml::from_str(&rendered)?;

    // 9b. 旧 `auto_update_check` (bool) は `auto_update` (enum) に置き換えられた。
    //     既存 config を黙って壊さないよう alias として解釈は続けるが、 移行を
    //     促す warning を出す。`auto_update` が明示されている場合は alias 無視。
    if config.options.auto_update_check.is_some() {
        if config.options.auto_update.is_some() {
            eprintln!(
                "\u{26a0} `auto_update_check` is deprecated and ignored because `auto_update` is set; remove `auto_update_check`."
            );
        } else {
            eprintln!(
                "\u{26a0} `auto_update_check` is deprecated; use `auto_update = \"off\" | \"notify\" | \"install\"` instead."
            );
        }
    }

    // 10. `when` (compile-time exclusion) フィルタ (#140)。
    //    Tera レンダリング後 (手順 7) の `when` 文字列が falsy な plugin を
    //    config から完全に除外する。これより後段の lazy 解決・sort_plugins・
    //    sync・loader.lua 生成は一切この plugin に触れない。`cond` (runtime
    //    guard) と違い clone も link も発生しない。
    config
        .plugins
        .retain(|p| p.when.as_deref().map(when_passes).unwrap_or(true));

    // 11. lazy 自動解決: on_* トリガーがあれば lazy = true にする (明示 false は尊重)
    for plugin in config.plugins.iter_mut() {
        let has_trigger = plugin.on_cmd.is_some()
            || plugin.on_ft.is_some()
            || plugin.on_map.is_some()
            || plugin.on_event.is_some()
            || plugin.on_path.is_some()
            || plugin.on_source.is_some();
        plugin.lazy = match plugin.lazy_raw {
            Some(v) => v,                // 明示指定を尊重
            None if has_trigger => true, // トリガーあり → 自動 lazy
            None => false,               // トリガーなし → eager
        };
    }

    Ok(config)
}

/// `depends` の値は **URL でも display_name でも引ける** ように lookup する。
/// これにより `depends = ["plenary.nvim"]` (名前) でも `depends = ["nvim-lua/plenary.nvim"]`
/// (URL) でも同じプラグインを参照できる。`on_source` と同じ identifier 空間。
pub fn sort_plugins(plugins: &mut Vec<Plugin>) -> Result<()> {
    let mut sorted = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut visiting = std::collections::HashSet::new();

    // URL と display_name の両方で引けるマップを構築
    let mut plugin_map: std::collections::HashMap<String, &Plugin> =
        std::collections::HashMap::new();
    for p in plugins.iter() {
        plugin_map.insert(p.url.clone(), p);
        plugin_map.insert(p.display_name(), p);
    }

    fn visit(
        key: &str,
        plugin_map: &std::collections::HashMap<String, &Plugin>,
        visited: &mut std::collections::HashSet<String>,
        visiting: &mut std::collections::HashSet<String>,
        sorted: &mut Vec<Plugin>,
    ) -> Result<()> {
        if visited.contains(key) {
            return Ok(());
        }
        if visiting.contains(key) {
            eprintln!("Warning: Cyclic dependency detected: {}", key);
            return Ok(());
        }

        visiting.insert(key.to_string());

        if let Some(plugin) = plugin_map.get(key) {
            // 重複防止: URL で visited チェック (display_name 経由で同じプラグインを2回入れない)
            if visited.contains(&plugin.url) {
                visiting.remove(key);
                return Ok(());
            }
            if let Some(deps) = &plugin.depends {
                for dep in deps {
                    visit(dep, plugin_map, visited, visiting, sorted)?;
                }
            }
            visited.insert(plugin.url.clone());
            visited.insert(plugin.display_name());
            visiting.remove(key);
            sorted.push((*plugin).clone());
        } else {
            eprintln!("Warning: Dependency not found in config: {}", key);
            visited.insert(key.to_string());
            visiting.remove(key);
        }
        Ok(())
    }

    for plugin in plugins.iter() {
        visit(
            &plugin.url,
            &plugin_map,
            &mut visited,
            &mut visiting,
            &mut sorted,
        )?;
    }

    *plugins = sorted;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_parses_custom_colors_and_falls_back_per_field() {
        use ratatui::style::Color;
        let config = parse_config(
            r##"
[options.theme]
foreground = "#123456"
selection_background = 42
error = "light-red"
success = "not-a-color"
"##,
        )
        .unwrap();
        assert_eq!(config.options.theme.foreground, Color::Rgb(18, 52, 86));
        assert_eq!(
            config.options.theme.selection_background,
            Color::Indexed(42)
        );
        assert_eq!(config.options.theme.error, Color::LightRed);
        assert_eq!(config.options.theme.success, Color::Green);
        assert_eq!(config.options.theme.muted, Color::DarkGray);
    }

    #[test]
    fn theme_presets_parse_and_appear_in_theme_preset_list() {
        let config = parse_config(
            r##"
[options]
theme_preset = "office"

[options.theme_presets.office]
foreground = "#111111"
background = "#222222"

[options.theme_presets.nord]
foreground = "#000001"
"##,
        )
        .unwrap();
        assert_eq!(config.options.theme_preset.as_deref(), Some("office"));
        assert_eq!(config.options.theme_presets.len(), 2);
        assert_eq!(
            config.options.theme_presets["office"].foreground,
            ratatui::style::Color::Rgb(0x11, 0x11, 0x11)
        );

        let list = config.options.theme_preset_list();
        // built-ins (5) + 1 genuinely new custom name ("office"); "nord"
        // overrides the built-in "nord" rather than adding a 7th entry.
        assert_eq!(list.len(), crate::theme::BUILTIN_PRESET_NAMES.len() + 1);

        let office = list
            .iter()
            .find(|(name, _, _)| name == "office")
            .expect("custom-only preset must be listed");
        assert!(office.2, "custom preset must be flagged is_custom");
        assert_eq!(
            office.1.foreground,
            ratatui::style::Color::Rgb(0x11, 0x11, 0x11)
        );

        let nord = list
            .iter()
            .find(|(name, _, _)| name == "nord")
            .expect("custom override of a built-in name must still be listed");
        assert!(
            nord.2,
            "custom preset overriding a built-in name must win and be flagged custom"
        );
        assert_eq!(nord.1.foreground, ratatui::style::Color::Rgb(0, 0, 1));
    }

    #[test]
    fn theme_preset_list_is_builtins_only_when_no_custom_presets_configured() {
        let config = parse_config("[options]").unwrap();
        let list = config.options.theme_preset_list();
        assert_eq!(list.len(), crate::theme::BUILTIN_PRESET_NAMES.len());
        assert!(list.iter().all(|(_, _, is_custom)| !is_custom));
    }

    #[test]
    fn test_parse_config_accepts_cooldown_global_and_per_plugin() {
        let toml = r#"
[options]
cooldown = "1d"

[[plugins]]
url = "owner/repo"
cooldown = "7d"

[[plugins]]
url = "owner/other"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.cooldown.as_deref(), Some("1d"));
        assert_eq!(config.plugins[0].cooldown.as_deref(), Some("7d"));
        assert_eq!(config.plugins[1].cooldown, None);
    }

    #[test]
    fn test_parse_config_cooldown_defaults_to_unset() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.cooldown, None);
        assert_eq!(config.plugins[0].cooldown, None);
    }

    #[test]
    fn test_parse_config_accepts_on_cmd_as_string() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_cmd = "Telescope"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(
            config.plugins[0].on_cmd,
            Some(vec!["Telescope".to_string()])
        );
    }

    #[test]
    fn test_parse_config_accepts_on_cmd_as_array() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_cmd = ["Telescope", "Grep"]
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(
            config.plugins[0].on_cmd,
            Some(vec!["Telescope".to_string(), "Grep".to_string()])
        );
    }

    #[test]
    fn test_parse_config_accepts_cache_root_option() {
        let toml = r#"
[options]
cache_root = "~/dotfiles/nvim/rvpm"

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(
            config.options.cache_root.as_deref(),
            Some("~/dotfiles/nvim/rvpm")
        );
    }

    #[test]
    fn test_parse_config_cache_root_defaults_to_none() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.cache_root, None);
    }

    #[test]
    fn test_parse_config_chezmoi_defaults_to_false() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(!config.options.chezmoi);
    }

    #[test]
    fn test_parse_config_auto_helptags_defaults_to_true() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.options.auto_helptags);
    }

    #[test]
    fn test_parse_config_accepts_auto_helptags_false() {
        let toml = r#"
[options]
auto_helptags = false

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(!config.options.auto_helptags);
    }

    #[test]
    fn test_parse_config_auto_update_defaults_to_install() {
        // opt-out: with nothing set, rvpm silently self-updates in the background.
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.update_mode(), AutoUpdateMode::Install);
        assert_eq!(config.options.update_check_interval, None);
    }

    #[test]
    fn test_parse_config_auto_update_explicit_modes() {
        for (value, expected) in [
            ("off", AutoUpdateMode::Off),
            ("notify", AutoUpdateMode::Notify),
            ("install", AutoUpdateMode::Install),
        ] {
            let toml = format!(
                r#"
[options]
auto_update = "{value}"

[[plugins]]
url = "owner/repo"
"#
            );
            let config = parse_config(&toml).unwrap();
            assert_eq!(config.options.update_mode(), expected, "value = {value}");
        }
    }

    #[test]
    fn test_parse_config_legacy_auto_update_check_maps_to_mode() {
        // Deprecated alias: false → off (must keep disabling for users who
        // turned updates off), true → notify (the old banner-only behaviour).
        let off = parse_config(
            r#"
[options]
auto_update_check = false

[[plugins]]
url = "owner/repo"
"#,
        )
        .unwrap();
        assert_eq!(off.options.update_mode(), AutoUpdateMode::Off);

        let notify = parse_config(
            r#"
[options]
auto_update_check = true

[[plugins]]
url = "owner/repo"
"#,
        )
        .unwrap();
        assert_eq!(notify.options.update_mode(), AutoUpdateMode::Notify);
    }

    #[test]
    fn test_parse_config_auto_update_overrides_legacy_alias() {
        // When both are present, the new key wins.
        let config = parse_config(
            r#"
[options]
auto_update = "off"
auto_update_check = true

[[plugins]]
url = "owner/repo"
"#,
        )
        .unwrap();
        assert_eq!(config.options.update_mode(), AutoUpdateMode::Off);
    }

    #[test]
    fn test_parse_config_accepts_update_check_interval() {
        let toml = r#"
[options]
update_check_interval = "12h"

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.update_check_interval.as_deref(), Some("12h"));
    }

    #[test]
    fn test_parse_config_merge_doc_defaults_to_false() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(!config.options.merge_doc);
    }

    #[test]
    fn test_parse_config_accepts_merge_doc_true() {
        let toml = r#"
[options]
merge_doc = true

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.options.merge_doc);
    }

    #[test]
    fn test_parse_config_per_plugin_merge_doc_defaults_to_none() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins[0].merge_doc, None);
    }

    #[test]
    fn test_parse_config_per_plugin_merge_doc_explicit_true() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
merge_doc = true
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins[0].merge_doc, Some(true));
    }

    #[test]
    fn test_parse_config_per_plugin_merge_doc_explicit_false() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
merge_doc = false
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins[0].merge_doc, Some(false));
    }

    #[test]
    fn test_parse_config_accepts_chezmoi_true() {
        let toml = r#"
[options]
chezmoi = true

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.options.chezmoi);
    }

    #[test]
    fn test_parse_config_preserves_readme_command_placeholders() {
        // `{{ width }}` 等は Tera パスで壊れず、リテラルのまま readme_command に残ること
        let toml = r#"
[options.browse]
readme_command = ["mdcat", "--columns", "{{ width }}", "{{ file_path }}"]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(
            config.options.browse.readme_command,
            Some(vec![
                "mdcat".to_string(),
                "--columns".to_string(),
                "{{ width }}".to_string(),
                "{{ file_path }}".to_string(),
            ])
        );
    }

    #[test]
    fn test_parse_config_preserves_all_readme_command_placeholders() {
        let toml = r#"
[options.browse]
readme_command = [
  "r",
  "{{ width }}", "{{ height }}",
  "{{ file_path }}", "{{ file_dir }}",
  "{{ file_name }}", "{{ file_stem }}", "{{ file_ext }}",
]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        let cmd = config.options.browse.readme_command.unwrap();
        assert!(cmd.contains(&"{{ width }}".to_string()));
        assert!(cmd.contains(&"{{ height }}".to_string()));
        assert!(cmd.contains(&"{{ file_path }}".to_string()));
        assert!(cmd.contains(&"{{ file_dir }}".to_string()));
        assert!(cmd.contains(&"{{ file_name }}".to_string()));
        assert!(cmd.contains(&"{{ file_stem }}".to_string()));
        assert!(cmd.contains(&"{{ file_ext }}".to_string()));
    }

    #[test]
    fn test_parse_config_icons_defaults_to_nerd() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.icons, IconStyle::Nerd);
    }

    #[test]
    fn test_parse_config_accepts_icons_unicode() {
        let toml = r#"
[options]
icons = "unicode"

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.icons, IconStyle::Unicode);
    }

    #[test]
    fn test_parse_config_accepts_icons_ascii() {
        let toml = r#"
[options]
icons = "ascii"

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.options.icons, IconStyle::Ascii);
    }

    #[test]
    fn test_parse_config_accepts_on_map_simple_string() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_map = ["<leader>f"]
"#;
        let config = parse_config(toml).unwrap();
        let maps = config.plugins[0].on_map.as_ref().unwrap();
        assert_eq!(maps.len(), 1);
        assert_eq!(maps[0].lhs, "<leader>f");
        assert!(
            maps[0].mode.is_empty(),
            "simple form leaves mode empty (defaults to 'n' at generate)"
        );
        assert_eq!(maps[0].desc, None);
    }

    #[test]
    fn test_parse_config_accepts_on_map_table_form() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_map = [
  { lhs = "<leader>v", mode = ["n", "x"], desc = "visual thing" },
]
"#;
        let config = parse_config(toml).unwrap();
        let maps = config.plugins[0].on_map.as_ref().unwrap();
        assert_eq!(maps.len(), 1);
        assert_eq!(maps[0].lhs, "<leader>v");
        assert_eq!(maps[0].mode, vec!["n".to_string(), "x".to_string()]);
        assert_eq!(maps[0].desc.as_deref(), Some("visual thing"));
    }

    #[test]
    fn test_parse_config_accepts_on_map_mixed_forms() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_map = [
  "<leader>a",
  { lhs = "<leader>b", mode = "x" },
  { lhs = "<leader>c", mode = ["n", "v"], desc = "C" },
]
"#;
        let config = parse_config(toml).unwrap();
        let maps = config.plugins[0].on_map.as_ref().unwrap();
        assert_eq!(maps.len(), 3);
        assert_eq!(maps[0].lhs, "<leader>a");
        assert!(maps[0].mode.is_empty());
        assert_eq!(maps[1].lhs, "<leader>b");
        assert_eq!(maps[1].mode, vec!["x".to_string()]);
        assert_eq!(maps[2].lhs, "<leader>c");
        assert_eq!(maps[2].mode, vec!["n".to_string(), "v".to_string()]);
        assert_eq!(maps[2].desc.as_deref(), Some("C"));
    }

    #[test]
    fn test_lazy_auto_true_when_on_cmd_set() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_cmd = "Foo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(
            config.plugins[0].lazy,
            "on_cmd が設定されていれば lazy = true になるべき"
        );
    }

    #[test]
    fn test_lazy_auto_true_when_on_event_set() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_event = "BufReadPre"
"#;
        let config = parse_config(toml).unwrap();
        assert!(
            config.plugins[0].lazy,
            "on_event が設定されていれば lazy = true になるべき"
        );
    }

    #[test]
    fn test_lazy_auto_true_when_on_ft_set() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_ft = ["rust"]
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.plugins[0].lazy);
    }

    #[test]
    fn test_lazy_auto_true_when_on_map_set() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_map = ["<leader>f"]
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.plugins[0].lazy);
    }

    #[test]
    fn test_lazy_auto_true_when_on_source_set() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_source = "telescope.nvim"
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.plugins[0].lazy);
    }

    #[test]
    fn test_lazy_auto_true_when_on_path_set() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_path = "*.rs"
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.plugins[0].lazy);
    }

    #[test]
    fn test_lazy_explicit_false_overrides_auto() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
lazy = false
on_cmd = "Foo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(
            !config.plugins[0].lazy,
            "lazy = false が明示されていればそちらを尊重"
        );
    }

    #[test]
    fn test_no_trigger_stays_eager() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(!config.plugins[0].lazy, "トリガーなしは eager のまま");
    }

    #[test]
    fn test_parse_config_accepts_on_event_as_string() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
on_event = "BufReadPre"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(
            config.plugins[0].on_event,
            Some(vec!["BufReadPre".to_string()])
        );
    }

    #[test]
    fn test_sort_plugins_dependencies() {
        let mut plugins = vec![
            Plugin {
                url: "A".to_string(),
                depends: Some(vec!["B".to_string()]),
                ..Default::default()
            },
            Plugin {
                url: "B".to_string(),
                ..Default::default()
            },
        ];

        sort_plugins(&mut plugins).unwrap();

        assert_eq!(plugins[0].url, "B");
        assert_eq!(plugins[1].url, "A");
    }

    #[test]
    fn test_sort_plugins_depends_by_display_name() {
        // depends に display_name (リポジトリ名) を使っても解決できる
        let mut plugins = vec![
            Plugin {
                url: "nvim-telescope/telescope.nvim".to_string(),
                depends: Some(vec!["plenary.nvim".to_string()]),
                ..Default::default()
            },
            Plugin {
                url: "nvim-lua/plenary.nvim".to_string(),
                ..Default::default()
            },
        ];

        sort_plugins(&mut plugins).unwrap();
        // plenary が先に来る
        assert_eq!(plugins[0].url, "nvim-lua/plenary.nvim");
        assert_eq!(plugins[1].url, "nvim-telescope/telescope.nvim");
    }

    #[test]
    fn test_sort_plugins_depends_by_url_still_works() {
        // depends に URL をそのまま使っても引ける (既存互換)
        let mut plugins = vec![
            Plugin {
                url: "nvim-telescope/telescope.nvim".to_string(),
                depends: Some(vec!["nvim-lua/plenary.nvim".to_string()]),
                ..Default::default()
            },
            Plugin {
                url: "nvim-lua/plenary.nvim".to_string(),
                ..Default::default()
            },
        ];

        sort_plugins(&mut plugins).unwrap();
        assert_eq!(plugins[0].url, "nvim-lua/plenary.nvim");
        assert_eq!(plugins[1].url, "nvim-telescope/telescope.nvim");
    }

    #[test]
    fn test_sort_plugins_cycle_resilience() {
        let mut plugins = vec![
            Plugin {
                url: "A".to_string(),
                depends: Some(vec!["B".to_string()]),
                ..Default::default()
            },
            Plugin {
                url: "B".to_string(),
                depends: Some(vec!["A".to_string()]),
                ..Default::default()
            },
            Plugin {
                url: "C".to_string(),
                ..Default::default()
            },
        ];

        let result = sort_plugins(&mut plugins);
        assert!(result.is_ok());
        assert!(plugins.iter().any(|p| p.url == "C"));
    }

    #[test]
    fn test_sort_plugins_missing_dependency_resilience() {
        let mut plugins = vec![Plugin {
            url: "A".to_string(),
            depends: Some(vec!["NOT_FOUND".to_string()]),
            ..Default::default()
        }];

        let result = sort_plugins(&mut plugins);
        // エラーにならずに成功すべき
        assert!(result.is_ok());
        // A はリストに残るべき
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].url, "A");
    }

    #[test]
    fn test_parse_config_with_tera() {
        let toml_content = r#"
[vars]
base = "/tmp/rvpm"

[options]

[[plugins]]
name = "plenary"
url = "nvim-lua/plenary.nvim"
dst = "{{ vars.base }}/plenary"
"#;

        let config = parse_config(toml_content).unwrap();
        assert_eq!(config.plugins[0].dst, Some("/tmp/rvpm/plenary".to_string()));
    }

    #[test]
    fn test_parse_config_with_env_and_os() {
        unsafe {
            std::env::set_var("RVPM_TEST_ENV", "hello");
        }
        let toml_content = r#"
[vars]
from_env = '{{ env.RVPM_TEST_ENV }}_{{ is_windows }}'

[options]

[[plugins]]
name = "test"
url = "repo"
dst = "{{ env.RVPM_TEST_ENV }}_{{ is_windows }}_{{ vars.from_env }}"
"#;

        let config = parse_config(toml_content).unwrap();
        let expected_dst = format!("hello_{0}_hello_{0}", cfg!(windows));
        assert_eq!(config.plugins[0].dst, Some(expected_dst));
    }

    #[test]
    fn test_parse_config_does_not_html_escape_rendered_values() {
        // parse_config renders the whole config through teravars::Engine. The
        // old code passed `Tera::one_off(.., false)` to force autoescape off;
        // `Engine::render` must preserve that. Pin the guarantee:
        // a `{{ }}` value containing &/</> must survive verbatim, not turn into
        // &amp; / &lt; / &gt;. (Quotes are left out — they'd break the TOML
        // re-parse whether escaped or not, which is unrelated to autoescape.)
        let toml_content = r#"
[vars]
special = "a & b < c > d"

[options]

[[plugins]]
name = "test"
url = "repo"
dst = "{{ vars.special }}"
"#;

        let config = parse_config(toml_content).unwrap();
        assert_eq!(
            config.plugins[0].dst.as_deref(),
            Some("a & b < c > d"),
            "rendered values must not be HTML-escaped (autoescape must stay off)"
        );
    }

    #[test]
    fn test_parse_config_ignores_tera_syntax_inside_comments() {
        // parse_config renders the *entire* raw file text through Tera
        // (`Engine::render_toml`, not plain `render`). A `#` comment that
        // happens to contain `{{ }}` example syntax (e.g. documenting the
        // templating feature inline, or referencing an undefined var as a
        // "don't do this" example) must never reach Tera's evaluator — it
        // used to blow up `parse_config` with an undefined-variable render
        // error even though the comment is inert TOML.
        let toml_content = r#"
# example: dst = "{{ vars.not_defined_anywhere }}"
# to disable a plugin: {% if false %}

[vars]
name = "app" # trailing comment with {{ vars.also_not_defined }}

[options]

[[plugins]]
name = "{% raw %}{{ vars.not_defined_anywhere }}{% endraw %}"
url = "repo"
dst = "{{ vars.name }}"
"#;

        let config = parse_config(toml_content).unwrap();
        assert_eq!(config.plugins[0].dst.as_deref(), Some("app"));
        assert_eq!(
            config.plugins[0].name.as_deref(),
            Some("{{ vars.not_defined_anywhere }}")
        );
    }

    #[test]
    fn test_parse_complex_config() {
        let toml_content = r#"
[options]

[[plugins]]
url = "nvim-telescope/telescope.nvim"
lazy = true
on_cmd = ["Telescope"]
on_path = ["*.rs"]
on_source = ["plenary.nvim"]
depends = ["plenary"]
merge = false
"#;
        let config = parse_config(toml_content).unwrap();
        let p = &config.plugins[0];
        assert_eq!(p.url, "nvim-telescope/telescope.nvim");
        assert!(p.lazy);
        assert_eq!(p.on_cmd, Some(vec!["Telescope".to_string()]));
        assert_eq!(p.on_path, Some(vec!["*.rs".to_string()]));
        assert_eq!(p.on_source, Some(vec!["plenary.nvim".to_string()]));
        assert_eq!(p.depends, Some(vec!["plenary".to_string()]));
        assert!(!p.merge);
    }

    #[test]
    fn test_plugin_canonical_path() {
        let p1 = Plugin {
            url: "https://github.com/owner/repo".to_string(),
            ..Default::default()
        };
        assert_eq!(p1.canonical_path(), "github.com/owner/repo");

        let p2 = Plugin {
            url: "owner/repo".to_string(),
            ..Default::default()
        };
        assert_eq!(p2.canonical_path(), "github.com/owner/repo");

        let p3 = Plugin {
            url: "git@github.com:owner/repo.git".to_string(),
            ..Default::default()
        };
        assert_eq!(p3.canonical_path(), "github.com/owner/repo");
    }

    #[test]
    fn test_plugin_default_name() {
        // owner/repo shorthand
        let p1 = Plugin {
            url: "nvim-lua/plenary.nvim".to_string(),
            ..Default::default()
        };
        assert_eq!(p1.default_name(), "plenary.nvim");

        // Full HTTPS URL
        let p2 = Plugin {
            url: "https://github.com/yukimemi/chronicle.vim".to_string(),
            ..Default::default()
        };
        assert_eq!(p2.default_name(), "chronicle.vim");

        // Full URL with .git suffix
        let p3 = Plugin {
            url: "https://github.com/owner/repo.git".to_string(),
            ..Default::default()
        };
        assert_eq!(p3.default_name(), "repo");

        // SSH URL
        let p4 = Plugin {
            url: "git@github.com:owner/telescope.nvim.git".to_string(),
            ..Default::default()
        };
        assert_eq!(p4.default_name(), "telescope.nvim");

        // Explicit name overrides
        let p5 = Plugin {
            url: "https://github.com/owner/long-ugly-name".to_string(),
            name: Some("short".to_string()),
            ..Default::default()
        };
        assert_eq!(p5.display_name(), "short");

        // No explicit name → default_name
        assert_eq!(p1.display_name(), "plenary.nvim");
    }

    // ========================================================
    // Tera テンプレート拡張テスト
    // ========================================================

    #[test]
    fn test_tera_if_block_excludes_plugin() {
        let toml = r#"
[vars]
use_blink = false

[options]

[[plugins]]
url = "owner/always"

{% if vars.use_blink %}
[[plugins]]
url = "owner/blink"
{% endif %}
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].url, "owner/always");
    }

    #[test]
    fn test_tera_if_block_includes_plugin_when_true() {
        let toml = r#"
[vars]
use_blink = true

[options]

[[plugins]]
url = "owner/always"

{% if vars.use_blink %}
[[plugins]]
url = "owner/blink"
{% endif %}
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 2);
    }

    #[test]
    fn test_vars_reference_other_vars() {
        let toml = r#"
[vars]
base = "/tmp"
full = "{{ vars.base }}/plugins"

[options]

[[plugins]]
url = "owner/repo"
dst = "{{ vars.full }}/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins[0].dst, Some("/tmp/plugins/repo".to_string()));
    }

    #[test]
    fn test_vars_forward_reference() {
        let toml = r#"
[vars]
full = "{{ vars.base }}/plugins"
base = "/tmp"

[options]

[[plugins]]
url = "owner/repo"
dst = "{{ vars.full }}/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins[0].dst, Some("/tmp/plugins/repo".to_string()));
    }

    #[test]
    fn test_tera_os_helpers_render_with_legacy_flag() {
        let rendered = render_config(
            "[options]\nwindows = {{ is_windows() }}\nlinux = {{ is_linux() }}\nmac = {{ is_mac() }}\nlegacy = {{ is_windows }}\n",
        )
        .unwrap();
        let parsed: toml::Value = toml::from_str(&rendered).unwrap();
        for (key, expected) in [
            ("windows", std::env::consts::OS == "windows"),
            ("linux", std::env::consts::OS == "linux"),
            ("mac", std::env::consts::OS == "macos"),
            ("legacy", cfg!(windows)),
        ] {
            assert_eq!(parsed["options"][key].as_bool(), Some(expected));
        }
    }

    #[test]
    fn test_tera_os_helpers_in_vars_and_build_hooks() {
        let config = parse_config(
            r#"
[vars]
platform = "{% if is_windows() %}windows{% elif is_linux() %}linux{% elif is_mac() %}macos{% else %}other{% endif %}"
path = '{{ vars.paths.cwd }}/build'
[vars.paths]
cwd = '{{ system.cwd }}'

[options]

[[plugins]]
url = "owner/repo"
name = '{{ vars.platform }}'
dst = '{{ vars.path }}'
{% if is_windows() %}
build = 'cmd /c build.bat'
{% elif is_linux() %}
build_lua = 'require("builder").linux()'
{% elif is_mac() %}
build = './build-macos.sh'
{% else %}
build_lua = 'require("builder").portable()'
{% endif %}
"#,
        )
        .unwrap();

        let (platform, build, build_lua) = match std::env::consts::OS {
            "windows" => ("windows", Some("cmd /c build.bat"), None),
            "linux" => ("linux", None, Some(r#"require("builder").linux()"#)),
            "macos" => ("macos", Some("./build-macos.sh"), None),
            _ => ("other", None, Some(r#"require("builder").portable()"#)),
        };
        let plugin = &config.plugins[0];
        assert_eq!(plugin.name.as_deref(), Some(platform));
        assert_eq!(plugin.build.as_deref(), build);
        assert_eq!(plugin.build_lua.as_deref(), build_lua);
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(plugin.dst, Some(format!("{}/build", cwd.display())));
    }

    #[test]
    fn test_tera_system_context_in_config() {
        let rendered = render_config(
            r#"
[options]
os = '{{ system.os }}'
arch = '{{ system.arch }}'
user = '{{ system.user }}'
host = '{{ system.host }}'
cwd = '{{ system.cwd }}'
"#,
        )
        .unwrap();
        let parsed: toml::Value = toml::from_str(&rendered).unwrap();
        let options = &parsed["options"];
        let system = teravars::SystemInfo::current();
        assert_eq!(options["os"].as_str(), Some(std::env::consts::OS));
        assert_eq!(options["arch"].as_str(), Some(std::env::consts::ARCH));
        assert_eq!(options["user"].as_str(), Some(system.user.as_str()));
        assert_eq!(options["host"].as_str(), Some(system.host.as_str()));
        assert_eq!(options["cwd"].as_str(), Some(system.cwd.as_str()));
    }

    #[test]
    fn test_vars_references_preserve_quotes() {
        let config = parse_config(
            r#"
[vars]
quoted = '"wow"'
derived = 'prefix {{ vars.quoted | replace(from="w", to="W") }}'

[options]

[[plugins]]
url = 'owner/repo'
name = '{{ vars.derived }}'
"#,
        )
        .unwrap();
        assert_eq!(config.plugins[0].name.as_deref(), Some(r#"prefix "WoW""#));
    }

    #[test]
    fn test_vars_resolves_templated_keys() {
        let config = parse_config(
            r#"
[vars]
key = 'channel'
'{{ vars.key }}' = 'stable'
entries = [{ '{{ vars.key }}' = '{{ system.os }}' }]

[options]

[[plugins]]
url = 'owner/repo'
name = '{{ vars.channel }}'
dst = '{{ vars.entries[0].channel }}'
"#,
        )
        .unwrap();
        assert_eq!(config.plugins[0].name.as_deref(), Some("stable"));
        assert_eq!(config.plugins[0].dst.as_deref(), Some(std::env::consts::OS));
    }

    #[test]
    fn test_vars_shares_tera_state_across_array_items() {
        let config = parse_config(
            r#"
[vars]
items = ['{% set label = true %}', '{{ label }}', '{{ system.cwd }}']

[options]

[[plugins]]
url = 'owner/repo'
when = '{{ vars.items[1] }}'
dst = '{{ vars.items[2] }}'
"#,
        )
        .unwrap();
        let plugin = &config.plugins[0];
        assert_eq!(plugin.url, "owner/repo");
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(plugin.dst.as_deref(), Some(cwd.to_string_lossy().as_ref()));
    }

    #[test]
    fn test_vars_non_convergence_keeps_partial_values() {
        let config = parse_config(
            r#"
[vars]
growing = 'x{{ vars.growing }}'
stable = 'resolved'

[options]

[[plugins]]
url = 'owner/repo'
name = '{{ vars.stable }}'
dst = '{{ vars.growing }}'
"#,
        )
        .unwrap();
        let plugin = &config.plugins[0];
        assert_eq!(plugin.name.as_deref(), Some("resolved"));
        let prefix = "x".repeat(1 << MAX_VARS_RESOLVE_ITERATIONS);
        assert_eq!(plugin.dst, Some(format!("{prefix}{{{{ vars.growing }}}}")));
    }

    #[test]
    fn test_tera_is_windows_in_if_block() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/always"

{% if is_windows %}
[[plugins]]
url = "owner/win-only"
{% endif %}
"#;
        let config = parse_config(toml).unwrap();
        if cfg!(windows) {
            assert_eq!(config.plugins.len(), 2);
        } else {
            assert_eq!(config.plugins.len(), 1);
        }
    }

    // ========================================================
    // `when` (compile-time exclusion) テスト (#140)
    // ========================================================

    #[test]
    fn test_when_passes_truthy_values() {
        for v in ["true", "True", "TRUE", " true ", "1", "yes", "on", "ON"] {
            assert!(when_passes(v), "{v:?} should be truthy");
        }
    }

    #[test]
    fn test_when_passes_falsy_values() {
        for v in ["false", "False", "0", "no", "off", "", "  ", "maybe"] {
            assert!(!when_passes(v), "{v:?} should be falsy");
        }
    }

    #[test]
    fn test_when_false_excludes_plugin() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/always"

[[plugins]]
url = "owner/gated"
when = "false"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].url, "owner/always");
    }

    #[test]
    fn test_when_true_includes_plugin() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/always"

[[plugins]]
url = "owner/gated"
when = "true"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 2);
        assert_eq!(config.plugins[1].url, "owner/gated");
    }

    #[test]
    fn test_when_omitted_includes_plugin() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].when, None);
    }

    #[test]
    fn test_when_renders_is_windows() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/always"

[[plugins]]
url = "owner/win-only"
when = "{{ is_windows }}"
"#;
        let config = parse_config(toml).unwrap();
        if cfg!(windows) {
            assert_eq!(config.plugins.len(), 2);
        } else {
            assert_eq!(config.plugins.len(), 1);
            assert_eq!(config.plugins[0].url, "owner/always");
        }
    }

    #[test]
    fn test_when_renders_is_windows_function() {
        let config = parse_config(
            r#"
[options]

[[plugins]]
url = "owner/always"

[[plugins]]
url = "owner/win-only"
when = "{{ is_windows() }}"
"#,
        )
        .unwrap();
        let expected: &[_] = if cfg!(windows) {
            &["owner/always", "owner/win-only"]
        } else {
            &["owner/always"]
        };
        let urls: Vec<_> = config.plugins.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(urls, expected);
    }

    #[test]
    fn test_when_renders_vars() {
        let toml = r#"
[vars]
enable_custom = true

[options]

[[plugins]]
url = "owner/custom"
when = "{{ vars.enable_custom }}"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].url, "owner/custom");
    }

    #[test]
    fn test_when_renders_vars_false() {
        let toml = r#"
[vars]
enable_custom = false

[options]

[[plugins]]
url = "owner/custom"
when = "{{ vars.enable_custom }}"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 0);
    }

    #[test]
    fn test_when_renders_env() {
        unsafe {
            std::env::set_var("RVPM_TEST_WHEN_FLAG", "1");
        }
        let toml = r#"
[options]

[[plugins]]
url = "owner/dev-tool"
when = "{{ env.RVPM_TEST_WHEN_FLAG }}"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].url, "owner/dev-tool");
    }

    #[test]
    fn test_when_false_plugin_excluded_from_deps() {
        // when=false の plugin は依存解決にも参加しない
        let toml = r#"
[options]

[[plugins]]
url = "owner/main"
depends = ["gated"]

[[plugins]]
name = "gated"
url = "owner/gated"
when = "false"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(config.plugins[0].url, "owner/main");
    }

    #[test]
    fn test_when_coexists_with_cond() {
        // when が通れば cond は runtime 用にそのまま残る
        let toml = r#"
[options]

[[plugins]]
url = "owner/maybe-win"
when = "true"
cond = "vim.g.maybe_win == 1"
"#;
        let config = parse_config(toml).unwrap();
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(
            config.plugins[0].cond.as_deref(),
            Some("vim.g.maybe_win == 1")
        );
    }

    #[test]
    fn test_parse_config_dev_defaults_to_false() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(!config.plugins[0].dev);
    }

    #[test]
    fn test_parse_config_dev_option() {
        let toml = r#"
[options]

[[plugins]]
url = "owner/repo"
dev = true
dst = "~/src/owner/repo"
"#;
        let config = parse_config(toml).unwrap();
        assert!(config.plugins[0].dev);
    }

    // ── setup フィールドの解釈 (interpret_setup) ──────────────────────────

    fn setup_value(src: &str) -> toml::Value {
        toml::Value::Table(toml::from_str(src).expect("test setup must be valid TOML"))
    }

    fn empty_opts() -> toml::Value {
        toml::Value::Table(toml::map::Map::new())
    }

    #[test]
    fn interpret_setup_empty_table_means_call_with_no_options() {
        let got = interpret_setup(&setup_value("")).expect("table");
        assert_eq!(got.main, None);
        assert_eq!(got.opts, empty_opts());
        assert!(!got.mixed_main);
    }

    #[test]
    fn interpret_setup_plain_table_is_the_options() {
        let got = interpret_setup(&setup_value("notify = true\nthrottle = 500")).expect("table");
        assert_eq!(got.main, None);
        assert_eq!(got.opts, setup_value("notify = true\nthrottle = 500"));
        assert!(!got.mixed_main);
    }

    #[test]
    fn interpret_setup_descriptor_carries_main_and_opts() {
        let got = interpret_setup(&setup_value(
            "main = \"mini.pick\"\nopts = { window = { config = { width = 40 } } }",
        ))
        .expect("table");
        assert_eq!(got.main.as_deref(), Some("mini.pick"));
        assert_eq!(
            got.opts,
            setup_value("window = { config = { width = 40 } }")
        );
        assert!(!got.mixed_main);
    }

    #[test]
    fn interpret_setup_descriptor_without_opts_calls_with_no_options() {
        let got = interpret_setup(&setup_value("main = \"mini.pick\"")).expect("table");
        assert_eq!(got.main.as_deref(), Some("mini.pick"));
        assert_eq!(got.opts, empty_opts());
    }

    #[test]
    fn interpret_setup_descriptor_form_can_pass_main_as_an_option() {
        // plugin 自身のオプションに `main` がある場合の逃げ道。
        let got = interpret_setup(&setup_value("opts = { main = \"left\" }")).expect("table");
        assert_eq!(got.main, None);
        assert_eq!(got.opts, setup_value("main = \"left\""));
        assert!(!got.mixed_main);
    }

    #[test]
    fn interpret_setup_flags_main_mixed_with_options() {
        // descriptor の書き間違いっぽいケース: table 全体が opts として渡るので
        // 呼び出し側が warn できるようフラグを立てる。
        let got =
            interpret_setup(&setup_value("main = \"mini.pick\"\nnotify = true")).expect("table");
        assert_eq!(got.main, None);
        assert!(got.mixed_main);
        assert_eq!(got.opts, setup_value("main = \"mini.pick\"\nnotify = true"));
    }

    #[test]
    fn interpret_setup_rejects_non_table_values() {
        assert!(interpret_setup(&toml::Value::Boolean(true)).is_none());
        assert!(interpret_setup(&toml::Value::String("mini.pick".into())).is_none());
    }

    #[test]
    fn parse_config_reads_setup_field() {
        let toml = r#"
[options]

[[plugins]]
url = "echasnovski/mini.nvim"
setup = { main = "mini.pick", opts = {} }

[[plugins]]
url = "owner/plain.nvim"
setup = {}

[[plugins]]
url = "owner/none.nvim"
"#;
        let config = parse_config(toml).unwrap();
        let d = interpret_setup(config.plugins[0].setup.as_ref().expect("setup")).expect("table");
        assert_eq!(d.main.as_deref(), Some("mini.pick"));
        assert!(config.plugins[1].setup.is_some());
        assert!(config.plugins[2].setup.is_none());
    }
}
