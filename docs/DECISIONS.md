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

## Phase 2: the read grant is handled by the contract

**Decision.** The contract handles the read grant: `ops::ReadGrant` is the
grant a plugin holds (the answer of `entity.read_grant@1`), and
`ops::read_with_grant` runs a read under it, acquiring a grant when the plugin
holds none and running a read again once under a freshly acquired grant when
the host refuses the one it named. `HostApi` offers both as default methods,
`acquire_read_grant` and `read_with_grant`, built on `op_invoke`. The refusal
codes of a grant and the naming of the grant on every item of a read are the
contract's, so no plugin parses its items' JSON to add an argument, and none
matches the codes. One refusal type, `ops::OpRefusal`, is read from an item or
an answer (`OpItemOutcome::refusal`, `OpResponse::first_refusal`); the plugin
no longer builds refusals from an outcome in two places.

**Deliberately not done.** A stricter form, where the host attributes reads to
the plugin's channel and `grant_id` leaves the wire, changes the protocol for
every host; it is collected as an upstream proposal.

## Phase 3: the panel registers once; the table is refreshed explicitly

**Decision.** The contract gained an explicit table refresh (`HostApi::refresh_table` with
the request `RefreshPanelTable`, API v65): the host loads the first page of every
host-paged table of the panel again, as it did at the registration, and nothing else of the
panel changes. Before, the editor re-registered the whole panel to make the host reload the
table: the status text was kept out of the definition and a count of loads was inside it so
that the new definition differed from the old. The editor now registers the panel once per
drawing (again only when the drawing's grant changes), writes its status as the value of a
plain label, and asks for the table to be refreshed after a change. Reloading by
re-registration no longer exists, and neither does the load counter.

**Deliberately not done.** The host serves the pages of a host-paged table, so it could
load them again itself when the drawing changed; that is collected as an upstream
proposal instead of being built here.

## Phase 4: a dialog's answers reach the editor typed

**Decision.** The contract gained `CommandStep::Run { command, values }`: an
interactive command's dialog answer ends the command with the command the plugin
wants run and the typed answers of the dialog beside it; the host hands them to
`BuiltinPlugin::run` (the request `Run`, API v65) and runs the command while the
window keeps drawing, or waits for it when it cannot. Before, the dialogs built a
command line from their answers (a number was formatted and parsed again, a
text was put in double quotes and lost the quotes it held), and the editor read
the line back; a value the dialog could not use went through a command of its
own that only showed a text. Now the dialogs hand the answers over and the
editor reads them and refuses what it cannot use, where the reason is shown; a
line typed on the command line is read as before.

## Phase 5 (design gate B): typed operation arguments — declined

**Decision.** Not done. The arguments of an operation item stay JSON text: the
plugin builds a value and turns it into text for each item, and the host and the
stand-in parse that text. Carrying the value itself would change the wire format
of every request (a host and its plugins move together, and the host's operation
code changes with it), for no gain in what the editor can do. It is kept as a
possible later change of the host (see `UPSTREAM_PROPOSALS.md`).

## Phase 6: one place for the remaining duplication

**Decision.** The largest point number is defined once, in the editor (phase 4
left the dialogs without it); a refusal is the contract's `OpRefusal` everywhere,
and the two comparisons of a refusal's code that remain are the editor's own rules
(a conflict, a point listed by groups). The action of a press on a table row
(`select`, `activate` with the fields `ref` and `kind`) is read by the contract
(`HostNotification::row_action`, API v65, no wire change), so the plugin compares
no action text and reads no field key for it; before, that would have been the
third upstream proposal.

## Layout

**Decision.** The plugin stays at `plugins/civpt-sample` inside the host
checkout and takes the contract crate by the relative path
`../../crates/ocs_plugin_api`; the host branch `plugin/civpt-simplification` is
checked out there. A Git dependency on the branch in the plugin's `Cargo.toml`
would build the contract's whole dependency tree from the fork for a plugin
that already sits beside the crate.

**Decision.** `plugins/civpt-sample` is a clone of `github.com/schoeller/civpt`.
Before, the folder held the same sources without a repository.
