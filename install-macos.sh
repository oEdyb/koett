#!/bin/zsh
set -euo pipefail

project_dir=${0:A:h}
app_path="/Applications/Koett.app"
legacy_app_path="/Applications/Local Voice Input.app"
stage_dir=$(mktemp -d)
stage_app="$stage_dir/Koett.app"
incoming_app="/Applications/.Koett-install-$$.app"
backup_app="/Applications/.Koett-backup-$$.app"
signing_identity=${KOETT_CODESIGN_IDENTITY:-}
new_app_installed=0
restore_legacy_on_failure=0

cleanup() {
    local exit_status=$?
    trap - EXIT
    rm -rf "$stage_dir" "$incoming_app"

    if (( exit_status != 0 && new_app_installed == 1 )); then
        rm -rf "$app_path"
    fi

    if [[ -e "$backup_app" ]]; then
        if (( exit_status == 0 )); then
            rm -rf "$backup_app"
        else
            mv "$backup_app" "$app_path"
            "$app_path/Contents/MacOS/koett" --register-login 2>/dev/null || true
            open -n -g "$app_path" 2>/dev/null || true
            print -u2 "The previous Koett version was restored."
        fi
    fi
    if (( exit_status != 0 && restore_legacy_on_failure == 1 )); then
        local legacy_restored=1
        "$legacy_app_path/Contents/MacOS/hold-to-talk" --register-login \
            2>/dev/null || legacy_restored=0
        open -n -g "$legacy_app_path" 2>/dev/null || legacy_restored=0
        if (( legacy_restored == 1 )); then
            print -u2 "The previous Local Voice Input app was restarted."
        else
            print -u2 "The previous Local Voice Input app could not be fully restored."
        fi
    fi
    exit "$exit_status"
}
trap cleanup EXIT

cd "$project_dir"
if ! command -v swift >/dev/null 2>&1; then
    print -u2 "Swift is required. Run: xcode-select --install"
    exit 1
fi
if ! command -v cmake >/dev/null 2>&1; then
    print -u2 "CMake is required to build the local meeting decoder."
    exit 1
fi
swift build -c release --product koett
swift build -c release --product koett-meeting-asr
meeting_products="$(swift build -c release --show-bin-path)"
meeting_library="$("$project_dir/scripts/build-meeting-whisper.sh")"

resource_bundle=".build/release/Koett_Koett.bundle"
kernel_bundle="$meeting_products/cohere-metal_CohereMetal.bundle"
if [[ ! -d "$resource_bundle" || ! -d "$kernel_bundle" ]]; then
    echo "Koett renderer or speech resources were not built." >&2
    exit 1
fi

mkdir -p "$stage_app/Contents/MacOS" "$stage_app/Contents/Resources"
cp ".build/release/koett" "$stage_app/Contents/MacOS/koett"
cp "Packaging/Info.plist" "$stage_app/Contents/Info.plist"
source_commit=$(git -C "$project_dir" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ -n "$(git -C "$project_dir" status --porcelain 2>/dev/null)" ]]; then
    source_commit="$source_commit-dirty"
fi
plutil -insert KoettSourceCommit -string "$source_commit" "$stage_app/Contents/Info.plist"
ditto "$resource_bundle" \
    "$stage_app/Contents/Resources/Koett_Koett.bundle"
ditto "$kernel_bundle" "$stage_app/Contents/Resources/${kernel_bundle:t}"
cp "Packaging/Notices/cohere-metal-LICENSE.txt" "$stage_app/Contents/Resources/"

if [[ -z "$signing_identity" ]]; then
    signing_identity=$(security find-identity -v -p codesigning | awk \
        '/"Developer ID Application:/ && !found { print $2; found = 1 }')
fi
if [[ -z "$signing_identity" ]]; then
    signing_identity=$(security find-identity -v -p codesigning | awk \
        '/"Apple Development:/ && !found { print $2; found = 1 }')
fi

