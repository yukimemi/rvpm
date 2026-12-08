// AI-assisted `rvpm add` (#93).
//
// このモジュールは静的 scan (#90, plugin_scan.rs) の代わりに外部 AI CLI
// (claude / agy / codex / opencode) を呼んで `[[plugins]]` 全体 + 必要な hook
// ファイルを提案させる。設計トレードオフ:
//
//   - **CLI subprocess 経由**: API key 管理を user の `claude login` / `agy` の
//     sign-in に委ねる。SDK 直叩きより薄く保ち、全ツール統一インターフェース。
//   - **構造化出力**: AI 出力は `<rvpm:plugin_entry>` 等の XML tag で囲ませ、
//     code fence や前置きが混ざっても robust に regex 抽出する。
//   - **Mode A (内蔵 chat loop)** がメイン路: rvpm が会話履歴を保持し毎ターン
//     `claude -p "..."` を一発投げ直す。長期会話は token 食うが TOML 抽出が
//     確実 + 3 ツール挙動統一。
//   - **Mode B (handoff)** は user に CLI を直接渡す逃げ道: prompt をテンポラリ
//     ファイルに保存してパスを announce、`claude` (interactive) を inherit-stdio
//     で spawn する。**stdin 事前注入はしない** (claude-code は EOF で即 exit する
//     ため interactive にならない)。user が CLI 内で prompt ファイルを読めば
//     refine 済み文脈が手に入る。CLI ツール側のファイル編集機能で config.toml /
//     hook 直接書かせる。**rvpm 側は結果を re-import しない** (README に明記)。

use anyhow::{Context, Result, anyhow};
use std::path::{Path, PathBuf};

mod chat;
mod prompt;

pub use chat::{ChatOutcome, run_ai_add, run_ai_tune};

/// 利用可能な AI CLI ツール。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Claude,
    /// **Deprecated**: Google は 2026-06-18 に Free / AI Pro / Ultra の個人
    /// アカウント向け Gemini CLI 提供を終了し、後継を Antigravity CLI
    /// (`agy`, [`Backend::Agy`]) とした。有料 Google Cloud API key と
    /// Enterprise ライセンスでは引き続き動くので backend 自体は残すが、
    /// 選択時に一度だけ移行を促す (`warn_if_deprecated`)。
    Gemini,
    /// Antigravity CLI (`agy`) — Gemini CLI の後継。Go 実装で、`-p` は
    /// **stdin を読まない** ため prompt 受け渡しだけ他 backend と異なる
    /// ([`PromptDelivery::FileRef`])。
    Agy,
    Codex,
    Opencode,
    /// Oh My Pi (`omp`) — one-shot via `-p --mode=json`, answer extracted from
    /// the JSONL event stream ([`extract_omp_answer`]).
    Omp,
}

/// `crate::config::AiBackend` (Off を含む TOML 設定型) → 実行時 `Backend` 変換。
///
/// `AiBackend::Off` は AI 機能を使わない指示なので runtime backend には変換できず
/// `Err(())` を返す。Caller (`run_add` / `run_tune`) は Off 判定を済ませた後に
/// 呼び出すか、`Err` を見て non-AI 経路に分岐する。
impl TryFrom<crate::config::AiBackend> for Backend {
    type Error = ();
    fn try_from(value: crate::config::AiBackend) -> std::result::Result<Self, ()> {
        match value {
            crate::config::AiBackend::Claude => Ok(Backend::Claude),
            crate::config::AiBackend::Gemini => Ok(Backend::Gemini),
            crate::config::AiBackend::Agy => Ok(Backend::Agy),
            crate::config::AiBackend::Codex => Ok(Backend::Codex),
            crate::config::AiBackend::Opencode => Ok(Backend::Opencode),
            crate::config::AiBackend::Omp => Ok(Backend::Omp),
            crate::config::AiBackend::Off => Err(()),
        }
    }
}

impl Backend {
    /// CLI 実行ファイル名 (PATH 上にあるべきもの)。
    pub fn cli_name(self) -> &'static str {
        match self {
            Backend::Claude => "claude",
            Backend::Gemini => "gemini",
            Backend::Agy => "agy",
            Backend::Codex => "codex",
            Backend::Opencode => "opencode",
            Backend::Omp => "omp",
        }
    }

    /// `cli_name()` が PATH 上に見つかるかを返す。Windows では `.ps1` 等の
    /// non-default PATHEXT も探すので、pnpm 等が `.ps1` wrapper のみ install した
    /// ケースでも検出できる。
    pub fn is_available(self) -> bool {
        resolve_cli(self.cli_name()).is_some()
    }

    /// バックエンド共通のラベル。
    pub fn label(self) -> &'static str {
        match self {
            Backend::Claude => "Claude",
            Backend::Gemini => "Gemini",
            Backend::Agy => "Antigravity",
            Backend::Codex => "Codex",
            Backend::Opencode => "OpenCode",
            Backend::Omp => "Oh My Pi",
        }
    }
}

/// 廃止予定の backend を選んだ user に一度だけ移行を促す。
///
/// `ensure_cli_installed` が oneshot / handoff 双方の入口なのでそこから呼ぶ。
/// chat loop は毎ターン `invoke_oneshot` を呼ぶため、`Once` で 1 プロセス
/// 1 回に絞らないと会話中ずっと同じ警告が出続ける。
fn warn_if_deprecated(backend: Backend) {
    static WARNED: std::sync::Once = std::sync::Once::new();
    if matches!(backend, Backend::Gemini) {
        WARNED.call_once(|| {
            eprintln!(
                "\u{26a0}\u{fe0f}  `gemini` is deprecated: Google retired Gemini CLI for Free / \
                 AI Pro / Ultra personal accounts on 2026-06-18. Paid Google Cloud API keys and \
                 Enterprise licences still work. Switch with `--ai agy` (or `ai = \"agy\"`)."
            );
        });
    }
}

/// 解決された CLI の起動情報。
#[derive(Debug, Clone)]
pub struct ResolvedCli {
    /// `Command::new` に渡すプログラム (`.exe` 直、もしくは `powershell.exe`)。
    pub program: PathBuf,
    /// プログラムの最初に付ける引数 (PowerShell 経由時は `-File <path>` 等)。
    pub prefix_args: Vec<String>,
}

/// `name` を PATH から解決する (Windows の `.ps1` 対応込み)。
///
/// 探索順:
///   1. `which(name)` — Unix なら直接、Windows なら PATHEXT デフォルト (`.exe`/`.cmd`/`.bat` 等)。
///      解決パスが `.ps1` だった場合は PowerShell 起動命令として包む。
///   2. (Windows のみ) `which("name.ps1")` — pnpm 等が `.ps1` のみ install した
///      ケースの fallback。PATHEXT に `.ps1` が無くても拾える。
///
/// `.ps1` を実行するには Windows の `CreateProcess` 単体では不可なので、
/// `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <full path>` で wrap する。
pub fn resolve_cli(name: &str) -> Option<ResolvedCli> {
    if let Ok(p) = which::which(name) {
        return Some(wrap_if_powershell(p));
    }
    #[cfg(windows)]
    {
        for ext in ["ps1", "cmd", "bat", "exe"] {
            if let Ok(p) = which::which(format!("{name}.{ext}")) {
                return Some(wrap_if_powershell(p));
            }
        }
    }
    None
}

fn wrap_if_powershell(path: PathBuf) -> ResolvedCli {
    let is_ps1 = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("ps1"))
        .unwrap_or(false);
    if is_ps1 {
        // PowerShell 7 (`pwsh.exe`) を優先、無ければ Windows PowerShell 5.1
        // (`powershell.exe`、Windows 標準同梱) に fallback。
        //   - pnpm 利用層は modern toolchain に偏るので PS7 入りが大多数。
        //   - pnpm の wrapper script は単純な PATH/exec 操作のみで、PS5.1 / 7
        //     どちらでも同じ挙動 (silent fallback の behavioral risk が無い)。
        //   - PS5.1 を primary にすると PS7 のみ user で odd ハマる可能性。
        //
        // `-NoProfile` で user の $PROFILE をスキップ (起動高速化 + side effect 排除)、
        // `-ExecutionPolicy Bypass` で署名要求と zone-prompt の両方を無効化
        // (Unrestricted は MOTW タグ付き script で interactive prompt を出すので、
        // subprocess 起動時に hang する可能性がある)。
        let ps_exe = if which::which("pwsh").is_ok() {
            "pwsh.exe"
        } else {
            "powershell.exe"
        };
        ResolvedCli {
            program: PathBuf::from(ps_exe),
            prefix_args: vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                path.to_string_lossy().into_owned(),
            ],
        }
    } else {
        ResolvedCli {
            program: path,
            prefix_args: Vec::new(),
        }
    }
}

