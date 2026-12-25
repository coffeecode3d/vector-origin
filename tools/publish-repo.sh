#!/bin/bash
# publish-repo.sh ARCH DIR: uploads the pacman repository files that
# build-package wrote into DIR to the GitHub release tagged repo-ARCH.
# Needs gh authenticated (GH_TOKEN in CI).
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 ARCH DIR" >&2
  exit 2
fi
arch=$1
dir=$(cd "$2" && pwd)
repo=${GITHUB_REPOSITORY:-coffeecode3d/vector-origin}
tag="repo-$arch"

if ! gh release view "$tag" --repo "$repo" >/dev/null 2>&1; then
  gh release create "$tag" --repo "$repo" \
    --title "Vector Origin pacman repository ($arch)" \
    --notes "Pacman repository for Vector Origin on $arch. Add it with tools/install.sh from the vector-origin repository."
fi

# Packages first, then the databases that point at them; otherwise a pacman
# that syncs mid-upload could see checksums for a package not there yet.
shopt -s nullglob
packages=("$dir"/vector-origin-*.pkg.tar.*)
[ "${#packages[@]}" -gt 0 ] || { echo "no packages in $dir" >&2; exit 1; }
for file in "${packages[@]}"; do
  gh release upload "$tag" "$file" --repo "$repo" --clobber
done
for name in vector-origin.db vector-origin.db.tar.gz vector-origin.files vector-origin.files.tar.gz; do
  gh release upload "$tag" "$dir/$name" --repo "$repo" --clobber
done

# Drop older packages and other leftovers from the release.
list=$(mktemp)
trap 'rm -f "$list"' EXIT
ls -1 "$dir" | sort > "$list"
gh release view "$tag" --repo "$repo" --json assets --jq '.assets[].name' |
while IFS= read -r asset; do
  grep -Fxq "$asset" "$list" ||
    gh release delete-asset "$tag" "$asset" --repo "$repo" -y
done

echo "published $tag from $dir"
