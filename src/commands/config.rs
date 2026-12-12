use super::*;
use std::borrow::Cow;
use std::collections::HashSet;
use toml_edit::Document;

/// `rvpm config` — config.toml を $EDITOR で直接開く。
/// ファイルが無ければテンプレートで自動作成してから開く。
/// 編集前後の mtime を比較して、 **実際に変更があった場合のみ `Ok(true)` を返す**。
/// 呼び出し側 (rvpm list TUI の `c` キー等) は戻り値で sync / generate を条件実行する。
pub(crate) async fn run_config() -> Result<bool> {
    let config_path = rvpm_config_path();
    ensure_config_exists(&config_path)?;
    let chezmoi_enabled = read_chezmoi_flag(&config_path);
    let edit_target = chezmoi::write_path(chezmoi_enabled, &config_path).await;
    println!("Opening {}", edit_target.display());
    // mtime を編集前後で比較して、 config.toml に変更が無ければ caller (rvpm list
    // TUI 等) が後続の `run_generate` を skip できるようにする。 todoke 系の
    // 「open & close せず別 nvim instance に send」ワークフローで、 編集してない
    // のに毎回 generate が走ると view tree の rebuild race を引き起こす #119。
    let before_mtime = std::fs::metadata(&edit_target)
        .and_then(|m| m.modified())
        .ok();
    open_editor_at_line(&edit_target, 1)?;
    let after_mtime = std::fs::metadata(&edit_target)
        .and_then(|m| m.modified())
        .ok();
    chezmoi::apply(&edit_target, &config_path).await;
    Ok(before_mtime != after_mtime)
}

pub(crate) async fn run_config_fmt(check: bool) -> Result<()> {
    let config_path = rvpm_config_path();
    let original = std::fs::read_to_string(&config_path)
        .with_context(|| format!("Reading {}", config_path.display()))?;
    let (formatted, managed) = format_config_source(&original)
        .with_context(|| format!("Cannot format {}", config_path.display()))?;
    let target = chezmoi::write_path(managed, &config_path).await;
    finish_config_fmt(&config_path, &target, &original, formatted, check)
}

fn finish_config_fmt(
    config_path: &Path,
    target: &Path,
    original: &str,
    formatted: Cow<'_, str>,
    check: bool,
) -> Result<()> {
    if target != config_path {
        let source = std::fs::read_to_string(target)
            .with_context(|| format!("Reading {}", target.display()))?;
        anyhow::ensure!(
            source == original,
            "{} differs from its chezmoi source ({}); reconcile the files before formatting",
            config_path.display(),
            target.display()
        );
    }
    let current = std::fs::read(config_path)
        .with_context(|| format!("Re-reading {}", config_path.display()))?;
    anyhow::ensure!(
        current == original.as_bytes(),
        "{} changed while resolving the formatting target; retry with the current file",
        config_path.display()
    );
    let Cow::Owned(output) = formatted else {
        return Ok(());
    };
    anyhow::ensure!(
        !check,
        "{} needs formatting (run rvpm config fmt)",
        target.display()
    );
    std::fs::write(target, output).with_context(|| format!("Writing {}", target.display()))?;
    println!("Formatted {}", target.display());
    if target != config_path {
        println!("Run `chezmoi apply` to apply the formatted source.");
    }
    Ok(())
}

fn field_order(key: &str) -> usize {
    const ORDER: &[&str] = &[
        "url",
        "name",
        "dst",
        "dev",
        "rev",
        "cooldown",
        "depends",
        "when",
        "cond",
        "merge",
        "merge_doc",
        "lazy",
        "on_cmd",
        "on_ft",
        "on_event",
        "on_path",
        "on_source",
        "on_map",
        "build",
        "build_lua",
        "setup",
    ];
    ORDER
        .iter()
        .position(|&entry| entry == key)
        .unwrap_or(ORDER.len())
}

