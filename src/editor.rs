//! The editor: its state and its flows. The table is a host-paged table of
//! the panel (API 51): the host serves the points and writes the cells of
//! its bound columns itself. The plugin holds the panel, the selected
//! point and the commands that need more than one field.

use crate::bus::{Bus, Values};
use crate::ops::{self, Point, Refusal};
use crate::dialogs;
use ocs_plugin_api::dialog::{
    DialogControl, DialogValue, HostTableColumn, PanelDef, PanelStyle,
};
use ocs_plugin_api::host::Handle;
use ocs_plugin_api::ops::{OpItemOutcome, OpRequest, OpResponse, ReadGrant};
use serde_json::{Value, json};
use std::collections::HashMap;

/// The id of the editor's panel.
pub const PANEL_ID: &str = "civpt.points";
/// The message of an editor that holds no point.
const START_MESSAGE: &str = "Open a drawing, then run CIVPTEDITOR.";
/// The largest point number the host stores.
const MAX_NUMBER: f64 = 2_147_483_647.0;
/// Whether the table shows easting, northing and elevation, as cells the
/// host writes: each reads one element of the point's position and, when
/// it is edited, sets that element.
const SHOW_COORDINATES: bool = true;

/// The editor's state.
/// What the editor holds of one drawing while another one is in front: its
/// grant, its selected point, what it last said, and the revisions it knows.
#[derive(Default)]
pub struct Drawing {
    grant: Option<ReadGrant>,
    selected: Option<(String, u64)>,
    message: String,
    rev: u64,
    table_rev: u64,
    last_selection: Option<u64>,
}

#[derive(Default)]
pub struct State {
    /// The read grant of the drawing (API 52); every read and the panel
    /// name it.
    grant: Option<ReadGrant>,
    /// The selected point: its handle text and its number.
    selected: Option<(String, u64)>,
    /// The last message.
    message: String,
    /// The revision a write expects; it is read before each write.
    rev: u64,
    /// The drawing and the grant the host holds the panel for: a drawing's
    /// grant serves its pages, so a panel registered for one drawing is not
    /// registered for the next one in front.
    registered: Option<(Option<u64>, String)>,
    /// The tab and revision of the last selection digest handled.
    last_selection: Option<u64>,
    /// The tab of the drawing the editor works on; `None` until the host
    /// named one.
    tab: Option<u64>,
    /// The revision the table was last loaded at.
    table_rev: u64,
    /// What the host told the editor, the newest first; at most eight lines.
    notes: Vec<String>,
    request_id: u64,
}

impl State {
    pub fn new() -> Self {
        Self {
            message: START_MESSAGE.to_owned(),
            ..Self::default()
        }
    }

    /// Keep a line about what the host told the editor; the newest eight stay.
    fn note(&mut self, text: String) {
        self.notes.insert(0, text);
        self.notes.truncate(8);
    }

    fn next_id(&mut self) -> u64 {
        self.request_id += 1;
        self.request_id
    }

    /// What the `civpt_state` tool answers: the state and the points of
    /// the first page (at most 200), read from the host.
    pub fn report(&mut self, bus: &mut dyn Bus) -> Value {
        let rows = match self.page(bus, None) {
            Ok((points, _, _)) => points.iter().map(ops::point_json).collect::<Vec<_>>(),
            Err(text) => {
                self.say(bus, &text);
                Vec::new()
            }
        };
        json!({
            "message": self.message,
            "selected": self.selected,
            "tab": self.tab,
            "notes": self.notes,
            "drawing selection": bus.selection(),
            "rows": rows,
        })
    }

    // ---- the panel -----------------------------------------------------

    /// The tab of the drawing in front; `None` until the host named one.
    pub fn front(&self) -> Option<u64> {
        self.tab
    }

    /// Put away what the editor holds of the drawing in front, for the
    /// drawing to be worked on again later.
    pub fn leave(&mut self) -> Drawing {
        Drawing {
            grant: self.grant.take(),
            selected: self.selected.take(),
            message: std::mem::take(&mut self.message),
            rev: std::mem::take(&mut self.rev),
            table_rev: std::mem::take(&mut self.table_rev),
            last_selection: self.last_selection.take(),
        }
    }

    /// Hold what was put away for the drawing of tab `tab` (nothing when that
    /// is `None`), and make it the drawing in front.
    pub fn enter(&mut self, tab: u64, drawing: Drawing) {
        let Drawing { grant, selected, message, rev, table_rev, last_selection } = drawing;
        self.tab = Some(tab);
        self.grant = grant;
        self.selected = selected;
        self.message = if message.is_empty() { START_MESSAGE.to_owned() } else { message };
        self.rev = rev;
        self.table_rev = table_rev;
        self.last_selection = last_selection;
    }

    /// Make the drawing of tab `tab` the drawing in front: what is held of
    /// the drawing in front is put away among `held`, and what was put away
    /// for this drawing comes back. Answers whether the drawing in front
    /// changed.
    pub fn swap(&mut self, tab: u64, held: &mut HashMap<u64, Drawing>) -> bool {
        if self.tab == Some(tab) {
            return false;
        }
        let left = self.tab.take();
        let drawing = self.leave();
        if let Some(left) = left {
            held.insert(left, drawing);
        }
        let drawing = held.remove(&tab).unwrap_or_default();
        self.enter(tab, drawing);
        true
    }

    /// What the panel's status shows: the message of the drawing in front.
    pub fn show(&mut self, bus: &mut dyn Bus) {
        if self.registered.is_none() {
            return;
        }
        let text = DialogValue::Text(self.message.clone());
        bus.update_panel(PANEL_ID, HashMap::from([("status".to_owned(), text)]));
    }

    /// The panel: its texts, its buttons and the table of the points.
    fn panel(&self, grant: &str) -> PanelDef {
        let mut columns = vec![
            // The row key of an object list is the object's handle text.
            column("handle", "Handle", "ref", "text", None),
            column("number", "Number", "/civil/number", "number", Some("/civil/number")),
            column("description", "Description", "/civil/description", "text", Some("/civil/description")),
        ];
        if SHOW_COORDINATES {
            for (index, (id, label)) in [("easting", "Easting (X)"), ("northing", "Northing (Y)"), ("elevation", "Elevation (Z)")].iter().enumerate() {
                // A coordinate cell reads one element of the position and
                // writes it: the host sets the element that was edited.
                let mut coordinate = column(id, label, "", "number", Some("/civil/position"));
                coordinate.read = Some("/civil/position".to_owned());
                coordinate.index = Some(index as u32);
                columns.insert(index, coordinate);
            }
        }
        let table = DialogControl::HostPagedTable {
            id: "points".to_owned(),
            label: None,
            op: ocs_plugin_api::ops::OP_LIST.to_owned(),
            args_json: json!({"kind": "cogo_point", "range": {"limit": 200}}).to_string(),
            columns,
            key_column: "handle".to_owned(),
            tree: false,
            grant_id: Some(grant.to_owned()),
            child: None,
        };
        let button = |id: &str, label: &str, command: &str| DialogControl::Button {
            id: id.to_owned(),
            label: label.to_owned(),
            action: Some(command.to_owned()),
            align_h: None,
            width: None,
        };
        PanelDef::new(PANEL_ID, "COGO Points")
            .with_style(PanelStyle::Form)
            .with_width(640.0)
            .with_control(label("status", ""))
            .with_control(button("refresh", "Refresh", "CIVPT_REFRESH"))
            .with_control(button("new", "New point", "CIVPT_NEW"))
            .with_control(button("edit", "Edit point", "CIVPT_EDIT"))
            .with_control(button("delete", "Delete point", "CIVPT_DELETE"))
            .with_control(button("delete_many", "Delete several", "CIVPT_DELETE_MULTI"))
            .with_control(DialogControl::InfoText {
                text: "Click a handle to select a point, or double-click a point in the drawing. Edits in the table are written by the host.".to_owned(),
                align_h: None,
            })
            .with_control(table)
    }

