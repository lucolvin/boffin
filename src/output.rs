//! Reads the replies, token counts and errors in what agent CLIs print.

use std::process::ExitStatus;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::first_line;

/// What an agent printed, and how it ended.
pub struct Output {
    pub status: ExitStatus,
    pub out: String,
    pub err: String,
}

/// What an answer took, as far as the agent says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Spend {
    /// Tokens, cached ones included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// US dollars at API prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

impl Spend {
    pub fn add(&mut self, other: Self) {
        fn sum<T: std::ops::Add<Output = T>>(a: Option<T>, b: Option<T>) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            }
        }
        self.input = sum(self.input, other.input);
        self.output = sum(self.output, other.output);
        self.cost = sum(self.cost, other.cost);
    }

    fn of(usage: &Value) -> Self {
        // With these names, input_tokens leaves out what went through the cache. Codex and
        // Antigravity include it, and call the cached part something else.
        let cached = ["cache_read_input_tokens", "cache_creation_input_tokens"];
        let cached: u64 = cached.iter().filter_map(|k| usage[k].as_u64()).sum();
        Self {
            input: usage["input_tokens"].as_u64().map(|n| n + cached),
            output: usage["output_tokens"].as_u64(),
            cost: None,
        }
    }
}

#[derive(Default)]
struct Parsed {
    text: Option<String>,
    error: Option<String>,
    spend: Spend,
}

/// The text of a reply and what it took, or why there's none. `raw` output is taken as it is.
pub fn read(output: &Output, raw: bool) -> Result<(String, Spend), String> {
    let ok = output.status.success();
    let out = output.out.trim();
    if !raw && out.starts_with(['{', '[']) {
        match parse(out) {
            Some(Parsed {
                error: Some(why), ..
            }) => return Err(first_line(&why)),
            Some(Parsed {
                text: Some(text),
                spend,
                ..
            }) if ok => return Ok((text, spend)),
            Some(Parsed {
                text: Some(text), ..
            }) if !text.is_empty() => {
                return Err(first_line(&text));
            }
            _ if ok => return Err("unreadable output".into()),
            _ => {}
        }
    } else if ok {
        return Ok((output.out.clone(), Spend::default()));
    }
    // What a shell, or a wrapper script around a missing CLI, exits with.
    if output.status.code() == Some(127) {
        return Err("not installed".into());
    }
    let why = output
        .err
        .lines()
        .chain(output.out.lines())
        .find(|l| l.to_lowercase().contains("error"))
        .or_else(|| output.err.lines().rev().find(|l| !l.trim().is_empty()))
        .map(first_line);
    Err(why.unwrap_or_else(|| output.status.to_string()))
}

/// Reads a JSON object, an array of events, or an event per line.
fn parse(out: &str) -> Option<Parsed> {
    match serde_json::from_str(out) {
        Ok(Value::Array(events)) => parse_events(&events),
        Ok(value) if value["type"].is_null() || value["type"] == "result" => parse_result(&value),
        Ok(event) => parse_events(&[event]),
        Err(_) => {
            let events: Vec<_> = out
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
            parse_events(&events)
        }
    }
}

fn parse_result(value: &Value) -> Option<Parsed> {
    let text = ["result", "response", "text"]
        .iter()
        .find_map(|k| value[k].as_str());
    let text = text.map(String::from);
    let failed = value["is_error"] == true
        || value["status"]
            .as_str()
            .is_some_and(|s| !s.eq_ignore_ascii_case("success"));
    let error = message(&value["error"])
        .or_else(|| {
            failed
                .then(|| text.clone().filter(|t| !t.is_empty()))
                .flatten()
        })
        .or_else(|| failed.then(|| "failed without saying why".to_owned()));
    if text.is_none() && error.is_none() {
        return None;
    }
    let mut spend = Spend::of(&value["usage"]);
    spend.cost = value["total_cost_usd"].as_f64();
    Some(Parsed { text, error, spend })
}

