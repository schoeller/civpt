//! A stand-in for the host's operations, for the tests of the editor. It
//! serves the operations the editor sends from one list of points.

#![cfg(test)]

use crate::bus::Bus;
use crate::ops::Point;
use crate::bus::Values;
use ocs_plugin_api::dialog::{DialogControl, DialogValue, PanelDef};
use ocs_plugin_api::host::{Handle, InteractiveCommand};
use ocs_plugin_api::ops as contract_ops;
use ocs_plugin_api::ops::{
    OpItemOutcome, OpItemResult, OpRequest, OpResponse, ReadGrant, OP_CREATE, OP_DELETE, OP_GET,
    OP_LIST, OP_RESOLVE, OP_UPDATE,
};
use serde_json::{Value, json};

pub struct FakeHost {
    pub points: Vec<Point>,
    /// The last grant the stand-in gave.
    pub grant: Option<String>,
    /// The ids of every grant the stand-in still holds (one drawing for all).
    pub grants: Vec<String>,
    /// How many grants the stand-in gave: each has an id of its own.
    pub grants_given: usize,
    /// Whether a request for a grant is answered with one.
    pub gives_grant: bool,
    /// Whether the drawing moves on between the read of a point and a write.
    pub moves_before_write: bool,
    /// The panel the stand-in holds.
    pub panel: Option<PanelDef>,
    /// The rows the table shows.
    pub displayed: Vec<Point>,
    /// How many times the table was loaded: by taking the panel's registration
    /// (once for a definition) and by each refresh.
    pub loads: usize,
    /// The text of the panel's status label last written.
    pub panel_text: String,
    pub rev: u64,
    /// Named point groups and the point numbers they list.
    pub groups: Vec<(String, Vec<u64>)>,
    pub visible: bool,
    /// How many requests that write the document (they carry an undo step)
    /// reached the stand-in.
    pub write_requests: usize,
    /// Handles of entities that are no points (a resolve names them `line`).
    pub others: Vec<u64>,
    /// The interactive command the stand-in was asked to start, if any; a
    /// test takes it and gives it the dialog's answer.
    pub interactive: Option<Box<dyn InteractiveCommand>>,    /// How many list requests and how many get requests the editor sent: a
    /// list walks the drawing, so the tests count them.
    pub lists: usize,
    pub gets: usize,
}

impl FakeHost {
    pub fn start() -> Self {
        Self {
            points: Vec::new(),
            grant: None,
            grants: Vec::new(),
            grants_given: 0,
            gives_grant: true,
            moves_before_write: false,
            panel: None,
            displayed: Vec::new(),
            loads: 0,
            panel_text: String::new(),
            rev: 0,
            groups: Vec::new(),
            visible: false,
            write_requests: 0,
            others: Vec::new(),
            interactive: None,
            lists: 0,
            gets: 0,
        }
    }

