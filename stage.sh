#!/usr/bin/env bash
# Build the plugin and put a package folder into a stage directory:
#   bash stage.sh <stage directory>
# The host finds the plugin when it starts with OCS_PLUGINS_DIR=<stage directory>.
set -euo pipefail
stage=${1:?usage: stage.sh <stage directory>}
package=$(cd "$(dirname "$0")" && pwd)
cd "$package"
# build.sh names the build folder after the folder it runs in; it sits beside the clone.
bash /home/sebastianschoeller/opencode/plugin_api/ProjectManagement/scripts/build.sh build
library="$package/../../../target-$(basename "$package")/debug/libcivpt_sample.so"
mkdir -p "$stage/civpt.sample"
# A copy, not a link: the build folder lies outside the stage folder.
cp "$library" "$stage/civpt.sample/civpt.sample.so"
cp "$package/plugin.toml" "$stage/civpt.sample/plugin.toml"
echo "staged $stage/civpt.sample"
