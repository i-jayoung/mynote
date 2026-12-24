//! Three-way merge. Missing map entries are deletions, not JSON nulls.
use serde_json::Value;

pub(super) fn profile(base: &Value, local: &Value, remote: &Value) -> Value {
    let mut out = remote.clone();
    for (key, value) in local.as_object().unwrap() {
        if value == &base[key] && key != "workspace" {
            continue;
        }
        out[key] = match key.as_str() {
            "workspace" => workspace(&base[key], value, &remote[key]),
            "records" | "shortcuts" => map(&base[key], value, &remote[key]),
            "desktop_cards" => by_id(&base[key], value, &remote[key], "noteId"),
            _ => value.clone(),
        };
    }
    out
}

// A card is tracked by note id. Absence of a previously present card is a
// close, so a concurrent move of another card cannot bring it back.
fn by_id(base: &Value, local: &Value, remote: &Value, field: &str) -> Value {
    let index = |v: &Value| {
        let mut items = serde_json::Map::new();
        for item in v.as_array()? {
            let id = if field.is_empty() { item } else { &item[field] };
            items.insert(id.as_str()?.to_owned(), item.clone());
        }
        Some(Value::Object(items))
    };
    let (Some(b), Some(l), Some(r)) = (index(base), index(local), index(remote)) else {
        return local.clone();
    };
    let values = map(&b, &l, &r);
    let mut rows: Vec<Value> = values.as_object().unwrap().values().cloned().collect();
    if field == "id" {
        rows.sort_by_key(|item| std::cmp::Reverse(item["time"].as_i64().unwrap_or_default()));
        rows.truncate(100);
    }
    Value::Array(rows)
}

fn map(base: &Value, local: &Value, remote: &Value) -> Value {
    if local == base {
        return remote.clone();
    }
    let (Some(old), Some(now), Some(other)) =
        (base.as_object(), local.as_object(), remote.as_object())
    else {
        return local.clone();
    };
    let mut out = other.clone();
    for key in old.keys().chain(now.keys()) {
        if old.get(key) != now.get(key) {
            if let Some(value) = now.get(key) {
                out.insert(key.clone(), value.clone());
            } else {
                out.remove(key);
            }
        }
    }
    Value::Object(out)
}

// Both devices start from the same checkpoint. Combine only their new opens,
// even when they independently reached the same count. Clearing history wins
// over a concurrent increment. An older client can omit the entire map.
fn merge_usage(base: &Value, local: &Value, remote: &Value) -> Value {
    let Some(left) = local.as_object() else {
        return remote.clone();
    };
    let Some(right) = remote.as_object() else {
        return local.clone();
    };
    let mut result = right.clone();
    if let Some(old) = base.as_object() {
        for id in old.keys() {
            if !left.contains_key(id) {
                result.remove(id);
            }
        }
    }
    for (id, count) in left {
        let previous = base.get(id).and_then(Value::as_u64);
        let Some(theirs) = right.get(id).and_then(Value::as_u64) else {
            if previous.is_none() {
                result.insert(id.clone(), count.clone());
            }
            continue;
        };
        let Some(ours) = count.as_u64() else { continue };
        let old = previous.unwrap_or_default();
        let merged = if ours < old || theirs < old {
            ours.min(theirs)
        } else {
            ours.saturating_add(theirs - old)
        };
        result.insert(id.clone(), Value::from(merged));
    }
    Value::Object(result)
}

pub(crate) fn workspace(base: &Value, local: &Value, remote: &Value) -> Value {
    // Older checkpoints may omit these keys entirely. Only an explicit empty
    // map/list in a newer checkpoint can clear them.
    let mut out = merge_fields(base, local, remote);
    // Concurrent first saves use independent IDs. Reconcile by target, retaining the
    // same ID on both devices regardless of which device uploads first.
    if let Some(reminders) = out.get_mut("reminders").and_then(Value::as_object_mut) {
        let mut seen = std::collections::HashSet::new();
        let mut ids = reminders.keys().cloned().collect::<Vec<_>>();
        ids.sort();
        for id in ids {
            if let Some(target) = reminders[&id].get("target")
                && !seen.insert(target.to_string())
            {
                reminders.remove(&id);
            }
        }
    }
    if local.is_object() && remote.is_object() && out.is_object() {
        if local.get("open_counts").is_some() || remote.get("open_counts").is_some() {
            out["open_counts"] = merge_usage(
                &base["open_counts"],
                &local["open_counts"],
                &remote["open_counts"],
            );
        }
        for key in ["reminders", "searches", "smart_searches"] {
            if out.get(key).is_none()
                && let Some(saved) = local.get(key).or_else(|| remote.get(key))
            {
                out[key] = saved.clone();
            }
        }
    }
    out
}

