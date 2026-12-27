#!/bin/sh
# Copies these pages to the GitHub wiki, which is a repository of its own.
# It overwrites what was edited there. Create its first page on the site once:
# https://github.com/Sn0wAlice/detox/wiki/_new
set -eu
cd "$(dirname "$0")"
out=$(mktemp -d)/wiki

git clone -q git@github.com:Sn0wAlice/detox.wiki.git "$out"
rm -f "$out"/*.md
for page in *.md; do
  # The wiki links to `Page`, the repository to `Page.md`.
  sed -E 's/\]\(([A-Za-z-]+)\.md(#[^)]*)?\)/](\1\2)/g' "$page" > "$out/$page"
done

cd "$out"
git add -A
git diff --cached --quiet && { echo "wiki already up to date"; exit; }
git commit -qm "docs: update from the repository"
git push -q
echo "published: https://github.com/Sn0wAlice/detox/wiki"