    /// The kind the stand-in's registry gives an entity: a point it holds is
    /// `cogo_point`, one of `others` is `line`, anything else is unknown.
    fn kind_of(&self, handle: &str) -> Option<&'static str> {
        let number = u64::from_str_radix(handle, 16).ok()?;
        if self.points.iter().any(|point| point.handle == handle) {
            Some("cogo_point")
        } else if self.others.contains(&number) {
            Some("line")
        } else {
            None
        }
    }

    fn point(number: u64) -> Point {
        Point {
            handle: format!("{number:X}"),
            number,
            east: 1000.0 + number as f64,
            north: 2000.0,
            elevation: Some(50.0),
            description: Some(format!("point {number}")),
        }
    }

    pub fn with_points(count: u64) -> Self {
        let mut host = Self::start();
        host.points = (1..=count).map(Self::point).collect();
        host
    }

    /// Whether every item of a read names the grant the stand-in holds.
    fn names_grant(&self, items: &[Value]) -> bool {
        items.iter().all(|item| {
            self.grants.iter().any(|grant| item["grant_id"] == *grant)
        })
    }

    fn refused(code: &str, message: &str) -> OpItemOutcome {
        OpItemOutcome::Rejected {
            code: code.to_owned(),
            message: message.to_owned(),
            field_errors: Vec::new(),
        }
    }

    fn answer(request: &OpRequest, outcomes: Vec<OpItemOutcome>) -> OpResponse {
        OpResponse {
            request_id: request.request_id,
            results: outcomes
                .into_iter()
                .enumerate()
                .map(|(index, outcome)| OpItemResult {
                    item_id: index as u32 + 1,
                    outcome,
                })
                .collect(),
            undo_step: None,
        }
    }

    fn values(point: &Point) -> Value {
        json!({
            "/civil/number": point.number,
            "/civil/position": [point.east, point.north, point.elevation],
            "/civil/description": point.description,
        })
    }

    fn list(&self, args: &Value) -> OpItemOutcome {
        let start = args["range"]["cursor"].as_str().and_then(|text| text.parse::<usize>().ok()).unwrap_or(0);
        let objects: Vec<Value> = self
            .points
            .iter()
            .skip(start)
            .take(200)
            .map(|point| json!({"ref": point.handle, "kind": "cogo_point"}))
            .collect();
        let end = start + objects.len();
        let more = self.points.len() > end && !objects.is_empty();
        OpItemOutcome::Applied {
            summary_json: json!({
                "rev": self.rev,
                "objects": objects,
                "total": self.points.len(),
                "truncated": more,
                "cursor": more.then(|| end.to_string()),
            })
            .to_string(),
        }
    }

    /// Answer of one write item after it was found valid. `apply` returns
    /// the removed point's number and the groups it left, for a delete.
    fn write(
        &mut self,
        args: &Value,
        apply: impl FnOnce(&mut Self) -> Option<(u64, Vec<String>)>,
    ) -> OpItemOutcome {
        // Change and delete items name the revision they expect; a create
        // item names none.
        if args["expected_rev"].as_u64().is_some_and(|expected| expected != self.rev) {
            return Self::refused("Conflict", "the drawing moved on");
        }
        let before = self.rev;
        let deleted = apply(self);
        let mut summary = json!({"ref": args["ref"], "kind": "cogo_point", "rev": before + 1});
        if let Some((number, groups)) = deleted {
            summary["number"] = json!(number);
            summary["groups"] = json!(groups.len());
            summary["removed_from_groups"] = json!(groups);
            summary["groups_truncated"] = json!(false);
        }
        OpItemOutcome::Applied {
            summary_json: summary.to_string(),
        }
    }

}

