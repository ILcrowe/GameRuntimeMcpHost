//! Tool Manifest가 쓰는 JSON Schema 부분집합의 검사. Python Host의
//! `_validate_schema_definition`·`_validate_json_value`와 같은 순서, 같은 문장이다.

use std::cmp::Ordering;

use crate::pycompat::errors::PyError;
use crate::pycompat::pyjson::{compare_numbers, equal, float_to_int, int_from_str, Dict, IntError, PyInt, Val};
use crate::pycompat::pystr::{self, PyStr};

const SCHEMA_KEYS: [&str; 24] = [
    "$id",
    "$schema",
    "additionalProperties",
    "anyOf",
    "default",
    "deprecated",
    "description",
    "enum",
    "examples",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "items",
    "maxItems",
    "maxLength",
    "maximum",
    "minItems",
    "minLength",
    "minimum",
    "properties",
    "readOnly",
    "required",
    "title",
    "type",
    "writeOnly",
];

const TYPES: [&str; 7] = ["array", "boolean", "integer", "null", "number", "object", "string"];

fn text(parts: &[&dyn Piece]) -> PyStr {
    let mut out = PyStr::new();
    for part in parts {
        part.append(&mut out);
    }
    out
}

trait Piece {
    fn append(&self, out: &mut PyStr);
}

impl Piece for &str {
    fn append(&self, out: &mut PyStr) {
        out.push_str(self);
    }
}

impl Piece for PyStr {
    fn append(&self, out: &mut PyStr) {
        out.push_py(self);
    }
}

impl Piece for String {
    fn append(&self, out: &mut PyStr) {
        out.push_str(self);
    }
}

/// `schema.get(key)`. 키가 없거나 값이 null이면 None.
fn present<'a>(schema: &'a Dict, key: &str) -> Option<&'a Val> {
    schema.get(key).filter(|value| !value.is_null())
}

fn all_strings(items: &[Val]) -> bool {
    items.iter().all(|item| matches!(item, Val::Str(_)))
}

/// Manifest의 Schema가 이 Host가 다루는 꼴인지 본다. 아니면 Host는 시작하지 않는다.
pub fn validate_definition(schema: &Val, path: &PyStr) -> Result<(), PyError> {
    let Val::Dict(schema) = schema else {
        return Err(PyError::value(text(&[path, &" must be a JSON Schema object."])));
    };

    let mut unknown: Vec<&PyStr> =
        schema.iter().map(|(key, _)| key).filter(|key| !SCHEMA_KEYS.iter().any(|known| key.eq_str(known))).collect();
    if !unknown.is_empty() {
        unknown.sort();
        let mut message = text(&[path, &" uses unsupported schema keyword(s): "]);
        for (index, key) in unknown.iter().enumerate() {
            if index > 0 {
                message.push_str(", ");
            }
            message.push_py(key);
        }
        return Err(PyError::value(message));
    }

    if let Some(expected) = present(schema, "type") {
        let single = [expected.clone()];
        let expected: &[Val] = match expected {
            Val::List(items) => items,
            _ => &single,
        };
        let supported = !expected.is_empty()
            && expected.iter().all(|item| match item {
                Val::Str(name) => TYPES.iter().any(|known| name.eq_str(known)),
                _ => false,
            });
        if !supported {
            return Err(PyError::value(text(&[path, &".type is not supported."])));
        }
    }

    if let Some(properties) = present(schema, "properties") {
        let Val::Dict(properties) = properties else {
            return Err(PyError::value(text(&[path, &".properties must be an object."])));
        };
        for (name, child) in properties.iter() {
            validate_definition(child, &text(&[path, &".properties.", name]))?;
        }
    }

    if let Some(items) = present(schema, "items") {
        validate_definition(items, &text(&[path, &".items"]))?;
    }

    if let Some(required) = present(schema, "required") {
        let valid = matches!(required, Val::List(items) if all_strings(items));
        if !valid {
            return Err(PyError::value(text(&[path, &".required must be an array of strings."])));
        }
    }

    if let Some(additional) = present(schema, "additionalProperties") {
        match additional {
            Val::Bool(_) => {}
            Val::Dict(_) => validate_definition(additional, &text(&[path, &".additionalProperties"]))?,
            _ => {
                return Err(PyError::value(text(&[
                    path,
                    &".additionalProperties must be a boolean or schema object.",
                ])))
            }
        }
    }

    if let Some(any_of) = present(schema, "anyOf") {
        let branches = match any_of {
            Val::List(items) if !items.is_empty() => items,
            _ => return Err(PyError::value(text(&[path, &".anyOf must be a non-empty array."]))),
        };
        for (index, child) in branches.iter().enumerate() {
            validate_definition(child, &text(&[path, &format!(".anyOf[{index}]")]))?;
        }
    }

    if let Some(choices) = present(schema, "enum") {
        if !matches!(choices, Val::List(_)) {
            return Err(PyError::value(text(&[path, &".enum must be an array."])));
        }
    }

    Ok(())
}

