//! The dialogs of the editor. The host shows a dialog for an interactive
//! command only and hands the answer to that command; the command then ends
//! with a command line, which the host runs as if it was typed. The editor's
//! commands carry out what was asked, through the operations of the host.

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, InteractiveCommand};
use std::collections::HashMap;

/// The command that shows a text: what a dialog answers when its values
/// cannot be used.
const SAY: &str = "CIVPT_SAY";

/// Values of the controls of a dialog, keyed by control id.
type Values = HashMap<String, DialogValue>;

/// Ends the command with a command line for the editor.
fn dispatch(line: String) -> CommandStep {
    CommandStep::Dispatch(line)
}

/// Ends the command with a text for the editor to show.
fn say(text: String) -> CommandStep {
    dispatch(format!("{SAY} {}", quoted(&text)))
}

/// The dialog of a new point.
pub struct NewPoint;

impl InteractiveCommand for NewPoint {
    fn prompt(&self) -> String {
        "Fill in the new point, or press Esc.".to_owned()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        Some(
            DialogDef::new("New point")
                .with_control(number_field("east", "Easting (X)", 0.0))
                .with_control(number_field("north", "Northing (Y)", 0.0))
                .with_control(checkbox("has_z", "Has elevation", true))
                .with_control(number_field("elevation", "Elevation (Z)", 0.0))
                .with_control(text_field("description", "Description", ""))
                .submit_label("Create"),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Cancel;
        };
        let (Some(east), Some(north)) = (number(&values, "east"), number(&values, "north")) else {
            return say("A point needs an easting and a northing.".to_owned());
        };
        // A point without an elevation: the position names none.
        let elevation = flag(&values, "has_z")
            .then(|| number(&values, "elevation"))
            .flatten()
            .map(|elevation| elevation.to_string())
            .unwrap_or_default();
        dispatch(format!(
            "CIVPT_NEW {east},{north},{elevation} {}",
            quoted(&text(&values, "description"))
        ))
    }
}

/// The dialog of an existing point, filled with its stored values. The
/// command line it ends with carries the number of the point.
pub struct EditPoint {
    number: u64,
    east: f64,
    north: f64,
    elevation: Option<f64>,
    description: String,
}

impl EditPoint {
    pub fn new(number: u64, east: f64, north: f64, elevation: Option<f64>, description: &str) -> Self {
        Self {
            number,
            east,
            north,
            elevation,
            description: description.to_owned(),
        }
    }
}

impl InteractiveCommand for EditPoint {
    fn prompt(&self) -> String {
        "Change the point, or press Esc.".to_owned()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        Some(
            DialogDef::new("Edit point")
                .with_control(number_field("number", "Number", self.number as f64))
                .with_control(number_field("east", "Easting (X)", self.east))
                .with_control(number_field("north", "Northing (Y)", self.north))
                .with_control(checkbox("has_z", "Has elevation", self.elevation.is_some()))
                .with_control(number_field("elevation", "Elevation (Z)", self.elevation.unwrap_or(0.0)))
                .with_control(text_field("description", "Description", &self.description))
                .submit_label("Change"),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Cancel;
        };
        let (Some(chosen), Some(east), Some(north)) = (
            number(&values, "number"),
            number(&values, "east"),
            number(&values, "north"),
        ) else {
            return say("The number and the coordinates must be numbers.".to_owned());
        };
        let point_number = match chosen {
            1.0..=MAX_NUMBER if chosen.fract() == 0.0 => chosen,
            _ => return say(format!("The number must be a whole number from 1 to {MAX_NUMBER}.")),
        };
        let elevation = flag(&values, "has_z")
            .then(|| number(&values, "elevation"))
            .flatten()
            .map(|elevation| elevation.to_string())
            .unwrap_or_else(|| "none".to_owned());
        dispatch(format!(
            "CIVPT_EDIT {point_number} east={east} north={north} z={elevation} desc={}",
            quoted(&text(&values, "description"))
        ))
    }
}

/// The dialog that asks for the numbers of the points to delete.
pub struct DeleteSeveral;

impl InteractiveCommand for DeleteSeveral {
    fn prompt(&self) -> String {
        "Name the points to delete, or press Esc.".to_owned()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        Some(
            DialogDef::new("Delete points")
                .with_control(text_field("numbers", "Point numbers, separated by spaces", ""))
                .submit_label("Delete"),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Cancel;
        };
        let numbers: Vec<String> = text(&values, "numbers")
            .split([' ', ','])
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        if numbers.is_empty() {
            return CommandStep::Cancel;
        }
        dispatch(format!("CIVPT_DELETE {}", numbers.join(" ")))
    }
}

/// The largest point number the host stores.
const MAX_NUMBER: f64 = 2_147_483_647.0;

/// One text in double quotes for a command line; inner quotes give way.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "'"))
}

fn number_field(id: &str, label: &str, default: f64) -> DialogControl {
    DialogControl::Number {
        id: id.to_owned(),
        label: label.to_owned(),
        default,
        min: None,
        max: None,
        step: None,
    }
}

fn text_field(id: &str, label: &str, default: &str) -> DialogControl {
    DialogControl::Text {
        id: id.to_owned(),
        label: label.to_owned(),
        default: default.to_owned(),
    }
}

fn checkbox(id: &str, label: &str, default: bool) -> DialogControl {
    DialogControl::Checkbox {
        id: id.to_owned(),
        label: label.to_owned(),
        default,
    }
}

/// A number a control holds; `None` when it holds none.
fn number(values: &Values, id: &str) -> Option<f64> {
    match values.get(id) {
        Some(DialogValue::Number(number)) if number.is_finite() => Some(*number),
        _ => None,
    }
}

/// A check box of a dialog: a missing value is unchecked.
fn flag(values: &Values, id: &str) -> bool {
    matches!(values.get(id), Some(DialogValue::Bool(true)))
}

/// A text a control holds; a control without text gives an empty text.
fn text(values: &Values, id: &str) -> String {
    match values.get(id) {
        Some(DialogValue::Text(text)) => text.clone(),
        _ => String::new(),
    }
}
