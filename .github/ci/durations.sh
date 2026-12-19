#!/usr/bin/env bash
# Refresh .github/ci/durations.tsv from a finished `scenarios` run:
#   bash .github/ci/durations.sh <run id>
# The shards and the chain segments are balanced by these seconds
# (`xtask test --shard/--segment --durations`); a scenario missing from the
# file counts as 60 s. Merged with the old file: a passed run sets the value,
# a scenario that only failed keeps its old value (a failure is often a
# timeout and says nothing about the real length), a new one takes the
# failed seconds.
set -euo pipefail
run=${1:?run id}
repo=${GITHUB_REPOSITORY:-anomal3/FreeOpenSourceSystemAI}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
gh run download "$run" -R "$repo" -p 'results-*' -D "$tmp"
out="$(dirname "$0")/durations.tsv"
old="$tmp/old.tsv"
grep -v '^#' "$out" > "$old" 2>/dev/null || true
{
  echo "# Seconds per scenario (x86_64 debug, KVM, -j 2) for \`xtask test --shard/--segment --durations\`."
  echo "# Last merged from run $run ($(date -u +%d.%m)); refresh with .github/ci/durations.sh <run id>."
  # results-K.tsv: shard, status, scenario, arch, profile, seconds, log, error.
  cat "$tmp"/*/*.tsv | awk -F'\t' -v old="$old" '
    BEGIN { while ((getline line < old) > 0) { split(line, f, "\t"); if (f[2] != "") keep[f[1]] = f[2] } }
    NF >= 6 && $3 !~ /^\(/ && $2 != "SKIP" {
      if ($2 == "ok") { if ($6 > ok[$3]) ok[$3] = $6 }
      else if ($6 > bad[$3]) bad[$3] = $6
    }
    END {
      for (s in keep) val[s] = keep[s]
      for (s in bad) if (!(s in keep)) val[s] = bad[s]
      for (s in ok) val[s] = ok[s]
      for (s in val) printf "%s\t%d\n", s, val[s]
    }' | sort
} > "$out.new"
mv "$out.new" "$out"
echo "$(grep -vc '^#' "$out") scenario(s) -> $out"
