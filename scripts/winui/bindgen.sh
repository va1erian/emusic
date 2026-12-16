#!/usr/bin/env bash
# Regenerates crates/winui/src/bindings.rs (the WinUI 3 projection used by the
# WinUI frontend spike) from the Windows App SDK NuGet metadata.
#
#   scripts/winui/bindgen.sh            # Windows App SDK 2.7.2
#   WINAPPSDK_VERSION=2.8.0 scripts/winui/bindgen.sh
#
# Runs on any OS with cargo, curl and unzip. The filter is
# scripts/winui/types.txt: add a type there, rerun, commit the result.
# windows-bindgen 0.66 is the line that targets windows-core 0.62, the version
# the workspace already uses through win32ui; do not bump one without the other.
set -euo pipefail

version="${WINAPPSDK_VERSION:-2.7.2}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fetch() {
    local id="$1"
    local url="https://api.nuget.org/v3-flatcontainer/${id}/${version}/${id}.${version}.nupkg"
    mkdir -p "$work/pkg/$id"
    curl -sSfL -o "$work/pkg/$id.nupkg" "$url"
    unzip -qo "$work/pkg/$id.nupkg" -d "$work/pkg/$id"
}

for id in microsoft.windowsappsdk.winui microsoft.windowsappsdk.interactiveexperiences microsoft.windowsappsdk.foundation; do
    fetch "$id"
done

winmds=(
    "$work"/pkg/microsoft.windowsappsdk.winui/metadata/*.winmd
    "$work"/pkg/microsoft.windowsappsdk.interactiveexperiences/metadata/10.0.18362.0/*.winmd
    "$work"/pkg/microsoft.windowsappsdk.foundation/metadata/*.winmd
)

mkdir -p "$work/gen/src"
cat > "$work/gen/Cargo.toml" <<'TOML'
[package]
name = "winui-bindgen"
version = "0.1.0"
edition = "2024"

[dependencies]
windows-bindgen = "=0.66.0"
TOML
cat > "$work/gen/src/main.rs" <<'RS'
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Warnings list members skipped for missing dependencies; that is the
    // point of the filter, so they are counted rather than fatal.
    let warnings = windows_bindgen::bindgen(args);
    eprintln!("{} warning lines", format!("{warnings}").lines().count());
}
RS

mapfile -t types < <(grep -v '^\s*$' "$root/scripts/winui/types.txt")

# `Windows.*` comes from the `windows` crate, except `Windows.UI.Xaml`, which
# `windows` 0.62 no longer ships (WinUI's metadata API still uses its TypeName).
cargo run --quiet --release --manifest-path "$work/gen/Cargo.toml" -- \
    --in default "${winmds[@]}" \
    --out "$root/crates/winui/src/bindings.rs" \
    --reference windows,skip-root,Windows.Foundation \
    --reference windows,skip-root,Windows.Graphics \
    --reference windows,skip-root,Windows.UI.Core \
    --reference windows,skip-root,Windows.UI.Text \
    --reference windows,skip-root,Windows.ApplicationModel \
    --implement \
    --filter "${types[@]}"

echo "wrote crates/winui/src/bindings.rs ($(wc -l < "$root/crates/winui/src/bindings.rs") lines)"
