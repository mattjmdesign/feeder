use serde_json::{Value, json};

pub fn strip_jsonc_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' && i + 1 < bytes.len() {
                let end = next_char_end(input, i + 1);
                out.push_str(&input[i..end]);
                i = end;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            let end = next_char_end(input, i);
            out.push_str(&input[i..end]);
            i = end;
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let end = next_char_end(input, i);
        out.push_str(&input[i..end]);
        i = end;
    }
    out
}

#[derive(Clone, Debug)]
struct JsoncMember {
    key: String,
    member_start: usize,
    value_start: usize,
    value_end: usize,
    comma_before: Option<usize>,
    comma_after: Option<usize>,
}

fn skip_jsonc_trivia(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) == Some(&b'/') && b.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b.get(i) == Some(&b'/') && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            continue;
        }
        return i;
    }
}

fn jsonc_string_end(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

fn jsonc_value_end(s: &str, start: usize) -> Option<usize> {
    let b = s.as_bytes();
    let i = skip_jsonc_trivia(s, start);
    match *b.get(i)? {
        b'"' => jsonc_string_end(b, i),
        b'{' => jsonc_object_members(s, i).map(|(_, close)| close + 1),
        b'[' => {
            let mut i = i + 1;
            loop {
                i = skip_jsonc_trivia(s, i);
                match *b.get(i)? {
                    b']' => return Some(i + 1),
                    b',' => i += 1,
                    _ => i = jsonc_value_end(s, i)?,
                }
            }
        }
        _ => {
            let mut i = i;
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']') && !b[i].is_ascii_whitespace() {
                if b[i] == b'/' && matches!(b.get(i + 1), Some(b'/') | Some(b'*')) {
                    break;
                }
                i += 1;
            }
            Some(i)
        }
    }
}

fn jsonc_object_members(s: &str, open: usize) -> Option<(Vec<JsoncMember>, usize)> {
    let b = s.as_bytes();
    if b.get(open) != Some(&b'{') {
        return None;
    }
    let mut members = Vec::new();
    let mut i = open + 1;
    let mut comma_before = None;
    loop {
        i = skip_jsonc_trivia(s, i);
        match *b.get(i)? {
            b'}' => return Some((members, i)),
            b'"' => {}
            _ => return None,
        }
        let key_start = i;
        let key_end = jsonc_string_end(b, key_start)?;
        let key: String = serde_json::from_str(&s[key_start..key_end]).ok()?;
        i = skip_jsonc_trivia(s, key_end);
        if *b.get(i)? != b':' {
            return None;
        }
        i = skip_jsonc_trivia(s, i + 1);
        let value_start = i;
        let value_end = jsonc_value_end(s, value_start)?;
        i = skip_jsonc_trivia(s, value_end);
        let comma_after = (*b.get(i)? == b',').then_some(i);
        members.push(JsoncMember { key, member_start: key_start, value_start, value_end, comma_before, comma_after });
        match *b.get(i)? {
            b',' => {
                comma_before = Some(i);
                i += 1;
            }
            b'}' => return Some((members, i)),
            _ => return None,
        }
    }
}

fn line_indent(s: &str, at: usize) -> String {
    let start = s[..at].rfind('\n').map_or(0, |i| i + 1);
    s[start..at].chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

fn indent_continuation(text: &str, indent: &str) -> String {
    let mut out = String::new();
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent);
        }
        out.push_str(line);
    }
    out
}

fn jsonc_insert_member(s: &str, open: usize, close: usize, name: &str, value: &Value) -> Option<String> {
    let (members, _) = jsonc_object_members(s, open)?;
    let close_indent = line_indent(s, close);
    let pretty = serde_json::to_string_pretty(value).ok()?;
    let (indent, at, prefix) = match members.last() {
        None => {
            let indent = format!("{close_indent}  ");
            (indent, close, "\n".to_string())
        }
        Some(last) => {
            let indent = line_indent(s, last.member_start);
            match last.comma_after {
                Some(comma) => (indent, comma + 1, "\n".to_string()),
                None => (indent, last.value_end, ",\n".to_string()),
            }
        }
    };
    let body = indent_continuation(&pretty, &indent);
    let insertion = format!("{prefix}{indent}\"{name}\": {body}");
    let mut out = String::with_capacity(s.len() + insertion.len());
    out.push_str(&s[..at]);
    out.push_str(&insertion);
    out.push_str(&s[at..]);
    if members.is_empty() {
        out.insert_str(at + insertion.len(), &format!("\n{close_indent}"));
    }
    Some(out)
}

