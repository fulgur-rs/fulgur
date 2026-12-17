#!/usr/bin/env bash
# Compare CLI wiring with the same backend and metadata on both sides.
set -euo pipefail
cd "$(dirname "$0")/.."
bin_dir="${CARGO_TARGET_DIR:-target}/debug"
cargo build --locked -p fulgur-cli -p fulgur-dev --features fulgur-cli/raikiri
count=0
failed=0
while IFS= read -r -d '' fixture; do
    args=(render "$fixture" --engine raikiri --creation-date 2020-01-01T00:00:00Z -o -)
    production=$("$bin_dir/fulgur" "${args[@]}" | sha256sum)
    development=$("$bin_dir/fulgur-dev" "${args[@]}" | sha256sum)
    if [[ "$production" != "$development" ]]; then
        echo "Different Raikiri output for $fixture" >&2
        failed=$((failed + 1))
    fi
    count=$((count + 1))
done < <(find crates/fulgur-vrt/fixtures -type f -name '*.html' -print0)
echo "Raikiri CLI comparison: $count fixtures, $failed differences"
(( count > 0 && failed == 0 ))