fn format_config_source(input: &str) -> Result<(Cow<'_, str>, bool)> {
    let (projected, protected, opaque_from) = project_config(input)?;
    let (sanitized, _) = sanitize_tera_raw(&projected);
    let doc = Document::parse(sanitized.as_str()).context("Invalid TOML outside Tera blocks")?;
    let managed = doc
        .get("options")
        .and_then(|o| o.get("chezmoi"))
        .and_then(Item::as_bool)
        .unwrap_or(false);
    let Some(plugins) = doc.get("plugins").and_then(Item::as_array_of_tables) else {
        return Ok((Cow::Borrowed(input), managed));
    };
    let starts = |text: &str| {
        std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect::<Vec<_>>()
    };
    let raw_lines = starts(input);
    let parsed_lines = starts(&sanitized);
    anyhow::ensure!(
        raw_lines.len() == parsed_lines.len(),
        "cannot locate multiline Tera substitutions safely"
    );
    let line_of = |offset| parsed_lines.partition_point(|&start| start <= offset) - 1;
    let mut edits = Vec::new();
    for plugin in plugins {
        let Some(header) = plugin.span().map(|span| line_of(span.start)) else {
            continue;
        };
        if opaque_from.is_some_and(|line| header >= line) {
            break;
        }
        if protected.contains(&header)
            || plugin
                .iter()
                .any(|(_, item)| item.as_table().is_some_and(|t| t.is_dotted()))
        {
            continue;
        }
        let mut fields = Vec::new();
        let mut first_available = header + 1;
        for (key, item) in plugin.iter().filter(|(_, item)| item.is_value()) {
            let start = plugin
                .key(key)
                .and_then(toml_edit::Key::span)
                .context("Missing key span")?;
            let end = item.span().context("Missing value span")?;
            let mut first = line_of(start.start);
            let last = line_of(end.end - 1);
            while first > first_available
                && input[raw_lines[first - 1]..raw_lines[first]]
                    .trim_start()
                    .starts_with('#')
            {
                first -= 1;
            }
            first_available = last + 1;
            let end = raw_lines.get(last + 1).copied().unwrap_or(input.len());
            let end = raw_lines[last]
                + input[raw_lines[last]..end]
                    .trim_end_matches(['\r', '\n'])
                    .len();
            fields.push((field_order(key), raw_lines[first]..end));
        }
        if fields.is_sorted_by_key(|(rank, _)| *rank) {
            continue;
        }
        let slots = fields
            .iter()
            .map(|(_, range)| range.clone())
            .collect::<Vec<_>>();
        fields.sort_unstable_by_key(|(rank, range)| (*rank, range.start));
        edits.extend(
            slots
                .into_iter()
                .zip(fields.into_iter().map(|(_, range)| range)),
        );
    }
    if edits.is_empty() {
        return Ok((Cow::Borrowed(input), managed));
    }
    let mut output = String::with_capacity(input.len());
    let mut last = 0;
    for (slot, replacement) in edits {
        anyhow::ensure!(last <= slot.start, "overlapping TOML field spans");
        output.push_str(&input[last..slot.start]);
        output.push_str(&input[replacement]);
        last = slot.end;
    }
    output.push_str(&input[last..]);
    Ok((Cow::Owned(output), managed))
}

#[derive(Clone, Default, PartialEq, Eq)]
struct TomlBoundary {
    quote: Option<(u8, bool)>,
    brackets: Vec<u8>,
}

impl TomlBoundary {
    fn scan(&mut self, mut line: &[u8]) -> Result<bool> {
        let mut has_substitution = false;
        while let Some((&c, rest)) = line.split_first() {
            line = rest;
            if self.quote.is_none() && c == b'#' {
                break;
            }
            if c == b'{' && line.starts_with(b"{") {
                let end = line
                    .windows(2)
                    .position(|pair| pair == b"}}")
                    .context("multiline or incomplete Tera substitution")?;
                anyhow::ensure!(
                    !line.starts_with(b"{-") && !line[..end].ends_with(b"-"),
                    "Tera whitespace control can join TOML lines"
                );
                line = &line[end + 2..];
                has_substitution = true;
                continue;
            }
            anyhow::ensure!(
                c != b'{' || !matches!(line.first(), Some(b'%' | b'#')),
                "expected a standalone Tera directive"
            );
            match self.quote {
                Some((b'"', _)) if c == b'\\' => line = line.get(1..).unwrap_or_default(),
                Some((quote, false)) if c == quote => self.quote = None,
                Some((quote, true)) if c == quote && line.starts_with(&[c, c]) => {
                    let run = line.iter().take_while(|&&b| b == c).count();
                    line = &line[run..];
                    self.quote = None;
                }
                Some(_) => {}
                None if matches!(c, b'"' | b'\'') => {
                    let multiline = line.starts_with(&[c, c]);
                    if multiline {
                        line = &line[2..];
                    }
                    self.quote = Some((c, multiline));
                }
                None if matches!(c, b'[' | b'{') => self.brackets.push(c),
                None if matches!(c, b']' | b'}') => {
                    let open = if c == b']' { b'[' } else { b'{' };
                    anyhow::ensure!(self.brackets.pop() == Some(open), "unmatched TOML bracket");
                }
                None => {}
            }
        }
        anyhow::ensure!(
            !matches!(self.quote, Some((_, false))),
            "unterminated TOML string"
        );
        Ok(has_substitution)
    }
}

