#!/usr/bin/env bash
# Which heavy scenarios this runner can run (.github/ci/heavy-scenarios.txt).
#
# Run from the repo root. Prints `skip=<comma list>` (for $GITHUB_OUTPUT),
# appends the FOSSAI_WITH_* switches of the present groups to $GITHUB_ENV and
# writes a Markdown table of the groups to the file named by $1 (optional).
set -euo pipefail

list="$(dirname "$0")/heavy-scenarios.txt"
md="${1:-/dev/null}"
skip=()
{
  echo "| Группа | Сценарии | Почему пропущены |"
  echo "|---|---|---|"
} > "$md"

while IFS= read -r line || [[ -n "$line" ]]; do
  [[ -z "${line// /}" || "$line" == \#* ]] && continue
  IFS='|' read -r group files envs names <<< "$line"
  group=$(echo $group); files=$(echo $files); envs=$(echo $envs); names=$(echo $names)
  missing=()
  IFS=',' read -ra wanted <<< "$files"
  for f in "${wanted[@]}"; do
    [[ -e "$f" ]] || missing+=("$f")
  done
  if (( ${#missing[@]} )); then
    read -ra these <<< "$names"
    skip+=("${these[@]}")
    echo "| $group | $names | нет ${missing[*]} |" >> "$md"
  elif [[ "$envs" != "-" ]]; then
    IFS=',' read -ra switches <<< "$envs"
    for e in "${switches[@]}"; do
      echo "$e=1" >> "${GITHUB_ENV:-/dev/null}"
    done
  fi
done < "$list"

# The same scenario may be listed by two groups.
printf 'skip=%s\n' "$(printf '%s\n' "${skip[@]}" | sort -u | paste -sd, -)"