fn parse_events(events: &[Value]) -> Option<Parsed> {
    let mut parsed = Parsed::default();
    let mut warning = None;
    for event in events {
        match event["type"].as_str() {
            Some("result") => return parse_result(event),
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                parsed.text = event["item"]["text"].as_str().map(String::from);
            }
            Some("turn.completed") => parsed.spend = Spend::of(&event["usage"]),
            Some("turn.failed") => parsed.error = message(&event["error"]),
            // Codex also sends these when it's about to try again.
            Some("error") => warning = message(event),
            _ => {}
        }
    }
    if parsed.text.is_none() && parsed.error.is_none() {
        parsed.error = warning;
    }
    (parsed.text.is_some() || parsed.error.is_some()).then_some(parsed)
}

fn message(error: &Value) -> Option<String> {
    let text = error.as_str().or_else(|| error["message"].as_str())?;
    // Codex passes on the API's error as JSON in a string.
    let inner: Option<Value> = serde_json::from_str(text).ok();
    let inner = inner.as_ref().and_then(|v| v["error"]["message"].as_str());
    Some(inner.unwrap_or(text).to_owned())
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    fn output(code: i32, out: &str, err: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            out: out.into(),
            err: err.into(),
        }
    }

    fn ok(out: &str) -> (String, Option<u64>, Option<u64>, Option<f64>) {
        let (text, s) = read(&output(0, out, ""), false).unwrap();
        (text, s.input, s.output, s.cost)
    }

    fn fails(code: i32, out: &str, err: &str) -> String {
        read(&output(code, out, err), false).unwrap_err()
    }

    #[test]
    fn claude() {
        let out = r#"{"total_cost_usd":0.5,"usage":{"input_tokens":2,"cache_creation_input_tokens":10,"cache_read_input_tokens":30,"output_tokens":4},"is_error":false,"result":"hi","type":"result"}"#;
        assert_eq!(ok(out), ("hi".into(), Some(42), Some(4), Some(0.5)));
        for code in [0, 1] {
            let out = r#"{"type":"result","is_error":true,"result":"You've hit your limit"}"#;
            assert_eq!(fails(code, out, "noise"), "You've hit your limit");
        }
    }

    #[test]
    fn antigravity() {
        let out = r#"{"status":"SUCCESS","response":"hi\n","usage":{"input_tokens":9,"output_tokens":4,"cache_read_tokens":3}}"#;
        assert_eq!(ok(out), ("hi\n".into(), Some(9), Some(4), None));
        assert_eq!(
            fails(
                0,
                r#"{"status":"ERROR","response":"","error":"no quota"}"#,
                ""
            ),
            "no quota"
        );
    }

    #[test]
    fn codex() {
        let out = r#"{"type":"thread.started"}
{"type":"item.completed","item":{"type":"error","message":"just a warning"}}
{"type":"error","message":"Reconnecting 1/5"}
{"type":"item.completed","item":{"type":"agent_message","text":"hi"}}
{"type":"turn.completed","usage":{"input_tokens":9,"cached_input_tokens":8,"output_tokens":1}}"#;
        assert_eq!(ok(out), ("hi".into(), Some(9), Some(1), None));
        let out = r#"{"type":"thread.started"}
{"type":"turn.failed","error":{"message":"{\"error\":{\"message\":\"bad model\"}}"}}"#;
        assert_eq!(fails(1, out, ""), "bad model");
    }

    #[test]
    fn qwen_and_grok() {
        let out = r#"[{"type":"system"},{"type":"assistant","message":{}},{"type":"result","is_error":false,"result":"hi","usage":{"input_tokens":1,"output_tokens":2}}]"#;
        assert_eq!(ok(out), ("hi".into(), Some(1), Some(2), None));
        assert_eq!(
            ok(r#"{"text":"hi","stopReason":"end_turn"}"#),
            ("hi".into(), None, None, None)
        );
    }

    #[test]
    fn plain_text_and_failures() {
        assert_eq!(ok("<command>ls</command>").0, "<command>ls</command>");
        assert_eq!(
            fails(1, "", "warming up\nError: no quota\n"),
            "Error: no quota"
        );
        assert_eq!(fails(127, "", "grok not found in PATH"), "not installed");
        assert_eq!(fails(0, "{\"cut off", ""), "unreadable output");
        assert_eq!(fails(0, "{}", ""), "unreadable output");
        let json = read(&output(0, "{\"a\":1}", ""), true).unwrap();
        assert_eq!(json.0, "{\"a\":1}");
    }
}