/// 1 セクション (例: `after.lua`) に対して AI が返す 2 案。
///
/// - `fresh`: 既存ファイルを **無視して** ゼロから書いた場合の提案。`None` は AI が
///   `(none)` を返した (= 何も書かなくて良い) を意味する。
/// - `merged`: 既存ファイル本文を AI に見せた上で **マージした** 提案。`None` は
///   「既存が prompt に渡されていなかった」or「AI が merged tag を返さなかった」の
///   どちらか。caller 側で同義に扱える (どちらにせよ merged は提示しない)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProposalSection {
    pub fresh: Option<String>,
    pub merged: Option<String>,
}

impl ProposalSection {
    /// fresh も merged も無い (AI 提案が一切ない) ならば true。
    pub fn is_empty(&self) -> bool {
        self.fresh.is_none() && self.merged.is_none()
    }
}

/// AI が出力する 1 ターン分の提案。
///
/// 各セクションは `fresh` (greenfield) と `merged` (既存と統合) の 2 案を持つ。
/// `[[plugins]]` block は最低 1 つ (fresh または merged) が必須、hook 系は両方
/// `None` なら何も書かない。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    /// `[[plugins]]` block (TOML として valid であることを `validate_proposal_toml` で検証)。
    /// `add` では `fresh` のみ、`tune` では `fresh` + `merged` 両方が想定される。
    pub plugin_entry: ProposalSection,
    pub init_lua: ProposalSection,
    pub before_lua: ProposalSection,
    pub after_lua: ProposalSection,
    /// 2-3 文の根拠説明 (preview 表示用)。
    pub explanation: String,
}

/// AI CLI が PATH に無いときのエラー (install hint 込み)。
pub fn ensure_cli_installed(backend: Backend) -> Result<()> {
    warn_if_deprecated(backend);
    if backend.is_available() {
        return Ok(());
    }
    let cli = backend.cli_name();
    let hint = match backend {
        Backend::Claude => "https://docs.claude.com/claude-code",
        Backend::Gemini => "https://ai.google.dev/gemini-api/docs/cli",
        Backend::Agy => "https://antigravity.google/cli",
        Backend::Codex => "https://github.com/openai/codex",
        Backend::Opencode => "https://opencode.ai",
        Backend::Omp => "https://github.com/can1357/oh-my-pi",
    };
    Err(anyhow!(
        "AI backend `{cli}` is not on PATH. Install it first ({hint}) or pass a different `--ai` flag."
    ))
}

/// prompt を CLI にどう渡すか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptDelivery {
    /// stdin に書いて close する (claude / gemini / codex / opencode / omp)。
    Stdin,
    /// temp file に書き、`@<path>` 参照を引数で渡す (agy)。
    FileRef,
}

/// backend ごとの prompt 受け渡し方式。
///
/// agy (Antigravity CLI) だけ `FileRef`。Go 実装なので `-p` は値必須で、
/// `-p -` は `-` という **literal な prompt** として解釈され stdin は読まれない
/// (v1.1.7 で実測)。かといって prompt を引数へ直に載せると、chat 2 turn 目以降は
/// 50-100KB に育つ一方 Windows の `CreateProcess` は command line 全体で 32767
/// 文字が上限なので破綻する。そこで temp file に書き、agy の `@<path>` context
/// 構文で参照させる。agy は v1.1.6 から system temp dir への読み取りを既定で
/// 許可しているので、非対話実行の途中で permission prompt に捕まることはない。
fn prompt_delivery(backend: Backend) -> PromptDelivery {
    match backend {
        Backend::Agy => PromptDelivery::FileRef,
        Backend::Claude | Backend::Gemini | Backend::Codex | Backend::Opencode | Backend::Omp => {
            PromptDelivery::Stdin
        }
    }
}

/// 「one-shot non-interactive で prompt を投げ、結果を stdout に出す」起動引数。
///
/// `prompt_path` は [`PromptDelivery::FileRef`] backend では **必須**、
/// [`PromptDelivery::Stdin`] backend では無視される。
///
/// FileRef で path を渡し忘れた場合に空参照 `-p @` を組み立ててしまうと、agy は
/// 「`@` というファイルが無い」とは言わず **文脈の無い prompt として普通に応答
/// する** ため、rvpm 側は tag 抽出に失敗するまで異常に気付けない。この不変条件
/// 自体は `invoke_oneshot` が守っているが、FileRef backend が増えたときや
/// `prompt_file` の構築順を動かしたときに黙って壊れないよう、ここで明示的に
/// エラーにしておく。
fn oneshot_args(
    backend: Backend,
    prompt_path: Option<&Path>,
    omp: &crate::config::OmpOptions,
) -> Result<Vec<String>> {
    let args = match backend {
        // claude / gemini: `-p -` で stdin から prompt を読む
        Backend::Claude | Backend::Gemini => vec!["-p".into(), "-".into()],
        // codex: `codex exec -` (ver 依存で `codex -p` のこともある)
        Backend::Codex => vec!["exec".into(), "-".into()],
        // opencode: `opencode run` で stdin から読み取り
        Backend::Opencode => vec!["run".into()],
        // omp: print mode は stdin から prompt を読む。rvpm は毎ターン会話履歴を
        // 再構築するので session は残さず、tool も全て無効 (prompt は自己完結)。
        // `--auto-approve` は付けない。
        Backend::Omp => {
            let mut a: Vec<String> = vec![
                "-p".into(),
                "--mode=json".into(),
                "--no-session".into(),
                "--no-tools".into(),
            ];
            a.extend(omp_model_args(omp));
            a
        }
        // agy: `agy -p "@<path>"` — `@` が agy の file-context 参照構文
        Backend::Agy => {
            let path = prompt_path.ok_or_else(|| {
                anyhow!(
                    "internal error: backend `{}` delivers its prompt by file reference \
                     but no prompt path was provided",
                    backend.cli_name()
                )
            })?;
            vec!["-p".into(), format!("@{}", path.display())]
        }
    };
    Ok(args)
}

/// `[options.omp]` → `--model` / `--thinking` 引数 (未指定は omp 自身の設定に委ねる)。
fn omp_model_args(omp: &crate::config::OmpOptions) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(m) = omp
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        a.push("--model".to_string());
        a.push(m.to_string());
    }
    if let Some(t) = omp.thinking {
        a.push("--thinking".to_string());
        a.push(t.as_str().to_string());
    }
    a
}

/// `omp -p --mode=json` の JSONL event stream から最終回答を取り出す。
///
/// `message_end` / `turn_end` は 1 message、`agent_end` は全 messages を持つ。
/// `agent_end` は tool call で終わった run では出ないので、どれか 1 つに頼らず
/// 全 event の assistant message のうち **最後の非空** の text を回答とする。thinking /
/// tool 出力 / 非 JSON 行は無視。回答が無ければエラー (生 stdout を返すと JSONL
/// 内の文字列を XML tag parser が誤認しうる)。
fn extract_omp_answer(stdout: &str) -> Result<String> {
    let mut text = String::new();
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        let messages: Vec<&serde_json::Value> = match v.get("type").and_then(|t| t.as_str()) {
            Some("agent_end") => v
                .get("messages")
                .and_then(|m| m.as_array())
                .map(|m| m.iter().collect())
                .unwrap_or_default(),
            Some("turn_end") | Some("message_end") => v.get("message").into_iter().collect(),
            _ => continue,
        };
        for message in messages {
            if message.get("role").and_then(|r| r.as_str()) != Some("assistant") {
                continue;
            }
            let Some(parts) = message.get("content").and_then(|c| c.as_array()) else {
                continue;
            };
            let mut message_text = String::new();
            for part in parts {
                if part.get("type").and_then(|t| t.as_str()) == Some("text")
                    && let Some(t) = part.get("text").and_then(|t| t.as_str())
                {
                    message_text.push_str(t);
                }
            }
            let message_text = message_text.trim();
            if !message_text.is_empty() {
                text = message_text.to_owned();
            }
        }
    }
    if text.is_empty() {
        return Err(anyhow!(
            "omp produced no assistant text in its --mode=json output \
             (set RVPM_AI_DUMP_RESPONSE=<path> to inspect the raw stream)"
        ));
    }
    Ok(text)
}