    /// Make sure the host holds the panel for the drawing's grant. A panel
    /// the host holds for another grant (another drawing, a grant that
    /// expired) is registered again.
    fn ensure_panel(&mut self, bus: &mut dyn Bus) -> bool {
        if self.grant.is_none() {
            match bus.acquire_grant() {
                Ok(grant) => self.grant = Some(grant),
                Err(text) => {
                    self.note(format!("the host gave no read grant: {text}"));
                    self.say(bus, "The host gave no read grant. Open a drawing, then press Refresh.");
                    return false;
                }
            }
        }
        let grant = self.grant.clone().expect("a grant is held");
        if self.registered == Some((self.tab, grant.grant_id.clone())) {
            return true;
        }
        if bus.register_panel(self.panel(&grant.grant_id)) {
            self.registered = Some((self.tab, grant.grant_id));
            // The registration loads the table: it shows the drawing's
            // revision now.
            self.table_rev = self.drawing_revision(bus).unwrap_or(self.table_rev);
            true
        } else {
            self.say(bus, "The host did not take the panel. Press Refresh.");
            false
        }
    }

    /// Load the table's first page again; it then shows the revision of the
    /// editor's last read. The panel stays registered as it is: the host
    /// serves the table, so the host loads it again when asked.
    fn reload(&mut self, bus: &mut dyn Bus) {
        if self.ensure_panel(bus) {
            bus.refresh_table(PANEL_ID);
        }
        self.table_rev = self.rev;
    }

    /// Show a message in the panel.
    fn say(&mut self, bus: &mut dyn Bus, text: &str) {
        self.message = text.chars().take(300).collect();
        self.show(bus);
    }

    /// Show a refusal.
    fn refused(&mut self, bus: &mut dyn Bus, refusal: &Refusal) {
        self.say(bus, &refusal_text(refusal));
    }

    // ---- reading -------------------------------------------------------

    /// Send a request; `Err` is the host's reason for not running the frame.
    fn send(&mut self, bus: &mut dyn Bus, request: &OpRequest) -> Result<OpResponse, String> {
        bus.invoke(request)
    }

    /// Send a read. It names the drawing's read grant; the host's handling of
    /// the grant (acquiring one, renewing one it refused) is the contract's.
    fn read(&mut self, bus: &mut dyn Bus, request: OpRequest) -> Result<OpResponse, String> {
        let answer = bus.read_with_grant(&mut self.grant, &request);
        if let Err(text) = &answer {
            self.note(format!("the read did not run: {text}"));
        }
        answer
    }

    /// One page of the points: its points, the total and the cursor of the
    /// next page.
    fn page(&mut self, bus: &mut dyn Bus, cursor: Option<&str>) -> Result<(Vec<Point>, u64, Option<String>), String> {
        let list = ops::list_points(self.next_id(), cursor)?;
        let listed = self.read(bus, list)?;
        let (handles, total, next, rev) = ops::read_list(&listed).map_err(|refusal| refusal.text())?;
        self.rev = rev;
        if handles.is_empty() {
            return Ok((Vec::new(), total, next));
        }
        let get = ops::get_points(self.next_id(), &handles, None)?;
        let read = self.read(bus, get)?;
        if let Some(refusal) = &read.first_refusal() {
            return Err(refusal.text());
        }
        let (points, rev) = ops::read_points(&read, &handles).map_err(|refusal| refusal.text())?;
        self.rev = rev;
        Ok((points, total, next))
    }

    /// Read one point; the revision is the one the answer names.
    fn point(&mut self, bus: &mut dyn Bus, handle: &str) -> Result<Point, String> {
        let request = ops::get_points(self.next_id(), std::slice::from_ref(&handle.to_owned()), None)?;
        let answer = self.read(bus, request)?;
        if let Some(refusal) = &answer.first_refusal() {
            self.note(format!("the host refused to read the point {handle}: {}", refusal.code));
            return Err(refusal.text());
        }
        let (mut points, rev) =
            ops::read_points(&answer, &[handle.to_owned()]).map_err(|refusal| refusal.text())?;
        self.rev = rev;
        self.note(format!("point {handle} read"));
        points.pop().ok_or_else(|| "the host did not answer the point".to_owned())
    }

    /// The point of a number, wherever in the drawing it is.
    fn point_of_number(&mut self, bus: &mut dyn Bus, number: u64) -> Result<Point, String> {
        let mut points = self.points_of_numbers(bus, &[number])?;
        points
            .pop()
            .ok_or_else(|| format!("Point {number} is not in the drawing."))
    }