struct Branch {
    boundary: TomlBoundary,
    after_table: bool,
    saw_else: bool,
}

// Blank opaque branches for the TOML parser, retaining the original line numbers.
// A branch must return to its starting lexical context; otherwise projected
// table headers could actually be inside a string or array.
fn project_config(input: &str) -> Result<(String, HashSet<usize>, Option<usize>)> {
    let mut projected = String::with_capacity(input.len());
    let mut protected = HashSet::new();
    let mut opaque_from = None;
    let mut branches: Vec<Branch> = Vec::new();
    let mut boundary = TomlBoundary::default();
    let mut after_table = false;
    let mut after_block = false;
    let mut header = None;
    for (index, line) in input.split_inclusive('\n').enumerate() {
        let trimmed = line.trim();
        let mut project_line = || -> Result<bool> {
            if let Some(directive) = trimmed.strip_prefix("{%") {
                let directive = directive
                    .strip_suffix("%}")
                    .context("expected a standalone Tera directive")?
                    .trim();
                anyhow::ensure!(
                    !directive.starts_with('-') && !directive.ends_with('-'),
                    "Tera whitespace control can join TOML lines"
                );
                anyhow::ensure!(
                    !directive.contains("%}"),
                    "expected one Tera directive per line"
                );
                let (keyword, argument) = directive
                    .split_once(char::is_whitespace)
                    .unwrap_or((directive, ""));
                match (keyword, argument.is_empty()) {
                    ("if", false) => {
                        if branches.is_empty() {
                            after_table = false;
                            if boundary != TomlBoundary::default()
                                && let Some(h) = header
                            {
                                protected.insert(h);
                            }
                        }
                        branches.push(Branch {
                            boundary: boundary.clone(),
                            after_table,
                            saw_else: false,
                        });
                    }
                    ("elif", false) | ("else" | "endif", true) => {
                        let branch = branches.last_mut().context("unmatched Tera directive")?;
                        anyhow::ensure!(
                            boundary == branch.boundary,
                            "Tera branches change the surrounding TOML string or bracket boundaries"
                        );
                        after_table = branch.after_table;
                        if directive == "endif" {
                            branches.pop();
                            after_block |= branches.is_empty();
                        } else {
                            anyhow::ensure!(!branch.saw_else, "unexpected Tera branch after else");
                            branch.saw_else = directive == "else";
                        }
                    }
                    _ => anyhow::bail!("unsupported Tera directive: {directive}"),
                }
                return Ok(false);
            }
            if boundary == TomlBoundary::default()
                && !trimmed.is_empty()
                && !trimmed.starts_with('#')
            {
                if branches.is_empty() {
                    if trimmed.starts_with('[') {
                        header = Some(index);
                    } else if after_block && let Some(h) = header {
                        protected.insert(h);
                    }
                    after_block = false;
                } else if !after_table {
                    if trimmed
                        .split('#')
                        .next()
                        .is_some_and(|s| s.trim_end() == "[[plugins]]")
                    {
                        after_table = true;
                    } else if let Some(h) = header {
                        protected.insert(h);
                    }
                }
            }
            if boundary.scan(line.as_bytes())? && opaque_from.is_none() {
                // An expansion can emit a new table or open a multiline value.
                // Even literal headers later in the source may no longer be headers.
                opaque_from = Some(header.unwrap_or(index));
            }
            Ok(branches.is_empty())
        };
        if project_line().with_context(|| format!("Line {}", index + 1))? {
            projected.push_str(line);
        } else if line.ends_with('\n') {
            projected.push('\n');
        }
    }
    anyhow::ensure!(branches.is_empty(), "unclosed Tera if block");
    Ok((projected, protected, opaque_from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_fmt_writes_managed_source_without_applying_it() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("destination.toml");
        let source = dir.path().join("source.toml");
        let original = "[[plugins]]\nlazy = true\nurl = 'owner/test'\n";
        let expected = "[[plugins]]\nurl = 'owner/test'\nlazy = true\n";
        std::fs::write(&destination, original).unwrap();
        std::fs::write(&source, original).unwrap();
        let (formatted, _) = format_config_source(original).unwrap();
        finish_config_fmt(&destination, &source, original, formatted, false).unwrap();
        assert_eq!(std::fs::read_to_string(destination).unwrap(), original);
        assert_eq!(std::fs::read_to_string(source).unwrap(), expected);
    }

    fn format_config(input: &str) -> Result<Cow<'_, str>> {
        Ok(format_config_source(input)?.0)
    }

    #[test]
    fn config_fmt_preserves_template_generated_plugin_boundaries() {
        let before = "[[plugins]]\nlazy = true\nurl = 'owner/before'\n";
        let after = "[[plugins]]\nurl = 'owner/before'\nlazy = true\n";
        let dynamic = "[[plugins]]\nlazy = {{ env.RVPM_EXTRA }}\nurl = 'owner/second'\n";
        let tail = "[[plugins]]\nlazy = true\nurl = 'owner/after'\n";
        let input = format!("[options]\n{before}{dynamic}{tail}");
        let formatted = format_config(&input).unwrap();

        let mut context = teravars::Context::new();
        context.insert(
            "env",
            &serde_json::json!({"RVPM_EXTRA": "true\nurl = 'owner/first'\n[[plugins]]"}),
        );
        let rendered = teravars::Engine::new_minimal()
            .render_toml(&formatted, &context)
            .unwrap();
        let config: crate::config::Config = toml::from_str(&rendered).unwrap();
        assert_eq!(config.plugins[1].url, "owner/first");
        assert_eq!(config.plugins[2].url, "owner/second");
        assert_eq!(formatted, format!("[options]\n{after}{dynamic}{tail}"));
    }

    #[tokio::test]
    async fn config_fmt_refuses_to_overwrite_drifted_chezmoi_config() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let source_path = dir.path().join("source.toml");
        let source = "[options]\nchezmoi = true\n[[plugins]]\nlazy = true\nurl = 'owner/base'\n";
        let original = format!("{source}[[plugins]]\nurl = 'owner/local'\n");
        std::fs::write(&config_path, &original).unwrap();
        std::fs::write(&source_path, source).unwrap();

        for check in [true, false] {
            let formatted = format_config(&original).unwrap();
            let error = finish_config_fmt(&config_path, &source_path, &original, formatted, check)
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("differs from its chezmoi source")
            );
            assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
            assert_eq!(std::fs::read_to_string(&source_path).unwrap(), source);
        }
    }

    #[tokio::test]
    async fn config_fmt_preserves_edits_saved_during_chezmoi_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let source_path = dir.path().join("source.toml");
        let source = "[options]\nchezmoi = true\n[[plugins]]\nlazy = true\nurl = 'owner/base'\n";
        std::fs::write(&source_path, source).unwrap();

        for check in [true, false] {
            std::fs::write(&config_path, source).unwrap();
            let original = std::fs::read_to_string(&config_path).unwrap();
            let formatted = format_config(&original).unwrap();

            // Save an edit after the initial read but before source-path lookup returns.
            let edited = format!("{source}[[plugins]]\nurl = 'owner/local'\n");
            std::fs::write(&config_path, &edited).unwrap();

            let error = finish_config_fmt(&config_path, &source_path, &original, formatted, check)
                .unwrap_err();
            assert!(error.to_string().contains("changed while resolving"));
            assert_eq!(std::fs::read_to_string(&config_path).unwrap(), edited);
            assert_eq!(std::fs::read_to_string(&source_path).unwrap(), source);
        }
    }

    #[test]
    fn config_fmt_keeps_plugin_order_comments_and_raw_values() {
        let input = "\
# file header
[options]
auto_helptags = false

[[plugins]]
# Lazy triggers
on_event = 'VimEnter' # inline with {{ vars.events }} example
# Plugin source
url = 'owner/z'
setup = { nested = { n = 1 } }

[[plugins]]
lazy = true
url = 'owner/a'
";
        let expected = "\
# file header
[options]
auto_helptags = false

[[plugins]]
# Plugin source
url = 'owner/z'
# Lazy triggers
on_event = 'VimEnter' # inline with {{ vars.events }} example
setup = { nested = { n = 1 } }

[[plugins]]
url = 'owner/a'
lazy = true
";
        let input = input.replace('\n', "\r\n");
        let expected = expected.replace('\n', "\r\n");
        assert_eq!(format_config(&input).unwrap(), expected);
        assert_eq!(format_config(&expected).unwrap(), expected);
    }

    #[test]
    fn config_fmt_preserves_nested_branches_and_duplicate_alternatives() {
        let protected = "\
{% if is_windows %}
[[plugins]]
lazy = true
url = 'owner/windows'
{% if vars.extra %}
[[plugins]]
lazy = true
url = 'owner/extra'
{% endif %}
{% elif vars.use_linux %}
[[plugins]]
lazy = true
url = 'owner/linux'
{% else %}
[[plugins]]
lazy = false
url = 'owner/unix'
{% endif %}
";
        let input = format!(
            "[[plugins]]\nlazy = true\nurl = 'owner/before'\n{protected}[[plugins]]\nlazy = true\nurl = 'owner/after'"
        );
        let expected = format!(
            "[[plugins]]\nurl = 'owner/before'\nlazy = true\n{protected}[[plugins]]\nurl = 'owner/after'\nlazy = true"
        );
        assert_eq!(format_config(&input).unwrap(), expected);
    }

    #[test]
    fn config_fmt_skips_plugins_with_conditional_fields_or_array_items() {
        let protected = "\
[[plugins]]
lazy = true
url = 'owner/fields'
{% if is_windows %}
on_cmd = 'Win'
{% else %}
on_cmd = 'Unix'
{% endif %}

[[plugins]]
lazy = true
url = 'owner/array'
on_event = [
  'BufRead',
{% if is_windows %}
  'VimEnter',
{% endif %}
]
";
        let input = format!("{protected}[[plugins]]\nlazy = true\nurl = 'owner/after'\n");
        let expected = format!("{protected}[[plugins]]\nurl = 'owner/after'\nlazy = true\n");
        assert_eq!(format_config(&input).unwrap(), expected);
    }

    #[test]
    fn config_fmt_does_not_treat_multiline_string_contents_as_headers() {
        let input = "\
[[plugins]]
setup = { opts = '''example
[[plugins]]
lazy = true
url = 'not/a-plugin'
# ends the multiline string: ''' }
url = 'owner/actual'
";
        let expected = "\
[[plugins]]
url = 'owner/actual'
setup = { opts = '''example
[[plugins]]
lazy = true
url = 'not/a-plugin'
# ends the multiline string: ''' }
";
        assert_eq!(format_config(input).unwrap(), expected);
    }

    #[test]
    fn config_fmt_rejects_ambiguous_template_boundaries() {
        for template in [
            "{% if is_windows %}\n",
            "{%- if is_windows %}\n{% endif %}\n",
            "{% if is_windows -%}\n{% endif %}\n",
            "lazy = {% if is_windows %}true{% else %}false{% endif %}\n",
            "{% if is_windows %}\nsetup = '''\n{% endif %}\n",
        ] {
            let input =
                format!("[[plugins]]\non_event = 'VimEnter'\nurl = 'owner/before'\n{template}");
            assert!(format_config(&input).is_err(), "{input}");
        }
    }
}
