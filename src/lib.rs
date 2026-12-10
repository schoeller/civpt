// The entry points that the contract's `export_plugin!` macro emits take a raw
// pointer to the socket name, as those of every plugin do.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

//! `civpt.sample`: a COGO point editor as a dockable panel.
//!
//! The plugin holds no widgets and no model data. Its panel holds a table
//! that the host serves and writes. The plugin reads and writes points only
//! through the operations of the host.

mod bus;
mod dialogs;
mod editor;
#[cfg(test)]
mod fake;
mod ops;

use bus::{HostBus, SenderBus};
use editor::State;
use ocs_plugin_api::dialog::DialogValue;
use ocs_plugin_api::host::{
    BuiltinPlugin, HostApi, HostNotification, PluginRequestSender, PluginTool,
};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
use ocs_plugin_api::manifest::{ApiVersion, PluginManifest};
use ocs_plugin_api::ribbon::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};
use std::sync::Mutex;

/// The tab a notification names; `None` for one of the application.
fn tab_of(notification: &HostNotification) -> Option<u64> {
    match notification {
        HostNotification::EntityActivated { tab_id, .. }
        | HostNotification::DocumentChangedDelta { tab_id, .. }
        | HostNotification::DocumentOpened { tab_id }
        | HostNotification::DocumentTabClosed { tab_id }
        | HostNotification::SelectionChangedDigest { tab_id, .. } => Some(*tab_id),
        _ => None,
    }
}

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

/// Most notifications of tabs without a sender that may wait for one; the
/// oldest is dropped when more arrive.
const MAX_WAITING: usize = 50;

struct PointEditor {
    state: Mutex<State>,
    /// A request sender for each tab the host called the plugin in, oldest
    /// first. A sender serves the drawing of the tab it was made for: used
    /// for another tab, its requests read or write that other drawing. The
    /// tab is `None` when the host names none.
    senders: Mutex<Vec<(Option<u64>, Box<dyn PluginRequestSender>)>>,
    /// Notifications of a tab that has no sender yet. They are handled when
    /// the host next calls the plugin in that tab.
    waiting: Mutex<Vec<HostNotification>>,
}

impl PointEditor {
    fn new() -> Self {
        Self {
            state: Mutex::new(State::new()),
            senders: Mutex::new(Vec::new()),
            waiting: Mutex::new(Vec::new()),
        }
    }

    /// Call `f` with a request sender for the tab the host just called the
    /// plugin in, and keep the sender for the notifications of that tab.
    /// Answers whether a sender exists.
    fn call_in_tab(&self, host: &dyn HostApi, f: impl FnOnce(&mut dyn PluginRequestSender)) -> bool {
        let Some(mut sender) = host.plugin_request_sender() else {
            return false;
        };
        // The tab the sender serves: this question names no tab, so the host
        // answers the one it works on.
        let tab = match sender.request(PluginRequest::GetTabId) {
            Ok(PluginResponse::TabId(tab)) => Some(tab),
            _ => None,
        };
        f(sender.as_mut());
        let mut senders = lock(&self.senders);
        senders.retain(|(known, _)| *known != tab);
        senders.push((tab, sender));
        drop(senders);
        self.handle_waiting(tab);
        true
    }

    /// Handle the notification: through the sender of the tab it names, when
    /// the host made one. A notification of a tab without a sender waits: a
    /// sender of another tab would act on that other drawing.
    fn deliver(&self, notification: HostNotification) {
        let tab = tab_of(&notification);
        let senders = lock(&self.senders);
        let newest = senders.len().checked_sub(1);
        let found = match tab {
            Some(tab) => match senders.iter().rposition(|(known, _)| *known == Some(tab)) {
                Some(found) => Some(found),
                None if newest.is_some_and(|index| senders[index].0.is_some()) => {
                    let mut waiting = lock(&self.waiting);
                    if waiting.len() == MAX_WAITING {
                        waiting.remove(0);
                    }
                    waiting.push(notification);
                    return;
                }
                // The host names no tab: the newest sender is the one.
                None => newest,
            },
            None => newest,
        };
        let Some(found) = found else {
            return;
        };
        let mut state = lock(&self.state);
        let mut bus = SenderBus {
            sender: senders[found].1.as_ref(),
        };
        match notification {
            // A row of the table was activated; the action carries the
            // reference and the kind of the row's object.
            HostNotification::PanelAction {
                panel_id,
                action,
                value: Some(DialogValue::Fields(fields)),
                ..
            } => {
                if panel_id == editor::PANEL_ID {
                    state.panel_action(&mut bus, &action, fields);
                }
            }
            HostNotification::DocumentOpened { tab_id } => state.document_opened(&mut bus, tab_id),
            HostNotification::DocumentTabClosed { tab_id } => state.tab_closed(&mut bus, tab_id),
            // The drawing changed: the points are listed again when one may
            // have changed. Records are changes of XRecords; a point keeps
            // its values in fields.
            HostNotification::DocumentChangedDelta {
                tab_id,
                added,
                modified,
                deleted,
                full_refresh_required,
                ..
            } => state.document_changed(
                &mut bus,
                tab_id,
                &added,
                &modified,
                &deleted,
                full_refresh_required,
            ),
            HostNotification::SelectionChangedDigest {
                tab_id,
                revision,
                count,
            } => state.selection_changed(&mut bus, tab_id, revision, count),
            // An entity was activated by a double-click in the drawing: a
            // point is selected and the editor opens on it.
            HostNotification::EntityActivated {
                tab_id,
                handle,
                kind,
            } => state.entity_activated(&mut bus, tab_id, handle, &kind),
            _ => {}
        }
    }

    /// Handle the notifications that waited for a sender of `tab`, in the
    /// order they came.
    fn handle_waiting(&self, tab: Option<u64>) {
        let waiting = {
            let mut waiting = lock(&self.waiting);
            let (mine, rest): (Vec<_>, Vec<_>) =
                waiting.drain(..).partition(|notice| tab_of(notice) == tab);
            *waiting = rest;
            mine
        };
        for notification in waiting {
            self.deliver(notification);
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
        self.call_in_tab(host, |_| ());
        // The panel is registered for the open drawing's read grant. When
        // no drawing is open, it is registered when one opens.
        lock(&self.state).start(&mut HostBus(host));
    }

    fn on_notification(&mut self, _command_id: Option<u64>, notification: HostNotification) {
        self.deliver(notification);
    }

    fn dispatch(&self, host: &mut dyn HostApi, cmd: &str) -> bool {
        // A command runs in the drawing in front: that drawing's sender
        // serves the notifications from now on.
        self.call_in_tab(host, |_| ());
        let mut state = lock(&self.state);
        state.run(&mut HostBus(host), cmd)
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
        self.call_in_tab(host, |_| ());
        let mut state = lock(&self.state);
        Ok(state.report(&mut HostBus(host)).to_string())
    }
}

/// Take a lock of the plugin; a lock left by a panic is still taken.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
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