pub(crate) fn splice_jsonc_entry(input: &str, key: &str, name: &str, value: &Value) -> Result<(String, bool), String> {
    let root = skip_jsonc_trivia(input, 0);
    let (members, close) = jsonc_object_members(input, root).ok_or_else(|| "couldn't read the commented config".to_string())?;
    let Some(container) = members.iter().find(|m| m.key == key) else {
        let wrapper = json!({ name: value });
        let next =
            jsonc_insert_member(input, root, close, key, &wrapper).ok_or_else(|| "couldn't read the commented config".to_string())?;
        return Ok((next, false));
    };
    if input.as_bytes().get(container.value_start) != Some(&b'{') {
        return Err(format!("`{key}` isn't an object"));
    }
    let (sub, sub_close) = jsonc_object_members(input, container.value_start).ok_or_else(|| format!("couldn't read `{key}`"))?;
    if let Some(existing) = sub.iter().find(|m| m.key == name) {
        let indent = line_indent(input, existing.member_start);
        let pretty = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        let body = indent_continuation(&pretty, &indent);
        let mut out = String::with_capacity(input.len() + body.len());
        out.push_str(&input[..existing.value_start]);
        out.push_str(&body);
        out.push_str(&input[existing.value_end..]);
        return Ok((out, true));
    }
    let next = jsonc_insert_member(input, container.value_start, sub_close, name, value).ok_or_else(|| format!("couldn't read `{key}`"))?;
    Ok((next, false))
}

pub(crate) fn remove_jsonc_entry(input: &str, key: &str, name: &str) -> Result<Option<String>, String> {
    let root = skip_jsonc_trivia(input, 0);
    let (members, _) = jsonc_object_members(input, root).ok_or_else(|| "couldn't read the commented config".to_string())?;
    let Some(container) = members.iter().find(|m| m.key == key) else { return Ok(None) };
    if input.as_bytes().get(container.value_start) != Some(&b'{') {
        return Err(format!("`{key}` isn't an object"));
    }
    let (sub, _) = jsonc_object_members(input, container.value_start).ok_or_else(|| format!("couldn't read `{key}`"))?;
    let Some(existing) = sub.iter().find(|m| m.key == name) else { return Ok(None) };
    let removed = if sub.len() == 1 { container } else { existing };
    let (start, end) = match (removed.comma_after, removed.comma_before) {
        (Some(comma), _) => (removed.member_start, comma + 1),
        (None, Some(comma)) => (comma, removed.value_end),
        (None, None) => (removed.member_start, removed.value_end),
    };
    Ok(Some(format!("{}{}", &input[..start], &input[end..])))
}

fn next_char_end(s: &str, start: usize) -> usize {
    s[start..].chars().next().map_or(s.len(), |c| start + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc_splicing_preserves_comments_siblings_and_removals() {
        let input = "{\n  // top\n  \"theme\": \"dark\", /* keep */\n  \"mcp\": {\n    \"other\": { \"enabled\": true }\n  }\n}\n";
        let want = json!({ "type": "local", "command": ["/bin/feeder", "mcp"], "enabled": true });
        let (next, replaced) = splice_jsonc_entry(input, "mcp", "feeder", &want).unwrap();
        assert!(!replaced);
        assert!(next.contains("// top") && next.contains("/* keep */") && next.contains("\"other\""));
        let parsed: Value = serde_json::from_str(&strip_jsonc_comments(&next)).unwrap();
        assert_eq!(parsed["mcp"]["feeder"], want);
        assert_eq!(parsed["theme"], "dark");

        let newer = json!({ "type": "local", "command": ["/new/feeder", "mcp"], "enabled": true });
        let (again, replaced) = splice_jsonc_entry(&next, "mcp", "feeder", &newer).unwrap();
        assert!(replaced);
        assert!(again.contains("// top"));
        let parsed: Value = serde_json::from_str(&strip_jsonc_comments(&again)).unwrap();
        assert_eq!(parsed["mcp"]["feeder"], newer);

        let removed = remove_jsonc_entry(&again, "mcp", "feeder").unwrap().unwrap();
        let parsed: Value = serde_json::from_str(&strip_jsonc_comments(&removed)).unwrap();
        assert!(parsed["mcp"].get("feeder").is_none());
        assert!(removed.contains("// top") && removed.contains("\"other\""));
    }

    #[test]
    fn jsonc_splicing_adds_the_mcp_key_when_it_is_missing() {
        let input = "{\n  // keep\n  \"theme\": \"dark\"\n}\n";
        let want = json!({ "type": "local", "command": ["/bin/feeder", "mcp"], "enabled": true });
        let (next, replaced) = splice_jsonc_entry(input, "mcp", "feeder", &want).unwrap();
        assert!(!replaced);
        assert!(next.contains("// keep"));
        let parsed: Value = serde_json::from_str(&strip_jsonc_comments(&next)).unwrap();
        assert_eq!(parsed["mcp"]["feeder"], want);
        assert_eq!(parsed["theme"], "dark");
    }
}
