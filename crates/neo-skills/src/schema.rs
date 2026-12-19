//! Minimal JSON-schema validator for tool arguments (master plan §22 step 3).
//!
//! Supports the subset tool schemas actually use: object/properties/required,
//! string/number/integer/boolean/array, enum, minimum/maximum, minLength,
//! additionalProperties:false. Small and dependency-free on purpose.

use serde_json::Value;

pub fn validate(schema: &Value, value: &Value) -> Result<(), String> {
    check(schema, value, "args")
}

fn check(schema: &Value, v: &Value, path: &str) -> Result<(), String> {
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(v)
    {
        return Err(format!(
            "{path} must be one of {}",
            Value::Array(options.clone())
        ));
    }
    let Some(ty) = schema.get("type").and_then(Value::as_str) else {
        return Ok(());
    };
    match ty {
        "object" => {
            let obj = v
                .as_object()
                .ok_or_else(|| format!("{path} must be an object"))?;
            let props = schema.get("properties").and_then(Value::as_object);
            if let Some(req) = schema.get("required").and_then(Value::as_array) {
                for r in req.iter().filter_map(Value::as_str) {
                    if obj.get(r).is_none_or(Value::is_null) {
                        return Err(format!("{path}.{r} is required"));
                    }
                }
            }
            for (k, val) in obj {
                match props.and_then(|p| p.get(k)) {
                    Some(sub) => check(sub, val, &format!("{path}.{k}"))?,
                    None if schema.get("additionalProperties") == Some(&Value::Bool(false)) => {
                        return Err(format!("{path}.{k} is not an accepted argument"));
                    }
                    None => {}
                }
            }
        }
        "string" => {
            let s = v
                .as_str()
                .ok_or_else(|| format!("{path} must be a string"))?;
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
                && (s.chars().count() as u64) < min
            {
                return Err(format!("{path} must be at least {min} characters"));
            }
        }
        "integer" | "number" => {
            let n = v
                .as_f64()
                .ok_or_else(|| format!("{path} must be a number"))?;
            if ty == "integer" && n.fract() != 0.0 {
                return Err(format!("{path} must be a whole number"));
            }
            if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
                && n < min
            {
                return Err(format!("{path} must be >= {min}"));
            }
            if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
                && n > max
            {
                return Err(format!("{path} must be <= {max}"));
            }
        }
        "boolean" => {
            v.as_bool()
                .ok_or_else(|| format!("{path} must be true or false"))?;
        }
        "array" => {
            let arr = v
                .as_array()
                .ok_or_else(|| format!("{path} must be a list"))?;
            if let Some(items) = schema.get("items") {
                for (i, item) in arr.iter().enumerate() {
                    check(items, item, &format!("{path}[{i}]"))?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn timer() -> Value {
        json!({
            "type": "object",
            "properties": {
                "minutes": {"type": "number", "minimum": 0.1, "maximum": 1440},
                "label": {"type": "string", "minLength": 1},
                "unit": {"enum": ["min", "sec"]},
                "tags": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["minutes"],
            "additionalProperties": false
        })
    }

    #[test]
    fn accepts_valid() {
        validate(
            &timer(),
            &json!({"minutes": 20, "label": "tea", "unit": "min", "tags": ["a"]}),
        )
        .unwrap();
    }

    #[test]
    fn rejects_invalid_with_path() {
        let s = timer();
        assert_eq!(
            validate(&s, &json!({})).unwrap_err(),
            "args.minutes is required"
        );
        assert_eq!(
            validate(&s, &json!({"minutes": null})).unwrap_err(),
            "args.minutes is required"
        );
        assert_eq!(
            validate(&s, &json!({"minutes": "20"})).unwrap_err(),
            "args.minutes must be a number"
        );
        assert_eq!(
            validate(&s, &json!({"minutes": 2000})).unwrap_err(),
            "args.minutes must be <= 1440"
        );
        assert!(
            validate(&s, &json!({"minutes": 1, "unit": "hr"}))
                .unwrap_err()
                .contains("one of")
        );
        assert_eq!(
            validate(&s, &json!({"minutes": 1, "x": 1})).unwrap_err(),
            "args.x is not an accepted argument"
        );
        assert_eq!(
            validate(&s, &json!({"minutes": 1, "tags": [1]})).unwrap_err(),
            "args.tags[0] must be a string"
        );
        assert_eq!(
            validate(&s, &json!({"minutes": 1, "label": ""})).unwrap_err(),
            "args.label must be at least 1 characters"
        );
    }

    #[test]
    fn integer_rejects_fraction() {
        let s = json!({"type": "integer"});
        assert!(validate(&s, &json!(3)).is_ok());
        assert!(validate(&s, &json!(3.5)).is_err());
    }
}
