use std::collections::HashSet;

use serde_json::{json, Value};

use crate::ollama::types::{OllamaToolCall, OllamaToolFunctionCall};

const MAX_PARSED_CALLS: usize = 8;

/// Bounded, whole-content fallback parser for models that emit tool calls
/// as `<tool_call>...</tool_call>`, a single fenced JSON block, or bare JSON
/// instead of Ollama's structured `tool_calls` field.
///
/// Any prose mixed with JSON, or any unknown tool name, returns an empty Vec.
pub fn parse_text_tool_calls(content: &str, known_tools: &HashSet<String>) -> Vec<OllamaToolCall> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // (a) One or more <tool_call>...</tool_call> blocks covering the entire trimmed content
    if trimmed.starts_with("<tool_call>") {
        let mut rest = trimmed;
        let mut out = Vec::new();
        while !rest.is_empty() {
            let Some(after_open) = rest.strip_prefix("<tool_call>") else {
                return Vec::new();
            };
            let Some(close_idx) = after_open.find("</tool_call>") else {
                return Vec::new();
            };
            let inner = after_open[..close_idx].trim();
            let parsed = parse_json_calls(inner, known_tools);
            if parsed.is_empty() {
                return Vec::new();
            }
            out.extend(parsed);
            if out.len() >= MAX_PARSED_CALLS {
                out.truncate(MAX_PARSED_CALLS);
                return out;
            }
            rest = after_open[close_idx + "</tool_call>".len()..].trim();
        }
        return out;
    }

    // (b) Single fenced code block (```json or ```) covering the entire trimmed content
    if let Some(after_fence) = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
    {
        // Only treat as single fenced block if the opening line has no extra prose
        let after_newline = match after_fence.find('\n') {
            Some(idx) if after_fence[..idx].trim().is_empty() => &after_fence[idx + 1..],
            _ => return Vec::new(),
        };
        let Some(body) = after_newline.strip_suffix("```") else {
            return Vec::new();
        };
        let inner = body.trim();
        // Ensure there are no intermediate ``` fences inside
        if inner.contains("```") {
            return Vec::new();
        }
        return parse_json_calls(inner, known_tools);
    }

    // (c) Bare JSON object or array
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return parse_json_calls(trimmed, known_tools);
    }

    Vec::new()
}

fn parse_json_calls(json_str: &str, known_tools: &HashSet<String>) -> Vec<OllamaToolCall> {
    let Ok(val) = serde_json::from_str::<Value>(json_str) else {
        return Vec::new();
    };

    match val {
        Value::Object(_) => single_call_from_value(&val, known_tools)
            .into_iter()
            .collect(),
        Value::Array(items) => {
            if items.is_empty() {
                return Vec::new();
            }
            let mut out = Vec::with_capacity(items.len().min(MAX_PARSED_CALLS));
            for item in items.iter().take(MAX_PARSED_CALLS) {
                let Some(call) = single_call_from_value(item, known_tools) else {
                    return Vec::new();
                };
                out.push(call);
            }
            out
        }
        _ => Vec::new(),
    }
}

fn single_call_from_value(val: &Value, known_tools: &HashSet<String>) -> Option<OllamaToolCall> {
    let obj = val.as_object()?;
    let name = obj.get("name")?.as_str()?.trim();
    if !known_tools.contains(name) {
        return None;
    }
    let arguments = match obj.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(_)) => obj.get("arguments")?.clone(),
        Some(Value::String(s)) => {
            let parsed: Value = serde_json::from_str(s).ok()?;
            if !parsed.is_object() {
                return None;
            }
            parsed
        }
        Some(_) => return None,
    };

    Some(OllamaToolCall {
        function: OllamaToolFunctionCall {
            name: name.to_string(),
            arguments,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> HashSet<String> {
        ["get_datetime", "write_note", "search_notes"]
            .into_iter()
            .map(String::from)
            .collect()
    }

    #[test]
    fn parses_fenced_json_block() {
        let input = "```json\n{\n  \"name\": \"write_note\",\n  \"arguments\": {\"title\": \"Hi\", \"body\": \"There\"}\n}\n```";
        let calls = parse_text_tool_calls(input, &tools());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function.name, "write_note");
        assert_eq!(calls[0].function.arguments["title"], "Hi");
    }

    #[test]
    fn parses_tool_call_xml_blocks() {
        let input = "<tool_call>\n{\"name\": \"get_datetime\", \"arguments\": {}}\n</tool_call>";
        let calls = parse_text_tool_calls(input, &tools());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function.name, "get_datetime");
    }

    #[test]
    fn parses_array_of_calls() {
        let input = r#"[
            {"name": "get_datetime"},
            {"name": "search_notes", "arguments": {"query": "todo"}}
        ]"#;
        let calls = parse_text_tool_calls(input, &tools());
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].function.name, "get_datetime");
        assert_eq!(calls[0].function.arguments, json!({}));
        assert_eq!(calls[1].function.name, "search_notes");
    }

    #[test]
    fn rejects_unknown_tool_and_prose_mixed_json() {
        let unknown = r#"{"name": "rm_rf", "arguments": {}}"#;
        assert!(parse_text_tool_calls(unknown, &tools()).is_empty());

        let prose = "Sure, here is the call:\n```json\n{\"name\": \"get_datetime\", \"arguments\": {}}\n```";
        assert!(parse_text_tool_calls(prose, &tools()).is_empty());

        let plain = "Today is Saturday, November 28.";
        assert!(parse_text_tool_calls(plain, &tools()).is_empty());
    }

    #[test]
    fn parses_string_encoded_arguments() {
        let input = r#"{"name": "search_notes", "arguments": "{\"query\":\"alpha\"}"}"#;
        let calls = parse_text_tool_calls(input, &tools());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function.arguments["query"], "alpha");
    }
}
