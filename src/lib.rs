// The entry points that the contract's `export_plugin!` macro emits take a raw
// pointer to the socket name, as those of every plugin do.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

//! `civpt.sample`: a COGO point editor as a dockable panel.
//!
//! The plugin holds no widgets and no model data. Its panel holds a table
//! that the host serves and writes. The plugin reads and writes points only
//! through the operations of the host.
//!
//! One plugin process serves every open drawing. The host hands a request
//! path over with each call and, since API v56, with each notification; a
//! request made through it reaches the drawing the call or notification
//! belongs to. The editor keeps what it holds per drawing and shows one
//! drawing, the one in front.

mod bus;
mod dialogs;
mod editor;
#[cfg(test)]
mod fake;
mod ops;

use bus::HostBus;
use editor::{Drawing, State, PANEL_ID};
use ocs_plugin_api::dialog::DialogValue;
use ocs_plugin_api::host::{BuiltinPlugin, HostApi, HostNotification, PluginTool};
use ocs_plugin_api::manifest::{ApiVersion, PluginManifest};
use ocs_plugin_api::ribbon::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

static MANIFEST: PluginManifest = PluginManifest {
    id: "civpt.sample",
    name: "COGO Point Editor",
    version: env!("CARGO_PKG_VERSION"),
    description: "A dockable editor for COGO points, as a sample plugin.",
    api_version: ApiVersion::CURRENT,
    ribbon_order: 120,
    xdata_apps: &[],
    command_prefixes: &["CIVPT_"],
};

/// The declarations of the plugin: it may write COGO points.
static DECLARATIONS: &str = r#"{"capabilities":["entity.write.cogo_point@1"]}"#;

/// The icon of the ribbon button (16 x 16, one pixel lines).
static ICON: &[u8] = include_bytes!("../point_editor.svg");

struct PointEditor {
    /// The state of the drawing in front.
    state: Mutex<State>,
    /// What the editor holds of each other open drawing, by its tab.
    others: Mutex<HashMap<u64, Drawing>>,
}

impl PointEditor {
    fn new() -> Self {
        Self {
            state: Mutex::new(State::new()),
            others: Mutex::new(HashMap::new()),
        }
    }

    /// Make the drawing of `tab` the drawing in front and answer its state:
    /// what is held of the drawing in front is put away, and what was put away
    /// for this drawing comes back. A call of the host names the tab of the
    /// drawing it is made for; `TabActivated` names the one in front.
    fn drawing(&self, tab: u64) -> MutexGuard<'_, State> {
        let mut state = lock(&self.state);
        let mut others = lock(&self.others);
        state.swap(tab, &mut others);
        state
    }

    /// A notification of the host, with the request path of the drawing it
    /// is about. The editor follows the drawing the host says is in front
    /// (`TabActivated`, or the tab a call of the host names); a notification
    /// about another drawing changes nothing that is shown.
    fn notified(&self, host: &mut dyn HostApi, notification: HostNotification) {
        let mut bus = HostBus(host);
        let front = lock(&self.state).front();
        let tab = notification.tab().unwrap_or_else(|| front.unwrap_or_default());
        if front.is_some_and(|front| front != tab)
            && !matches!(&notification, HostNotification::TabActivated { .. })
        {
            // The document of another tab was replaced or its tab closed:
            // what was put away for that tab is no longer valid.
            if matches!(
                &notification,
                HostNotification::DocumentOpened { .. } | HostNotification::DocumentTabClosed { .. }
            ) {
                lock(&self.others).remove(&tab);
            }
            return;
        }
        let mut state = self.drawing(tab);
        match notification {
            // Another drawing is in front.
            HostNotification::TabActivated { .. } => state.in_front(&mut bus),
            // A row of the table was clicked: the action carries the
            // reference and the kind of the row's object.
            HostNotification::PanelAction {
                panel_id,
                action,
                value: Some(DialogValue::Fields(fields)),
                ..
            } => {
                if panel_id == PANEL_ID {
                    state.panel_action(&mut bus, &action, fields);
                }
            }
            // A whole document became resident in the tab in front: the new
            // document has nothing of the document before.
            HostNotification::DocumentOpened { .. } => state.document_opened(&mut bus),
            // The drawing in front was closed: the editor holds nothing of
            // it until the host says which drawing is in front.
            HostNotification::DocumentTabClosed { .. } => state.tab_closed(&mut bus),
            // The drawing changed: the points are listed again when one may
            // have changed. Records are changes of XRecords; a point keeps
            // its values in fields.
            HostNotification::DocumentChangedDelta {
                added,
                modified,
                deleted,
                full_refresh_required,
                ..
            } => state.document_changed(
                &mut bus,
                &added,
                &modified,
                &deleted,
                full_refresh_required,
            ),
            // The selection of the drawing changed.
            HostNotification::SelectionChangedDigest { revision, count, .. } => {
                state.selection_changed(&mut bus, revision, count)
            }
            // An entity was activated by a double-click in the drawing: a
            // point is selected and the editor opens on it.
            HostNotification::EntityActivated { handle, kind, .. } => {
                state.entity_activated(&mut bus, handle, &kind)
            }
            _ => {}
        }
    }
}