/// 인자 검사가 멈춘 이유.
pub enum Failure {
    /// 인자가 Schema와 맞지 않는다(`ToolArgumentValidationError`). 호출자에게 -32602로 알린다.
    Invalid(PyStr),
    /// Schema의 제약 값이 계산할 수 없는 꼴이라 Python이 다른 예외를 낸 경우다.
    Raised(PyError),
}

fn invalid(parts: &[&dyn Piece]) -> Result<(), Failure> {
    Err(Failure::Invalid(text(parts)))
}

fn matches_type(value: &Val, expected: &PyStr) -> Result<bool, Failure> {
    Ok(match expected.as_str() {
        Some("object") => matches!(value, Val::Dict(_)),
        Some("array") => matches!(value, Val::List(_)),
        Some("string") => matches!(value, Val::Str(_)),
        Some("integer") => matches!(value, Val::Int(_)),
        Some("number") => match value {
            Val::Int(_) => true,
            Val::Float(number) => number.is_finite(),
            _ => false,
        },
        Some("boolean") => matches!(value, Val::Bool(_)),
        Some("null") => value.is_null(),
        _ => return Err(Failure::Invalid(text(&[&"Unsupported schema type: ", expected]))),
    })
}

/// `int(value)`. 길이·개수 제약 값을 정수로 바꾼다.
fn to_int(value: &Val) -> Result<PyInt, Failure> {
    let raise = |message: String| Failure::Raised(PyError::other(message));
    match value {
        Val::Int(number) => Ok(number.clone()),
        Val::Bool(flag) => Ok(PyInt::from_u64(*flag as u64)),
        Val::Float(number) if number.is_nan() => Err(raise("cannot convert float NaN to integer".to_string())),
        Val::Float(number) if number.is_infinite() => {
            Err(raise("cannot convert float infinity to integer".to_string()))
        }
        Val::Float(number) => Ok(float_to_int(number.trunc())),
        Val::Str(literal) => int_from_str(literal).map_err(|error| match error {
            IntError::Invalid => {
                // CPython은 이 자리에서 repr을 200자까지만 쓴다(`%.200R`).
                let shown = pystr::repr(literal).slice(0, 200);
                Failure::Raised(PyError::other(text(&[&"invalid literal for int() with base 10: ", &shown])))
            }
            IntError::TooManyDigits(count) => raise(IntError::digit_limit_message(count)),
        }),
        other => Err(raise(format!(
            "int() argument must be a string, a bytes-like object or a real number, not '{}'",
            other.type_name()
        ))),
    }
}

/// `value <op> limit`. 순서를 정할 수 없는 짝이면 Python의 TypeError 문장을 낸다.
fn compare(value: &Val, limit: &Val, operator: &str) -> Result<Option<Ordering>, Failure> {
    match limit {
        Val::Bool(_) | Val::Int(_) | Val::Float(_) => Ok(compare_numbers(value, limit)),
        other => Err(Failure::Raised(PyError::other(format!(
            "'{operator}' not supported between instances of '{}' and '{}'",
            value.type_name(),
            other.type_name()
        )))),
    }
}

