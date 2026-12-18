use pg_worker_core::executable_test_support::write_private_executable;
use std::path::Path;

/// Install the combo-list stand-in, which authenticates to the fixture with the CLI data file.
pub(super) fn install(home: &Path) {
    write_private_executable(
        home.join("omniroute"),
        r#"#!/bin/sh
set -eu
[ "$#" -eq 5 ] && [ "$1" = --output ] && [ "$2" = json ] &&
    [ "$3" = --no-color ] && [ "$4" = combo ] && [ "$5" = list ] || exit 91
[ -z "${OMNIROUTE_API_KEY+x}" ] || exit 91
IFS= read -r assignment < "$DATA_DIR/.env"
case "$assignment" in
    OMNIROUTE_API_KEY=?*) ;;
    *) exit 91 ;;
esac
response=$(printf 'header = "Authorization: Bearer %s"\n' "${assignment#OMNIROUTE_API_KEY=}" |
    curl --silent --show-error --max-time 5 --config - --write-out '|%{http_code}' "$OMNIROUTE_BASE_URL/api/combos")
status=${response##*|}
if [ "$status" = 200 ]; then
    printf '%s\n' "${response%|*}"
else
    printf '{"combos":[],"error":"HTTP %s"}\n' "$status"
    exit 1
fi
"#,
    );
}
