#!/usr/bin/env bash
# Pack the heavy test packages built on this PC for the cloud scenario run
# (.github/workflows/scenarios.yml): one deps-<arch>-<group>.tar.gz per group
# of .github/ci/heavy-scenarios.txt whose files are all here, with paths from
# the repo root. Nothing secret goes in: no build/keys, only packages and
# programs that the images carry anyway.
#
#   bash .github/ci/pack-test-deps.sh            # -> build/test-deps/*.tar.gz
#   gh release create test-deps --prerelease --title "Test packages for CI" \
#      --notes "Heavy packages for the scenario run in GitHub Actions" build/test-deps/*.tar.gz
#   # later, to refresh:
#   gh release upload test-deps build/test-deps/*.tar.gz --clobber
#
# A release asset may be at most 2 GiB; a bigger group is reported and left out.
set -euo pipefail
cd "$(dirname "$0")/../.."
arch="${ARCH:-x86_64}"
out=build/test-deps
mkdir -p "$out"
declare -A seen=()

while IFS= read -r line || [[ -n "$line" ]]; do
  [[ -z "${line// /}" || "$line" == \#* ]] && continue
  IFS='|' read -r group files _ _ <<< "$line"
  group=$(echo $group); files=$(echo $files)
  IFS=',' read -ra wanted <<< "$files"
  todo=()
  missing=0
  for f in "${wanted[@]}"; do
    [[ -e "$f" ]] || { echo "$group: no $f - skipped"; missing=1; break; }
    # A file shared by several groups (debian-12.fpk) goes into one archive.
    [[ -n "${seen[$f]:-}" ]] || todo+=("$f")
  done
  (( missing )) && continue
  case "$group" in
    obsos) for f in build/linux/depsprobe-"$arch" build/linux/servoprobe-"$arch"; do [[ -e "$f" ]] && todo+=("$f"); done ;;
    craft) for f in build/linux/craft-* build/linux/*craft-"$arch".version; do [[ -e "$f" ]] && todo+=("$f"); done ;;
  esac
  (( ${#todo[@]} )) || continue
  file="$out/deps-$arch-$group.tar.gz"
  echo "$group: ${todo[*]}"
  tar -czf "$file" "${todo[@]}"
  size=$(wc -c < "$file")
  if (( size > 2000000000 )); then
    echo "$group: $file is $size bytes, over the 2 GiB asset limit - removed"
    rm -f "$file"
    continue
  fi
  for f in "${todo[@]}"; do seen[$f]=1; done
done < .github/ci/heavy-scenarios.txt

ls -la "$out"
