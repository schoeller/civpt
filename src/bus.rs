//! The calls the editor makes on the host.
//!
//! The host hands a request path over with each call and with each
//! notification; one path serves the drawing the call or notification
//! belongs to. `Bus` names the calls of the host the editor makes, so the
//! stand-in of the tests serves the same calls; every flow of the editor
//! takes a `&mut dyn Bus`.

use ocs_plugin_api::dialog::{DialogValue, PanelDef};
use ocs_plugin_api::host::{Handle, HostApi, InteractiveCommand};
use ocs_plugin_api::ops::{OpRequest, OpResponse, ReadGrant};
use std::collections::HashMap;

/// Values of panel controls, keyed by control id.
pub type Values = HashMap<String, DialogValue>;

pub trait Bus {
    /// Run one operation. `Err` means the host did not run the frame.
    fn invoke(&mut self, request: &OpRequest) -> Result<OpResponse, String>;
    /// Acquire the read grant of the drawing (`ReadGrant`): what its reads
    /// name and what its table's pages are charged to.
    fn acquire_grant(&mut self) -> Result<ReadGrant, String>;
    /// Run a read under the drawing's read grant; the contract acquires the
    /// grant when `grant` is `None` and renews one the host refused.
    fn read_with_grant(
        &mut self,
        grant: &mut Option<ReadGrant>,
        request: &OpRequest,
    ) -> Result<OpResponse, String>;
    /// Register the panel of the plugin. Registering a panel the host does
    /// not hold yet, or one that differs from the stored one, loads its
    /// table's first page.
    fn register_panel(&mut self, panel: PanelDef) -> bool;
    /// Load the first page of a registered panel's host-paged tables again.
    fn refresh_table(&mut self, panel_id: &str) -> bool;
    /// Change the values of a registered panel's controls.
    fn update_panel(&mut self, panel_id: &str, values: Values) -> bool;
    /// Show or hide a panel (`None` toggles it).
    fn toggle_panel(&mut self, panel_id: &str, show: Option<bool>) -> bool;
    /// Start an interactive command of the host; its dialog is shown.
    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>);
    /// The handles of the drawing's selection.
    fn selection(&mut self) -> Vec<Handle>;
}

/// The host itself.
pub struct HostBus<'a>(pub &'a mut dyn HostApi);

impl Bus for HostBus<'_> {
    fn invoke(&mut self, request: &OpRequest) -> Result<OpResponse, String> {
        self.0.op_invoke(request)
    }
    fn acquire_grant(&mut self) -> Result<ReadGrant, String> {
        self.0.acquire_read_grant()
    }
    fn read_with_grant(
        &mut self,
        grant: &mut Option<ReadGrant>,
        request: &OpRequest,
    ) -> Result<OpResponse, String> {
        self.0.read_with_grant(grant, request)
    }
    fn register_panel(&mut self, panel: PanelDef) -> bool {
        self.0.register_panel(panel)
    }
    fn update_panel(&mut self, panel_id: &str, values: Values) -> bool {
        self.0.update_panel(panel_id, values)
    }
    fn refresh_table(&mut self, panel_id: &str) -> bool {
        self.0.refresh_table(panel_id)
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
