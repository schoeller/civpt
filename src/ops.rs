//! The operations the editor sends, as the guide shows them: the item
//! arguments as JSON text and the answers read back.

use ocs_plugin_api::host::Handle;
use ocs_plugin_api::ops::{
    OpApply, OpItem, OpItemOutcome, OpRequest, OpResponse, OpUndo, OpUndoMode, OP_CREATE, OP_DELETE, OP_GET,
    OP_LIST, OP_RESOLVE, OP_UPDATE,
};
use serde_json::{Value, json};

/// Most handles one resolve item carries (the host's cap).
const MAX_RESOLVE: usize = 256;

/// One point as JSON, for the `civpt_state` tool.
pub fn point_json(point: &Point) -> Value {
    json!({
        "handle": point.handle,
        "number": point.number,
        "east": point.east,
        "north": point.north,
        "elevation": point.elevation,
        "description": point.description,
    })
}

/// `entity.read_grant@1`: the budget every read of points must name.
/// The sizes asked for are: 200,000 rows, 8 MiB of answers, one hour.
pub fn read_grant(id: u64) -> Result<OpRequest, String> {
    request(
        id,
        ocs_plugin_api::ops::OP_READ_GRANT,
        vec![json!({
            "requested_rows": 200_000,
            "requested_bytes": 8_388_608,
            "window_ms": 3_600_000,
        })],
    )
}

/// The id of the grant the host answered.
pub fn read_grant_id(answer: &OpResponse) -> Result<String, Refusal> {
    let summary = applied(answer)?;
    summary
        .get("grant_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| bad("grant_id"))
}

/// Name the grant on every item of a read. A refused grant is re-acquired.
pub fn name_grant(request: &mut OpRequest, grant: &str) {
    for item in &mut request.items {
        if let Ok(Value::Object(mut args)) = serde_json::from_str::<Value>(&item.args_json) {
            args.insert("grant_id".to_owned(), json!(grant));
            item.args_json = Value::Object(args).to_string();
        }
    }
}

/// Whether an answer refused the grant a read named.
pub fn grant_refused(answer: &OpResponse) -> bool {
    answer.results.iter().any(|result| {
        matches!(
            &result.outcome,
            OpItemOutcome::Rejected { code, .. }
                if matches!(code.as_str(), "NoReadGrant" | "UnknownGrant" | "GrantExpired")
        )
    })
}

/// The paths of a COGO point the editor reads.
pub const PATHS: [&str; 3] = ["/civil/number", "/civil/position", "/civil/description"];

/// One point as the host stores it.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    /// The handle text, exactly as the host sent it.
    pub handle: String,
    pub number: u64,
    pub east: f64,
    pub north: f64,
    pub elevation: Option<f64>,
    pub description: Option<String>,
}

/// A refused item: the host's code and message, and the field errors.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub code: String,
    pub message: String,
    pub fields: Vec<(String, String)>,
}

impl Refusal {
    /// A short text for the panel.
    pub fn text(&self) -> String {
        let mut text = format!("{}: {}", self.code, self.message);
        for (path, message) in self.fields.iter().take(3) {
            text.push_str(&format!(" [{path}: {message}]"));
        }
        text
    }
}

fn request(id: u64, op: &str, items: Vec<Value>) -> Result<OpRequest, String> {
    let mut list = Vec::new();
    for (index, args) in items.into_iter().enumerate() {
        list.push(OpItem {
            item_id: index as u32 + 1,
            args_json: args.to_string(),
        });
    }
    if list.is_empty() {
        return Err("the request would carry no item".to_owned());
    }
    Ok(OpRequest {
        request_id: id,
        op_id: op.to_owned(),
        undo: None,
        apply: OpApply::AllOrNothing,
        items: list,
    })
}

fn with_undo(mut request: OpRequest, label: &str) -> OpRequest {
    request.undo = Some(OpUndo {
        label: label.to_owned(),
        mode: OpUndoMode::Auto,
    });
    request
}

