use crate::config::{Comparison, HookDefinition};
use serde_json::Value;
use std::cmp::Ordering;

impl HookDefinition {
    pub(super) fn matches(&self, metadata: &Value) -> bool {
        self.conditions.iter().all(|(op, fields)| {
            fields.iter().all(|(path, expected)| {
                lookup(metadata, path).is_some_and(|actual| op.test(actual, expected))
            })
        })
    }
}

fn lookup<'a>(metadata: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(metadata, |value, key| match value {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?),
            _ => value.get(key),
        })
}

impl Comparison {
    fn test(self, actual: &Value, expected: &Value) -> bool {
        let order = numeric_order(actual, expected);
        let equal = order.map_or_else(|| actual == expected, Ordering::is_eq);
        match self {
            Self::Eq => equal,
            Self::Neq => !equal,
            Self::Gt => order.is_some_and(Ordering::is_gt),
            Self::Gte => order.is_some_and(Ordering::is_ge),
            Self::Lt => order.is_some_and(Ordering::is_lt),
            Self::Lte => order.is_some_and(Ordering::is_le),
        }
    }
}

fn numeric_order(a: &Value, b: &Value) -> Option<Ordering> {
    let integer = |v: &Value| {
        v.as_i64()
            .map(i128::from)
            .or_else(|| v.as_u64().map(i128::from))
    };
    match (integer(a), integer(b)) {
        (Some(x), Some(y)) => Some(x.cmp(&y)),
        _ => a.as_f64()?.partial_cmp(&b.as_f64()?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn all_fields_must_match() {
        let hook: HookDefinition = serde_json::from_value(json!({
            "script":"alert", "eq":{"agent.connection":"alias", "enabled":true},
            "neq":{"status":"idle"}, "gt":{"usage.0":0}, "lte":{"usage.0":10},
            "gte":{"count":2}, "lt":{"count":3}
        }))
        .unwrap();
        let mut data = json!({"agent":{"connection":"alias"}, "enabled":true,
            "status":"running", "usage":[10], "count":2});
        assert!(hook.matches(&data));
        for value in [json!(0), json!(11), json!("5")] {
            data["usage"][0] = value;
            assert!(!hook.matches(&data));
        }
        data["usage"] = json!([5]);
        data.as_object_mut().unwrap().remove("status");
        assert!(!hook.matches(&data));
    }

    #[test]
    fn unknown_operators_are_errors() {
        let invalid = json!({"script":"alert", "ge":{"count":2}});
        assert!(serde_json::from_value::<HookDefinition>(invalid).is_err());
    }
}
