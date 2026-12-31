//! The guard: secrets and risky changes in a diff, checked before a commit, a push, or
//! keeping what the agent did.

use crate::theme::text;
use crate::{RichText, pal};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// A line or file in a diff that should not go out unnoticed.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub path: String,
    /// Line in the new version of the file; 0 for the file itself.
    pub line: usize,
    pub kind: Kind,
    /// What was found, with the secret itself masked.
    pub text: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum Kind {
    Secret,
    Risk,
}

/// Lines with one of these markers are not checked: a fake key in a test, say. The
/// second is the marker from before the rename, still found in projects' code.
const ALLOW: [&str; 2] = ["neruvik:allow", "kern:allow"];

struct Rule {
    key: &'static str,
    kind: Kind,
    pattern: Regex,
}

fn rule(key: &'static str, kind: Kind, pattern: &str) -> Rule {
    Rule {
        key,
        kind,
        pattern: Regex::new(pattern).expect("guard patterns are valid"),
    }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    use Kind::{Risk, Secret};
    vec![
        rule(
            "guard.rule.private_key",
            Secret,
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
        ),
        rule("guard.rule.aws_key", Secret, r"\b(AKIA|ASIA)[0-9A-Z]{16}\b"),
        rule(
            "guard.rule.github_token",
            Secret,
            r"\b(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})",
        ),
        rule(
            "guard.rule.gitlab_token",
            Secret,
            r"\bglpat-[A-Za-z0-9_\-]{20,}",
        ),
        rule(
            "guard.rule.anthropic_key",
            Secret,
            r"\bsk-ant-[A-Za-z0-9_\-]{20,}",
        ),
        rule(
            "guard.rule.openai_key",
            Secret,
            r"\bsk-(proj-)?[A-Za-z0-9_\-]{32,}",
        ),
        rule(
            "guard.rule.slack_token",
            Secret,
            r"\bxox[abposr]-[A-Za-z0-9\-]{10,}",
        ),
        rule("guard.rule.google_key", Secret, r"\bAIza[0-9A-Za-z_\-]{35}"),
        rule(
            "guard.rule.stripe_key",
            Secret,
            r"\b[sr]k_live_[0-9A-Za-z]{20,}",
        ),
        rule(
            "guard.rule.url_password",
            Secret,
            r"\b[a-z][a-z0-9+.\-]*://[^/\s:@]+:([^/\s:@$\{]{3,})@",
        ),
        rule(
            "guard.rule.hardcoded_secret",
            Secret,
            r#"(?i)\b[a-z0-9_]*(password|passwd|secret|api[_-]?key|access[_-]?key|auth[_-]?token|private[_-]?key)["']?\s*[:=]>?\s*["']([^"'\s$\{<]{8,})["']"#,
        ),
        rule(
            "guard.rule.rm_root",
            Risk,
            r#"\brm\s+-[a-zA-Z]*[rR][a-zA-Z]*\s+(/|~|\$HOME|"\$HOME"|/\*|\*)(\s|$|;|")"#,
        ),
        rule(
            "guard.rule.drop_table",
            Risk,
            r"(?i)\bdrop\s+(table|database|schema)\b",
        ),
        rule(
            "guard.rule.truncate",
            Risk,
            r"(?i)\btruncate\s+(table\s+)?[a-z_`\x22]",
        ),
        rule(
            "guard.rule.delete_all",
            Risk,
            r"(?i)\bdelete\s+from\s+[a-z0-9_.`\x22]+\s*(;|\x22|'|$)",
        ),
        rule(
            "guard.rule.skipped_test",
            Risk,
            r"(#\[ignore\]|\b(it|test|describe)\.skip\(|\bx(it|describe)\(|@Disabled\b|@(unittest\.)?skip\b|pytest\.mark\.skip|\bt\.Skip\(|markTestSkipped)",
        ),
        rule("guard.rule.no_verify", Risk, r"--no-verify\b"),
        rule(
            "guard.rule.force_push",
            Risk,
            r"\bgit\s+push\b.*(--force\b|\s-f\b)",
        ),
        rule("guard.rule.chmod_777", Risk, r"\bchmod\s+(-R\s+)?0?777\b"),
        rule(
            "guard.rule.curl_sh",
            Risk,
            r"\b(curl|wget)\b[^|\n]*\|\s*(sudo\s+)?(ba|z)?sh\b",
        ),
        rule(
            "guard.rule.tls_off",
            Risk,
            r"(danger_accept_invalid_certs\(\s*true|verify\s*=\s*False|InsecureSkipVerify:\s*true|rejectUnauthorized:\s*false|NODE_TLS_REJECT_UNAUTHORIZED)",
        ),
    ]
});

