# civpt: the sample point editor

`civpt.sample` is a sample plugin for OpenCAD Studio: an editor for COGO points and point groups that is built only on the host-operated plugin API (registered kinds, generic record paths, host-paged tables, declared commands).

## Where the plugin builds

The crate reads the contract crate by a relative path (`../../crates/ocs_plugin_api`), so it builds inside a checkout of OpenCAD Studio, in the folder `plugins/civpt-sample` of that checkout:

```
cd <checkout of OpenCAD Studio>/plugins
git clone https://github.com/schoeller/civpt civpt-sample
bash civpt-sample/stage.sh <stage directory>
```

`stage.sh` builds the plugin and puts a package folder `civpt.sample` into the stage directory. The host loads it when it starts with `OCS_PLUGINS_DIR=<stage directory>`.

The checkout must hold the host API the plugin declares (see `api_version` in `plugin.toml`): API v65 of the host branch `plugin/civpt-simplification` (upstream request [#4657](https://github.com/HakanSeven12/OpenCADStudio/pull/4657)), which the plugin needs for the request path a notification carries and for the grant handling of reads.

## Tests

```
cd civpt-sample
ORCH_WORKER=civpt bash <path to>/ProjectManagement/scripts/build.sh test --locked
```

The tests run against a stand-in host in the plugin itself (`src/fake.rs`); no running editor is needed. The build script is part of the project management folder of the plugin API project; outside that project, `cargo test --locked` builds the same tests in the plugin's own build folder.

## Layout

- `src/editor.rs`: the editor (panels, commands, the table of points)
- `src/ops.rs`: the requests the editor sends to the host
- `src/bus.rs`, `src/dialogs.rs`: the transport to the host and its panels
- `src/fake.rs`: the stand-in host for the tests
- `plugin.toml`, `point_editor.svg`: the plugin's manifest and icon