impl BuiltinPlugin for PointEditor {
    fn manifest(&self) -> &'static PluginManifest {
        &MANIFEST
    }

    fn declarations(&self) -> Option<&'static str> {
        Some(DECLARATIONS)
    }

    fn ribbon(&self) -> Box<dyn CadModule> {
        Box::new(PointEditorModule)
    }

    fn on_load(&mut self, host: &mut dyn HostApi) {
        let tab = host.tab_id();
        let mut bus = HostBus(host);
        let mut state = self.drawing(tab);
        state.in_front(&mut bus);
    }

    fn on_notification_with_host(
        &mut self,
        host: &mut dyn HostApi,
        _command_id: Option<u64>,
        notification: HostNotification,
    ) {
        self.notified(host, notification);
    }

    /// A command runs with the typed answers of its dialog beside it: the
    /// editor reads them as they are (see `State::run_values`).
    fn run(
        &self,
        host: &mut dyn HostApi,
        command: &str,
        values: &std::collections::HashMap<String, DialogValue>,
    ) -> bool {
        let tab = host.tab_id();
        let mut bus = HostBus(host);
        let mut state = self.drawing(tab);
        state.run_values(&mut bus, command, values)
    }

    /// A command runs in the drawing the host makes the call for: the
    /// drawing in front.
    fn dispatch(&self, host: &mut dyn HostApi, cmd: &str) -> bool {
        let tab = host.tab_id();
        let mut bus = HostBus(host);
        let mut state = self.drawing(tab);
        state.run(&mut bus, cmd)
    }

    /// The tool that lets a script read what the editor holds.
    fn tools(&self) -> Vec<PluginTool> {
        vec![PluginTool {
            name: "civpt_state".to_owned(),
            description: "Answer what the COGO point editor holds: the points of the first \
                          page, the selected point and the last message."
                .to_owned(),
            input_schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#
                .to_owned(),
        }]
    }

    fn call_tool(
        &mut self,
        host: &mut dyn HostApi,
        name: &str,
        _arguments: &str,
    ) -> Result<String, String> {
        if name != "civpt_state" {
            return Err(format!("unknown tool '{name}'"));
        }
        let tab = host.tab_id();
        let mut bus = HostBus(host);
        let mut state = self.drawing(tab);
Ok(state.report(&mut bus).to_string())
    }
}

/// Take a lock of the plugin; a lock left by a panic is still taken.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

struct PointEditorModule;

impl CadModule for PointEditorModule {
    fn id(&self) -> &'static str {
        MANIFEST.id
    }

    fn title(&self) -> &'static str {
        "COGO Points"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![RibbonGroup {
                title: "Points",
                tools: vec![RibbonItem::LargeTool(ToolDef {
                    id: "CIVPTEDITOR",
                    label: "Point editor",
                    icon: IconKind::Svg(ICON),
                    event: ModuleEvent::Command("CIVPTEDITOR".to_owned()),
                })],
            }]
        })
    }
}

ocs_plugin_api::export_plugin!(PointEditor::new());
