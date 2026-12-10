# Decisions

One paragraph per decision taken while the sample plugin and the contract
crate it uses were simplified. Later work should be able to read why a thing
is the way it is.

## Phase 1: the request path of a notification

**Decision.** The host passes a request path with each notification: the
contract gained `BuiltinPlugin::on_notification_with_host`, delivered by the
runner for a plugin that reports API v56 or newer, with a `HostApi` whose
requests name the drawing the notification is about (`HostNotification::tab()`
names it). It was added as a new method with a default that calls
`on_notification`, so no plugin changes that makes no request from a
notification. The alternatives were a contract adapter that the plugin builds
over a `PluginRequestSender` (it would bring the per-drawing bookkeeping back
into every plugin, or send every request to the drawing in front), and
changing the signature of `on_notification` (it would break every plugin that
implements it). Several drawings can be open with one plugin process serving
them all, which is why a request from a notification must reach the drawing
the notification is about and not the drawing in front.

**Consequences.** The plugin keeps no sender of its own and asks for no tab
id. Because the path belongs to a drawing, the plugin keeps what it holds
(grant, selected point, revisions, last message) per drawing, puts it away
when another drawing is in front, and takes it back when the first one is in
front again. A change in a drawing that is not in front no longer switches the
table to that drawing; the drawing's revision is compared when it is in front
again.

**Decision, added while phase 1 was built.** The host announces a tab
switch: `HostNotification::TabActivated` (API v56, wire tag 18) names the
drawing in front. Before it, a plugin could not learn that the drawing in
front changed until the host called it or until something happened in that
drawing, so its panel kept showing the old drawing for a while. The host sends
the notification at the message boundary that notices the change, once per
drawing that comes in front. The editor now takes the drawing in front only
from this announcement and from the tab a call of the host names; what happens
in another drawing no longer makes it the drawing in front.

## Layout

**Decision.** The plugin stays at `plugins/civpt-sample` inside the host
checkout and takes the contract crate by the relative path
`../../crates/ocs_plugin_api`; the host branch `plugin/civpt-simplification` is
checked out there. A Git dependency on the branch in the plugin's `Cargo.toml`
would build the contract's whole dependency tree from the fork for a plugin
that already sits beside the crate.

**Decision.** `plugins/civpt-sample` is a clone of `github.com/schoeller/civpt`.
Before, the folder held the same sources without a repository.