fn merge_fields(base: &Value, local: &Value, remote: &Value) -> Value {
    if local == remote || remote == base {
        return local.clone();
    }
    if local == base {
        return remote.clone();
    }
    // Both clients can save their first workspace after the same empty
    // profile. Neither client's untouched defaults should count as edits.
    let mut initial;
    let base = if base.is_null() && local.is_object() && remote.is_object() {
        initial = crate::ui::default_workspace_json();
        // A partial checkpoint from an older version cannot delete newer fields.
        if let Some(fields) = initial.as_object_mut() {
            fields.retain(|key, _| local.get(key).is_some());
        }
        &initial
    } else {
        base
    };
    let mut out = map(base, local, remote);
    if !base.is_object() || !local.is_object() || !remote.is_object() {
        return out;
    }
    for key in ["list_sorts", "positions", "todo", "reminders"] {
        if local[key].is_object() && remote[key].is_object() {
            if base[key].is_object() {
                out[key] = map(&base[key], &local[key], &remote[key]);
            } else if base.get(key).is_none() && key == "reminders" {
                out[key] = map(
                    &Value::Object(Default::default()),
                    &local[key],
                    &remote[key],
                );
            }
        }
    }
    for (key, field) in [("recent", "id"), ("collapsed", ""), ("smart_searches", "")] {
        if local[key].is_array()
            && remote[key].is_array()
            && local[key] != base[key]
            && remote[key] != base[key]
        {
            let empty = Value::Array(Vec::new());
            out[key] = by_id(
                base.get(key).unwrap_or(&empty),
                &local[key],
                &remote[key],
                field,
            );
            if key == "smart_searches"
                && let Some(values) = out[key].as_array_mut()
            {
                values.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                values.truncate(12);
            }
        }
    }
    if base["todo"]["desktop"].is_object()
        && local["todo"]["desktop"].is_object()
        && remote["todo"]["desktop"].is_object()
    {
        out["todo"]["desktop"] = map(
            &base["todo"]["desktop"],
            &local["todo"]["desktop"],
            &remote["todo"]["desktop"],
        );
    }
    // The active index is meaningful only within its own tab list.
    if local["tabs"] != base["tabs"] || local["active"] != base["active"] {
        for key in ["tabs", "active"] {
            if let Some(value) = local.get(key) {
                out[key] = value.clone();
            }
        }
    }
    out
}

