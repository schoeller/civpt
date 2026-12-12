# Upstream proposals

Changes to the host that the sample plugin does not need to work, and that
were deliberately not built. Each one moves work into the host, which already
executes the operations and serves the panels.

## 1. The read grant belongs to the plugin's channel

Today every item of a read names the grant it uses (`grant_id` in its
arguments). The host knows which plugin and which drawing a request comes
from, so it can keep the grant itself and attribute a read to it: `grant_id`
would leave the wire, the contract's help of API v65 that names the grant on
each item would become unnecessary, and a plugin could not name a grant it was
never given. It changes the wire for every host and plugin, so it is one
change to make on its own.

## 2. The host loads a host-paged table again when the drawing changed

The host serves the pages of a host-paged table from the drawing itself. A
plugin whose table shows the drawing has to notice a change and ask for the
page to be loaded again (`HostApi::refresh_table`, API v65). The host knows
about each change of the drawing and could load the first page of every
table of the drawing in front again by itself. A plugin would then not
follow the change notifications for its tables.

## 3. Typed operation arguments (an open question, and the same question
for the panel action)

The arguments of an item of a request are JSON text. A value carried as a
value would spare every plugin the formatting of its requests and the host
the parsing of them, at the price of the wire format of a request. It is
left open as a possible later change.

The action of a press on a table row is covered now: the contract reads the
action and the row's object out of the notification
(`HostNotification::row_action`, API v65), so the plugin needs no knowledge of
the action's text or of the field keys. A typed variant of the notification
itself would be a wire change of the same kind as the one above.