/// [`PromptDelivery::FileRef`] 用の一時 prompt ファイル。drop で削除される。
///
/// 生成を `tempfile` に委ねるのは、名前が当てられる temp file を避けるため
/// (CodeRabbit 指摘)。prompt には user の `config.toml` と plugin README が
/// そのまま載るので:
///
/// - `pid + 連番` のような予測可能な名前だと、共有 temp dir に先回りで symlink を
///   張られたとき `fs::write` が無関係なファイルを潰しうる。
/// - default perms のまま置くと同一ホストの他 user から中身を読める。
///
/// `tempfile` は `O_EXCL` 相当 + owner-only perms で作るので両方塞がる。
///
/// **ハンドルは開いたまま保持する**: agy が読む前に消えないよう、この struct が
/// 生きている間はファイルも生きている必要がある。tempfile は Windows でも
/// share-read で開くため、別プロセスからの読み取りは妨げない (E2E テスト
/// `agy_oneshot_round_trips_through_temp_file` で実証)。
struct TempPromptFile {
    inner: tempfile::NamedTempFile,
}

impl TempPromptFile {
    /// prompt を安全な一時ファイルに書き出す。
    fn write(prompt_text: &str) -> Result<Self> {
        use std::io::Write;
        let mut inner = tempfile::Builder::new()
            .prefix("rvpm-ai-oneshot-")
            .suffix(".md")
            .tempfile()
            .context("failed to create a temp file for the AI prompt")?;
        inner
            .write_all(prompt_text.as_bytes())
            .context("failed to write the AI prompt to its temp file")?;
        // flush してから CLI に渡す。BufWriter ではないので実質 no-op だが、
        // 「子プロセスが読む時点で中身が揃っている」ことを明示しておく。
        inner
            .flush()
            .context("failed to flush the AI prompt temp file")?;
        Ok(Self { inner })
    }

    fn path(&self) -> &Path {
        self.inner.path()
    }
}

/// CLI を一発呼び出しモードで起動して prompt を投げ、応答を文字列で返す。
/// prompt は stdin 経由 (shell escape & 長文対策)、agy のみ temp file 経由
/// ([`prompt_delivery`] 参照)。
///
/// **timeout**: 5 分 (300 秒)。当初 90 秒だったが、chat 2 turn 目以降は
/// `build_followup_prompt` で `initial + prior_response + feedback` を全部
/// 再投入するので prompt が 50-100KB クラスに膨らみ、Gemini が 90 秒では
/// 収まらないケース報告あり。300 秒なら現実的に余裕がある。
/// `RVPM_AI_TIMEOUT_SECS` 環境変数で per-call 上書き可能 (ネットワーク遅延が
/// 強い環境向け)。
pub async fn invoke_oneshot(
    backend: Backend,
    prompt_text: &str,
    omp: &crate::config::OmpOptions,
) -> Result<String> {
    use tokio::io::AsyncWriteExt;
    use tokio::process::Command;
    use tokio::time::{Duration, timeout};

    ensure_cli_installed(backend)?;
    let resolved = resolve_cli(backend.cli_name())
        .ok_or_else(|| anyhow!("AI CLI `{}` is not on PATH", backend.cli_name()))?;

    // prompt サイズを表示 (timeout 原因の透明性 + sanity check)。
    eprintln!(
        "  (prompt size: {} bytes / {} lines)",
        prompt_text.len(),
        prompt_text.lines().count()
    );

    let delivery = prompt_delivery(backend);
    // FileRef の場合だけ temp file を作る。guard は child の wait が終わるまで
    // 生かす必要がある (先に drop すると agy が読む前にファイルが消える)。
    let prompt_file = match delivery {
        PromptDelivery::FileRef => Some(TempPromptFile::write(prompt_text)?),
        PromptDelivery::Stdin => None,
    };

    let mut cmd = Command::new(&resolved.program);
    cmd.args(&resolved.prefix_args);
    cmd.args(oneshot_args(
        backend,
        prompt_file.as_ref().map(|f| f.path()),
        omp,
    )?);
    cmd.stdin(match delivery {
        PromptDelivery::Stdin => std::process::Stdio::piped(),
        // agy は stdin を読まないので開けない。piped のまま渡すと閉じ忘れで
        // 待たれる余地が残るため、null で即 EOF にしておく。
        PromptDelivery::FileRef => std::process::Stdio::null(),
    })
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    // tokio Command の `kill_on_drop` は default false。timeout で future が
    // drop されたとき子プロセスを残さないように true にする (CodeRabbit Critical)。
    .kill_on_drop(true);

    let mut child = cmd.spawn().with_context(|| {
        format!(
            "failed to spawn AI CLI `{}` (is it installed and on PATH?)",
            backend.cli_name()
        )
    })?;

    // stdin に prompt を書き込んで close (EOF を AI に伝える)。
    // FileRef backend では stdin が null なので `take()` は None になり、この
    // ブロックごと skip される。
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(prompt_text.as_bytes())
            .await
            .context("failed to write prompt to AI CLI stdin")?;
        // explicit drop → close stdin → AI が EOF 受け取って応答開始
    }

    // timeout は default 300 秒、`RVPM_AI_TIMEOUT_SECS` で上書き可能。
    let timeout_secs = std::env::var("RVPM_AI_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(300);
    let output = timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| {
            anyhow!(
                "AI CLI `{}` timed out after {timeout_secs}s. \
                 The chat follow-up prompt grows with conversation history; \
                 set RVPM_AI_TIMEOUT_SECS=600 or longer if your network is slow.",
                backend.cli_name()
            )
        })?
        .with_context(|| format!("AI CLI `{}` failed to produce output", backend.cli_name()))?;

    // ここまで来れば CLI は prompt を読み終えている。明示 drop でファイルを消す
    // (関数末尾までの暗黙 drop に頼ると、意図しない早期 return で寿命が読みづらい)。
    drop(prompt_file);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!(
            "AI CLI `{}` exited with status {}: {}",
            backend.cli_name(),
            output.status,
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    // RVPM_AI_DUMP_RESPONSE=<path> があれば生の応答を保存 (#141)
    if let Ok(dump_path) = std::env::var("RVPM_AI_DUMP_RESPONSE")
        && !dump_path.trim().is_empty()
    {
        if let Err(e) = std::fs::write(&dump_path, &stdout) {
            eprintln!("\u{26a0}\u{fe0f}  Failed to dump AI response to {dump_path}: {e}");
        } else {
            eprintln!("\u{1f4dd} AI response dumped to {dump_path}");
        }
    }

    if backend == Backend::Omp {
        return extract_omp_answer(&stdout);
    }
    Ok(stdout)
}

/// AI 応答から `<rvpm:plugin_entry>` 等の XML tag を抜き取る。
///
/// 各セクションは `<rvpm:NAME>` (fresh) と `<rvpm:NAME_merged>` (merged) を
/// 並列に探す。`<rvpm:plugin_entry>` (= fresh) は最低でも fresh / merged の
/// **どちらか** が存在しないとエラー。hook 系 (`init_lua` 等) は両方無くても OK。
pub fn parse_proposal(response: &str) -> Result<Proposal> {
    let plugin_entry = extract_section(response, "plugin_entry");
    if plugin_entry.is_empty() {
        return Err(anyhow!(
            "AI response missing required <rvpm:plugin_entry> (or <rvpm:plugin_entry_merged>) tag"
        ));
    }
    let init_lua = extract_section(response, "init_lua");
    let before_lua = extract_section(response, "before_lua");
    let after_lua = extract_section(response, "after_lua");
    let explanation =
        extract_tag(response, "explanation").unwrap_or_else(|| "(no explanation given)".into());
    Ok(Proposal {
        plugin_entry,
        init_lua,
        before_lua,
        after_lua,
        explanation: explanation.trim().to_string(),
    })
}

