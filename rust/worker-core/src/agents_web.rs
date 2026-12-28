//! Field allowlist for new and retained web copies of the agent inventory.
use serde_json::Value;

/// The common schema for publisher code and web clients.
pub fn schema() -> Value {
    serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .expect("agent inventory schema")
}

/// Drop fields outside the public schema from the inventory and its nested rows.
/// The private collector inventory is stored separately.
pub fn retain_public(inventory: &mut Value) -> Option<()> {
    let schema = schema();
    let root = inventory.as_object_mut()?;
    let hosts = root.get_mut("hosts")?.as_array_mut()?;
    hosts.retain_mut(|host| {
        let Some(host) = host.as_object_mut() else {
            return false;
        };
        host.retain(|key, value| {
            if !listed(&schema["host_fields"], key) {
                return false;
            }
            match key.as_str() {
                "agents" => rows(value, |key| {
                    listed(&schema["fields"], key) || listed(&schema["data_fields"], key)
                }),
                "disks" => rows(value, |key| listed(&schema["disk_fields"], key)),
                "failed_sources" => rows(value, |key| listed(&schema["failure_fields"], key)),
                "resources" => value.as_object_mut().is_some_and(|resources| {
                    resources
                        .retain(|name, values| numbers(values, &schema["resource_fields"][name]));
                    true
                }),
                _ => scalar(value),
            }
        });
        true
    });
    root.retain(|key, value| {
        listed(&schema["inventory_fields"], key) && (key == "hosts" || scalar(value))
    });
    Some(())
}

/// Keep only scalar fields in the allowed columns of each object row.
fn rows(value: &mut Value, allowed: impl Fn(&str) -> bool) -> bool {
    if value.is_null() {
        return true;
    }
    value.as_array_mut().is_some_and(|rows| {
        rows.retain_mut(|row| {
            row.as_object_mut().is_some_and(|row| {
                row.retain(|key, value| allowed(key) && scalar(value));
                true
            })
        });
        true
    })
}

/// Resource groups contain only named numeric measurements or nulls.
fn numbers(value: &mut Value, fields: &Value) -> bool {
    fields.is_array()
        && value.as_object_mut().is_some_and(|group| {
            group
                .retain(|key, value| listed(fields, key) && (value.is_number() || value.is_null()));
            true
        })
}

/// An allowed field cannot carry an unexpected nested payload.
fn scalar(value: &Value) -> bool {
    !value.is_array() && !value.is_object()
}

/// Test membership in a schema field list.
fn listed(fields: &Value, key: &str) -> bool {
    fields
        .as_array()
        .is_some_and(|fields| fields.iter().any(|field| field == key))
}
