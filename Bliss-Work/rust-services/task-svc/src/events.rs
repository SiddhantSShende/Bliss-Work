//! Event payload builders shared by several task-svc workflows, ported from
//! `services/task-svc/app/events.py`. Payloads are plain JSON objects whose key ORDER is part of
//! the contract the differential tests compare (the workspace enables serde_json
//! `preserve_order`), and every event is written to the outbox with topic `task.events.v1` and the
//! task id as the Kafka key.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Map, Value, json};
use uuid::Uuid;

pub(crate) struct TaskAssigned<'a> {
    pub event_id: Uuid,
    pub org_id: Uuid,
    pub occurred_at: String,
    pub task_id: Uuid,
    pub assignee_id: Uuid,
    pub sender_id: Uuid,
    pub status_version: i32,
    pub sender_username: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    /// The full recipient set (sender plus every assignee). Omitted from the payload when empty.
    pub members: &'a [String],
    /// `(channel_id, channel_name)`: present only when the assignee came from channel membership.
    /// `channelName` is omitted when the name is empty, and nothing is added without a channel id.
    pub channel: Option<(&'a str, Option<&'a str>)>,
}

/// `events.task_assigned`.
pub(crate) fn task_assigned(event: TaskAssigned<'_>) -> Value {
    let mut map = Map::new();
    map.insert("eventId".into(), json!(event.event_id.to_string()));
    map.insert("orgId".into(), json!(event.org_id.to_string()));
    map.insert("occurredAt".into(), json!(event.occurred_at));
    map.insert("type".into(), json!("task.assigned"));
    map.insert("taskId".into(), json!(event.task_id.to_string()));
    map.insert("assigneeId".into(), json!(event.assignee_id.to_string()));
    map.insert("senderId".into(), json!(event.sender_id.to_string()));
    map.insert("statusVersion".into(), json!(event.status_version));
    map.insert("senderUsername".into(), json!(event.sender_username));
    map.insert("title".into(), json!(event.title));
    map.insert("description".into(), json!(event.description));
    if !event.members.is_empty() {
        map.insert("members".into(), json!(event.members));
    }
    if let Some((channel_id, channel_name)) = event.channel
        && !channel_id.is_empty()
    {
        map.insert("channelId".into(), json!(channel_id));
        if let Some(name) = channel_name.filter(|name| !name.is_empty()) {
            map.insert("channelName".into(), json!(name));
        }
    }
    Value::Object(map)
}

pub(crate) struct TaskWithdrawn<'a> {
    pub event_id: Uuid,
    pub org_id: Uuid,
    pub occurred_at: String,
    pub task_id: Uuid,
    /// The ids are strings exactly as the legacy handler holds them (the assignee id is the raw path
    /// segment, the sender is the caller's user id).
    pub assignee_id: &'a str,
    pub sender_id: &'a str,
    pub status_version: i32,
    pub assignee_username: &'a str,
    pub members: &'a [String],
}

/// `events.task_withdrawn`. `members` is omitted when empty.
pub(crate) fn task_withdrawn(event: TaskWithdrawn<'_>) -> Value {
    let mut map = Map::new();
    map.insert("eventId".into(), json!(event.event_id.to_string()));
    map.insert("orgId".into(), json!(event.org_id.to_string()));
    map.insert("occurredAt".into(), json!(event.occurred_at));
    map.insert("type".into(), json!("task.withdrawn"));
    map.insert("taskId".into(), json!(event.task_id.to_string()));
    map.insert("assigneeId".into(), json!(event.assignee_id));
    map.insert("senderId".into(), json!(event.sender_id));
    map.insert("statusVersion".into(), json!(event.status_version));
    map.insert("assigneeUsername".into(), json!(event.assignee_username));
    if !event.members.is_empty() {
        map.insert("members".into(), json!(event.members));
    }
    Value::Object(map)
}

pub(crate) struct TaskDeleted {
    pub event_id: Uuid,
    pub org_id: Uuid,
    pub occurred_at: String,
    pub task_id: Uuid,
    pub assignee_id: Uuid,
    pub sender_id: Uuid,
    pub status_version: i32,
}

/// `events.task_deleted`: internal only (an admin hard delete); no assignee username is stamped.
pub(crate) fn task_deleted(event: TaskDeleted) -> Value {
    json!({
        "eventId": event.event_id.to_string(),
        "orgId": event.org_id.to_string(),
        "occurredAt": event.occurred_at,
        "type": "task.deleted",
        "taskId": event.task_id.to_string(),
        "assigneeId": event.assignee_id.to_string(),
        "senderId": event.sender_id.to_string(),
        "statusVersion": event.status_version,
    })
}

/// `list(dict.fromkeys(ids))`: de-duplicate while keeping first-seen order.
pub(crate) fn dedupe_in_order(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base<'a>(members: &'a [String], channel: Option<(&'a str, Option<&'a str>)>) -> Value {
        task_assigned(TaskAssigned {
            event_id: Uuid::nil(),
            org_id: Uuid::from_u128(1),
            occurred_at: "2026-01-02T03:04:05.006Z".to_owned(),
            task_id: Uuid::from_u128(2),
            assignee_id: Uuid::from_u128(3),
            sender_id: Uuid::from_u128(4),
            status_version: 2,
            sender_username: "ada",
            title: "T",
            description: "D",
            members,
            channel,
        })
    }

    fn keys(value: &Value) -> Vec<&str> {
        value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn task_assigned_keeps_the_legacy_key_order_and_optional_fields() {
        let plain = base(&[], None);
        assert_eq!(
            keys(&plain),
            [
                "eventId",
                "orgId",
                "occurredAt",
                "type",
                "taskId",
                "assigneeId",
                "senderId",
                "statusVersion",
                "senderUsername",
                "title",
                "description"
            ],
            "no members and no channel: neither key is present"
        );
        let members = ["a".to_owned(), "b".to_owned()];
        let with_members = base(&members, None);
        assert_eq!(keys(&with_members).last(), Some(&"members"));
        let channel = base(&members, Some(("c1", Some("general"))));
        assert_eq!(
            keys(&channel)[11..],
            ["members", "channelId", "channelName"]
        );
        let nameless = base(&members, Some(("c1", None)));
        assert_eq!(keys(&nameless)[11..], ["members", "channelId"]);
        let empty_channel = base(&members, Some(("", Some("ignored"))));
        assert_eq!(keys(&empty_channel)[11..], ["members"]);
    }

    #[test]
    fn task_withdrawn_keeps_the_legacy_shape() {
        let members = ["m".to_owned()];
        let event = task_withdrawn(TaskWithdrawn {
            event_id: Uuid::nil(),
            org_id: Uuid::from_u128(1),
            occurred_at: "2026-01-02T03:04:05.006Z".to_owned(),
            task_id: Uuid::from_u128(2),
            assignee_id: "RAW-Assignee",
            sender_id: "sender",
            status_version: 3,
            assignee_username: "ada",
            members: &members,
        });
        let keys: Vec<&str> = event
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "eventId",
                "orgId",
                "occurredAt",
                "type",
                "taskId",
                "assigneeId",
                "senderId",
                "statusVersion",
                "assigneeUsername",
                "members"
            ]
        );
        assert_eq!(
            event["assigneeId"], "RAW-Assignee",
            "the path segment is kept as given"
        );
        assert_eq!(event["type"], "task.withdrawn");
    }

    #[test]
    fn dedupe_keeps_first_seen_order() {
        let ids = ["b", "a", "b", "c", "a"].map(str::to_owned);
        assert_eq!(dedupe_in_order(ids), ["b", "a", "c"]);
    }
}
