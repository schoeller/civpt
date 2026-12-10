//! The calls the editor makes on the host.
//!
//! `dispatch` hands the plugin a `HostApi`; a notification does not, and there
//! the plugin talks through the request sender it cached at load. `Bus` hides
//! the difference, so every flow of the editor takes a `&mut dyn Bus`.

use ocs_plugin_api::dialog::{DialogValue, PanelDef};
use ocs_plugin_api::host::{Handle, HostApi, InteractiveCommand, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
use ocs_plugin_api::ops::{OpRequest, OpResponse};
use std::collections::HashMap;

/// Values of panel controls, keyed by control id.
pub type Values = HashMap<String, DialogValue>;

pub trait Bus {
    /// Run one operation. `Err` means the host did not run the frame.
    fn invoke(&mut self, request: &OpRequest) -> Result<OpResponse, String>;
    /// Register the panel of the plugin. Registering a panel the host does
    /// not hold yet, or one that differs from the stored one, loads its
    /// table's first page.
    fn register_panel(&mut self, panel: PanelDef) -> bool;
    /// Change the values of a registered panel's controls.
    fn update_panel(&mut self, panel_id: &str, values: Values) -> bool;
    /// Show or hide a panel (`None` toggles it).
    fn toggle_panel(&mut self, panel_id: &str, show: Option<bool>) -> bool;
    /// Start an interactive command of the host; its dialog is shown.
    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>);
    /// The handles of the drawing's selection.
    fn selection(&mut self) -> Vec<Handle>;
}

/// The bus of `dispatch`.
pub struct HostBus<'a>(pub &'a mut dyn HostApi);

impl Bus for HostBus<'_> {
    fn invoke(&mut self, request: &OpRequest) -> Result<OpResponse, String> {
        self.0.op_invoke(request)
    }
    fn register_panel(&mut self, panel: PanelDef) -> bool {
        self.0.register_panel(panel)
    }
    fn update_panel(&mut self, panel_id: &str, values: Values) -> bool {
        self.0.update_panel(panel_id, values)
    }
    fn toggle_panel(&mut self, panel_id: &str, show: Option<bool>) -> bool {
        self.0.toggle_panel(panel_id, show)
    }
    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
        self.0.start_interactive(command);
    }
    fn selection(&mut self) -> Vec<Handle> {
        self.0.selection()
    }
}

/// The bus of a notification: every call is one request over the sender.
pub struct SenderBus<'a> {
    pub sender: &'a dyn PluginRequestSender,
}

impl Bus for SenderBus<'_> {
    fn invoke(&mut self, request: &OpRequest) -> Result<OpResponse, String> {
        let answer = self
            .sender
            .request(PluginRequest::OpInvoke {
                request: Box::new(request.clone()),
            })
            .map_err(|error| error.to_string())?;
        match answer {
            PluginResponse::OpResult(response) => Ok(*response),
            other => Err(format!("unexpected answer to an operation: {other:?}")),
        }
    }
    fn register_panel(&mut self, panel: PanelDef) -> bool {
        matches!(
            self.sender.request(PluginRequest::RegisterPanel(panel)),
            Ok(PluginResponse::PanelRegistered(true))
        )
    }
    fn update_panel(&mut self, panel_id: &str, values: Values) -> bool {
        matches!(
            self.sender.request(PluginRequest::UpdatePanel {
                panel_id: panel_id.to_owned(),
                values,
            }),
            Ok(PluginResponse::PanelUpdated(true))
        )
    }
    fn toggle_panel(&mut self, panel_id: &str, show: Option<bool>) -> bool {
        matches!(
            self.sender.request(PluginRequest::TogglePanel {
                panel_id: panel_id.to_owned(),
                show,
            }),
            Ok(PluginResponse::Bool(true))
        )
    }
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {
        // A notification hands the host no command to start: the editor
        // starts a command from its commands alone.
    }
    fn selection(&mut self) -> Vec<Handle> {
        match self.sender.request(PluginRequest::GetSelection) {
            // The host answers the selection with its own variant.
            Ok(PluginResponse::Selection(handles) | PluginResponse::Handles(handles)) => handles,
            // A failure is never silent: the host's log shows it.
            other => {
                eprintln!("[civpt.sample] GetSelection gave {other:?}; the selection is empty");
                Vec::new()
            }
        }
    }
}
