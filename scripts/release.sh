#!/usr/bin/env bash
# Bump Recordify's version, commit, tag, and push so GitHub Actions publishes installers.
#
# Usage:
#   ./scripts/release.sh                  # bump patch (0.2.18 -> 0.2.19)
#   ./scripts/release.sh patch|minor|major
#   ./scripts/release.sh 0.2.19
#   ./scripts/release.sh 0.2.19 -m "Ship Minecraft/java per-app audio listing"
#
# Options:
#   -m, --message MSG   Commit message (default: "Ship vX.Y.Z")
#   --dry-run           Print what would happen; don't write/commit/push
#   --no-push           Commit + tag locally only
#   -h, --help          Show this help

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

usage() {
  sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
}

die() {
  echo "error: $*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

need git
need node
need cargo
need python3

BUMP="patch"
EXPLICIT=""
MESSAGE=""
DRY_RUN=0
NO_PUSH=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --no-push)
      NO_PUSH=1
      shift
      ;;
    -m|--message)
      [[ $# -ge 2 ]] || die "$1 requires a message"
      MESSAGE="$2"
      shift 2
      ;;
    patch|minor|major)
      BUMP="$1"
      shift
      ;;
    [0-9]*.[0-9]*.[0-9]*)
      EXPLICIT="$1"
      shift
      ;;
    *)
      die "unknown argument: $1 (try --help)"
      ;;
  esac
done

current_version() {
  node -p "require('./package.json').version"
}

bump_semver() {
  local ver="$1" kind="$2"
  python3 - "$ver" "$kind" <<'PY'
import sys
ver, kind = sys.argv[1], sys.argv[2]
parts = ver.split(".")
if len(parts) != 3 or not all(p.isdigit() for p in parts):
    sys.exit(f"invalid semver: {ver}")
major, minor, patch = map(int, parts)
if kind == "major":
    major, minor, patch = major + 1, 0, 0
elif kind == "minor":
    minor, patch = minor + 1, 0
elif kind == "patch":
    patch += 1
else:
    sys.exit(f"unknown bump kind: {kind}")
print(f"{major}.{minor}.{patch}")
PY
}

set_versions() {
  local ver="$1"
  python3 - "$ver" <<'PY'
import json, pathlib, re, sys

ver = sys.argv[1]
root = pathlib.Path(".")

# Cargo.toml [workspace.package] version
cargo = root / "Cargo.toml"
text = cargo.read_text()
if "[workspace.package]" not in text:
    sys.exit("Cargo.toml missing [workspace.package]")
# Replace only the first `version = "..."` that appears after [workspace.package].
parts = text.split("[workspace.package]", 1)
head, rest = parts[0], parts[1]
new_rest, n = re.subn(r'(?m)^(version\s*=\s*")[^"]+(")', rf"\g<1>{ver}\2", rest, count=1)
if n != 1:
    sys.exit("could not update Cargo.toml workspace version")
cargo.write_text(head + "[workspace.package]" + new_rest)

# package.json
pkg_path = root / "package.json"
pkg = json.loads(pkg_path.read_text())
pkg["version"] = ver
pkg_path.write_text(json.dumps(pkg, indent=2) + "\n")

# src-tauri/tauri.conf.json
tauri_path = root / "src-tauri" / "tauri.conf.json"
tauri = json.loads(tauri_path.read_text())
tauri["version"] = ver
tauri_path.write_text(json.dumps(tauri, indent=2) + "\n")

print(f"updated Cargo.toml, package.json, src-tauri/tauri.conf.json → {ver}")
PY
}

CURRENT="$(current_version)"
if [[ -n "$EXPLICIT" ]]; then
  NEW="$EXPLICIT"
else
  NEW="$(bump_semver "$CURRENT" "$BUMP")"
fi

[[ "$NEW" != "$CURRENT" ]] || die "new version equals current version ($CURRENT)"

BRANCH="$(git branch --show-current)"
MSG="${MESSAGE:-Ship v$NEW}"

echo "Recordify release"
echo "  current : $CURRENT"
echo "  next    : $NEW  (tag v$NEW)"
echo "  branch  : $BRANCH"
echo "  message : $MSG"
echo "  push    : $([[ $NO_PUSH -eq 1 ]] && echo no || echo yes)"
echo

if [[ $DRY_RUN -eq 1 ]]; then
  echo "(dry-run) would bump versions, commit, tag v$NEW, and push"
  exit 0
fi

[[ "$BRANCH" == "main" ]] || die "must be on main (currently on $BRANCH)"
if git rev-parse "v$NEW" >/dev/null 2>&1; then
  die "tag v$NEW already exists locally"
fi
if git ls-remote --tags origin "refs/tags/v$NEW" 2>/dev/null | grep -q .; then
  die "tag v$NEW already exists on origin"
fi

# Refuse unexpected untracked junk. echoclip/ and .tmp/ are local-only.
# The release script itself is always included when new.
if git status --porcelain | grep -E '^\?\?' | grep -Ev '^\?\? (echoclip/|\.tmp/|scripts/release\.sh)' | grep -q .; then
  echo "untracked files present (excluding echoclip/, .tmp/, scripts/release.sh):" >&2
  git status --porcelain | grep -E '^\?\?' | grep -Ev '^\?\? (echoclip/|\.tmp/|scripts/release\.sh)' >&2
  die "clean up untracked files first, or add them intentionally"
fi

set_versions "$NEW"

# Refresh Cargo.lock package versions, then verify --locked for CI.
cargo metadata --format-version 1 --no-deps >/dev/null
cargo check --workspace >/dev/null
cargo check --workspace --locked >/dev/null

# Stage version files, the release script, and any modified tracked sources.
git add Cargo.toml Cargo.lock package.json src-tauri/tauri.conf.json scripts/release.sh
# Include modified tracked files; never add echoclip/ or .tmp/.
while IFS= read -r path; do
  [[ -z "$path" ]] && continue
  case "$path" in
    echoclip/*|.tmp/*) continue ;;
  esac
  git add -- "$path"
done < <(git diff --name-only; git diff --cached --name-only)

if git diff --cached --quiet; then
  die "nothing to commit after version bump"
fi

git commit -m "$MSG"
git tag "v$NEW"

if [[ $NO_PUSH -eq 1 ]]; then
  echo "created commit + tag v$NEW locally (not pushed)"
  exit 0
fi

git push origin HEAD "v$NEW"

echo
echo "pushed v$NEW — GitHub Actions will build installers and publish:"
echo "  https://github.com/Madan-bhat/recordify/releases/tag/v$NEW"
echo "  https://github.com/Madan-bhat/recordify/actions"
