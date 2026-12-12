//! Shared pieces for the tools the app itself gives teammates when an
//! account (Google, Microsoft) is connected.

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::time::Duration;

/// How much of a file or email is handed to a teammate.
pub const MAX_TEXT_CHARS: usize = 12_000;

/// One tool a teammate gets while an account is connected.
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
    /// The user approves each use.
    pub asks: bool,
}

pub fn text<'a>(arguments: &'a Value, key: &str) -> &'a str {
    arguments.get(key).and_then(Value::as_str).unwrap_or_default().trim()
}

pub fn shorten(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    format!("{}…", value.chars().take(max_chars).collect::<String>())
}

/// The email addresses in a list argument.
pub fn addresses(arguments: &Value, key: &str) -> Vec<String> {
    match arguments.get(key) {
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        Some(Value::String(joined)) => joined.split([',', ';']).map(str::to_string).collect(),
        _ => Vec::new(),
    }
    .into_iter()
    .map(|address| address.trim().to_string())
    .filter(|address| !address.is_empty())
    .collect()
}

pub fn client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())
}

/// Sends a request and reads the JSON answer: `Err((status, body))` when the
/// service refused it. Status 0 means the service could not be reached.
pub async fn send(request: RequestBuilder) -> Result<Value, (u16, Value)> {
    let response = request
        .send()
        .await
        .map_err(|error| (0, Value::String(error.to_string())))?;
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    if status.is_success() {
        Ok(body)
    } else {
        Err((status.as_u16(), body))
    }
}

/// A time the model wrote, read in the Mac's time zone. The flag says whether
/// it was a date with no time.
pub fn parse_when(value: &str) -> Result<(DateTime<Local>, bool), String> {
    let value = value.trim();
    if let Ok(exact) = DateTime::parse_from_rfc3339(value) {
        return Ok((exact.with_timezone(&Local), false));
    }
    let local = |naive: NaiveDateTime| {
        Local
            .from_local_datetime(&naive)
            .earliest()
            .ok_or_else(|| format!("{value} does not exist on this Mac's clock."))
    };
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(value, format) {
            return Ok((local(naive)?, false));
        }
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| format!("Could not read the time \"{value}\". Use YYYY-MM-DD or YYYY-MM-DDTHH:MM."))?;
    Ok((local(date.and_hms_opt(0, 0, 0).unwrap_or_default())?, true))
}

/// A web page as plain text: tags, styles and scripts removed.
pub fn html_to_text(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let tag = rest[open..].to_ascii_lowercase();
        let hidden = ["<style", "<script", "<head"].iter().find(|name| tag.starts_with(**name));
        let skip_to = match hidden {
            Some(name) => {
                let closing = format!("</{}", &name[1..]);
                tag.find(&closing).map(|at| at + closing.len()).unwrap_or(tag.len())
            }
            None => 0,
        };
        let after = &rest[open + skip_to..];
        let line_break = ["<br", "<p", "</p", "<div", "</div", "<tr", "<li", "<h"].iter().any(|name| tag.starts_with(name));
        if line_break {
            text.push('\n');
        }
        rest = match after.find('>') {
            Some(close) => &after[close + 1..],
            None => "",
        };
    }
    text.push_str(rest);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let mut tidy = String::new();
    let mut blank = true;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            if !blank {
                tidy.push('\n');
            }
            blank = true;
        } else {
            tidy.push_str(&line.split_whitespace().collect::<Vec<_>>().join(" "));
            tidy.push('\n');
            blank = false;
        }
    }
    tidy.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_times_in_local_time_and_spots_whole_days() {
        let (time, all_day) = parse_when("2026-11-20T14:30").unwrap();
        assert_eq!((time.format("%Y-%m-%d %H:%M").to_string().as_str(), all_day), ("2026-11-20 14:30", false));
        assert!(parse_when("2026-11-20").unwrap().1);
        assert!(!parse_when("2026-11-20T09:00:00+05:30").unwrap().1);
        assert!(parse_when("next Friday").is_err());
    }

    #[test]
    fn turns_a_web_page_into_text() {
        let page = "<html><head><style>p { color: red }</style></head><body><p>Hi&nbsp;Rohan,</p><div>Total: 5 &lt; 10<br>Thanks</div><script>track()</script></body></html>";
        assert_eq!(html_to_text(page), "Hi Rohan,\n\nTotal: 5 < 10\nThanks");
    }

    #[test]
    fn reads_addresses_from_a_list_or_one_line() {
        assert_eq!(addresses(&json!({ "to": ["a@example.com", " "] }), "to"), ["a@example.com"]);
        assert_eq!(addresses(&json!({ "to": "a@example.com, b@example.com" }), "to"), ["a@example.com", "b@example.com"]);
        assert!(addresses(&json!({}), "to").is_empty());
    }
}