    /// The points of numbers, wherever in the drawing they are. The pages of
    /// the drawing are walked once for all of them: each page costs a list
    /// and a read of its points, so looking the numbers up one by one would
    /// walk the drawing again for each.
    fn points_of_numbers(&mut self, bus: &mut dyn Bus, numbers: &[u64]) -> Result<Vec<Point>, String> {
        let wanted: Vec<u64> = numbers.to_vec();
        let mut found = Vec::new();
        let mut cursor = None;
        for _ in 0..1_000 {
            let (points, _, next) = self.page(bus, cursor.as_deref())?;
            found.extend(points.into_iter().filter(|point| wanted.contains(&point.number)));
            if found.len() == wanted.len() {
                return Ok(found);
            }
            match next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        let missing: Vec<String> = wanted
            .iter()
            .filter(|number| !found.iter().any(|point| point.number == **number))
            .map(u64::to_string)
            .collect();
        if !missing.is_empty() {
            return Err(format!("Point {} is not in the drawing.", missing.join(", ")));
        }
        Ok(found)
    }

    fn select(&mut self, bus: &mut dyn Bus, point: &Point) {
        self.selected = Some((point.handle.clone(), point.number));
        let elevation = match point.elevation {
            Some(z) => format!("elevation {z:.3}"),
            None => "no elevation".to_owned(),
        };
        self.say(
            bus,
            &format!(
                "Point {} selected: easting {:.3}, northing {:.3}, {}.",
                point.number, point.east, point.north, elevation
            ),
        );
    }

    // ---- commands ------------------------------------------------------

    /// Run a command line (the name, then its words). Answer whether the
    /// command is one of the editor's.
    pub fn run(&mut self, bus: &mut dyn Bus, line: &str) -> bool {
        let words = words(line);
        if words.is_empty() {
            return false;
        }
        let args = &words[1..];
        match words[0].to_ascii_uppercase().as_str() {
            "CIVPTEDITOR" => {
                bus.toggle_panel(PANEL_ID, None);
                self.ensure_panel(bus);
            }
            "CIVPT_REFRESH" => {
                self.grant = None;
                self.reload(bus);
            }
            "CIVPT_NEW" => self.new_command(bus, args),
            "CIVPT_EDIT" => self.edit_command(bus, args),
            "CIVPT_DELETE" => self.delete_command(bus, args),
            "CIVPT_DELETE_MULTI" => self.delete_many_command(bus),
            _ => return false,
        }
        true
    }

    /// Run a command with the typed answers of its dialog beside it (the
    /// `Run` step of one of the editor's commands): the commands a dialog
    /// answers. The values are read as they are; a value that cannot be used
    /// is refused here, where the reason is shown.
    pub fn run_values(
        &mut self,
        bus: &mut dyn Bus,
        command: &str,
        values: &HashMap<String, DialogValue>,
    ) -> bool {
        match command.to_ascii_uppercase().as_str() {
            "CIVPT_NEW" => {
                let (Some(east), Some(north)) = (field_number(values, "east"), field_number(values, "north")) else {
                    self.say(bus, "A point needs an easting and a northing.");
                    return true;
                };
                let elevation = flag(values, "has_z")
                    .then(|| field_number(values, "elevation"))
                    .flatten();
                self.create(bus, east, north, elevation, &text(values, "description"));
            }
            "CIVPT_EDIT" => {
                let (chosen, east, north) = (
                    field_number(values, "number"),
                    field_number(values, "east"),
                    field_number(values, "north"),
                );
                let (Some(number), Some(east), Some(north)) = (chosen, east, north) else {
                    self.say(bus, "The number and the coordinates must be numbers.");
                    return true;
                };
                if number.fract() != 0.0 || !(1.0..=MAX_NUMBER).contains(&number) {
                    self.say(bus, &format!("The number must be a whole number from 1 to {MAX_NUMBER}."));
                    return true;
                }
                let elevation = flag(values, "has_z")
                    .then(|| field_number(values, "elevation"))
                    .flatten();
                let edit = Edit {
                    number,
                    east,
                    north,
                    elevation,
                    description: text(values, "description"),
                };
                match self.point_of_number(bus, number as u64) {
                    Ok(point) => self.change(bus, &point, &edit),
                    Err(text) => self.say(bus, &text),
                }
            }
            "CIVPT_DELETE_MULTI" => {
                let numbers: Vec<String> = number_words(&text(values, "numbers"));
                self.delete_numbers(bus, &numbers);
            }
            _ => return false,
        }
        true
    }

    /// A panel action of the host. A click on the key cell of a row gives
    /// the action `select`, a double-click on it `activate`; either carries
    /// the reference and the kind of the row's object, and a row that is a
    /// point becomes the selected one.
    pub fn panel_action(
        &mut self,
        bus: &mut dyn Bus,
        action: &str,
        fields: Values,
    ) {
        if action != "select" && action != "activate" {
            return;
        }
        let (Some(DialogValue::Text(reference)), Some(DialogValue::Text(kind))) =
            (fields.get("ref"), fields.get("kind"))
        else {
            return;
        };
        self.note(format!("the action {action} names the row {reference}, a {kind}"));
        if kind != "cogo_point" {
            self.say(bus, &format!("The row is not a point (its kind is {kind})."));
            return;
        }
        match self.point(bus, reference) {
            Ok(point) => self.select(bus, &point),
            Err(text) => self.say(bus, &text),
        }
    }

    /// An entity was activated in the drawing by a double-click. A COGO
    /// point is selected and the editor opens on it; an entity of another
    /// kind changes nothing. The double-click asks for the editor: the
    /// point is read and the document is not written.
    pub fn entity_activated(&mut self, bus: &mut dyn Bus, handle: Handle, kind: &str) {
        if kind != "cogo_point" {
            return;
        }
        bus.toggle_panel(PANEL_ID, Some(true));
        if !self.ensure_panel(bus) {
            return;
        }
        let reference = format!("{handle:X}");
        self.note(format!("the point {reference} was double-clicked"));
        match self.point(bus, &reference) {
            Ok(point) => self.select(bus, &point),
            Err(text) => self.say(bus, &text),
        }
    }

    /// The point a command works on: the selected one, or the one of the
    /// number the command names.
    fn target(&mut self, bus: &mut dyn Bus, number: Option<&String>) -> Result<Point, String> {
        match number {
            None => match self.selected.clone() {
                Some((handle, _)) => self.point(bus, &handle),
                None => Err("Select a point first (double-click its handle), or name its number.".to_owned()),
            },
            Some(text) => {
                let number = parse_number(text)
                    .ok_or_else(|| format!("{text:?} is not a point number."))?;
                self.point_of_number(bus, number as u64)
            }
        }
    }

    /// Edit a point. `CIVPT_EDIT <number> key=value ...` is the script form;
    /// `CIVPT_EDIT` alone shows the dialog of the selected point. The dialog
    /// is shown by an interactive command of the host; its answer comes back
    /// as a command line of the script form (see `dialogs`).
    fn edit_command(&mut self, bus: &mut dyn Bus, args: &[String]) {
        let point = match self.target(bus, args.first()) {
            Ok(point) => point,
            Err(text) => return self.say(bus, &text),
        };
        // With a `key=value` word after the number it is the script form;
        // otherwise the dialog.
        if args.len() <= 1 {
            bus.start_interactive(Box::new(dialogs::EditPoint::new(
                point.number,
                point.east,
                point.north,
                point.elevation,
                point.description.as_deref().unwrap_or_default(),
            )));
            return;
        }
        let edit = match script_edit(&point, &args[1..]) {
            Ok((_, edit)) => edit,
            Err(text) => return self.say(bus, &text),
        };
        self.change(bus, &point, &edit);
    }

    /// Send the changed fields of an edit as one update, then read the point
    /// back and show what changed.
    fn change(&mut self, bus: &mut dyn Bus, point: &Point, edit: &Edit) {
        match self.apply_edit(bus, point, edit) {
            Ok(point) => {
                let number = point.number;
                self.select(bus, &point);
                self.say(bus, &format!("Point {number} changed."));
                self.reload(bus);
            }
            Err(text) => self.say(bus, &text),
        }
    }

    /// Send the changed fields of an edit as one update, then read the
    /// point back.
    fn apply_edit(&mut self, bus: &mut dyn Bus, point: &Point, edit: &Edit) -> Result<Point, String> {
        check_edit(edit)?;
        let writes = edit_writes(point, edit)?;
        let request = ops::update_point(self.next_id(), &point.handle, self.rev, writes)?;
        self.write(bus, &request, &point.handle)
    }

    /// Send a write for one point; then read it back with the revision the
    /// answer names.
    fn write(&mut self, bus: &mut dyn Bus, request: &OpRequest, handle: &str) -> Result<Point, String> {
        let answer = self.send(bus, request)?;
        if let Some(refusal) = &answer.first_refusal() {
            return Err(refusal_text(&refusal));
        }
        self.rev = summary_revision(&answer).unwrap_or(self.rev);
        self.point(bus, handle)
    }

    // ---- create --------------------------------------------------------

    /// Create a point. `CIVPT_NEW <east>,<north>[,<elevation>] [<description>]`
    /// is the script form; `CIVPT_NEW` alone shows the dialog. The dialog is
    /// shown by an interactive command of the host; its answer comes back as
    /// a command line of the script form (see `dialogs`).
    fn new_command(&mut self, bus: &mut dyn Bus, args: &[String]) {
        let Some(position) = args.first() else {
            bus.start_interactive(Box::new(dialogs::NewPoint));
            return;
        };
        let values = parse_position(position)
            .map(|(east, north, elevation)| (east, north, elevation, args[1..].join(" ")));
        let (east, north, elevation, description) = match values {
            Ok(values) => values,
            Err(text) => return self.say(bus, &text),
        };
        self.create(bus, east, north, elevation, &description);
    }

    /// Make a point with the values; the host assigns its number.
    fn create(&mut self, bus: &mut dyn Bus, east: f64, north: f64, elevation: Option<f64>, description: &str) {
        if !(east.is_finite() && north.is_finite() && elevation.is_none_or(f64::is_finite)) {
            return self.say(bus, "A point needs numbers as easting and northing.");
        }
        let request = match ops::create_point(self.next_id(), east, north, elevation, Some(description)) {
            Ok(request) => request,
            Err(text) => return self.say(bus, &text),
        };
        let answer = match self.send(bus, &request) {
            Ok(answer) => answer,
            Err(text) => return self.say(bus, &text),
        };
        if let Some(refusal) = &answer.first_refusal() {
            return self.refused(bus, &refusal);
        }
        let handle = created_handle(&answer);
        match handle.and_then(|handle| self.point(bus, &handle).ok()) {
            Some(point) => {
                self.select(bus, &point);
                let number = point.number;
                self.say(bus, &format!("Point {number} created. It is at the end of the table."));
                self.reload(bus);
            }
            None => self.say(bus, "The host did not name the new point. Press Refresh."),
        }
    }

    // ---- delete --------------------------------------------------------

    /// Delete points: the numbers of `CIVPT_DELETE <number> ... [CASCADE]`,
    /// else the selected point.
    fn delete_command(&mut self, bus: &mut dyn Bus, args: &[String]) {
        if args.is_empty() {
            match self.selected.clone() {
                Some((handle, _)) => self.delete(bus, &[handle], false),
                None => self.say(bus, "Select a point first (double-click its handle), or name its number."),
            }
            return;
        }
        self.delete_numbers(bus, args);
    }

    /// Ask for the points to delete in a dialog. The dialog is shown by an
    /// interactive command of the host; its answer comes back as the
    /// command `CIVPT_DELETE <number> ...`.
    fn delete_many_command(&mut self, bus: &mut dyn Bus) {
        bus.start_interactive(Box::new(dialogs::DeleteSeveral));
    }

    /// Delete the points of numbers (they may be on any page). The word
    /// `CASCADE` as the last one asks to remove the points from the point
    /// groups that list them.
    fn delete_numbers(&mut self, bus: &mut dyn Bus, words: &[String]) {
        let cascade = words.last().is_some_and(|word| word.eq_ignore_ascii_case("cascade"));
        let numbers = if cascade {
            &words[..words.len() - 1]
        } else {
            words
        };
        let mut wanted = Vec::new();
        for word in numbers {
            let Some(number) = parse_number(word) else {
                return self.say(bus, &format!("{word:?} is not a point number."));
            };
            wanted.push(number as u64);
        }
        match self.points_of_numbers(bus, &wanted) {
            Ok(points) => {
                let handles: Vec<String> = points.iter().map(|point| point.handle.clone()).collect();
                self.delete(bus, &handles, cascade);
            }
            Err(text) => self.say(bus, &text),
        }
    }

    /// Delete the points. When a point group lists one of them, the host
    /// refuses: the points are removed from the groups and deleted only when
    /// the cascade was named.
    fn delete(&mut self, bus: &mut dyn Bus, handles: &[String], cascade: bool) {
        // All the points are read in one request; the points of a long list
        // are read 256 at a time, as one request takes.
        let mut items = Vec::new();
        for part in handles.chunks(256) {
            let request = match ops::get_points(self.next_id(), part, None) {
                Ok(request) => request,
                Err(text) => return self.say(bus, &text),
            };
            let answer = match self.read(bus, request) {
                Ok(answer) => answer,
                Err(text) => return self.say(bus, &text),
            };
            if let Some(refusal) = &answer.first_refusal() {
                return self.say(bus, &refusal.text());
            }
            let points = match ops::read_points(&answer, part).map_err(|refusal| refusal.text()) {
                Ok((points, _)) => points,
                Err(text) => return self.say(bus, &text),
            };
            for handle in part {
                if points.iter().any(|point| &point.handle == handle) {
                    items.push((handle.clone(), self.rev));
                } else {
                    return self.say(bus, &format!("The host did not answer the point {handle}."));
                }
            }
        }
        let request = match ops::delete_points(self.next_id(), &items, cascade) {
            Ok(request) => request,
            Err(text) => return self.say(bus, &text),
        };
        let answer = match self.send(bus, &request) {
            Ok(answer) => answer,
            Err(text) => return self.say(bus, &text),
        };
        if let Some(refusal) = &answer.first_refusal() {
            if refusal.code == "HasDependents" {
                return self.say(
                    bus,
                    &format!(
                        "Not deleted. {}. Name CASCADE after the numbers to remove the point \
                         from the point groups and delete it.",
                        refusal.message
                    ),
                );
            }
            self.refused(bus, &refusal);
            self.reload(bus);
            return;
        }
        let deleted = answer
            .results
            .iter()
            .filter(|result| matches!(result.outcome, OpItemOutcome::Applied { .. }))
            .count();
        let groups = ops::read_deleted(&answer)
            .map(|(items, _)| items.iter().filter(|item| !item.groups.is_empty()).count())
            .unwrap_or(0);
        let mut text = format!("Deleted {deleted} point(s).");
        if groups > 0 {
            text.push_str(&format!(" Removed from {groups} point group(s)."));
        }
        // A delete reads nothing back; its answer names the revision.
        self.rev = summary_revision(&answer).unwrap_or(self.rev);
        self.selected = None;
        self.say(bus, &text);
        self.reload(bus);
    }

    // ---- notifications of the host -------------------------------------

    /// A drawing was opened in the tab in front: the editor holds nothing of
    /// the document before (the host replaced it) and its panel is registered
    /// for the grant of the new one.
    pub fn document_opened(&mut self, bus: &mut dyn Bus) {
        self.hold_nothing();
        self.ensure_panel(bus);
    }

    /// The drawing in front was closed: the editor holds nothing of it, and
    /// its panel is registered for another drawing's grant, or none.
    pub fn tab_closed(&mut self, bus: &mut dyn Bus) {
        self.tab = None;
        self.hold_nothing();
        self.ensure_panel(bus);
    }

    /// Hold nothing of the drawing in front: its selected point, its grant
    /// and the panel registered for it.
    fn hold_nothing(&mut self) {
        self.selected = None;
        self.message = START_MESSAGE.to_owned();
        self.last_selection = None;
        self.grant = None;
        self.registered = None;
    }

    /// The drawing in front changed. The table is loaded again when a point
    /// may have changed (see [`Self::points_changed`]), and a selected point
    /// that was removed is no longer the selected one. The host also tells
    /// of the write this editor made itself: the table shows that revision
    /// already, and nothing is loaded again.
    pub fn document_changed(
        &mut self,
        bus: &mut dyn Bus,
        added: &[Handle],
        modified: &[Handle],
        deleted: &[Handle],
        full_refresh: bool,
    ) {
        let changed = self.points_changed(bus, added, modified, deleted, full_refresh);
        self.note(format!(
            "{} added, {} changed, {} removed: {}",
            added.len(),
            modified.len(),
            deleted.len(),
            if changed {
                "a point may have changed; the table is loaded again"
            } else {
                "no point changed"
            }
        ));
        if !changed {
            return;
        }
        let removed = self.selected.as_ref().is_some_and(|(selected, _)| {
            deleted
                .iter()
                .any(|deleted| format!("{deleted:X}") == selected.as_str())
        });
        if removed {
            self.selected = None;
            self.message = START_MESSAGE.to_owned();
        }
        self.reload(bus);
    }

    /// Whether a change of the drawing may change a point the table shows.
    /// Entities that were added or changed are resolved, which spends no
    /// read budget: when none of them is a point, the table is as it was. A
    /// removed point cannot be resolved, and more entities than one resolve
    /// item takes cannot either: then, and when a point is among them, the
    /// revision of the drawing is read, one row. A revision other than the
    /// one the table shows means the table is loaded again.
    fn points_changed(
        &mut self,
        bus: &mut dyn Bus,
        added: &[Handle],
        modified: &[Handle],
        deleted: &[Handle],
        full_refresh: bool,
    ) -> bool {
        let touched: Vec<Handle> = added.iter().chain(modified).cloned().collect();
        if !full_refresh && deleted.is_empty() {
            if touched.is_empty() {
                return false;
            }
            if let Ok(request) = ops::resolve(self.next_id(), &touched) {
                let Ok(answer) = self.send(bus, &request) else {
                    return true;
                };
                let Ok((points, _)) = ops::read_resolved(&answer) else {
                    return true;
                };
                if points.is_empty() {
                    return false;
                }
            }
        }
        self.revision_moved(bus)
    }

    /// The revision the drawing is at now, read with a resolve, which needs
    /// no read grant: the null handle names no object and the answer names
    /// the revision. `None` when the host did not answer.
    fn drawing_revision(&mut self, bus: &mut dyn Bus) -> Option<u64> {
        let request = ops::revision(self.next_id()).ok()?;
        let answer = self.send(bus, &request).ok()?;
        let (_, revision) = ops::read_resolved(&answer).ok()?;
        self.rev = revision;
        self.note(format!(
            "the drawing is at revision {revision}; the table shows {}",
            self.table_rev
        ));
        Some(revision)
    }

    /// Whether the drawing moved on since the table was loaded at its
    /// revision. A revision the host does not answer leaves the question
    /// open: the table is loaded again.
    fn revision_moved(&mut self, bus: &mut dyn Bus) -> bool {
        match self.drawing_revision(bus) {
            Some(revision) => revision != self.table_rev,
            None => true,
        }
    }

    /// The drawing is in front (the plugin loaded, or the host announced that
    /// the drawing came in front): the panel is registered for its grant,
    /// its status shows, and its table is loaded again when the drawing moved
    /// on since the table was loaded.
    pub fn in_front(&mut self, bus: &mut dyn Bus) {
        self.ensure_panel(bus);
        self.show(bus);
        if self.registered.is_some() && self.revision_moved(bus) {
            self.reload(bus);
        }
    }

    /// The selection of the drawing changed: select the point when the
    /// selection holds exactly one COGO point.
    pub fn selection_changed(&mut self, bus: &mut dyn Bus, revision: u64, count: u64) {
        if self.last_selection == Some(revision) {
            return;
        }
        self.last_selection = Some(revision);
        if count == 0 {
            return;
        }
        let selected = bus.selection();
        self.note(format!(
            "the selection holds {} handle(s): {selected:?}",
            selected.len()
        ));
        if selected.is_empty() {
            return;
        }
        let request = match ops::resolve(self.next_id(), &selected) {
            Ok(request) => request,
            Err(text) => return self.say(bus, &text),
        };
        let answer = match self.send(bus, &request) {
            Ok(answer) => answer,
            Err(text) => return self.say(bus, &text),
        };
        let (handles, _) = match ops::read_resolved(&answer) {
            Ok(found) => found,
            Err(refusal) => return self.refused(bus, &refusal),
        };
        if handles.len() != 1 {
            return self.say(
                bus,
                &format!("{} COGO points are selected. Double-click the handle of one to select it.", handles.len()),
            );
        }
        match self.point(bus, &handles[0]) {
            Ok(point) => self.select(bus, &point),
            Err(text) => self.say(bus, &text),
        }
    }
}

/// A number a dialog's control holds; `None` when it holds no number.
fn field_number(values: &HashMap<String, DialogValue>, id: &str) -> Option<f64> {
    match values.get(id) {
        Some(DialogValue::Number(number)) if number.is_finite() => Some(*number),
        _ => None,
    }
}

/// A check box of a dialog: a missing value is unchecked.
fn flag(values: &HashMap<String, DialogValue>, id: &str) -> bool {
    matches!(values.get(id), Some(DialogValue::Bool(true)))
}

/// A text a dialog's control holds; a control without text gives an empty
/// text.
fn text(values: &HashMap<String, DialogValue>, id: &str) -> String {
    match values.get(id) {
        Some(DialogValue::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

/// The numbers of a text of a dialog, separated by spaces or commas.
fn number_words(text: &str) -> Vec<String> {
    text.split([',', ' '])
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The words of a command line: a part in double quotes is one word and
/// loses its quotes, so a text with spaces is one word.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in line.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            _ if character.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            _ => {
                word.push(character);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

// ---- values that change a point ---------------------------------------

/// The values an edit sets.
#[derive(Clone, Debug, PartialEq)]
struct Edit {
    number: f64,
    east: f64,
    north: f64,
    elevation: Option<f64>,
    description: String,
}

/// The text a refusal shows.
fn refusal_text(refusal: &Refusal) -> String {
    if refusal.code == "Conflict" {
        "The drawing changed. Press Refresh, then try again.".to_owned()
    } else {
        refusal.text()
    }
}

/// The `set` writes of an edit: the fields that changed. `Err` when no field
/// changed.
fn edit_writes(row: &Point, edit: &Edit) -> Result<Vec<Value>, String> {
    let mut writes = Vec::new();
    if edit.number != row.number as f64 {
        writes.push(ops::set("/civil/number", json!(edit.number as u64)));
    }
    if edit.east != row.east || edit.north != row.north || edit.elevation != row.elevation {
        writes.push(ops::set(
            "/civil/position",
            ops::position_value(edit.east, edit.north, edit.elevation),
        ));
    }
    let description = edit.description.trim();
    if description != row.description.as_deref().unwrap_or("") {
        let value = if description.is_empty() {
            Value::Null
        } else {
            json!(description)
        };
        writes.push(ops::set("/civil/description", value));
    }
    if writes.is_empty() {
        Err("Nothing to change: the values are the stored ones.".to_owned())
    } else {
        Ok(writes)
    }
}

/// Check the values of an edit; they are checked again by the host.
fn check_edit(edit: &Edit) -> Result<(), String> {
    if edit.number.fract() != 0.0 || !(1.0..=MAX_NUMBER).contains(&edit.number) {
        return Err(format!(
            "The number must be a whole number from 1 to {MAX_NUMBER}."
        ));
    }
    if !edit.east.is_finite()
        || !edit.north.is_finite()
        || edit
            .elevation
            .is_some_and(|elevation| !elevation.is_finite())
    {
        return Err("The coordinates must be numbers.".to_owned());
    }
    Ok(())
}

/// The script form of an edit: the words `key=value` after the number.
fn script_edit(row: &Point, changes: &[String]) -> Result<(Point, Edit), String> {
    let mut edit = Edit {
        number: row.number as f64,
        east: row.east,
        north: row.north,
        elevation: row.elevation,
        description: row.description.clone().unwrap_or_default(),
    };
    for word in changes {
        let Some((key, value)) = word.split_once('=') else {
            return Err(format!("Write a change as key=value, not {word:?}."));
        };
        let bad = || format!("Bad value for {key}: {value:?}.");
        match key.to_ascii_lowercase().as_str() {
            "number" => edit.number = value.parse().map_err(|_| bad())?,
            "x" | "east" => edit.east = value.parse().map_err(|_| bad())?,
            "y" | "north" => edit.north = value.parse().map_err(|_| bad())?,
            "z" | "elevation" => {
                edit.elevation = if value == "none" {
                    None
                } else {
                    Some(value.parse().map_err(|_| bad())?)
                }
            }
            "desc" | "description" => edit.description = value.to_owned(),
            _ => {
                return Err(format!(
                    "Unknown field {key:?}; the fields are number, x, y, z and desc."
                ))
            }
        }
    }
    Ok((row.clone(), edit))
}

/// A whole number written on the command line.
fn parse_number(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && number.fract() == 0.0)
}

/// A position of the script form: `east,north` or `east,north,elevation`;
/// an empty elevation or `none` means no elevation.
fn parse_position(text: &str) -> Result<(f64, f64, Option<f64>), String> {
    let bad = || format!("Write the position as east,north[,elevation], not {text:?}.");
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if !(2..=3).contains(&parts.len()) {
        return Err(bad());
    }
    let number = |text: &str| text.parse::<f64>().ok().filter(|value| value.is_finite());
    let (Some(east), Some(north)) = (number(parts[0]), number(parts[1])) else {
        return Err(bad());
    };
    let elevation = match parts.get(2) {
        None => None,
        Some(text) if text.is_empty() || *text == "none" => None,
        Some(text) => Some(number(text).ok_or_else(bad)?),
    };
    Ok((east, north, elevation))
}

/// One label of the panel.
fn label(id: &str, text: &str) -> DialogControl {
    DialogControl::Label {
        id: id.to_owned(),
        text: text.to_owned(),
        align_h: None,
    }
}

/// One column of the table. `write` names the field a committed edit of
/// the column writes; the host writes it.
fn column(id: &str, text: &str, path: &str, format: &str, write: Option<&str>) -> HostTableColumn {
    HostTableColumn {
        id: id.to_owned(),
        label: text.to_owned(),
        path: path.to_owned(),
        format: format.to_owned(),
        write: write.map(str::to_owned),
        ..Default::default()
    }
}

/// The revision of an answer, as its applied items name it.
fn summary_revision(answer: &OpResponse) -> Option<u64> {
    answer.results.iter().find_map(|result| match &result.outcome {
        OpItemOutcome::Applied { summary_json } => {
            let summary: Value = serde_json::from_str(summary_json).ok()?;
            summary.get("rev").and_then(Value::as_u64)
        }
        OpItemOutcome::Rejected { .. } => None,
    })
}

/// The handle of the object a create made, as its answer names it.
fn created_handle(answer: &OpResponse) -> Option<String> {
    match answer.results.first().map(|result| &result.outcome) {
        Some(OpItemOutcome::Applied { summary_json }) => {
            let summary: Value = serde_json::from_str(summary_json).ok()?;
            summary.get("ref").and_then(Value::as_str).map(str::to_owned)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeHost;
    use ocs_plugin_api::dialog::DialogResponse;
    use ocs_plugin_api::host::CommandStep;

    type Values = HashMap<String, DialogValue>;

    /// An editor that started on a host with 205 points.
    fn opened() -> (State, FakeHost) {
        let mut host = FakeHost::with_points(205);
        host.rev = 7;
        let mut state = State::new();
        state.in_front(&mut host);
        (state, host)
    }

    /// The values a dialog is submitted with.
    fn values(numbers: &[(&str, f64)], texts: &[(&str, &str)], checked: &[&str]) -> Values {
        let mut values: Values = numbers
            .iter()
            .map(|(id, value)| ((*id).to_owned(), DialogValue::Number(*value)))
            .collect();
        for (id, text) in texts {
            values.insert((*id).to_owned(), DialogValue::Text((*text).to_owned()));
        }
        for id in checked {
            values.insert((*id).to_owned(), DialogValue::Bool(true));
        }
        values
    }

    fn table_of(panel: &PanelDef) -> &DialogControl {
        panel
            .controls
            .iter()
            .find(|control| matches!(control, DialogControl::HostPagedTable { .. }))
            .expect("the panel holds the table")
    }

    #[test]
    fn the_panel_holds_the_buttons_and_one_table_for_the_grant() {
        let (_state, host) = opened();
        let panel = host.panel.expect("the host holds the panel");
        let mut buttons = Vec::new();
        for control in &panel.controls {
            if let DialogControl::Button { action, .. } = control {
                buttons.push(action.clone().unwrap_or_default());
            }
        }
        assert_eq!(
            buttons,
            ["CIVPT_REFRESH", "CIVPT_NEW", "CIVPT_EDIT", "CIVPT_DELETE", "CIVPT_DELETE_MULTI"]
        );
        let table = table_of(&panel);
        let DialogControl::HostPagedTable { grant_id, columns, key_column, op, args_json, .. } = table
        else {
            unreachable!("one table was found")
        };
        assert_eq!(grant_id.as_deref(), Some("G1"), "the table names the read grant");
        assert_eq!(key_column, "handle");
        assert_eq!(op, "entity.list@1");
        assert!(args_json.contains("\"cogo_point\""));
        assert!(columns.iter().any(|column| column.id == "easting"), "the coordinates show");
        assert_eq!(columns[0].read.as_deref(), Some("/civil/position"), "the easting reads the position");
        assert_eq!(columns[0].index, Some(0), "the easting reads the first element");
        assert_eq!(columns[1].read.as_deref(), Some("/civil/position"));
        assert_eq!(columns[1].index, Some(1), "the northing reads the second element");
        assert_eq!(columns[2].read.as_deref(), Some("/civil/position"));
        assert_eq!(columns[2].index, Some(2), "the elevation reads the third element");
        assert_eq!(columns[3].path, "ref", "the row key is the handle text");
        assert_eq!(columns[4].write.as_deref(), Some("/civil/number"));
        assert_eq!(columns[5].write.as_deref(), Some("/civil/description"));
        assert_eq!(host.displayed.len(), 200, "the table shows the first page");
    }

    #[test]
    fn a_panel_is_not_taken_before_the_host_gave_a_grant() {
        let mut host = FakeHost::with_points(3);
        let mut state = State::new();
        // The stand-in gives no grant: nothing reads, and no panel is taken.
        host.gives_grant = false;
        state.in_front(&mut host);
        assert!(host.panel.is_none());
        assert!(state.message.contains("read grant"), "{}", state.message);
    }

    #[test]
    fn the_state_tool_reads_the_first_page_through_the_grant() {
        let (mut state, mut host) = opened();
        let report = state.report(&mut host);
        assert_eq!(report["rows"].as_array().map(Vec::len), Some(200));
        assert_eq!(report["rows"][0]["handle"], "1");
        assert_eq!(report["rows"][0]["number"], 1);
    }

    #[test]
    fn an_edit_sends_the_changed_fields_and_reads_the_point_back() {
        let (mut state, mut host) = opened();
        assert!(state.run(&mut host, "civpt_edit 3 x=5000 desc=Moved"));
        assert_eq!(host.points[2].east, 5000.0);
        assert_eq!(host.points[2].description.as_deref(), Some("Moved"));
        assert_eq!(host.points[2].north, 2000.0, "an unchanged field is not sent");
        assert_eq!(host.rev, 8);
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(3));
        assert!(state.message.contains("Point 3 changed"), "{}", state.message);
        assert_eq!(
            host.displayed[2].east,
            5000.0,
            "the table was loaded again and shows the stored value"
        );
    }

    #[test]
    fn a_refused_edit_shows_the_reason_and_changes_nothing() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_EDIT 3 number=4");
        assert_eq!(host.points[2].number, 3);
        assert!(state.message.contains("NumberInUse"), "{}", state.message);
        assert_eq!(host.rev, 7);
    }

    #[test]
    fn a_write_against_another_revision_is_a_conflict() {
        let (mut state, mut host) = opened();
        // The drawing moves on between the read of the point and the write.
        host.moves_before_write = true;
        state.run(&mut host, "CIVPT_EDIT 3 desc=Late");
        assert_eq!(host.points[2].description.as_deref(), Some("point 3"));
        assert!(state.message.contains("Press Refresh"), "{}", state.message);
    }

    /// Give the dialog of the command the editor started its answer, as the
    /// host does: the command ends with a command line, which the editor
    /// runs. Answers the step the command ended with.
    fn answer(state: &mut State, host: &mut FakeHost, answer: DialogResponse) -> CommandStep {
        let mut command = host
            .interactive
            .take()
            .expect("the editor started a command that shows a dialog");
        let step = command.on_dialog_response(answer);
        drop(command);
        if let CommandStep::Run { command, values } = &step {
            assert!(
                state.run_values(host, command, values),
                "the command is one of the editor's: {command}"
            );
        }
        step
    }

    #[test]
    fn the_edit_dialog_sets_the_fields_of_a_point() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_EDIT 3");
        answer(
            &mut state,
            &mut host,
            DialogResponse::Submitted(values(
                &[("number", 3.0), ("east", 10.0), ("north", 20.0)],
                &[("description", "Typed")],
                &[],
            )),
        );
        assert_eq!(host.points[2].elevation, None, "the box for the elevation is off");
        assert_eq!(host.points[2].description.as_deref(), Some("Typed"));
        assert_eq!(host.points[2].east, 10.0);
    }

    #[test]
    fn the_point_clicked_in_the_table_is_edited_by_its_dialog() {
        let (mut state, mut host) = opened();
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        state.run(&mut host, "CIVPT_EDIT");
        answer(
            &mut state,
            &mut host,
            DialogResponse::Submitted(values(
                &[("number", 5.0), ("east", 1.0), ("north", 2.0), ("elevation", 30.0)],
                &[],
                &["has_z"],
            )),
        );
        assert_eq!(host.points[4].east, 1.0);
        assert_eq!(host.points[4].elevation, Some(30.0));
    }

    #[test]
    fn the_new_point_dialog_creates_a_point() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_NEW");
        assert!(host.interactive.is_some(), "the editor shows a dialog");
        assert_eq!(host.points.len(), 205, "nothing is made before the answer");
        answer(
            &mut state,
            &mut host,
            DialogResponse::Submitted(values(
                &[("east", 700.0), ("north", 800.0)],
                &[("description", "Made in a dialog")],
                &[],
            )),
        );
        assert_eq!(host.points.len(), 206);
        assert_eq!(host.points[205].east, 700.0);
        assert_eq!(host.points[205].elevation, None);
        assert_eq!(host.points[205].description.as_deref(), Some("Made in a dialog"));
    }

    #[test]
    fn a_description_with_quotes_survives_its_dialog_and_a_typed_line_is_parsed_as_before() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_EDIT 3");
        answer(
            &mut state,
            &mut host,
            DialogResponse::Submitted(values(
                &[("number", 3.0), ("east", 1003.0), ("north", 2000.0)],
                &[("description", "He said \"next\" to me")],
                &[],
            )),
        );
        assert_eq!(
            host.points[2].description.as_deref(),
            Some("He said \"next\" to me"),
            "the quotes of the answer come as they were typed"
        );
        // A line the user types: one word in double quotes is one word.
        state.run(&mut host, "CIVPT_EDIT 3 desc=\"Two words\"");
        assert_eq!(host.points[2].description.as_deref(), Some("Two words"));
    }

    #[test]
    fn a_dialog_answer_that_is_no_number_shows_the_reason_and_writes_nothing() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_NEW");
        answer(
            &mut state,
            &mut host,
            DialogResponse::Submitted(values(&[], &[("east", "seven")], &[("has_z")])),
        );
        assert!(state.message.contains("easting and a northing"), "{}", state.message);
        assert_eq!(host.points.len(), 205);
        assert_eq!(host.write_requests, 0);
    }

