use serde_json::{Map, Value};

use crate::{Error, Result};

pub const NAME_MAX_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct Frontmatter {
    pub fields: Map<String, Value>,
    pub name: String,
    pub description: String,
    pub body: String,
    pub on_request: bool,
}

pub fn parse(text: &str) -> Result<Frontmatter> {
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        .ok_or_else(|| Error::Invalid("SKILL.md must start with YAML frontmatter between --- lines".into()))?;
    let mut offset = 0;
    let mut closing = None;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']) == "---" {
            closing = Some(offset);
            break;
        }
        offset += line.len();
    }
    let end = closing.ok_or_else(|| Error::Invalid("SKILL.md frontmatter is missing its closing --- line".into()))?;
    let yaml = &rest[..end];
    let body = rest[end + 3..].trim_start_matches(['\n', '\r']).to_string();
    let value: Value = serde_yaml_ng::from_str(yaml).map_err(|e| Error::Invalid(format!("invalid SKILL.md frontmatter: {e}")))?;
    let Value::Object(fields) = value else {
        return Err(Error::Invalid("SKILL.md frontmatter must be a YAML mapping".into()));
    };
    let name = text_field(&fields, "name")?;
    validate_name(&name)?;
    let description = text_field(&fields, "description")?;
    let on_request = flag(&fields, "disable-model-invocation");
    Ok(Frontmatter { fields, name, description, body, on_request })
}

fn flag(fields: &Map<String, Value>, key: &str) -> bool {
    match fields.get(key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => value.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn text_field(fields: &Map<String, Value>, key: &str) -> Result<String> {
    match fields.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.trim().to_string()),
        Some(Value::String(_)) | None => Err(Error::Invalid(format!("SKILL.md frontmatter needs a non-empty `{key}`"))),
        Some(_) => Err(Error::Invalid(format!("SKILL.md frontmatter `{key}` must be a string"))),
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    let problem = if name.is_empty() {
        Some("it is empty")
    } else if name.chars().count() > NAME_MAX_CHARS {
        Some("it is longer than 64 characters")
    } else if !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        Some("use only lowercase letters, digits and hyphens")
    } else if name.starts_with('-') || name.ends_with('-') {
        Some("it must not start or end with a hyphen")
    } else if name.contains("--") {
        Some("it must not contain consecutive hyphens")
    } else {
        None
    };
    match problem {
        Some(problem) => Err(Error::Invalid(format!("invalid skill name `{name}`: {problem}"))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_quoted_block_and_nested_frontmatter() {
        let text = "---\nname: rust-best-practices\ndescription: >-\n  Write idiomatic Rust.\n  Follow the repo style.\nmetadata:\n  version: 2\n  tags:\n    - rust\n    - lint\n---\n\n# Rust\n\nBody.\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.name, "rust-best-practices");
        assert_eq!(parsed.description, "Write idiomatic Rust. Follow the repo style.");
        assert_eq!(parsed.fields["metadata"]["version"], 2);
        assert_eq!(parsed.fields["metadata"]["tags"][1], "lint");
        assert_eq!(parsed.body, "# Rust\n\nBody.\n");
    }

    #[test]
    fn disable_model_invocation_marks_a_skill_on_request() {
        let parsed = parse("---\nname: grilling\ndescription: Ask hard questions.\ndisable-model-invocation: true\n---\nBody").unwrap();
        assert!(parsed.on_request);
        let quoted = parse("---\nname: grilling\ndescription: Ask hard questions.\ndisable-model-invocation: \"true\"\n---\nBody").unwrap();
        assert!(quoted.on_request);
        let off = parse("---\nname: grilling\ndescription: Ask hard questions.\ndisable-model-invocation: false\n---\nBody").unwrap();
        assert!(!off.on_request);
    }

    #[test]
    fn accepts_quoted_scalars_and_crlf() {
        let parsed = parse("---\r\nname: \"my-skill\"\r\ndescription: 'Use when testing.'\r\n---\r\nBody").unwrap();
        assert_eq!(parsed.name, "my-skill");
        assert_eq!(parsed.description, "Use when testing.");
        assert_eq!(parsed.body, "Body");
    }

    #[test]
    fn rejects_missing_broken_or_invalid_frontmatter() {
        assert!(parse("# no frontmatter").is_err());
        assert!(parse("---\nname: ok\n").is_err());
        assert!(parse("---\nname: ok\n---\nbody").is_err(), "description is required");
        assert!(parse("---\nname: 3\ndescription: nope\n---\n").is_err());
        assert!(parse("---\n- a\n- b\n---\n").is_err());
        assert!(parse("---\nname: ok\ndescription: [unclosed\n---\n").is_err());
    }

    #[test]
    fn names_follow_the_agent_skills_rules() {
        for good in ["a", "rust-best-practices", "skill2", "a1-b2"] {
            validate_name(good).unwrap();
        }
        for bad in ["", "-lead", "trail-", "double--hyphen", "Upper", "has space", "under_score", &"x".repeat(65)] {
            assert!(validate_name(bad).is_err(), "{bad} should be rejected");
        }
    }
}