// HashSet iteration order differs between processes. A new order must not
// publish a fresh profile and cause another device to echo it back.
pub(crate) fn canonical_workspace(workspace: &mut Value) {
    if let Some(paths) = workspace.get_mut("collapsed").and_then(Value::as_array_mut) {
        paths.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn concurrent_usage_counts_deltas_and_respects_clearing() {
        let before = json!({"open_counts":{"n":5}});
        let once = json!({"open_counts":{"n":6}});
        let more = json!({"open_counts":{"n":8}});
        let cleared = json!({"open_counts":{}});
        assert_eq!(workspace(&before, &once, &once)["open_counts"]["n"], 7);
        assert_eq!(workspace(&before, &more, &once)["open_counts"]["n"], 9);
        assert_eq!(workspace(&before, &once, &more)["open_counts"]["n"], 9);
        assert_eq!(workspace(&before, &cleared, &more), cleared);
        assert_eq!(workspace(&before, &more, &cleared), cleared);
        assert_eq!(workspace(&before, &before, &more), more);
    }

    #[test]
    fn note_usage_merges_per_note_and_survives_older_clients() {
        let old = json!({"active":0});
        let a = json!({"active":0,"open_counts":{"a":2}});
        let b = json!({"active":0,"open_counts":{"b":3}});
        let both = workspace(&old, &a, &b);
        assert_eq!(both["open_counts"], json!({"a":2,"b":3}));
        assert_eq!(
            workspace(&a, &both, &old)["open_counts"],
            both["open_counts"]
        );
        let more = json!({"active":0,"open_counts":{"a":5,"b":3}});
        assert_eq!(workspace(&both, &a, &more)["open_counts"], json!({"a":5}));
    }

    #[test]
    fn one_alarm_per_target_after_offline_creation() {
        let base = json!({"reminders":{}});
        let left = json!({"reminders":{"a":{"target":{"Note":"first"},"due":11}}});
        let right = json!({"reminders":{"b":{"target":{"Note":"first"},"due":22}}});
        assert_eq!(workspace(&base, &left, &right), left);
        assert_eq!(workspace(&base, &right, &left), left);
    }
    #[test]
    fn old_desktop_omission_is_not_a_reminder_cancellation() {
        let current = json!({"workspace":{"active":0,"reminders":{"a":1},"smart_searches":["#a"],"searches":["abc"]}});
        let old = json!({"workspace":{"active":1}});
        let mut expected = current.clone();
        expected["workspace"]["active"] = json!(1);
        assert_eq!(profile(&current, &current, &old), expected);
        assert_eq!(profile(&current, &old, &current), expected);
        let cleared =
            json!({"workspace":{"active":0,"reminders":{},"smart_searches":[],"searches":[]}});
        assert_eq!(profile(&current, &current, &cleared), cleared);
    }
    #[test]
    fn reminders_merge_across_upgrades_and_respect_cancellation() {
        let base = json!({"tabs":[]});
        let left = json!({"tabs":[],"reminders":{"a":1},"smart_searches":["#a"]});
        let right = json!({"tabs":[],"reminders":{"b":2},"smart_searches":["#b"]});
        let merged = workspace(&base, &left, &right);
        assert_eq!(merged["reminders"], json!({"a":1,"b":2}));
        assert_eq!(merged["smart_searches"], json!(["#a", "#b"]));
        let mut changed = merged.clone();
        changed["reminders"]["b"] = json!(3);
        assert_eq!(
            workspace(&merged, &right, &changed)["reminders"],
            json!({"b":3})
        );
    }
    #[test]
    fn first_two_checkpoints_preserve_independent_changes() {
        let mut left = crate::ui::default_workspace_json();
        let mut right = left.clone();
        left["list_sorts"]["f:代购"] = json!("Title");
        left["collapsed"] = json!(["每日笔记"]);
        right["list_sorts"]["all"] = json!("Created");
        right["widths"] = json!([210, 330]);
        let merged = workspace(&Value::Null, &left, &right);
        assert_eq!(merged, workspace(&Value::Null, &right, &left));
        assert_eq!(
            merged["list_sorts"],
            json!({"all":"Created","f:代购":"Title"})
        );
        assert_eq!(merged["collapsed"], left["collapsed"]);
        assert_eq!(merged["widths"], right["widths"]);
        let partial = json!({"widths":[210,330]});
        assert_eq!(workspace(&Value::Null, &partial, &partial), partial);
        let combined = workspace(&Value::Null, &partial, &left);
        assert_eq!(combined["collapsed"], left["collapsed"]);
        assert_eq!(combined["widths"], partial["widths"]);
    }

    #[test]
    fn independent_card_and_folder_changes_do_not_undo_a_close() {
        let base = json!({"desktop_cards":[{"noteId":"a"},{"noteId":"b"}],"workspace":{"collapsed":["a"],"recent":[]}});
        let local = json!({"desktop_cards":[{"noteId":"b"}],"workspace":{"collapsed":[],"recent":[{"id":"a","time":2}]}});
        let remote = json!({"desktop_cards":[{"noteId":"a"},{"noteId":"b","x":20}],"workspace":{"collapsed":["a","b"],"recent":[{"id":"b","time":1}]}});
        let out = profile(&base, &local, &remote);
        assert_eq!(out["desktop_cards"], json!([{"noteId":"b","x":20}]));
        assert_eq!(out["workspace"]["collapsed"], json!(["b"]));
        assert_eq!(
            out["workspace"]["recent"],
            json!([{"id":"a","time":2},{"id":"b","time":1}])
        );
    }

    #[test]
    fn independent_changes_and_resets_survive_a_remote_edit() {
        let base = json!({
            "folder_order":["a","b"],
            "shortcuts":{"lockApp":"ctrl-l","newNote":"ctrl-alt-n"},
            "workspace":{"list_sorts":{"all":"title"},"typewriter":false,"tabs":["a","b"],"active":0},
            "records":{"old":["digest","object"]}
        });
        let mut local = base.clone();
        local["shortcuts"]["lockApp"] = json!("");
        local["workspace"]["list_sorts"] = json!({});
        local["workspace"]["active"] = json!(1);
        let mut remote = base.clone();
        remote["folder_order"] = json!(["b", "a"]);
        remote["shortcuts"]["newNote"] = json!("ctrl-alt-m");
        remote["workspace"]["list_sorts"]["tasks"] = json!("modified");
        remote["workspace"]["typewriter"] = json!(true);
        remote["workspace"]["tabs"] = json!(["c"]);
        remote["records"]["new"] = json!(["other", "id"]);
        let out = profile(&base, &local, &remote);
        assert_eq!(out["folder_order"], remote["folder_order"]);
        assert_eq!(
            out["shortcuts"],
            json!({"lockApp":"","newNote":"ctrl-alt-m"})
        );
        assert_eq!(out["workspace"]["list_sorts"], json!({"tasks":"modified"}));
        assert_eq!(out["workspace"]["active"], 1);
        assert_eq!(out["workspace"]["tabs"], local["workspace"]["tabs"]);
        assert_eq!(out["workspace"]["typewriter"], true);
        assert_eq!(out["records"], remote["records"]);
        assert_eq!(profile(&out, &out, &remote), remote);
    }
}