/// `entity.list@1` for one page of the points.
pub fn list_points(id: u64, cursor: Option<&str>) -> Result<OpRequest, String> {
    let range = match cursor {
        None => json!({"limit": 200}),
        Some(cursor) => json!({"cursor": cursor, "limit": 200}),
    };
    request(id, OP_LIST, vec![json!({"kind": "cogo_point", "range": range})])
}

/// `entity.resolve@1` of the null handle: the answer names the revision of
/// the drawing, and a resolve needs no read grant.
pub fn revision(id: u64) -> Result<OpRequest, String> {
    request(id, OP_RESOLVE, vec![json!({"handles": ["0"]})])
}

/// `entity.get@1` for handles, in one request.
pub fn get_points(
    id: u64,
    handles: &[String],
    expected_rev: Option<u64>,
) -> Result<OpRequest, String> {
    if handles.len() > 256 {
        return Err(format!(
            "one request reads at most 256 points, not {}",
            handles.len()
        ));
    }
    let items = handles
        .iter()
        .map(|handle| {
            let mut item = json!({"handle": handle, "paths": PATHS});
            if let Some(rev) = expected_rev {
                item["expected_rev"] = json!(rev);
            }
            item
        })
        .collect();
    request(id, OP_GET, items)
}

/// The handles of a list answer, with the total, the cursor to the next page
/// and the revision the answer names.
pub fn read_list(answer: &OpResponse) -> Result<(Vec<String>, u64, Option<String>, u64), Refusal> {
    let summary = applied(answer)?;
    let objects = summary
        .get("objects")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("objects"))?;
    let handles = objects
        .iter()
        .filter_map(|object| {
            let reference = object.get("ref")?.as_str()?;
            Some(reference.to_owned())
        })
        .collect();
    let total = summary.get("total").and_then(Value::as_u64).unwrap_or(0);
    let cursor = summary
        .get("cursor")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let rev = summary.get("rev").and_then(Value::as_u64).unwrap_or(0);
    Ok((handles, total, cursor, rev))
}

/// The points of a get answer. The answer has one result per handle of the
/// request, in request order; a refused item names no point. The revision is
/// the one the answer names.
pub fn read_points(
    answer: &OpResponse,
    handles: &[String],
) -> Result<(Vec<Point>, u64), Refusal> {
    let mut points = Vec::with_capacity(handles.len());
    let mut rev = 0;
    for (result, handle) in answer.results.iter().zip(handles) {
        let summary = match &result.outcome {
            OpItemOutcome::Applied { summary_json } => parse(summary_json)?,
            OpItemOutcome::Rejected { .. } => continue,
        };
        rev = summary.get("rev").and_then(Value::as_u64).unwrap_or(rev);
        let values = summary.get("values").ok_or_else(|| bad("values"))?;
        let Some(number) = values.get("/civil/number").and_then(Value::as_u64) else {
            continue;
        };
        let Some((east, north, elevation)) = position(values) else {
            continue;
        };
        points.push(Point {
            handle: handle.clone(),
            number,
            east,
            north,
            elevation,
            description: text(values, "/civil/description"),
        });
    }
    Ok((points, rev))
}

/// The position as the host reports it: east, north, and the elevation
/// (`None` when the host reports no elevation).
fn position(values: &Value) -> Option<(f64, f64, Option<f64>)> {
    let axis = values.get("/civil/position")?.as_array()?;
    let number = |index: usize| axis.get(index).and_then(Value::as_f64);
    Some((number(0)?, number(1)?, number(2)))
}

