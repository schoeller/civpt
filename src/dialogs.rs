//! The dialogs of the editor. The host shows the dialog of an interactive
//! command and hands the command the answers; the command ends its step with
//! `CommandStep::Run`: the editor's command to run, with the typed answers
//! beside it. No answer is formatted into a command line and read back: the
//! editor reads them as they are, and the check of the values is the
//! editor's, where the reason is shown.

use std::collections::HashMap;

use ocs_plugin_api::dialog::{
    DialogControl, DialogDef, DialogResponse, DialogValue,
};
use ocs_plugin_api::host::{CommandStep, InteractiveCommand};

/// Values of the controls of a dialog, keyed by control id.
type Values = HashMap<String, DialogValue>;

/// Ends the command: the editor runs `command` with the answers of the dialog.
fn run(command: &str, values: Values) -> CommandStep {
    CommandStep::Run {
        command: command.to_owned(),
        values,
    }
}

/// The step after the dialog was answered: a submission runs the command
/// with the answers; a dialog that was closed ends the command.
fn answered(command: &str, response: DialogResponse) -> CommandStep {
    match response {
        DialogResponse::Submitted(values) => run(command, values),
        DialogResponse::Cancelled => CommandStep::Cancel,
    }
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
        answered("CIVPT_NEW", response)
    }
}

/// The dialog of an existing point, filled with its stored values. The
/// editor finds the point by the number the dialog shows.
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
        answered("CIVPT_EDIT", response)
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
        answered("CIVPT_DELETE_MULTI", response)
    }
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
