#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "Usage: $0 <plutus-tag>" >&2
    exit 1
fi

tag="$1"
repo="${PLUTUS_REPO:-https://github.com/IntersectMBO/plutus.git}"
script_dir="$(cd "$(dirname "$0")" && pwd)"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

git clone --depth 1 --branch "$tag" --filter=blob:none --sparse "$repo" "$tmp/plutus"
git -C "$tmp/plutus" sparse-checkout set plutus-conformance/test-cases/uplc/evaluation

cp "$tmp/plutus/plutus-conformance/LICENSE" "$script_dir/LICENSE"
cp "$tmp/plutus/plutus-conformance/NOTICE" "$script_dir/NOTICE"

eval_dir="$tmp/plutus/plutus-conformance/test-cases/uplc/evaluation"
file_list="$tmp/files.txt"
(
    cd "$eval_dir"
    find . -type f \( -name '*.flat' -o -name '*.flat.expected' -o -name '*.budget.expected' \) \
        | sed 's|^\./||' \
        | LC_ALL=C sort
) > "$file_list"

archive="$script_dir/conformance-${tag}.tar.gz"
COPYFILE_DISABLE=1 tar -cf - -C "$eval_dir" -T "$file_list" | gzip -n -9 > "$archive"

echo "Wrote $archive ($(wc -l < "$file_list" | tr -d ' ') files, $(wc -c < "$archive" | tr -d ' ') bytes)"