fn text(values: &Value, path: &str) -> Option<String> {
    match values.get(path) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn bad(what: &str) -> Refusal {
    Refusal {
        code: "BadAnswer".to_owned(),
        message: format!("the host's answer has no {what}"),
        fields: Vec::new(),
    }
}

/// The summary of an answer whose one item applied, or the refusal.
pub fn applied(answer: &OpResponse) -> Result<Value, Refusal> {
    match answer.results.first().map(|result| &result.outcome) {
        Some(OpItemOutcome::Applied { summary_json }) => parse(summary_json),
        Some(OpItemOutcome::Rejected {
            code,
            message,
            field_errors,
        }) => Err(Refusal {
            code: code.clone(),
            message: message.clone(),
            fields: field_errors
                .iter()
                .map(|error| (error.path.clone(), error.message.clone()))
                .collect(),
        }),
        None => Err(bad("item")),
    }
}

fn parse(summary_json: &str) -> Result<Value, Refusal> {
    serde_json::from_str(summary_json).map_err(|_| bad("JSON summary"))
}

/// `entity.update@1` for one point with the writes that changed a value.
pub fn update_point(
    id: u64,
    handle: &str,
    expected_rev: u64,
    writes: Vec<Value>,
) -> Result<OpRequest, String> {
    let item = json!({"ref": handle, "expected_rev": expected_rev, "writes": writes});
    Ok(with_undo(
        request(id, OP_UPDATE, vec![item])?,
        "Edit point",
    ))
}

/// A `set` write of one field.
pub fn set(path: &str, value: Value) -> Value {
    json!({"op": "set", "path": path, "value": value})
}

/// The value of a position as the host takes it: east, north and the
/// elevation, or `null` for a point without one.
pub fn position_value(east: f64, north: f64, elevation: Option<f64>) -> Value {
    json!([east, north, elevation])
}

/// `entity.create@1` for one point; the host assigns the number.
pub fn create_point(
    id: u64,
    east: f64,
    north: f64,
    elevation: Option<f64>,
    description: Option<&str>,
) -> Result<OpRequest, String> {
    let mut params = json!({"/civil/position": position_value(east, north, elevation)});
    if let Some(text) = description.filter(|text| !text.is_empty()) {
        params["/civil/description"] = json!(text);
    }
    Ok(with_undo(
        request(id, OP_CREATE, vec![json!({"kind": "cogo_point", "params": params})])?,
        "New point",
    ))
}

/// `entity.delete@1` for handles, without or with the cascade.
pub fn delete_points(
    id: u64,
    items: &[(String, u64)],
    cascade: bool,
) -> Result<OpRequest, String> {
    let items = items
        .iter()
        .map(|(handle, rev)| {
            let mut item = json!({"ref": handle, "expected_rev": rev});
            if cascade {
                item["cascade"] = json!(true);
            }
            item
        })
        .collect();
    Ok(with_undo(
        request(id, OP_DELETE, items)?,
        "Delete point",
    ))
}

/// One applied delete item: the handles of the groups the point was removed
/// from.
#[derive(Clone, Debug, PartialEq)]
pub struct Deleted {
    pub groups: Vec<String>,
}

pub fn read_deleted(answer: &OpResponse) -> Result<(Vec<Deleted>, u64), Refusal> {
    let mut deleted = Vec::new();
    let mut rev = 0;
    for result in &answer.results {
        let OpItemOutcome::Applied { summary_json } = &result.outcome else {
            continue;
        };
        let summary = parse(summary_json)?;
        rev = summary.get("rev").and_then(Value::as_u64).unwrap_or(rev);
        deleted.push(Deleted {
            groups: summary
                .get("removed_from_groups")
                .and_then(Value::as_array)
                .map(|array| {
                    array
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        });
    }
    Ok((deleted, rev))
}

/// `entity.resolve@1`: which handles are COGO points.
pub fn resolve(id: u64, selected: &[Handle]) -> Result<OpRequest, String> {
    if selected.len() > MAX_RESOLVE {
        return Err(format!(
            "one resolve item takes at most {MAX_RESOLVE} handles",
        ));
    }
    let handles = selected
        .iter()
        .map(|handle| format!("{handle:X}"))
        .collect::<Vec<_>>();
    request(id, OP_RESOLVE, vec![json!({"handles": handles})])
}

/// The handles of the resolve answer that are COGO points.
pub fn read_resolved(answer: &OpResponse) -> Result<(Vec<String>, u64), Refusal> {
    let summary = applied(answer)?;
    let found = summary
        .get("resolved")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("resolved"))?;
    let points = found
        .iter()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("cogo_point"))
        .filter_map(|entry| entry.get("handle").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let rev = summary.get("rev").and_then(Value::as_u64).unwrap_or(0);
    Ok((points, rev))
}