/// `<rvpm:NAME>` (fresh) と `<rvpm:NAME_merged>` (merged) の両方を抽出する。
///
/// 中身が空 / `(none)` のタグは `None` 扱いに正規化。`plugin_entry` も他の
/// セクションも同じ規則 (TOML 本文に `(none)` を書く意味は無いので衝突しない)。
fn extract_section(response: &str, name: &str) -> ProposalSection {
    let fresh = extract_optional_section(response, name);
    let merged_tag = format!("{name}_merged");
    let merged = extract_optional_section(response, &merged_tag);
    ProposalSection { fresh, merged }
}

/// セクション本文を `Option<String>` で返す。`(none)` (大文字小文字無視) や空は `None`。
fn extract_optional_section(text: &str, name: &str) -> Option<String> {
    let body = extract_tag(text, name)?;
    let trimmed = body.trim();
    if trimmed.eq_ignore_ascii_case("(none)") || trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `<rvpm:NAME>...</rvpm:NAME>` の中身を返す (前後 whitespace つき)。
/// 見つからなければ `None`。
///
/// AI の preamble に `<rvpm:plugin_entry>` という単語が混じる false positive を避けるため、
/// **最後の occurrence** を起点に matching する: 構造化出力は応答末尾に来るのが
/// 通常だし、preamble の言及で偶発的に block を切り出す事故が起きにくい。
fn extract_tag(text: &str, name: &str) -> Option<String> {
    let open = format!("<rvpm:{name}>");
    let close = format!("</rvpm:{name}>");
    let start_off = text.rfind(&open)? + open.len();
    let close_off = text[start_off..].find(&close)? + start_off;
    Some(text[start_off..close_off].to_string())
}

/// AI 提案 TOML が valid であることを軽く verify (parse できるか + `[[plugins]]`
/// が 1 件あるか)。
pub fn validate_proposal_toml(toml_src: &str) -> Result<()> {
    let value: toml::Value =
        toml::from_str(toml_src).context("AI-proposed TOML failed to parse")?;
    let plugins = value
        .get("plugins")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("AI proposal missing `[[plugins]]` array"))?;
    if plugins.is_empty() {
        return Err(anyhow!("AI proposal contains 0 plugin entries"));
    }
    if plugins.len() > 1 {
        return Err(anyhow!(
            "AI proposed {} plugin entries; expected exactly 1 for `rvpm add`",
            plugins.len()
        ));
    }
    Ok(())
}

/// この backend で `_merged` variant 出力をデフォルトで有効にしてよいか。
///
/// 既知の問題:
///   - **Gemini CLI v0.39 の `_recoverFromLoop`**: fresh + merged の near-duplicate
///     XML を連続で吐くと loop guard に検知されて abort される (user 報告)。
///     仮説検証済み: `RVPM_AI_NO_MERGED=1` で同 prompt を投げると通る。
///
/// 解決方針: Gemini はデフォルトで `_merged` を **自動 OFF**。Claude / Codex は
/// 従来通り fresh + merged の 2 案を出す。
///
/// override:
///   - `RVPM_AI_FORCE_MERGED=1` — backend に関わらず強制 ON (Gemini ユーザーが
///     新しいバージョンの CLI で試したい場合等の escape hatch)
///   - `RVPM_AI_NO_MERGED=1` — backend に関わらず強制 OFF (デバッグ用)
pub fn should_emit_merged(backend: Backend) -> bool {
    should_emit_merged_with(backend, |k| std::env::var(k).ok())
}

/// `should_emit_merged` の testable な実体。env 読み込みを closure に注入する。
///
/// なぜ injection: Rust 2024 では `std::env::set_var` / `remove_var` が `unsafe`
/// 扱いになり、cargo test の並列実行下で他テストが env を変更すると非決定的
/// になる。closure を取れば process-global env を触らずに backend dispatch /
/// override 優先順位の単体テストが書ける (CodeRabbit PR #104 post-merge 指摘)。
pub fn should_emit_merged_with(backend: Backend, get_env: impl Fn(&str) -> Option<String>) -> bool {
    let flag = |name: &str| {
        get_env(name)
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
    };
    if flag("RVPM_AI_FORCE_MERGED") {
        return true;
    }
    if flag("RVPM_AI_NO_MERGED") {
        return false;
    }
    match backend {
        Backend::Gemini => false,
        // agy は gemini-cli とは別コードベース (Go 実装) で `_recoverFromLoop`
        // を持たないため、Gemini の merged-OFF 特例は引き継がない。
        Backend::Agy | Backend::Claude | Backend::Codex | Backend::Opencode | Backend::Omp => true,
    }
}

/// CLI 起動時に最初の user message をどう注入するかの戦略。各 backend の
/// interactive 起動時の引数仕様に合わせて切り替える。
#[derive(Debug, Clone, Copy)]
enum FirstMessageStrategy {
    /// `<cli> "<msg>"` — positional arg で interactive を継続したまま最初の
    /// user message を送る。claude / codex / opencode 等。
    Positional,
    /// `gemini -i "<msg>"` / `agy -i "<msg>"` — `--prompt-interactive` 相当の
    /// short flag。`-p` (non-interactive) と区別して対話継続する。
    InteractiveFlag,
    /// Auto-send が安全に出来ない backend 用フォールバック。argless で
    /// interactive 起動 + stderr に「コピペしてください」案内を出す。
    #[allow(dead_code)]
    Manual,
}

fn first_message_strategy(backend: Backend) -> FirstMessageStrategy {
    match backend {
        // claude: `claude "<msg>"`
        // codex:  `codex  "<msg>"` (claude と同様 positional 仕様)
        // opencode: `opencode "<msg>"`
        Backend::Claude | Backend::Codex | Backend::Opencode | Backend::Omp => {
            FirstMessageStrategy::Positional
        }
        // gemini: `gemini -i "<msg>"` (`-p` だと one-shot non-interactive)
        // agy:    `agy -i "<msg>"` — `--prompt-interactive` の short alias で同形
        Backend::Gemini | Backend::Agy => FirstMessageStrategy::InteractiveFlag,
    }
}