    #[test]
    fn a_closed_dialog_changes_nothing() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_NEW");
        assert!(matches!(answer(&mut state, &mut host, DialogResponse::Cancelled), CommandStep::Cancel));
        assert_eq!(host.points.len(), 205);
        state.run(&mut host, "CIVPT_EDIT 3");
        answer(&mut state, &mut host, DialogResponse::Cancelled);
        assert_eq!(host.write_requests, 0);
    }

    #[test]
    fn the_dialog_of_several_points_deletes_them() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_DELETE_MULTI");
        answer(
            &mut state,
            &mut host,
            DialogResponse::Submitted(values(&[], &[("numbers", "2, 4")], &[])),
        );
        assert_eq!(host.points.len(), 203);
        assert!(state.message.contains("Deleted 2 point(s)"), "{}", state.message);
    }

    #[test]
    fn a_new_point_gets_the_next_number_of_the_host() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "civpt_new 700,800,25 Created by script");
        assert_eq!(host.points.len(), 206);
        assert_eq!(host.points[205].number, 206);
        assert_eq!(host.points[205].elevation, Some(25.0));
        assert_eq!(host.points[205].description.as_deref(), Some("Created by script"));
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(206));
        assert!(state.message.contains("Point 206 created"), "{}", state.message);
    }

    #[test]
    fn a_delete_removes_the_points_of_numbers_and_the_selected_point() {
        let (mut state, mut host) = opened();
        state.run(&mut host, "CIVPT_DELETE 2 4");
        assert_eq!(host.points.len(), 203);
        assert!(!host.points.iter().any(|point| point.number == 2 || point.number == 4));
        assert!(state.message.contains("Deleted 2 point(s)"), "{}", state.message);
        // A point on the second page is found too.
        state.run(&mut host, "CIVPT_DELETE 205");
        assert_eq!(host.points.len(), 202);
        state.panel_action(
            &mut host,
            "activate",
            Values::from([
                ("ref".to_owned(), DialogValue::Text("5".to_owned())),
                ("kind".to_owned(), DialogValue::Text("cogo_point".to_owned())),
            ]),
        );
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(5));
        state.run(&mut host, "CIVPT_DELETE");
        assert!(!host.points.iter().any(|point| point.number == 5));
    }

    #[test]
    fn a_point_of_a_group_is_deleted_with_the_cascade_only() {
        let (mut state, mut host) = opened();
        host.groups = vec![("Sites".to_owned(), vec![1, 2])];
        state.run(&mut host, "CIVPT_DELETE 2");
        assert_eq!(host.points.len(), 205, "without the cascade nothing is deleted");
        assert!(state.message.contains("Not deleted"), "{}", state.message);
        assert!(state.message.contains("CASCADE"), "{}", state.message);
        state.run(&mut host, "CIVPT_DELETE 2 cascade");
        assert_eq!(host.points.len(), 204);
        assert_eq!(host.groups[0].1, vec![1]);
        assert!(state.message.contains("1 point group"), "{}", state.message);
    }

    #[test]
    fn a_group_with_one_member_refuses_the_cascade() {
        let (mut state, mut host) = opened();
        host.groups = vec![("Only".to_owned(), vec![1])];
        state.run(&mut host, "CIVPT_DELETE 1 CASCADE");
        assert_eq!(host.points.len(), 205);
        assert!(state.message.contains("GroupWouldEmpty"), "{}", state.message);
    }

    #[test]
    fn points_of_numbers_are_looked_up_in_one_walk_of_the_drawing() {
        let (mut state, mut host) = opened();
        host.lists = 0;
        // The first number is on the first page, the second on the next one.
        state.run(&mut host, "CIVPT_DELETE 2 205");
        assert_eq!(host.lists, 2, "the drawing is walked once, two pages");
        assert_eq!(host.points.len(), 203);
        host.lists = 0;
        state.run(&mut host, "CIVPT_DELETE 204 300");
        assert_eq!(host.lists, 2, "a number that is not in the drawing costs no second walk");
        assert!(state.message.contains("Point 300 is not in the drawing"), "{}", state.message);
        assert_eq!(host.points.len(), 203, "nothing is deleted when a number is missing");
    }

    #[test]
    fn a_delete_reads_its_points_in_one_request() {
        let (mut state, mut host) = opened();
        host.gets = 0;
        state.run(&mut host, "CIVPT_DELETE 2 3 4 5");
        assert_eq!(host.points.len(), 201);
        // One read of the pages' points, one read of the four to delete.
        assert_eq!(host.gets, 2, "the points to delete are read together");
    }

    #[test]
    fn the_revision_of_a_change_is_read_without_a_list() {
        let (mut state, mut host) = opened();
        opened_on_tab(&mut state, &mut host);
        state.run(&mut host, "CIVPT_EDIT 3 x=5000");
        host.lists = 0;
        let loads = host.loads;
        // Another change touches a point: the drawing may have moved on.
        host.points[2].east = 6000.0;
        host.rev += 1;
        changed(&mut state, &mut host, &[3], &[]);
        assert_eq!(host.loads, loads + 1);
        assert_eq!(host.lists, 0, "the revision comes from a resolve, which lists nothing");
        assert_eq!(host.displayed[2].east, 6000.0);
    }

    #[test]
    fn a_read_whose_grant_the_host_refuses_runs_again_under_a_new_grant() {
        let (mut state, mut host) = opened();
        assert_eq!(host.grant.as_deref(), Some("G1"));
        assert_eq!(host.grants_given, 1);
        // The host replaced the grant it holds for the plugin; a read naming
        // the old one is refused.
        host.grants.clear();
        host.grants_given = 9;
        state.run(&mut host, "CIVPT_EDIT 3 desc=UnderANewGrant");
        assert_eq!(host.points[2].description.as_deref(), Some("UnderANewGrant"));
        assert_eq!(host.grant.as_deref(), Some("G10"), "the read ran under a grant acquired afresh");
        assert_eq!(host.grants_given, 10, "one grant was acquired for it");
        assert!(state.message.contains("Point 3 changed"), "{}", state.message);
        // The table names the grant the editor holds now.
        let panel = host.panel.clone().expect("the host holds the panel");
        let DialogControl::HostPagedTable { grant_id, .. } = table_of(&panel) else {
            unreachable!("one table was found")
        };
        assert_eq!(grant_id.as_deref(), Some("G10"));
    }

    #[test]
    fn commands_of_others_are_not_taken() {
        let (mut state, mut host) = opened();
        assert!(!state.run(&mut host, "LINE 0,0 10,10"));
        assert!(state.run(&mut host, "CIVPT_REFRESH"));
    }

    #[test]
    fn refresh_loads_the_table_again_for_a_new_grant() {
        let (mut state, mut host) = opened();
        let first = host.panel.clone().unwrap();
        // A point made in the drawing by someone else: the table is stale.
        let point = Point {
            handle: "FF".to_owned(),
            number: 99,
            east: 1.0,
            north: 2.0,
            elevation: None,
            description: None,
        };
        host.points.push(point.clone());
        state.run(&mut host, "CIVPT_REFRESH");
        let second = host.panel.clone().unwrap();
        assert_ne!(first.controls, second.controls, "another panel registers again");
        assert_eq!(host.displayed.len(), 200);
        assert!(host.points.iter().any(|point| point.number == 99));
    }

    /// The values a row action carries: the reference and the kind of the
    /// row's object.
    fn row(reference: &str, kind: &str) -> Values {
        Values::from([
            ("ref".to_owned(), DialogValue::Text(reference.to_owned())),
            ("kind".to_owned(), DialogValue::Text(kind.to_owned())),
        ])
    }

    /// The editor started on the drawing of tab 1.
    fn opened_on_tab(state: &mut State, host: &mut FakeHost) {
        // A command ran in the drawing: it is the drawing in front.
        let mut held = HashMap::new();
        state.swap(1, &mut held);
        state.in_front(host);
    }

    /// The handles of the entity ids.
    fn handles(ids: &[u64]) -> Vec<Handle> {
        ids.iter().map(|id| Handle::from(*id)).collect()
    }

    /// The host tells that the entities of the ids were changed and removed
    /// in the drawing in front.
    fn changed(state: &mut State, host: &mut FakeHost, modified: &[u64], deleted: &[u64]) {
        let (modified, deleted) = (handles(modified), handles(deleted));
        state.document_changed(host, &[], &modified, &deleted, false);
    }

    #[test]
    fn a_row_click_then_delete_without_a_number_deletes_that_point() {
        let (mut state, mut host) = opened();
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(5));
        state.run(&mut host, "CIVPT_DELETE");
        assert_eq!(host.points.len(), 204);
        assert!(!host.points.iter().any(|point| point.number == 5));
        assert!(state.message.contains("Deleted 1 point(s)"), "{}", state.message);
        assert!(
            !host.displayed.iter().any(|point| point.number == 5),
            "the table shows the new state"
        );
        assert_eq!(state.selected, None, "the deleted point is no longer the selected one");
    }

    #[test]
    fn a_delete_with_a_number_still_deletes_by_number() {
        let (mut state, mut host) = opened();
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        state.run(&mut host, "CIVPT_DELETE 7");
        assert_eq!(host.points.len(), 204);
        assert!(!host.points.iter().any(|point| point.number == 7));
        assert!(host.points.iter().any(|point| point.number == 5));
    }

    #[test]
    fn a_row_of_another_kind_does_not_change_the_remembered_point() {
        let (mut state, mut host) = opened();
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        state.panel_action(&mut host, "select", row("FF", "alignment"));
        assert!(state.message.contains("not a point"), "{}", state.message);
        state.run(&mut host, "CIVPT_DELETE");
        assert_eq!(host.points.len(), 204);
        assert!(!host.points.iter().any(|point| point.number == 5));
    }

    #[test]
    fn an_activated_point_opens_the_editor_on_it_and_writes_nothing() {
        let (mut state, mut host) = opened();
        state.entity_activated(&mut host, Handle::from(5), "cogo_point");
        assert!(host.visible, "the editor opened");
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(5));
        assert!(state.message.contains("Point 5 selected"), "{}", state.message);
        assert_eq!(host.write_requests, 0, "a double-click writes nothing");
        assert_eq!(host.rev, 7);
    }

    #[test]
    fn an_activated_entity_of_another_kind_changes_nothing() {
        let (mut state, mut host) = opened();
        state.entity_activated(&mut host, Handle::from(5), "line");
        assert!(!host.visible);
        assert_eq!(state.selected, None);
        assert_eq!(state.message, START_MESSAGE);
        assert_eq!(host.write_requests, 0);
    }

    #[test]
    fn a_coordinate_column_reads_and_writes_one_element_of_the_position() {
        let (_state, host) = opened();
        let panel = host.panel.clone().expect("the host holds the panel");
        let DialogControl::HostPagedTable { columns, .. } = table_of(&panel) else {
            unreachable!("one table was found")
        };
        let coordinates: Vec<&HostTableColumn> = columns
            .iter()
            .filter(|column| column.read.is_some())
            .collect();
        assert_eq!(coordinates.len(), 3);
        for (index, column) in coordinates.iter().enumerate() {
            assert_eq!(column.read.as_deref(), Some("/civil/position"));
            assert_eq!(column.index, Some(index as u32));
            assert_eq!(
                column.write.as_deref(),
                Some("/civil/position"),
                "the cell writes the element it reads"
            );
        }
    }

    #[test]
    fn a_point_changed_in_the_drawing_shows_in_the_table() {
        let (mut state, mut host) = opened();
        opened_on_tab(&mut state, &mut host);
        let loads = host.loads;
        // A point moved in the drawing, by a grip for example.
        host.points[2].east = 5000.0;
        host.rev += 1;
        changed(&mut state, &mut host, &[3], &[]);
        assert_eq!(host.displayed[2].east, 5000.0);
        assert_eq!(host.loads, loads + 1);
    }

    #[test]
    fn a_change_to_no_point_leaves_the_table_as_it_is() {
        let (mut state, mut host) = opened();
        opened_on_tab(&mut state, &mut host);
        let loads = host.loads;
        host.others.push(0xF0);
        host.rev += 1;
        changed(&mut state, &mut host, &[0xF0], &[]);
        assert_eq!(host.loads, loads);
    }

    #[test]
    fn the_write_of_the_editor_itself_does_not_load_the_table_twice() {
        let (mut state, mut host) = opened();
        opened_on_tab(&mut state, &mut host);
        state.run(&mut host, "CIVPT_EDIT 3 x=5000");
        let loads = host.loads;
        // The host tells of the write the editor made.
        changed(&mut state, &mut host, &[3], &[]);
        assert_eq!(host.loads, loads, "the table shows the revision of the write already");
        assert_eq!(host.displayed[2].east, 5000.0);
    }

    #[test]
    fn a_point_removed_in_the_drawing_leaves_the_table_and_the_selection() {
        let (mut state, mut host) = opened();
        opened_on_tab(&mut state, &mut host);
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        host.points.retain(|point| point.number != 5);
        host.rev += 1;
        changed(&mut state, &mut host, &[], &[5]);
        assert!(!host.displayed.iter().any(|point| point.number == 5));
        assert_eq!(state.selected, None);
    }

    #[test]
    fn another_drawing_is_shown_when_the_host_says_it_is_in_front() {
        let (mut state, mut host) = opened();
        opened_on_tab(&mut state, &mut host);
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        // A change in another drawing changes nothing the panel shows: the
        // selected point and the table are the drawing in front's.
        let loads = host.loads;
        let touched = handles(&[0xF0]);
        host.others.push(0xF0);
        state.document_changed(&mut host, &[], &touched, &[], false);
        assert_eq!(host.loads, loads, "a change in another drawing loads no table");
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(5));
        // The host says another drawing is in front: the panel is
        // registered for its grant and shows its (empty) status; what is
        // held of the drawing before is put away, not forgotten.
        let mut held = HashMap::new();
        assert!(state.swap(2, &mut held), "another drawing is in front");
        state.in_front(&mut host);
        assert_eq!(state.selected, None, "nothing is held of the new drawing");
        assert!(held.contains_key(&1), "the drawing before is put away");
        assert_eq!(host.panel_text, START_MESSAGE);
        // The host says the first drawing is in front again: the panel shows
        // it with its selected point, and its table is loaded again only
        // when the drawing moved on.
        let loads = host.loads;
        assert!(state.swap(1, &mut held));
        state.in_front(&mut host);
        assert_eq!(state.selected.as_ref().map(|(_, number)| *number), Some(5));
        assert!(host.panel_text.contains("Point 5 selected"), "{}", host.panel_text);
        assert_eq!(host.loads, loads, "the drawing did not move on");
        host.rev += 1;
        state.in_front(&mut host);
        assert_eq!(host.loads, loads + 1, "the drawing moved on: the table is loaded again");
        // A document opens in its tab: the new document has nothing of the
        // document before.
        state.document_opened(&mut host);
        assert_eq!(state.selected, None);
        // The drawing in front is closed: the editor holds nothing of it.
        state.panel_action(&mut host, "select", row("5", "cogo_point"));
        state.tab_closed(&mut host);
        assert_eq!(state.selected, None);
        assert_eq!(state.front(), None);
        assert!(host.panel.is_some(), "the panel is registered again");
    }
}
