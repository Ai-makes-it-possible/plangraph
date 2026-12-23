//! The stand-ins for the programs the publisher starts, and the folder modes of its tests.

use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
};

/// Refuse a link or a file: a folder mode would make a file executable.
fn assert_folder(path: &Path) {
    let folder = fs::symlink_metadata(path).unwrap().is_dir();
    assert!(folder, "{} is no real folder", path.display());
}

/// Give the owner all rights on a folder.
pub(crate) fn open_folder(path: &Path) {
    assert_folder(path);
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// Take the right to write into a folder away.
pub(crate) fn make_read_only(path: &Path) {
    assert_folder(path);
    fs::set_permissions(path, fs::Permissions::from_mode(0o500)).unwrap();
}

#[test]
fn the_folder_helpers_refuse_a_file() {
    let file = tempfile::NamedTempFile::new().unwrap();
    for helper in [open_folder, make_read_only] {
        assert!(std::panic::catch_unwind(|| helper(file.path())).is_err());
    }
}

/// Stands in for npm on PATH. The files of the ui/ fixture steer it; it names the bundle by its
/// content, as the real build does. It keeps its records in its package cache.
pub(super) const NPM: &str = r#"#!/bin/sh
out=$npm_config_cache
mkdir -p "$out"
env > "$out/npm-env"
nice >> "$out/npm-nice"
ls -A "$HOME" > "$out/npm-home-held"
echo "$*" >> "$out/npm-calls"
if test -f probe; then
    echo "$1" >> "$out/looked"
    while read -r path; do test -e "$path" && echo "$1 sees $path" >> "$out/seen"; done < probe
    touch "$(dirname "$0")/planted" 2>/dev/null && echo "$1 wrote the node folder" >> "$out/seen"
fi
test -f real-home && ls -A "$(cat real-home)" 2>/dev/null | sed "s/^/$1 /" >> "$out/real-home"
test -f port && { bash -c "exec 3<>/dev/tcp/127.0.0.1/$(cat port)" 2>/dev/null \
    && echo "$1 connected" || echo "$1 cut off"; } >> "$out/net"
if test -f seal && test "$1" = run; then
    for at in . "$HOME"; do
        mkdir -p "$at/sealed/inner"
        echo x > "$at/sealed/inner/file"
        ln -s "$(cat seal)" "$at/sealed/link"
        chmod 000 "$at/sealed/inner" "$at/sealed"
    done
fi
test -f broken && exit 1
test -f shut && { chmod 000 .; exit 1; }
test -f slow && { setsid sh -c 'echo > "$1/started"; sleep 3; echo > "$1/survived"' sh "$out" &
    sleep 30; }
test "$1" = run || exit 0
mkdir -p dist/assets
word=$(cat src/main.js)
sed "s/@@/$word/" index.html > dist/index.html
cp src/main.js "dist/assets/index-$word.js"
test -f empty && echo '<html></html>' > dist/index.html
test -f nobundle && rm "dist/assets/index-$word.js"
test -f noworker && echo 'new URL(`gone.js`,import.meta.url)' >> "dist/assets/index-$word.js"
test -f nostyle && sed -i 's|</html>|<link href="./assets/gone.css"></html>|' dist/index.html
test -f extra && while read -r name; do mkdir -p "dist/$(dirname "$name")"; echo x > "dist/$name"; done < extra
test -f linked && ln -s ../index.html dist/assets/linked.js
test -d tests && cp tests/* dist/assets/
true
"#;

/// Stands in for `pg-spawnd agents-view --publish`: masks the stored view by the current words.
pub(super) const SPAWND: &str = r#"#!/bin/sh
test "$*" = "agents-view --publish" || exit 2
test -f "$HOME/spawnd-broken" && exit 1
text=$(cat "$HOME/.local/state/plangraph/agents-view.json") || exit 1
if test -f "$PLANGRAPH_SCRUB_WORDS"; then
    while read -r word; do text=$(printf '%s' "$text" | sed "s/$word/[masked]/g"); done < "$PLANGRAPH_SCRUB_WORDS"
fi
printf '%s\n' "$text"
"#;

/// Lay out npm as a node installation does: `node` in `bin`, npm as a link there to the
/// program under `lib`.
pub(super) fn install_npm(prefix: &Path, script: &str) {
    let program = prefix.join("lib/node_modules/npm/bin/npm-cli.js");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::create_dir_all(prefix.join("bin")).unwrap();
    pg_worker_core::executable_test_support::write_executable(program, script);
    pg_worker_core::executable_test_support::write_executable(
        prefix.join("bin/node"),
        "#!/bin/sh\nexit 0\n",
    );
    symlink(
        "../lib/node_modules/npm/bin/npm-cli.js",
        prefix.join("bin/npm"),
    )
    .unwrap();
}