fn check_count(
    schema: &Dict,
    count: usize,
    path: &PyStr,
    minimum_key: &str,
    maximum_key: &str,
    unit: &str,
) -> Result<(), Failure> {
    let count = PyInt::from_u64(count as u64);
    if let Some(minimum) = present(schema, minimum_key) {
        if count.compare(&to_int(minimum)?) == Ordering::Less {
            return invalid(&[path, &" must contain at least ", &minimum.py_str(), &" ", &unit, &"."]);
        }
    }
    if let Some(maximum) = present(schema, maximum_key) {
        if count.compare(&to_int(maximum)?) == Ordering::Greater {
            return invalid(&[path, &" must contain at most ", &maximum.py_str(), &" ", &unit, &"."]);
        }
    }
    Ok(())
}

/// 값 하나를 Schema에 견준다. Python Host의 `_validate_json_value`.
pub fn validate_value(value: &Val, schema: &Val, path: &PyStr) -> Result<(), Failure> {
    let Val::Dict(schema) = schema else {
        return invalid(&[path, &" schema must be an object."]);
    };

    if let Some(expected) = present(schema, "type") {
        let single = [expected.clone()];
        let expected: &[Val] = match expected {
            Val::List(items) => items,
            _ => &single,
        };
        if expected.is_empty() || !all_strings(expected) {
            return invalid(&[path, &" has an invalid schema type."]);
        }
        let mut matched = false;
        let mut names = PyStr::new();
        for (index, item) in expected.iter().enumerate() {
            let Val::Str(name) = item else { continue };
            if !matched && matches_type(value, name)? {
                matched = true;
            }
            if index > 0 {
                names.push_str(" or ");
            }
            names.push_py(name);
        }
        if !matched {
            return invalid(&[path, &" must be ", &names, &"; got ", &value.type_name(), &"."]);
        }
    }

    if let Some(choices) = schema.get("enum") {
        let Val::List(choices) = choices else {
            return Err(Failure::Raised(PyError::other(format!(
                "argument of type '{}' is not iterable",
                choices.type_name()
            ))));
        };
        if !choices.iter().any(|choice| equal(value, choice)) {
            return invalid(&[path, &" must be one of ", &Val::List(choices.clone()).py_repr(), &"."]);
        }
    }

    if let Val::Str(string) = value {
        check_count(schema, string.len(), path, "minLength", "maxLength", "characters")?;
    }

    let is_number = match value {
        Val::Int(_) => true,
        Val::Float(number) => number.is_finite(),
        _ => false,
    };
    if is_number {
        if let Some(minimum) = present(schema, "minimum") {
            if compare(value, minimum, "<")? == Some(Ordering::Less) {
                return invalid(&[path, &" must be greater than or equal to ", &minimum.py_str(), &"."]);
            }
        }
        if let Some(maximum) = present(schema, "maximum") {
            if compare(value, maximum, ">")? == Some(Ordering::Greater) {
                return invalid(&[path, &" must be less than or equal to ", &maximum.py_str(), &"."]);
            }
        }
        if let Some(minimum) = present(schema, "exclusiveMinimum") {
            if matches!(compare(value, minimum, "<=")?, Some(Ordering::Less | Ordering::Equal)) {
                return invalid(&[path, &" must be greater than ", &minimum.py_str(), &"."]);
            }
        }
        if let Some(maximum) = present(schema, "exclusiveMaximum") {
            if matches!(compare(value, maximum, ">=")?, Some(Ordering::Greater | Ordering::Equal)) {
                return invalid(&[path, &" must be less than ", &maximum.py_str(), &"."]);
            }
        }
    }

    if let Val::Dict(object) = value {
        let empty_list = Val::List(Vec::new());
        let Val::List(required) = schema.get("required").unwrap_or(&empty_list) else {
            return invalid(&[path, &".required must be an array."]);
        };
        for name in required {
            let missing = match name {
                Val::Str(name) => !object.contains(name),
                // 문자열이 아닌 이름은 객체의 키가 될 수 없다. 시작 검사를 통과한 Schema에는 없다.
                _ => true,
            };
            if missing {
                return invalid(&[path, &".", &name.py_str(), &" is required."]);
            }
        }

        let empty_dict = Val::Dict(Dict::new());
        let Val::Dict(properties) = schema.get("properties").unwrap_or(&empty_dict) else {
            return invalid(&[path, &".properties must be an object."]);
        };

        let additional = schema.get("additionalProperties");
        for (name, child) in object.iter() {
            let child_path = text(&[path, &".", name]);
            if let Some(child_schema) = properties.get_py(name).filter(|found| !found.is_null()) {
                validate_value(child, child_schema, &child_path)?;
                continue;
            }
            match additional {
                Some(Val::Bool(false)) => return invalid(&[&child_path, &" is not an allowed argument."]),
                Some(schema @ Val::Dict(_)) => validate_value(child, schema, &child_path)?,
                _ => {}
            }
        }
    }

    if let Val::List(items) = value {
        check_count(schema, items.len(), path, "minItems", "maxItems", "items")?;
        if let Some(item_schema @ Val::Dict(_)) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate_value(item, item_schema, &text(&[path, &format!("[{index}]")]))?;
            }
        }
    }

    if let Some(any_of) = present(schema, "anyOf") {
        let branches = match any_of {
            Val::List(items) if !items.is_empty() => items,
            _ => return invalid(&[path, &".anyOf must be a non-empty array."]),
        };
        let mut errors: Vec<PyStr> = Vec::new();
        let mut matched = false;
        for branch in branches {
            match validate_value(value, branch, path) {
                Ok(()) => {
                    matched = true;
                    break;
                }
                Err(Failure::Invalid(message)) => errors.push(message),
                Err(raised) => return Err(raised),
            }
        }
        if !matched {
            let mut detail = PyStr::new();
            for (index, message) in errors.iter().take(3).enumerate() {
                if index > 0 {
                    detail.push_str(" | ");
                }
                detail.push_py(message);
            }
            return invalid(&[path, &" must match at least one allowed shape: ", &detail]);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pycompat::pyjson::loads;

    fn value(source: &str) -> Val {
        loads(&PyStr::from(source)).unwrap()
    }

    fn check(argument: &str, schema: &str) -> Result<(), String> {
        match validate_value(&value(argument), &value(schema), &PyStr::from("arguments")) {
            Ok(()) => Ok(()),
            Err(Failure::Invalid(message)) => Err(format!("invalid: {}", message.to_string_lossy())),
            Err(Failure::Raised(error)) => Err(format!("raised: {}", error.message.to_string_lossy())),
        }
    }

    #[test]
    fn reports_like_python() {
        let schema = r#"{"type":"object","required":["name"],"additionalProperties":false,"properties":{
            "name":{"type":"string","minLength":2,"maxLength":4},
            "count":{"type":["integer","null"],"minimum":1,"exclusiveMaximum":10},
            "mode":{"enum":["a",1,null]},
            "tags":{"type":"array","minItems":1,"maxItems":2,"items":{"type":"string"}},
            "any":{"anyOf":[{"type":"string"},{"type":"integer","minimum":5}]}}}"#;
        assert_eq!(check(r#"{"name":"ab"}"#, schema), Ok(()));
        assert_eq!(check(r#"{}"#, schema), Err("invalid: arguments.name is required.".into()));
        assert_eq!(check(r#"[]"#, schema), Err("invalid: arguments must be object; got list.".into()));
        assert_eq!(
            check(r#"{"name":"a"}"#, schema),
            Err("invalid: arguments.name must contain at least 2 characters.".into())
        );
        assert_eq!(
            check(r#"{"name":"abcde"}"#, schema),
            Err("invalid: arguments.name must contain at most 4 characters.".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","count":true}"#, schema),
            Err("invalid: arguments.count must be integer or null; got bool.".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","count":0}"#, schema),
            Err("invalid: arguments.count must be greater than or equal to 1.".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","count":10}"#, schema),
            Err("invalid: arguments.count must be less than 10.".into())
        );
        assert_eq!(check(r#"{"name":"ab","mode":1.0}"#, schema), Ok(()));
        assert_eq!(
            check(r#"{"name":"ab","mode":"b"}"#, schema),
            Err("invalid: arguments.mode must be one of ['a', 1, None].".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","tags":["x",2]}"#, schema),
            Err("invalid: arguments.tags[1] must be string; got int.".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","tags":[]}"#, schema),
            Err("invalid: arguments.tags must contain at least 1 items.".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","extra":1}"#, schema),
            Err("invalid: arguments.extra is not an allowed argument.".into())
        );
        assert_eq!(
            check(r#"{"name":"ab","any":3}"#, schema),
            Err("invalid: arguments.any must match at least one allowed shape: arguments.any must be string; got int. | arguments.any must be greater than or equal to 5.".into())
        );
    }

    #[test]
    fn odd_constraints_raise_like_python() {
        assert_eq!(
            check(r#""x""#, r#"{"minLength":"abc"}"#),
            Err("raised: invalid literal for int() with base 10: 'abc'".into())
        );
        assert_eq!(
            check(r#""x""#, r#"{"minLength":[1]}"#),
            Err("raised: int() argument must be a string, a bytes-like object or a real number, not 'list'".into())
        );
        assert_eq!(check(r#""x""#, r#"{"maxLength":NaN}"#), Err("raised: cannot convert float NaN to integer".into()));
        assert_eq!(
            check(r#""x""#, r#"{"minLength":2.9}"#),
            Err("invalid: arguments must contain at least 2.9 characters.".into())
        );
        assert_eq!(check(r#""xy""#, r#"{"minLength":2.9}"#), Ok(()));
        assert_eq!(
            check("1", r#"{"minimum":"5"}"#),
            Err("raised: '<' not supported between instances of 'int' and 'str'".into())
        );
        assert_eq!(
            check("1.5", r#"{"exclusiveMaximum":[]}"#),
            Err("raised: '>=' not supported between instances of 'float' and 'list'".into())
        );
        assert_eq!(check("0", r#"{"minimum":true}"#), Err("invalid: arguments must be greater than or equal to True.".into()));
        assert_eq!(check("1", r#"{"enum":null}"#), Err("raised: argument of type 'NoneType' is not iterable".into()));
        assert_eq!(check("NaN", r#"{"enum":[NaN]}"#), Ok(()));
        assert_eq!(check("{}", r#"{"required":null}"#), Err("invalid: arguments.required must be an array.".into()));
    }

    #[test]
    fn definitions_are_checked_at_startup() {
        let accepts = |schema: &str| validate_definition(&value(schema), &PyStr::from("tools[x].inputSchema")).is_ok();
        assert!(accepts(r#"{"type":"object","properties":{"a":{"type":["string","null"]}},"required":["a"]}"#));
        assert!(accepts(r#"{"enum":null,"type":null,"minLength":"abc"}"#));
        assert!(!accepts(r#"{"type":[]}"#));
        assert!(!accepts(r#"{"type":"float"}"#));
        assert!(!accepts(r#"{"pattern":"x"}"#));
        assert!(!accepts(r#"{"items":[]}"#));
        assert!(!accepts(r#"{"anyOf":[]}"#));
        assert!(!accepts(r#"{"additionalProperties":1}"#));
        assert!(!accepts(r#"{"required":[1]}"#));
        assert!(!accepts(r#"{"enum":{}}"#));
        assert!(!accepts(r#"[]"#));
    }
}