impl Bus for FakeHost {
    fn invoke(&mut self, request: &OpRequest) -> Result<OpResponse, String> {
        let args: Vec<Value> = request
            .items
            .iter()
            .map(|item| serde_json::from_str(&item.args_json).expect("the editor sends JSON"))
            .collect();
        self.write_requests += usize::from(request.undo.is_some());
        self.lists += usize::from(request.op_id == OP_LIST);
        self.gets += usize::from(request.op_id == OP_GET);
        // The drawing moves on before a write is judged.
        if self.moves_before_write && request.undo.is_some() {
            self.rev += 1;
        }
        let outcomes: Vec<OpItemOutcome> = match request.op_id.as_str() {
            ocs_plugin_api::ops::OP_READ_GRANT => {
                // As the host does: a grant the stand-in holds from now on, or
                // a refusal when it gives none. Each grant has an id of its own.
                if !self.gives_grant {
                    vec![Self::refused("ReadBudgetExhausted", "the plugin gets no grant here")]
                } else {
                    self.grants_given += 1;
                    let grant_id = format!("G{}", self.grants_given);
                    self.grant = Some(grant_id.clone());
                    self.grants.push(grant_id.clone());
                    vec![OpItemOutcome::Applied {
                        summary_json: json!({
                            "grant_id": grant_id, "row_cap": 200_000, "byte_cap": 8_388_608,
                            "expires_at_ms": u64::MAX,
                        })
                        .to_string(),
                    }]
                }
            }
            // A read names the grant the stand-in holds for the plugin, or
            // none it holds, is refused as the host refuses it.
            ocs_plugin_api::ops::OP_LIST | ocs_plugin_api::ops::OP_GET if !self.names_grant(&args) => {
                vec![Self::refused("NoReadGrant", "the read names no grant the host holds")]
            }
            OP_LIST => vec![self.list(&args[0])],
            OP_GET => args
                .iter()
                .map(|args| match self.points.iter().find(|point| point.handle == args["handle"].as_str().unwrap_or("")) {
                    Some(point) => OpItemOutcome::Applied {
                        summary_json: json!({"rev": self.rev, "values": Self::values(point)}).to_string(),
                    },
                    None => Self::refused("UnknownHandle", "no such point"),
                })
                .collect(),
            OP_UPDATE => vec![{
                let handle = args[0]["ref"].as_str().unwrap_or("").to_owned();
                let Some(index) = self.points.iter().position(|point| point.handle == handle) else {
                    return Ok(Self::answer(request, vec![Self::refused("UnknownHandle", "no such point")]));
                };
                let writes = args[0]["writes"].as_array().cloned().unwrap_or_default();
                let mut next = self.points[index].clone();
                let mut refusal = None;
                for write in &writes {
                    let path = write["path"].as_str().unwrap_or("");
                    let value = &write["value"];
                    match path {
                        "/civil/number" => {
                            let number = value.as_u64().unwrap_or(0);
                            if self.points.iter().any(|point| point.number == number) {
                                refusal = Some(Self::refused("NumberInUse", &format!("point number {number} already exists in the drawing")));
                            } else {
                                next.number = number;
                            }
                        }
                        "/civil/position" => {
                            let axes = value.as_array().cloned().unwrap_or_default();
                            next.east = axes[0].as_f64().unwrap_or(0.0);
                            next.north = axes[1].as_f64().unwrap_or(0.0);
                            next.elevation = axes[2].as_f64();
                        }
                        "/civil/description" => {
                            next.description = value.as_str().map(str::to_owned);
                        }
                        other => panic!("the editor writes no field {other}"),
                    }
                }
                match refusal {
                    Some(refusal) => refusal,
                    None => self.write(&args[0], |host| {
                            host.points[index] = next.clone();
                            None
                        }),
                }
            }],
            OP_CREATE => vec![{
                let number = self.points.iter().map(|point| point.number).max().unwrap_or(0) + 1;
                let position = args[0]["params"]["/civil/position"].as_array().cloned().unwrap_or_default();
                let mut point = Self::point(number);
                point.east = position[0].as_f64().unwrap_or(0.0);
                point.north = position[1].as_f64().unwrap_or(0.0);
                point.elevation = position[2].as_f64();
                point.description = args[0]["params"]["/civil/description"].as_str().map(str::to_owned);
                let handle = point.handle.clone();
                self.write(&args[0], |host| {
                    host.points.push(point.clone());
                    None
                });
                OpItemOutcome::Applied {
                    summary_json: json!({"ref": handle, "kind": "cogo_point", "rev": self.rev}).to_string(),
                }
            }],
            OP_DELETE => {
                // Every item is judged first; a refused one refuses the request.
                let cascade = args[0]["cascade"].as_bool().unwrap_or(false);
                let mut refusals = Vec::new();
                for args in &args {
                    let handle = args["ref"].as_str().unwrap_or("");
                    let refusal = match self.points.iter().find(|point| point.handle == handle) {
                        None => Self::refused("UnknownHandle", "no such point"),
                        Some(point) => {
                            let listing: Vec<String> = self
                                .groups
                                .iter()
                                .filter(|(_, numbers)| numbers.contains(&point.number))
                                .map(|(name, _)| name.clone())
                                .collect();
                            if !cascade && !listing.is_empty() {
                                Self::refused(
                                    "HasDependents",
                                    &format!(
                                        "{} point group(s) list point {}: {:?}",
                                        listing.len(),
                                        point.number,
                                        listing
                                    ),
                                )
                            } else if self.groups.iter().any(|(_, numbers)| {
                                numbers.len() == 1 && numbers.contains(&point.number)
                            }) {
                                Self::refused("GroupWouldEmpty", "a group would be left without members")
                            } else {
                                OpItemOutcome::Applied {
                                    summary_json: String::new(),
                                }
                            }
                        }
                    };
                    refusals.push((args, refusal));
                }
                if refusals.iter().any(|(_, outcome)| matches!(outcome, OpItemOutcome::Rejected { .. })) {
                    refusals
                        .into_iter()
                        .map(|(_, outcome)| match outcome {
                            OpItemOutcome::Applied { .. } => Self::refused(
                                "RequestNotApplied",
                                "another item of the request was refused",
                            ),
                            other => other,
                        })
                        .collect()
                } else {
                    refusals
                        .into_iter()
                        .map(|(args, _)| {
                            let handle = args["ref"].as_str().unwrap_or("").to_owned();
                            let number = self
                                .points
                                .iter()
                                .find(|point| point.handle == handle)
                                .map(|point| point.number)
                                .unwrap_or(0);
                            self.write(args, |host| {
                                host.points.retain(|other| other.handle != handle);
                                let mut left = Vec::new();
                                for (name, numbers) in &mut host.groups {
                                    if numbers.contains(&number) {
                                        left.push(name.clone());
                                    }
                                    numbers.retain(|other| *other != number);
                                }
                                Some((number, left))
                            })
                        })
                        .collect()
                }
            }
            OP_RESOLVE => {
                // As the host: an entity answers with its handle text and
                // kind; one that is gone or unknown is not answered.
                let handles = args[0]["handles"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let resolved: Vec<Value> = handles
                    .iter()
                    .filter_map(|handle| handle.as_str())
                    .map(|handle| json!({"handle": handle, "kind": self.kind_of(handle)}))
                    // An entity that is gone or unknown names no kind.
                    .filter(|entry| !entry["kind"].is_null())
                    .collect();
                vec![OpItemOutcome::Applied {
                    summary_json: json!({"rev": self.rev, "resolved": resolved}).to_string(),
                }]
            }
            other => return Err(format!("the host does not serve {other}")),
        };
        // A write that applied moves the revision on; a read does not.
        self.rev += u64::from(
            request.undo.is_some()
                && outcomes
                    .iter()
                    .any(|outcome| matches!(outcome, OpItemOutcome::Applied { .. })),
        );
        Ok(Self::answer(request, outcomes))
    }

    /// Load the table's first page again, as the host does for a panel that
    /// it holds; a panel it does not hold is not served.
    fn refresh_table(&mut self, panel_id: &str) -> bool {
        if self.panel.is_none() || panel_id != crate::editor::PANEL_ID {
            return false;
        }
        self.displayed = self.points.iter().take(200).cloned().collect();
        self.loads += 1;
        true
    }

    /// Take the panel when its host-paged table names the grant the stand-in
    /// gave. A new definition registers again and fills the table with the
    /// first page of the points as they are now.
    /// The grant the stand-in gives, as the contract reads one from the
    /// answer of `entity.read_grant@1`.
    fn acquire_grant(&mut self) -> Result<ReadGrant, String> {
        let request = ReadGrant::request(0, 200_000, 8_388_608, 3_600_000).expect("a grant request");
        let answer = self.invoke(&request)?;
        ReadGrant::from_answer(&answer).map_err(|refusal| refusal.text())
    }

    /// The contract's handling of the grant over the stand-in's operations.
    fn read_with_grant(
        &mut self,
        grant: &mut Option<ReadGrant>,
        request: &OpRequest,
    ) -> Result<OpResponse, String> {
        contract_ops::read_with_grant(|request| self.invoke(request), grant, request)
    }

    fn register_panel(&mut self, panel: PanelDef) -> bool {
        let tables: Vec<&DialogControl> = panel
            .controls
            .iter()
            .filter(|control| matches!(control, DialogControl::HostPagedTable { .. }))
            .collect();
        if tables.len() != 1 {
            return false;
        }
        let DialogControl::HostPagedTable { grant_id, .. } = tables[0] else {
            unreachable!()
        };
        if !grant_id.as_deref().is_some_and(|grant| self.grants.iter().any(|held| held == grant)) {
            return false;
        }
        if self.panel.as_ref() == Some(&panel) {
            return true;
        }
        self.panel = Some(panel);
        self.displayed = self.points.iter().take(200).cloned().collect();
        true
    }

    fn update_panel(&mut self, _panel_id: &str, values: Values) -> bool {
        self.panel_text = values
            .get("status")
            .and_then(|value| match value {
                DialogValue::Text(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        true
    }
    /// Show or hide the panel; `None` toggles it.
    fn toggle_panel(&mut self, _panel_id: &str, show: Option<bool>) -> bool {
        self.visible = show.unwrap_or(!self.visible);
        true
    }

    /// Keep the command a test hands the answer of its dialog.
    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
        self.interactive = Some(command);
    }

    fn selection(&mut self) -> Vec<Handle> {
        Vec::new()
    }

}
