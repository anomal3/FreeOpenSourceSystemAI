#!/usr/bin/env bash
# Refresh .github/ci/durations.tsv from a finished `scenarios` run:
#   bash .github/ci/durations.sh <run id>
# The shards are balanced by these seconds (`xtask test --shard --durations`);
# a scenario missing from the file counts as 60 s.
set -euo pipefail
run=${1:?run id}
repo=${GITHUB_REPOSITORY:-anomal3/FreeOpenSourceSystemAI}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
gh run download "$run" -R "$repo" -p 'results-*' -D "$tmp"
out="$(dirname "$0")/durations.tsv"
{
  echo "# Seconds per scenario (x86_64 debug, KVM, -j 2) for \`xtask test --shard --durations\`."
  echo "# From run $run ($(date -u +%d.%m)); refresh with .github/ci/durations.sh <run id>."
  # results-K.tsv: shard, status, scenario, arch, profile, seconds, log, error.
  cat "$tmp"/*/*.tsv | awk -F'\t' 'NF >= 6 && $3 !~ /^\(/ { if ($6 > max[$3]) max[$3] = $6 } END { for (s in max) printf "%s\t%d\n", s, max[s] }' | sort
} > "$out"
echo "$(grep -vc '^#' "$out") scenario(s) -> $out"