if [[ -z "$signing_identity" ]]; then
    signing_identity="-"
    print -u2 "Warning: no Apple Development signing identity was found."
    print -u2 "This ad-hoc build can require new macOS privacy approval after an update."
else
    echo "Signing Koett with a stable identity."
fi

"$project_dir/scripts/stage-meeting-worker.sh" "$stage_app" "$meeting_products" "$meeting_library" "$signing_identity"
"$project_dir/scripts/embed-sparkle.sh" "$stage_app" "$signing_identity"

codesign --force --options runtime \
    --entitlements "$project_dir/Packaging/Koett.entitlements" \
    --sign "$signing_identity" "$stage_app"
codesign --verify --deep --strict "$stage_app"

designated_requirement() {
    codesign -d -r- "$1" 2>/dev/null | sed -n 's/^designated => //p'
}

# macOS ties Microphone, Accessibility, Screen Recording and Automation grants
# to the designated requirement. A different requirement makes macOS ask for
# every permission again, so refuse that unless it is intended.
if [[ -e "$app_path" ]]; then
    installed_requirement=$(designated_requirement "$app_path")
    staged_requirement=$(designated_requirement "$stage_app")
    if [[ "$installed_requirement" == *"anchor apple"* \
        && "$installed_requirement" != "$staged_requirement" \
        && "${KOETT_ALLOW_SIGNATURE_CHANGE:-}" != 1 ]]; then
        print -u2 "This build is signed differently from the installed Koett."
        print -u2 "Installed: $installed_requirement"
        print -u2 "This build: $staged_requirement"
        print -u2 "macOS would ask for every permission again. Koett was not updated."
        print -u2 "Set KOETT_CODESIGN_IDENTITY to the installed identity, or rerun with KOETT_ALLOW_SIGNATURE_CHANGE=1."
        exit 1
    fi
fi

ditto "$stage_app" "$incoming_app"
codesign --verify --deep --strict "$incoming_app"

if [[ ! -e "$app_path" \
    && -x "$legacy_app_path/Contents/MacOS/hold-to-talk" ]]; then
    "$legacy_app_path/Contents/MacOS/hold-to-talk" --unregister-login
    restore_legacy_on_failure=1
    osascript -e 'tell application id "com.olledyberg.LocalVoiceInput" to quit' 2>/dev/null || true
    for _ in {1..20}; do
        if ! pgrep -f '^/Applications/Local Voice Input\.app/Contents/MacOS/hold-to-talk$' >/dev/null; then
            break
        fi
        sleep 0.25
    done
    if pgrep -f '^/Applications/Local Voice Input\.app/Contents/MacOS/hold-to-talk$' >/dev/null; then
        echo "Local Voice Input did not stop. Koett was not installed." >&2
        exit 1
    fi
fi

if [[ -e "$app_path" ]]; then
    # Keep the Login Item registered across upgrades. Unregistering and
    # registering again makes macOS post a new "Background Items Added"
    # notice on every install; the bundle keeps its path and identifier.
    osascript -e 'tell application id "com.olledyberg.Koett" to quit' 2>/dev/null || true
    for _ in {1..20}; do
        if ! pgrep -f '^/Applications/Koett\.app/Contents/MacOS/koett$' >/dev/null; then
            break
        fi
        sleep 0.25
    done
    if pgrep -f '^/Applications/Koett\.app/Contents/MacOS/koett$' >/dev/null; then
        echo "Koett did not stop. The update was cancelled." >&2
        exit 1
    fi
    mv "$app_path" "$backup_app"
fi
mv "$incoming_app" "$app_path"
new_app_installed=1
codesign --verify --deep --strict "$app_path"

"$app_path/Contents/MacOS/koett" --register-login
# A clean environment: T3 Code kills apps that carry a finished agent chat's variables.
env -i HOME="$HOME" PATH=/usr/bin:/bin open -n -g "$app_path"

echo "Installed and started Koett."
