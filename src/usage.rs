//! What the agent costs: tokens and dollars per run, per day in `.neruvik/usage.json`, and
//! the project's daily limit.

use crate::{Path, PathBuf, Value, history, workspace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Tokens and cost of one or more agent runs.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    /// Dollars, as the CLI reports them; Codex reports none.
    pub cost: f64,
    pub runs: u32,
}

impl Usage {
    pub fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.output += other.output;
        self.cost += other.cost;
        self.runs += other.runs;
    }

    /// `$0.42 · 18k tokens`, or only the tokens when there is no cost.
    pub fn label(&self) -> String {
        let tokens = tokens(self.input + self.output);
        if self.cost > 0.0 {
            format!("{} · {tokens}", dollars(self.cost))
        } else {
            tokens
        }
    }
}

/// `$1.50` in English, `1,50 $` in Polish; amounts under ten cents with a third
/// decimal, so a short run does not show as nothing.
pub fn dollars(value: f64) -> String {
    dollars_in(&rust_i18n::locale(), value)
}

fn dollars_in(locale: &str, value: f64) -> String {
    let number = if value > 0.0 && value < 0.1 {
        format!("{value:.3}")
    } else {
        format!("{value:.2}")
    };
    if locale == "pl" {
        format!("{} $", number.replace('.', ","))
    } else {
        format!("${number}")
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "token counts shown to one decimal place"
)]
pub fn tokens(count: u64) -> String {
    match count {
        0..1_000 => crate::i18n::plural("usage.tokens", count),
        1_000..1_000_000 => t!("usage.tokens_thousands", n = count / 1_000).into_owned(),
        _ => {
            let millions = format!("{:.1}", count as f64 / 1e6);
            let millions = if &*rust_i18n::locale() == "pl" {
                millions.replace('.', ",")
            } else {
                millions
            };
            t!("usage.tokens_millions", n = millions).into_owned()
        }
    }
}

/// The usage a CLI reports at the end of a run: Claude Code's `result` event or Codex's
/// `turn.completed`.
pub fn from_event(value: &Value) -> Option<Usage> {
    let number = |value: &Value| value.as_u64().unwrap_or(0);
    match value["type"].as_str()? {
        "result" => {
            let usage = &value["usage"];
            Some(Usage {
                input: number(&usage["input_tokens"])
                    + number(&usage["cache_creation_input_tokens"])
                    + number(&usage["cache_read_input_tokens"]),
                output: number(&usage["output_tokens"]),
                cost: value["total_cost_usd"].as_f64().unwrap_or(0.0),
                runs: 1,
            })
        }
        "turn.completed" => {
            let usage = &value["usage"];
            Some(Usage {
                input: number(&usage["input_tokens"]),
                output: number(&usage["output_tokens"]),
                cost: 0.0,
                runs: 1,
            })
        }
        _ => None,
    }
}

/// Usage per day, kept for two months.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Ledger {
    days: BTreeMap<String, Usage>,
}

const KEPT_DAYS: usize = 62;

fn ledger_path(root: &Path) -> PathBuf {
    root.join(".neruvik/usage.json")
}

/// The day as `2026-12-02`, in UTC.
pub fn day(seconds: i64) -> String {
    // Howard Hinnant's days-to-civil algorithm.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn today() -> String {
    day(history::now())
}

/// Today's usage in this project.
pub fn load_today(root: &Path) -> Usage {
    let ledger: Ledger = workspace::read_json(&ledger_path(root)).unwrap_or_default();
    ledger.days.get(&today()).copied().unwrap_or_default()
}

/// Add a run to today's usage and return the new total.
pub fn record(root: &Path, run: &Usage) -> Result<Usage, String> {
    let path = ledger_path(root);
    let mut ledger: Ledger = workspace::read_json(&path).unwrap_or_default();
    let total = ledger.days.entry(today()).or_default();
    total.add(run);
    let total = *total;
    while ledger.days.len() > KEPT_DAYS {
        ledger.days.pop_first();
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    workspace::write_json(&path, &ledger).map_err(|error| error.to_string())?;
    Ok(total)
}

/// Why the agent may not start: today's cost reached the project's daily limit.
pub fn over_budget(today: &Usage, budget: f64) -> Option<String> {
    (budget > 0.0 && today.cost >= budget).then(|| {
        t!(
            "usage.over_budget",
            spent = dollars(today.cost),
            budget = dollars(budget)
        )
        .into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn days_follow_the_calendar() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_796_255_999), "2026-12-02");
        assert_eq!(day(1_796_256_000), "2026-12-03");
    }

    #[test]
    fn both_clis_report_their_usage() {
        let claude = json!({"type": "result", "total_cost_usd": 0.0421,
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 9000,
                      "cache_creation_input_tokens": 1000, "output_tokens": 500}});
        assert_eq!(
            from_event(&claude),
            Some(Usage {
                input: 10_010,
                output: 500,
                cost: 0.0421,
                runs: 1
            })
        );
        let codex = json!({"type": "turn.completed",
            "usage": {"input_tokens": 2500, "cached_input_tokens": 2000, "output_tokens": 40}});
        assert_eq!(
            from_event(&codex).map(|usage| usage.label()),
            Some("2k tokens".into())
        );
        assert_eq!(from_event(&json!({"type": "assistant"})), None);
    }

    #[test]
    fn the_ledger_adds_up_the_day_and_the_budget_stops_the_agent() {
        let temp = tempfile::tempdir().unwrap();
        let run = Usage {
            input: 1_000,
            output: 200,
            cost: 0.75,
            runs: 1,
        };
        record(temp.path(), &run).unwrap();
        let total = record(temp.path(), &run).unwrap();
        assert_eq!(total.runs, 2);
        assert_eq!(load_today(temp.path()), total);
        assert_eq!(total.label(), "$1.50 · 2k tokens");
        assert!(over_budget(&total, 0.0).is_none());
        assert!(over_budget(&total, 2.0).is_none());
        let message = over_budget(&total, 1.5).unwrap();
        assert!(message.contains("$1.50 of $1.50"), "{message}");
        assert_eq!(dollars(0.0116), "$0.012");
        assert_eq!(dollars(0.0), "$0.00");
    }

    #[test]
    fn dollars_follow_the_locale() {
        assert_eq!(dollars_in("pl", 1.5), "1,50 $");
        assert_eq!(dollars_in("pl", 0.0116), "0,012 $");
        assert_eq!(dollars_in("en", 1.5), "$1.50");
    }
}