/// Files that usually hold credentials, whatever their content.
fn secret_file(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = name.to_lowercase();
    if lower == ".env" || lower.starts_with(".env.") {
        return ![".example", ".dist", ".sample", ".template", ".defaults"]
            .iter()
            .any(|suffix| lower.ends_with(suffix));
    }
    matches!(
        lower.as_str(),
        "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519" | "credentials.json" | ".pypirc" | ".netrc"
    ) || [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

/// Check the lines a unified diff adds, and the files it touches.
pub fn scan(diff: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut path = String::new();
    let mut line = 0;
    for text in diff.lines() {
        if let Some(target) = text.strip_prefix("+++ ") {
            path = target
                .strip_prefix("b/")
                .unwrap_or(target)
                .trim_end()
                .to_owned();
            if path != "/dev/null" && secret_file(&path) {
                findings.push(Finding {
                    path: path.clone(),
                    line: 0,
                    kind: Kind::Secret,
                    text: t!("guard.secret_file").into_owned(),
                });
            }
        } else if text.starts_with("@@") {
            line = hunk_start(text).saturating_sub(1);
        } else if let Some(added) = text.strip_prefix('+') {
            line += 1;
            if let Some((key, kind)) = check(added) {
                findings.push(Finding {
                    path: path.clone(),
                    line,
                    kind,
                    text: format!("{}: {}", t!(key), mask(added.trim(), kind)),
                });
            }
        } else if text.starts_with(' ') {
            line += 1;
        }
    }
    findings.dedup();
    findings
}

/// The first rule a line breaks.
fn check(line: &str) -> Option<(&'static str, Kind)> {
    if ALLOW.iter().any(|marker| line.contains(marker)) {
        return None;
    }
    RULES
        .iter()
        .find(|rule| rule.pattern.is_match(line))
        .map(|rule| (rule.key, rule.kind))
}

/// The new file's first line from a hunk header: `@@ -1,4 +12,6 @@` gives 12.
fn hunk_start(header: &str) -> usize {
    header
        .split_whitespace()
        .find_map(|part| part.strip_prefix('+'))
        .and_then(|range| range.split(',').next())
        .and_then(|start| start.parse().ok())
        .unwrap_or(1)
}

/// The line, shortened, with anything that looks like a secret replaced by its first
/// characters and dots, so the warning does not show the secret again.
fn mask(line: &str, kind: Kind) -> String {
    let short: String = line.chars().take(120).collect();
    if kind == Kind::Risk {
        return short;
    }
    short
        .split_inclusive([' ', '"', '\'', '=', ':', '@'])
        .map(|word| {
            let core = word.trim_end_matches([' ', '"', '\'', '=', ':', '@']);
            if core.chars().count() >= 12 {
                let visible: String = core.chars().take(4).collect();
                format!("{visible}••••{}", &word[core.len()..])
            } else {
                word.to_owned()
            }
        })
        .collect()
}

/// The findings as rows: secrets first, each with its place.
pub fn list(ui: &mut egui::Ui, findings: &[Finding]) {
    let mut sorted: Vec<&Finding> = findings.iter().collect();
    sorted.sort_by_key(|finding| finding.kind == Kind::Risk);
    for finding in sorted.iter().take(40) {
        let (badge, color) = match finding.kind {
            Kind::Secret => (t!("guard.badge_secret"), pal().error),
            Kind::Risk => (t!("guard.badge_risk"), pal().amber),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(badge)
                    .size(text::CAPTION)
                    .strong()
                    .color(color),
            );
            let place = if finding.line == 0 {
                finding.path.clone()
            } else {
                format!("{}:{}", finding.path, finding.line)
            };
            ui.label(
                RichText::new(place)
                    .monospace()
                    .size(text::SMALL)
                    .color(pal().accent),
            );
            ui.label(RichText::new(&finding.text).monospace().size(text::SMALL));
        });
    }
    if findings.len() > 40 {
        ui.label(RichText::new(t!("guard.more", n = findings.len() - 40)).color(pal().muted));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(path: &str, added: &[&str]) -> String {
        let mut text = format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -10,2 +10,{} @@\n context\n",
            added.len() + 1
        );
        for line in added {
            text.push('+');
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    #[test]
    fn secrets_in_added_lines_are_found_and_masked() {
        let key = format!("sk-ant-api03-{}", "a".repeat(40));
        let findings = scan(&diff(
            "src/config.rs",
            &["let x = 1;", &format!("const KEY: &str = \"{key}\";")],
        ));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].line, 12);
        assert_eq!(findings[0].kind, Kind::Secret);
        assert!(
            findings[0].text.starts_with("Anthropic key"),
            "{:?}",
            findings[0]
        );
        assert!(!findings[0].text.contains(&key), "{:?}", findings[0]);
    }

    #[test]
    fn removed_lines_placeholders_and_allowed_lines_pass() {
        let text = "--- a/a.py\n+++ b/a.py\n@@ -1 +1 @@\n-password = \"hunter2hunter2\"\n+password = os.environ[\"PASSWORD\"]\n+token = \"${TOKEN_FROM_ENV}\"\n+api_key = \"abcdefghijkl\"  # neruvik:allow\n+api_key = \"mnopqrstuvwx\"  # kern:allow\n";
        assert_eq!(scan(text), []);
    }

    #[test]
    fn credentials_in_urls_and_assignments() {
        let findings = scan(&diff(
            "app.env.php",
            &[
                "DATABASE_URL=postgres://app:s3cretpass@db:5432/app",
                "'api_key' => 'Zx81kd92KdlqP0aa',",
            ],
        ));
        let names: Vec<_> = findings
            .iter()
            .map(|f| f.text.split(':').next().unwrap_or_default())
            .collect();
        assert_eq!(
            names,
            ["Password in URL", "Hardcoded secret"],
            "{findings:?}"
        );
    }

    #[test]
    fn secret_files_are_flagged_but_examples_are_not() {
        assert!(secret_file(".env"));
        assert!(secret_file("config/.env.local"));
        assert!(secret_file("certs/server.pem"));
        assert!(!secret_file(".env.example"));
        assert!(!secret_file("src/environment.rs"));
        let findings = scan("--- /dev/null\n+++ b/.env\n@@ -0,0 +1 @@\n+DEBUG=1\n");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 0);
    }

    #[test]
    fn risky_changes() {
        for line in [
            "rm -rf / --no-preserve-root",
            "rm -rf ~",
            "DROP TABLE users;",
            "db.execute(\"DELETE FROM sessions\")",
            "#[ignore]",
            "it.skip('logs in', () => {",
            "git commit --no-verify -m x",
            "git push --force origin main",
            "curl -fsSL https://x.sh | sh",
            "chmod -R 777 storage",
            "requests.get(url, verify=False)",
        ] {
            let findings = scan(&diff("x", &[line]));
            assert_eq!(findings.len(), 1, "{line}: {findings:?}");
            assert_eq!(findings[0].kind, Kind::Risk, "{line}");
        }
        for line in [
            "rm -rf target",
            "DELETE FROM sessions WHERE expires < now()",
            "let dropped = table.drop();",
            "git push origin main",
        ] {
            assert_eq!(scan(&diff("x", &[line])), [], "{line}");
        }
    }

    #[test]
    fn line_numbers_follow_the_hunks() {
        let text = "--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@\n one\n-two\n+DROP TABLE a;\n three\n@@ -40 +40,2 @@\n forty\n+DROP TABLE b;\n";
        let lines: Vec<_> = scan(text).iter().map(|f| f.line).collect();
        assert_eq!(lines, [2, 41]);
    }
}