/// Mode B のハンドオフ: prompt をテンポラリファイルに書き出し、CLI を
/// **interactive モードで** 起動する (stdin / stdout / stderr とも親 TTY を継承)。
/// rvpm は CLI 終了まで `wait` するだけで、それ以降の状態は CLI 側に委譲する。
///
/// **prompt の事前注入 (stdin pipe) はしない**: stdin pipe + drop すると claude-code
/// などは EOF を受けて即座に exit するため、interactive にならない。
/// 代わりに prompt をテンポラリ MD ファイルに保存してパスを announce する。
///
/// **CLI 別の "first message" 戦略**: `first_message_strategy` を参照。
///   - claude: positional arg
///   - gemini: `-i <msg>` flag
///   - codex: コピペ案内のみ (interactive-first-message の安定 flag が無いため)
///
/// CLI 終了まで blocking wait するが、`spawn_blocking` で別 thread に逃がして
/// Tokio executor は塞がない。
pub async fn run_handoff(
    backend: Backend,
    prompt_text: &str,
    omp: &crate::config::OmpOptions,
) -> Result<()> {
    use console::style;

    ensure_cli_installed(backend)?;
    let resolved = resolve_cli(backend.cli_name())
        .ok_or_else(|| anyhow!("AI CLI `{}` is not on PATH", backend.cli_name()))?;

    // prompt をテンポラリファイルに保存
    let mut tmp_path = std::env::temp_dir();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    tmp_path.push(format!("rvpm-ai-prompt-{stamp}.md"));
    std::fs::write(&tmp_path, prompt_text)
        .with_context(|| format!("failed to write prompt to {}", tmp_path.display()))?;

    let path_str = tmp_path.to_string_lossy().into_owned();
    // **Passive な指示** + **Windows-safe な単一行プレーンテキスト**:
    //
    //   1. Passive 化: 旧 wording は "apply parts ... refine ... revise" と動詞
    //      先行だったため、claude code 等が handoff 直後に勝手に config.toml /
    //      hook を書き換える事故が起きた (user 報告)。「読むだけ」「次の指示を
    //      待て」「Edit/Write は明示要求まで使うな」の 3 点で釘を刺す。
    //
    //   2. CreateProcess-safe: first_message は CLI argument として渡される
    //      (`claude "<msg>"` / `gemini -i "<msg>"` / `codex "<msg>"`) ので、改行や
    //      `**bold**` 装飾、バッククオート入りカッコなどを含めると Windows の
    //      pwsh wrapper (`pwsh -File gemini.ps1 -i <msg>`) で spawn 失敗するケース
    //      を観測 (user 報告 — gemini 限定で `failed to spawn`)。**単一行の
    //      プレーンテキスト** に保ち、特殊文字は最小限にする。
    let first_message = format!(
        "Read the file at {path_str} for our shared context. \
         Summarize what it contains in 1-2 sentences. \
         Do NOT apply, edit, or write any files yet. \
         Wait for my next instruction before running Edit or Write tools."
    );

    eprintln!();
    eprintln!(
        "\u{1f4dd} Hand-off prompt saved to:\n   {}",
        style(&path_str).cyan()
    );
    eprintln!();

    let strategy = first_message_strategy(backend);
    if matches!(strategy, FirstMessageStrategy::Manual) {
        eprintln!(
            "Starting `{}` interactively. Once the prompt opens, paste this as \
             your first message:\n",
            backend.cli_name()
        );
        eprintln!("  {}", style(&first_message).bold());
        eprintln!();
    } else {
        eprintln!(
            "Starting `{}` interactively. The first message asking it to read \
             the file above will be sent automatically.\n",
            backend.cli_name()
        );
    }

    // 子プロセスを spawn_blocking 内で起動 + wait (std::process は async に乗らないため)。
    let label = backend.cli_name().to_string();
    let program = resolved.program.clone();
    let prefix_args = resolved.prefix_args.clone();
    let model_args = if backend == Backend::Omp {
        omp_model_args(omp)
    } else {
        Vec::new()
    };
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&prefix_args);
        cmd.args(&model_args);
        match strategy {
            FirstMessageStrategy::Positional => {
                // claude "<msg>"
                cmd.arg(&first_message);
            }
            FirstMessageStrategy::InteractiveFlag => {
                // gemini -i "<msg>"
                cmd.arg("-i").arg(&first_message);
            }
            FirstMessageStrategy::Manual => {
                // no extra args — user pastes the message after the prompt opens
            }
        }
        let status = cmd
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status()
            .with_context(|| format!("failed to spawn AI CLI `{label}`"))?;
        let _ = status; // exit status は無視 (user 操作なのでエラーじゃない)
        Ok(())
    })
    .await
    .context("failed to join blocking handoff task")??;

    Ok(())
}

/// 1 hook ファイル (例: `after.lua`) に対する user の最終選択。
///
/// chat loop の `print_proposal_preview` + per-section dialog で確定し、
/// `write_hook_files` がそのまま実行する。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum HookChoice {
    /// 何も書かない (既存ファイルがあれば保持、無ければ作らない)。
    #[default]
    Keep,
    /// 指定の body をファイルに書く (既存があれば上書き)。chat loop が `fresh` /
    /// `merged` どちらを選ぶかは事前に解決済みで、ここには本文だけが渡る。
    Write(String),
    /// 既存ファイルがあれば削除する (#115)。 AI が tag を omit した
    /// (= 「この hook はもう要らない」のシグナル) ケースを user が拾って
    /// 採用した時に出る。 既存が無ければ no-op (冪等)。
    Remove,
}

/// `write_hook_files` の引数。3 hook ファイル分の決定を持つ。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookWriteDecisions {
    pub init_lua: HookChoice,
    pub before_lua: HookChoice,
    pub after_lua: HookChoice,
}

/// AI mode で生成された hook 内容を、呼び出し側で resolve 済みの per-plugin
/// config dir (`<config_root>/plugins/<host>/<owner>/<repo>/`) に書き込む。
///
/// `decisions` は chat loop 側で per-file に user が確定した選択 (Keep / Write)。
/// Write を選んだファイルは既存があっても **上書き** する: user は preview で
/// 「Use fresh (overwrite)」「Use merged (overwrite)」を明示選択した前提なので、
/// ここで silent skip すると user の選択を裏切ることになる。
///
/// `chezmoi_enabled` (`options.chezmoi`) が true のとき、書き込みは `chezmoi::write_path`
/// 経由で source state に行い、`chezmoi::apply` で target に反映する。
/// raw `fs::write` で target に直書きすると次の `chezmoi apply` で削除/drift 扱いになるため、
/// `rvpm edit` 等の他コマンドと同じ規約に揃える。
///
/// path 解決は呼び出し側 (`run_add`) が `resolve_plugin_config_dir` 経由で行う。
/// ここでホスト名や url 形式を再パースしないことで、GitLab / 他 host や
/// `Plugin::canonical_path` の形式変更にも自動追従する。
pub async fn write_hook_files(
    plugin_dir: &Path,
    decisions: &HookWriteDecisions,
    chezmoi_enabled: bool,
) -> Result<HookWriteResult> {
    // 全 Keep なら作業ディレクトリの create も不要 (no-op)。
    let all_keep = [
        &decisions.init_lua,
        &decisions.before_lua,
        &decisions.after_lua,
    ]
    .iter()
    .all(|c| matches!(c, HookChoice::Keep));
    if all_keep {
        return Ok(HookWriteResult::default());
    }

    // Write 選択がある場合のみディレクトリを作る (Remove のみだと plugin_dir 不要)。
    let any_write = [
        &decisions.init_lua,
        &decisions.before_lua,
        &decisions.after_lua,
    ]
    .iter()
    .any(|c| matches!(c, HookChoice::Write(_)));
    if any_write {
        std::fs::create_dir_all(plugin_dir).with_context(|| {
            format!(
                "failed to create plugin config dir {}",
                plugin_dir.display()
            )
        })?;
    }

    let mut result = HookWriteResult::default();
    for (name, choice) in [
        ("init.lua", &decisions.init_lua),
        ("before.lua", &decisions.before_lua),
        ("after.lua", &decisions.after_lua),
    ] {
        let target = plugin_dir.join(name);
        match choice {
            HookChoice::Keep => {}
            HookChoice::Write(body) => {
                crate::chezmoi::write_routed(
                    chezmoi_enabled,
                    &target,
                    format!("{}\n", body.trim_end()),
                )
                .await
                .with_context(|| format!("failed to write {}", target.display()))?;
                result.written.push(target);
            }
            HookChoice::Remove => {
                crate::chezmoi::delete_routed(chezmoi_enabled, &target)
                    .await
                    .with_context(|| format!("failed to remove {}", target.display()))?;
                result.removed.push(target);
            }
        }
    }
    Ok(result)
}

/// `write_hook_files` の戻り値 (#115)。
/// 旧シグネチャの `Vec<PathBuf>` (= 書き込んだファイル) との互換性を残しつつ、
/// 削除されたファイルを別フィールドに分けて呼び出し側がサマリ表示できるようにする。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookWriteResult {
    /// 新規作成または上書きされたファイルパス。
    pub written: Vec<PathBuf>,
    /// 削除されたファイルパス (chezmoi-aware: source / target 両方を扱う、 #115)。
    pub removed: Vec<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_try_from_aibackend_maps_runtime_variants() {
        use crate::config::AiBackend as Cfg;
        assert_eq!(Backend::try_from(Cfg::Claude), Ok(Backend::Claude));
        assert_eq!(Backend::try_from(Cfg::Gemini), Ok(Backend::Gemini));
        assert_eq!(Backend::try_from(Cfg::Agy), Ok(Backend::Agy));
        assert_eq!(Backend::try_from(Cfg::Codex), Ok(Backend::Codex));
        assert_eq!(Backend::try_from(Cfg::Opencode), Ok(Backend::Opencode));
        assert_eq!(Backend::try_from(Cfg::Omp), Ok(Backend::Omp));
        assert_eq!(Backend::try_from(Cfg::Off), Err(()));
    }

    #[test]
    fn should_emit_merged_default_per_backend() {
        // closure injection で process-global env を触らずに判定。
        // 並列実行下でも他テストの env 変更に影響されない (CodeRabbit 指摘対応)。
        let no_env = |_: &str| None;
        assert!(should_emit_merged_with(Backend::Claude, no_env));
        assert!(should_emit_merged_with(Backend::Codex, no_env));
        assert!(should_emit_merged_with(Backend::Opencode, no_env));
        assert!(should_emit_merged_with(Backend::Omp, no_env));
        assert!(!should_emit_merged_with(Backend::Gemini, no_env));
        // agy は gemini-cli とは別実装 (Go) で `_recoverFromLoop` を持たないので、
        // Gemini の merged-OFF 特例は引き継がない。
        assert!(should_emit_merged_with(Backend::Agy, no_env));
    }

    fn no_omp() -> crate::config::OmpOptions {
        crate::config::OmpOptions::default()
    }

    #[test]
    fn oneshot_args_per_backend() {
        // stdin 経由の backend は prompt path を渡されても無視する。
        assert_eq!(
            oneshot_args(Backend::Claude, None, &no_omp()).unwrap(),
            vec!["-p", "-"]
        );
        assert_eq!(
            oneshot_args(Backend::Gemini, None, &no_omp()).unwrap(),
            vec!["-p", "-"]
        );
        assert_eq!(
            oneshot_args(Backend::Codex, None, &no_omp()).unwrap(),
            vec!["exec", "-"]
        );
        assert_eq!(
            oneshot_args(Backend::Opencode, None, &no_omp()).unwrap(),
            vec!["run"]
        );
        // agy は stdin を読まないので `@<path>` 参照で渡す。
        assert_eq!(
            oneshot_args(Backend::Agy, Some(Path::new("/tmp/p.md")), &no_omp()).unwrap(),
            vec!["-p", "@/tmp/p.md"]
        );
    }

    #[test]
    fn oneshot_args_omp_is_non_interactive_json_without_tools_or_session() {
        assert_eq!(
            oneshot_args(Backend::Omp, None, &no_omp()).unwrap(),
            vec!["-p", "--mode=json", "--no-session", "--no-tools"]
        );
    }

    #[test]
    fn omp_model_and_thinking_apply_only_when_set_and_only_to_omp() {
        use crate::config::{OmpOptions, OmpThinking};
        let set = OmpOptions {
            model: Some("openai/gpt-5.2".into()),
            thinking: Some(OmpThinking::High),
        };
        let args = oneshot_args(Backend::Omp, None, &set).unwrap();
        assert_eq!(
            args,
            vec![
                "-p",
                "--mode=json",
                "--no-session",
                "--no-tools",
                "--model",
                "openai/gpt-5.2",
                "--thinking",
                "high"
            ]
        );
        // 他 backend の引数は [options.omp] の影響を受けない。
        assert_eq!(
            oneshot_args(Backend::Claude, None, &set).unwrap(),
            vec!["-p", "-"]
        );
        // blank model は無視。
        let blank = OmpOptions {
            model: Some("  ".into()),
            thinking: None,
        };
        assert!(omp_model_args(&blank).is_empty());
    }

    #[test]
    fn omp_options_parse_from_toml() {
        use crate::config::{AiBackend, Config, OmpThinking};
        let cfg: Config = toml::from_str(
            "[options]\nai = \"omp\"\n[options.omp]\nmodel = \"opus\"\nthinking = \"xhigh\"\n",
        )
        .unwrap();
        assert_eq!(cfg.options.ai, AiBackend::Omp);
        assert_eq!(cfg.options.omp.model.as_deref(), Some("opus"));
        assert_eq!(cfg.options.omp.thinking, Some(OmpThinking::Xhigh));
        let bad: Config = toml::from_str(
            "[options]\nai = \"off\"\n[options.omp]\nmodel = \"opus\"\nthinking = \"bogus\"\nunknown = true\n",
        )
        .unwrap();
        assert_eq!(bad.options.ai, AiBackend::Off);
        assert_eq!(bad.options.omp.model.as_deref(), Some("opus"));
        assert_eq!(bad.options.omp.thinking, None);
        let bad_model: Config =
            toml::from_str("[options.omp]\nmodel = 42\nthinking = \"high\"\n").unwrap();
        assert_eq!(bad_model.options.omp.model, None);
        assert_eq!(bad_model.options.omp.thinking, Some(OmpThinking::High));
        let default: Config = toml::from_str("[options]\n").unwrap();
        assert_eq!(default.options.omp, crate::config::OmpOptions::default());
    }

    #[test]
    fn omp_answer_is_last_nonempty_assistant_text() {
        let stdout = [
            "warning: not json",
            r#"{"type":"session","id":"s1"}"#,
            r#"{"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"prompt"}]}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"."}]}}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","content":[{"type":"text","text":"<rvpm:explanation>ok</rvpm:explanation>"}]}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"  "}]}}"#,
        ]
        .join("\n");
        let out = extract_omp_answer(&stdout).unwrap();
        assert_eq!(
            extract_tag(&out, "explanation").map(|s| s.trim().to_string()),
            Some("ok".to_string())
        );
    }

    #[test]
    fn omp_answer_reads_agent_end_messages() {
        let stdout = r#"{"type":"agent_end","messages":[{"role":"user","content":[{"type":"text","text":"q"}]},{"role":"assistant","content":[{"type":"text","text":"final"}]}]}"#;
        assert_eq!(extract_omp_answer(stdout).unwrap(), "final");
    }

    #[test]
    fn omp_answer_preserves_all_text_blocks_in_latest_message() {
        let stdout = [
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"earlier answer"}]}}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","content":[{"type":"text","text":"<rvpm:plugin_entry>url = \"owner/repo\"</rvpm:plugin_entry>\n"},{"type":"thinking","thinking":"ignore"},{"type":"text","text":"<rvpm:explanation>ok</rvpm:explanation>"}]}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":" "},{"type":"toolCall","name":"x"}]}}"#,
        ]
        .join("\n");
        assert_eq!(
            extract_omp_answer(&stdout).unwrap(),
            "<rvpm:plugin_entry>url = \"owner/repo\"</rvpm:plugin_entry>\n<rvpm:explanation>ok</rvpm:explanation>"
        );
    }

    #[test]
    fn omp_answer_errors_without_assistant_text() {
        let stdout = [
            r#"{"type":"session","id":"s1"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"toolCall","name":"x"}]}}"#,
        ]
        .join("\n");
        let err = extract_omp_answer(&stdout).unwrap_err().to_string();
        assert!(err.contains("omp"), "{err}");
        assert!(extract_omp_answer("").is_err());
    }

    #[test]
    fn oneshot_args_errors_when_file_ref_backend_has_no_path() {
        // 空参照 `-p @` を組み立てると agy は「文脈の無い prompt」として普通に
        // 応答してしまい、静かに誤動作する。loud に落ちることを固定する。
        let err = oneshot_args(Backend::Agy, None, &no_omp())
            .unwrap_err()
            .to_string();
        assert!(err.contains("agy"), "unexpected error message: {err}");
        assert!(
            !oneshot_args(Backend::Agy, Some(Path::new("/tmp/p.md")), &no_omp())
                .unwrap()
                .contains(&"@".to_string()),
            "empty `@` reference must never be produced"
        );
    }

    #[test]
    fn prompt_delivery_is_file_ref_only_for_agy() {
        assert_eq!(prompt_delivery(Backend::Agy), PromptDelivery::FileRef);
        for b in [
            Backend::Claude,
            Backend::Gemini,
            Backend::Codex,
            Backend::Opencode,
            Backend::Omp,
        ] {
            assert_eq!(prompt_delivery(b), PromptDelivery::Stdin);
        }
    }

    #[test]
    fn temp_prompt_file_writes_then_deletes_on_drop() {
        let path = {
            let f = TempPromptFile::write("hello prompt").expect("write temp prompt");
            // ハンドルを保持したままでも中身が読めること (agy が読む前提)。
            assert_eq!(std::fs::read_to_string(f.path()).unwrap(), "hello prompt");
            f.path().to_path_buf()
        };
        assert!(!path.exists(), "temp prompt file should be removed on drop");
    }

    #[test]
    fn temp_prompt_file_names_are_unique_within_a_process() {
        // chat loop は 1 プロセスで何度も呼ぶので、名前が被ると後続の呼び出しが
        // 前の prompt を上書き/共有してしまう。
        let a = TempPromptFile::write("a").unwrap();
        let b = TempPromptFile::write("b").unwrap();
        assert_ne!(a.path(), b.path());
    }

    /// agy backend の実 subprocess 経路 (temp file 書き出し → `@<path>` 参照 →
    /// stdout 回収) を通しで確認する。
    ///
    /// `agy` の install と sign-in が要るので通常の `cargo test` からは外す。
    /// 手動実行: `cargo test -- --ignored --nocapture agy_oneshot`
    #[tokio::test]
    #[ignore = "requires an installed, authenticated `agy` on PATH"]
    async fn agy_oneshot_round_trips_through_temp_file() {
        let prompt = "Reply with EXACTLY this line and nothing else, and do not \
                      edit any files:\n<rvpm:explanation>ok</rvpm:explanation>";
        let out = invoke_oneshot(Backend::Agy, prompt, &crate::config::OmpOptions::default())
            .await
            .expect("agy one-shot invocation");
        assert_eq!(
            extract_tag(&out, "explanation").map(|s| s.trim().to_string()),
            Some("ok".to_string()),
            "unexpected agy response: {out}"
        );
    }

    #[test]
    fn should_emit_merged_force_overrides_backend_default() {
        // RVPM_AI_FORCE_MERGED=1 は backend に関わらず ON
        let force_on = |k: &str| {
            if k == "RVPM_AI_FORCE_MERGED" {
                Some("1".to_string())
            } else {
                None
            }
        };
        assert!(should_emit_merged_with(Backend::Gemini, force_on));
        assert!(should_emit_merged_with(Backend::Claude, force_on));
    }

    #[test]
    fn should_emit_merged_no_merged_overrides_backend_default() {
        // RVPM_AI_NO_MERGED=1 は backend に関わらず OFF
        let no_merged = |k: &str| {
            if k == "RVPM_AI_NO_MERGED" {
                Some("1".to_string())
            } else {
                None
            }
        };
        assert!(!should_emit_merged_with(Backend::Claude, no_merged));
        assert!(!should_emit_merged_with(Backend::Codex, no_merged));
        assert!(!should_emit_merged_with(Backend::Gemini, no_merged));
    }

    #[test]
    fn should_emit_merged_force_wins_over_no_merged() {
        // 両方立ってたら FORCE が勝つ (escape hatch を尊重)
        let both = |k: &str| match k {
            "RVPM_AI_FORCE_MERGED" | "RVPM_AI_NO_MERGED" => Some("1".to_string()),
            _ => None,
        };
        assert!(should_emit_merged_with(Backend::Gemini, both));
    }

    #[test]
    fn should_emit_merged_treats_zero_and_empty_as_unset() {
        // "0" と "" は flag 立ってない扱い (rvpm 一般の環境変数規約)
        let zero = |k: &str| {
            if k == "RVPM_AI_NO_MERGED" {
                Some("0".to_string())
            } else {
                None
            }
        };
        assert!(should_emit_merged_with(Backend::Claude, zero));
        let empty = |k: &str| {
            if k == "RVPM_AI_NO_MERGED" {
                Some(String::new())
            } else {
                None
            }
        };
        assert!(should_emit_merged_with(Backend::Claude, empty));
    }

    #[test]
    fn parse_proposal_extracts_required_tags() {
        let response = r#"
some preamble that should be ignored

<rvpm:plugin_entry>
[[plugins]]
url = "owner/repo"
on_cmd = ["Foo"]
</rvpm:plugin_entry>

<rvpm:init_lua>
vim.g.foo = 1
</rvpm:init_lua>

<rvpm:before_lua>(none)</rvpm:before_lua>
<rvpm:after_lua>
require('foo').setup({})
</rvpm:after_lua>

<rvpm:explanation>
README shows :Foo as the entry command.
</rvpm:explanation>
"#;
        let p = parse_proposal(response).unwrap();
        let entry_fresh = p.plugin_entry.fresh.as_deref().unwrap();
        assert!(entry_fresh.contains("[[plugins]]"));
        assert!(entry_fresh.contains(r#"url = "owner/repo""#));
        assert!(p.plugin_entry.merged.is_none(), "no _merged tag was sent");
        assert_eq!(p.init_lua.fresh.as_deref(), Some("vim.g.foo = 1"));
        assert!(p.before_lua.fresh.is_none(), "(none) must collapse to None");
        assert_eq!(
            p.after_lua.fresh.as_deref(),
            Some("require('foo').setup({})")
        );
        assert!(p.explanation.contains("README shows"));
    }

    #[test]
    fn parse_proposal_extracts_merged_variants_when_present() {
        // tune-style response: AI returns both fresh and merged for hook files
        // and for the [[plugins]] entry.
        let response = r#"
<rvpm:plugin_entry>
[[plugins]]
url = "owner/repo"
on_cmd = ["Foo"]
</rvpm:plugin_entry>

<rvpm:plugin_entry_merged>
[[plugins]]
url = "owner/repo"
on_cmd = ["Foo", "FooBar"]
rev = "v1.0"
</rvpm:plugin_entry_merged>

<rvpm:init_lua>(none)</rvpm:init_lua>
<rvpm:init_lua_merged>(none)</rvpm:init_lua_merged>

<rvpm:before_lua>vim.g.foo_new = 1</rvpm:before_lua>
<rvpm:before_lua_merged>
vim.g.foo_old = "user"
vim.g.foo_new = 1
</rvpm:before_lua_merged>

<rvpm:after_lua>require('foo').setup({})</rvpm:after_lua>
<rvpm:after_lua_merged>
require('foo').setup({})
vim.keymap.set("n", "<leader>f", ":Foo<CR>")
</rvpm:after_lua_merged>

<rvpm:explanation>tune proposal.</rvpm:explanation>
"#;
        let p = parse_proposal(response).unwrap();
        // plugin_entry: both fresh and merged
        assert!(
            p.plugin_entry
                .fresh
                .as_deref()
                .unwrap()
                .contains("[[plugins]]")
        );
        let merged_entry = p.plugin_entry.merged.as_deref().unwrap();
        assert!(merged_entry.contains(r#"rev = "v1.0""#));
        assert!(merged_entry.contains("FooBar"));
        // init_lua: both (none) → both None
        assert!(p.init_lua.fresh.is_none());
        assert!(p.init_lua.merged.is_none());
        // before_lua: fresh + merged differ
        assert_eq!(p.before_lua.fresh.as_deref(), Some("vim.g.foo_new = 1"));
        assert!(
            p.before_lua
                .merged
                .as_deref()
                .unwrap()
                .contains("vim.g.foo_old")
        );
        // after_lua: merged adds keymap that fresh doesn't have
        assert!(p.after_lua.fresh.as_deref().unwrap().contains("setup({})"));
        assert!(
            p.after_lua
                .merged
                .as_deref()
                .unwrap()
                .contains("vim.keymap.set")
        );
    }

    #[test]
    fn parse_proposal_accepts_only_merged_when_fresh_missing() {
        // Defensive: if the AI returns ONLY the merged variant (no fresh) we still
        // accept it — the chat preview will surface "no fresh available" so user
        // sees what's offered. This matters because Codex / Claude / Gemini may
        // each occasionally drop a tag.
        let response = r#"
<rvpm:plugin_entry_merged>
[[plugins]]
url = "owner/repo"
</rvpm:plugin_entry_merged>
<rvpm:explanation>only merged available.</rvpm:explanation>
"#;
        let p = parse_proposal(response).unwrap();
        assert!(p.plugin_entry.fresh.is_none());
        assert!(p.plugin_entry.merged.is_some());
    }

    #[test]
    fn parse_proposal_missing_plugin_entry_errors() {
        let response = "<rvpm:explanation>nothing else</rvpm:explanation>";
        assert!(parse_proposal(response).is_err());
    }

    #[test]
    fn parse_proposal_ignores_tag_name_in_preamble() {
        // AI が "I will use the <rvpm:plugin_entry> tag below..." のように preamble で
        // tag 名を言及するケース。最後の occurrence を起点にすれば誤切り出しを回避できる。
        let response = r#"
I will populate the <rvpm:plugin_entry> tag below with the proposal.

<rvpm:plugin_entry>
[[plugins]]
url = "real/entry"
</rvpm:plugin_entry>
<rvpm:init_lua>(none)</rvpm:init_lua>
<rvpm:before_lua>(none)</rvpm:before_lua>
<rvpm:after_lua>(none)</rvpm:after_lua>
<rvpm:explanation>ok</rvpm:explanation>
"#;
        let p = parse_proposal(response).unwrap();
        let entry = p.plugin_entry.fresh.as_deref().unwrap();
        assert!(entry.contains("real/entry"));
        assert!(!entry.contains("populate"));
    }

    #[test]
    fn parse_proposal_extracts_when_wrapped_in_markdown_fences() {
        // 一部 CLI は ``` fence を勝手に付ける可能性。tag 抽出は中身さえあれば OK。
        let response = r#"
```
<rvpm:plugin_entry>
[[plugins]]
url = "x/y"
</rvpm:plugin_entry>
<rvpm:init_lua>(none)</rvpm:init_lua>
<rvpm:before_lua>(none)</rvpm:before_lua>
<rvpm:after_lua>(none)</rvpm:after_lua>
<rvpm:explanation>ok</rvpm:explanation>
```
"#;
        let p = parse_proposal(response).unwrap();
        assert!(
            p.plugin_entry
                .fresh
                .as_deref()
                .unwrap()
                .contains(r#"url = "x/y""#)
        );
        assert!(p.init_lua.fresh.is_none());
    }

    #[test]
    fn validate_proposal_toml_accepts_single_plugin_entry() {
        let toml_src = r#"
[[plugins]]
url = "owner/repo"
on_cmd = ["Foo"]
"#;
        validate_proposal_toml(toml_src).unwrap();
    }

    #[test]
    fn validate_proposal_toml_rejects_multiple_plugin_entries() {
        let toml_src = r#"
[[plugins]]
url = "a/b"

[[plugins]]
url = "c/d"
"#;
        assert!(validate_proposal_toml(toml_src).is_err());
    }

    #[test]
    fn validate_proposal_toml_rejects_invalid_syntax() {
        let toml_src = "[[plugins]\nurl = ";
        assert!(validate_proposal_toml(toml_src).is_err());
    }

    #[test]
    fn validate_proposal_toml_rejects_no_plugins_array() {
        let toml_src = r#"name = "ignored""#;
        assert!(validate_proposal_toml(toml_src).is_err());
    }

    #[test]
    fn wrap_if_powershell_wraps_ps1_path() {
        // .ps1 ファイルは pwsh.exe (PS7 入りなら) または powershell.exe で起動。
        // どちらが選ばれるかは test 実行環境に依存するので exact 比較しない。
        let p = std::path::PathBuf::from("C:/foo/gemini.ps1");
        let r = wrap_if_powershell(p);
        let prog = r.program.to_string_lossy().to_ascii_lowercase();
        assert!(
            prog == "pwsh.exe" || prog == "powershell.exe",
            "expected pwsh.exe or powershell.exe, got {prog}"
        );
        assert!(r.prefix_args.iter().any(|a| a == "-File"));
        assert!(r.prefix_args.iter().any(|a| a.contains("gemini.ps1")));
        // ExecutionPolicy Bypass で署名要求 + zone prompt を無効化する
        assert!(r.prefix_args.iter().any(|a| a == "Bypass"));
        // -NoProfile で user $PROFILE スキップ
        assert!(r.prefix_args.iter().any(|a| a == "-NoProfile"));
    }

    #[test]
    fn wrap_if_powershell_passes_exe_through() {
        // .exe は直接起動 (prefix_args 空)。
        let p = std::path::PathBuf::from("C:/foo/claude.exe");
        let r = wrap_if_powershell(p.clone());
        assert_eq!(r.program, p);
        assert!(r.prefix_args.is_empty());
    }

    #[test]
    fn wrap_if_powershell_passes_unix_path_through() {
        // 拡張子無し (Unix の典型的な executable) も直接起動。
        let p = std::path::PathBuf::from("/usr/local/bin/codex");
        let r = wrap_if_powershell(p.clone());
        assert_eq!(r.program, p);
        assert!(r.prefix_args.is_empty());
    }

    #[tokio::test]
    async fn write_hook_files_writes_only_files_with_write_decision() {
        // 呼び出し側 (`run_add`) が plugin_dir を resolve 済みで渡す前提を確認。
        // chezmoi_enabled=false で従来 path (raw fs::write 相当) と挙動一致するか。
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp
            .path()
            .join("plugins")
            .join("github.com")
            .join("o")
            .join("r");
        let decisions = HookWriteDecisions {
            init_lua: HookChoice::Write("vim.g.x = 1".to_string()),
            before_lua: HookChoice::Keep,
            after_lua: HookChoice::Write("require('o').setup({})".to_string()),
        };
        let result = write_hook_files(&plugin_dir, &decisions, false)
            .await
            .unwrap();
        assert_eq!(result.written.len(), 2);
        assert!(result.removed.is_empty());
        assert!(plugin_dir.join("init.lua").exists());
        assert!(!plugin_dir.join("before.lua").exists());
        assert!(plugin_dir.join("after.lua").exists());
    }

    #[tokio::test]
    async fn write_hook_files_overwrites_existing_when_user_chose_write() {
        // user が「Use fresh / Use merged」を選んだら overwrite するのが新仕様。
        // 旧実装は silent skip していたが、user の選択を尊重するようになった。
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("p");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("after.lua"), "OLD CONTENT\n").unwrap();
        let decisions = HookWriteDecisions {
            after_lua: HookChoice::Write("NEW CONTENT".to_string()),
            ..Default::default()
        };
        write_hook_files(&plugin_dir, &decisions, false)
            .await
            .unwrap();
        let body = std::fs::read_to_string(plugin_dir.join("after.lua")).unwrap();
        assert_eq!(body, "NEW CONTENT\n");
    }

    #[tokio::test]
    async fn write_hook_files_keep_does_not_touch_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("p");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("after.lua"), "USER\n").unwrap();
        let decisions = HookWriteDecisions::default(); // all Keep
        let result = write_hook_files(&plugin_dir, &decisions, false)
            .await
            .unwrap();
        assert!(result.written.is_empty());
        assert!(result.removed.is_empty());
        let body = std::fs::read_to_string(plugin_dir.join("after.lua")).unwrap();
        assert_eq!(body, "USER\n");
    }

    #[tokio::test]
    async fn write_hook_files_remove_deletes_existing_file() {
        // #115: HookChoice::Remove should delete the existing hook file.
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("p");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("after.lua"), "STALE\n").unwrap();
        let decisions = HookWriteDecisions {
            after_lua: HookChoice::Remove,
            ..Default::default()
        };
        let result = write_hook_files(&plugin_dir, &decisions, false)
            .await
            .unwrap();
        assert!(result.written.is_empty());
        assert_eq!(result.removed.len(), 1);
        assert!(!plugin_dir.join("after.lua").exists());
    }

    #[tokio::test]
    async fn write_hook_files_remove_idempotent_when_file_absent() {
        // Remove on a non-existent file is a no-op (no error).
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("p");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let decisions = HookWriteDecisions {
            after_lua: HookChoice::Remove,
            ..Default::default()
        };
        let result = write_hook_files(&plugin_dir, &decisions, false)
            .await
            .unwrap();
        assert!(result.written.is_empty());
        // removed list still records the path, but the file simply isn't there.
        assert_eq!(result.removed.len(), 1);
    }

    #[tokio::test]
    async fn write_hook_files_remove_alone_does_not_create_plugin_dir() {
        // If only Remove is requested and plugin_dir doesn't exist, we shouldn't
        // create it just to delete a file inside it (cleaner side-effects).
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("p"); // does not exist
        let decisions = HookWriteDecisions {
            after_lua: HookChoice::Remove,
            ..Default::default()
        };
        write_hook_files(&plugin_dir, &decisions, false)
            .await
            .unwrap();
        assert!(!plugin_dir.exists());
    }

    #[test]
    fn extract_optional_section_collapses_none_marker() {
        let resp = "<rvpm:init_lua>  (none)  </rvpm:init_lua>";
        assert_eq!(extract_optional_section(resp, "init_lua"), None);
    }

    #[test]
    fn extract_optional_section_keeps_real_content() {
        let resp = "<rvpm:init_lua>vim.g.x = 1</rvpm:init_lua>";
        assert_eq!(
            extract_optional_section(resp, "init_lua").as_deref(),
            Some("vim.g.x = 1")
        );
    }
}
