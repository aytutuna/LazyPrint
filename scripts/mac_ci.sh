#!/bin/bash
# The Apple jobs, run on the MacBook by SharedKit's mac/run.sh (see mac/remote.sh for the environment).
#   mac_ci.sh <macos|mac|ios-kit|ios-app|ios|test|testflight|macappstore>
# ios runs ios-kit and ios-app; test runs macos, mac and ios. testflight and macappstore sign with the team's API key
# and upload.
set -euo pipefail

cd "$(dirname "$0")/.."
root=$PWD
mkdir -p .scratch
job=${1:?usage: mac_ci.sh <job>}
. "$SHAREDKIT/mac/xcode.sh" 27.2

sims=()
trap 'for u in ${sims[@]+"${sims[@]}"}; do xcrun simctl shutdown "$u" || true; done' EXIT

# Boots the repo's own simulator, made on first use, and shuts it down on exit.
sim() { # <name> <device type> <iOS version>
  udid=$(bash "$SHAREDKIT/mac/sim.sh" "$1" "$2" "$3")
  sims+=("$udid")
  xcrun simctl bootstatus "$udid" -b
}

# The screens ScreenshotTests keeps, renamed from the export's own file names to their attachment names
# (02-print.png, ...) through the manifest the export writes.
export_screens() { # <xcresult> <out dir>
  rm -rf "$2"
  mkdir -p "$2"
  [ -d "$1" ] || { echo "No app test results to export"; return 0; }
  xcrun xcresulttool export attachments --path "$1" --output-path "$2"
  if [ -f "$2/manifest.json" ]; then
    python3 - "$2" <<'PY'
import json, os, re, sys
out = sys.argv[1]
with open(os.path.join(out, "manifest.json")) as f:
    tests = json.load(f)
for test in tests:
    for attachment in test.get("attachments", []):
        src = os.path.join(out, attachment.get("exportedFileName", ""))
        name = attachment.get("suggestedHumanReadableName", "")
        # The suggested name ends in "_<index>_<UUID>" before the extension.
        name = re.sub(r"(_\d+)?_[0-9A-Fa-f-]{36}(?=\.\w+$)", "", name)
        if not name or not src.endswith(".png") or not os.path.isfile(src):
            continue
        if not name.endswith(".png"):
            name += ".png"
        dst = os.path.join(out, name)
        if not os.path.exists(dst):
            os.rename(src, dst)
PY
  fi
  ls "$2"
  for f in "$2"/*.png; do
    [ -f "$f" ] && echo "$(basename "$f") $(sips -g pixelWidth -g pixelHeight "$f" | awk '/pixel/ {printf "%s ", $2}')"
  done
  return 0
}

macos() {
  swift --version
  swift build
  rm -rf .scratch/shots
  LAZYPRINT_SHOTS=$root/.scratch/shots swift test --parallel
  bash scripts/make_app.sh
  plutil -lint "dist/Lazy Print.app/Contents/Info.plist"
  codesign --verify --deep "dist/Lazy Print.app"
  # The Rust core's tests, which GitHub ran on a Mac runner too.
  (cd core && cargo test --workspace --locked)
  (cd core && cargo test --locked -p lazyprint-sheet)
}

# The sandboxed Mac App Store target, built with the Xcode macappstore uploads with, so a compiler or SDK break shows
# here and not at upload. Signed ad hoc, which still puts the entitlements in the binary.
mac() {
  xcodegen generate --spec mac/project.yml
  local out=$root/.scratch/mac-store
  xcodebuild build \
    -project mac/LazyPrintMacApp.xcodeproj \
    -scheme LazyPrintMacApp \
    -configuration Release \
    -destination generic/platform=macOS \
    -derivedDataPath "$out" \
    CODE_SIGN_IDENTITY=- \
    CODE_SIGNING_REQUIRED=NO \
    CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO
  local app="$out/Build/Products/Release/Lazy Print.app"
  plutil -lint "$app/Contents/Info.plist"
  plutil -lint "$app/Contents/Resources/PrivacyInfo.xcprivacy"
  codesign -d --entitlements :- "$app" > .scratch/entitlements.plist
  cat .scratch/entitlements.plist
  for key in app-sandbox network.client network.server print files.user-selected.read-write files.bookmarks.app-scope; do
    [ "$(/usr/libexec/PlistBuddy -c "Print :com.apple.security.$key" .scratch/entitlements.plist)" = true ] \
      || { echo "Missing entitlement: $key"; exit 1; }
  done
  if /usr/libexec/PlistBuddy -c "Print :com.apple.security.get-task-allow" .scratch/entitlements.plist >/dev/null 2>&1; then
    echo "get-task-allow is set"
    exit 1
  fi
  codesign -dv "$app" > .scratch/codesign.txt 2>&1
  grep -q runtime .scratch/codesign.txt
  /usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Contents/Info.plist" | grep -qx com.lazyprint.lazyprint
  /usr/libexec/PlistBuddy -c "Print :CFBundleName" "$app/Contents/Info.plist" | grep -qx "Lazy Print"
}

# The app's project and its UI tests, built once for a simulator (optimized, unsigned, which the Simulator allows).
build_app() { # <derived data>
  xcodegen generate --spec ios/project.yml
  xcodebuild build-for-testing \
    -project ios/LazyPrintiOS.xcodeproj \
    -scheme LazyPrintiOS \
    -configuration Release \
    -destination "platform=iOS Simulator,id=$udid" \
    -derivedDataPath "$1" \
    CODE_SIGNING_ALLOWED=NO
}

ui_tests() { # <derived data> <xcresult>
  rm -rf "$2"
  xcodebuild test-without-building \
    -project ios/LazyPrintiOS.xcodeproj \
    -scheme LazyPrintiOS \
    -configuration Release \
    -destination "platform=iOS Simulator,id=$udid" \
    -derivedDataPath "$1" \
    -resultBundlePath "$2" \
    CODE_SIGNING_ALLOWED=NO
}

# The shared Swift suite on the iOS Simulator, then the app's UI tests on an iPad.
ios-kit() {
  xcodebuild -version
  xcrun simctl list runtimes
  sim "Lazy Print CI" "iPhone 17 Pro Max" 26.5
  rm -rf .scratch/ios-tests.xcresult
  xcodebuild test \
    -scheme LazyPrint-Package \
    -configuration Release \
    -destination "platform=iOS Simulator,id=$udid" \
    -resultBundlePath "$root/.scratch/ios-tests.xcresult" \
    ENABLE_TESTABILITY=YES \
    CODE_SIGNING_ALLOWED=NO
  ipad
}

ipad() {
  sim "Lazy Print iPad CI" com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-16GB 26.5
  build_app "$root/.scratch/ipad-build"
  ui_tests "$root/.scratch/ipad-build" "$root/.scratch/ios-ipad-tests.xcresult" || { export_screens "$root/.scratch/ios-ipad-tests.xcresult" "$root/.scratch/ios-screenshots-ipad"; return 1; }
  export_screens "$root/.scratch/ios-ipad-tests.xcresult" "$root/.scratch/ios-screenshots-ipad"
}

ios-app() {
  sim "Lazy Print CI" "iPhone 17 Pro Max" 26.5
  build_app "$root/.scratch/app-build"
  ui_tests "$root/.scratch/app-build" "$root/.scratch/ios-app-tests.xcresult" || { export_screens "$root/.scratch/ios-app-tests.xcresult" "$root/.scratch/ios-screenshots"; return 1; }
  export_screens "$root/.scratch/ios-app-tests.xcresult" "$root/.scratch/ios-screenshots"
}

testflight() {
  local work=$root/.scratch/upload-ios
  rm -rf "$work"
  mkdir -p "$work"
  xcodegen generate --spec ios/project.yml
  # The archive is left unsigned and signed on export instead: an automatically signed archive wants a development
  # profile, which needs a registered device.
  bash "$SHAREDKIT/release/asc_archive.sh" --platform ios --project ios/LazyPrintiOS.xcodeproj --scheme LazyPrintiOS \
    --archive "$work/LazyPrint.xcarchive" --build-number "$MAC_BUILD_NUMBER" --team "$APPLE_TEAM_ID" --derived-data "$work/dd"
  # An unsigned build drops the entitlements, so the share extension and the app are signed ad hoc with theirs before
  # the export, which then signs them for real and keeps the app group.
  local app="$work/LazyPrint.xcarchive/Products/Applications/LazyPrint.app"
  codesign --force --sign - --entitlements ios/LazyPrintShare/LazyPrintShare.entitlements "$app/PlugIns/LazyPrintShare.appex"
  codesign --force --sign - --entitlements ios/LazyPrintiOS/LazyPrint.entitlements "$app"
  bash "$SHAREDKIT/mac/upload.sh" --archive "$work/LazyPrint.xcarchive" --team "$APPLE_TEAM_ID" --export-dir "$work/export"
  echo "UPLOADED TestFlight build $MAC_BUILD_NUMBER"
}

macappstore() {
  local work=$root/.scratch/upload-mac
  rm -rf "$work"
  mkdir -p "$work"
  xcodegen generate --spec mac/project.yml
  # Signed ad hoc, which keeps the sandbox entitlements in the binary, and for real on export, which also makes the
  # signed installer package.
  bash "$SHAREDKIT/release/asc_archive.sh" --platform macos --project mac/LazyPrintMacApp.xcodeproj --scheme LazyPrintMacApp \
    --archive "$work/LazyPrint.xcarchive" --build-number "$MAC_BUILD_NUMBER" --team "$APPLE_TEAM_ID" --derived-data "$work/dd"
  bash "$SHAREDKIT/mac/upload.sh" --archive "$work/LazyPrint.xcarchive" --team "$APPLE_TEAM_ID" --export-dir "$work/export"
  echo "UPLOADED Mac App Store build $MAC_BUILD_NUMBER"
}

case $job in
  macos|mac|ios-kit|ios-app|testflight|macappstore) "$job" ;;
  ios) ios-kit; ios-app ;;
  test) ios-kit; ios-app; macos; mac ;;
  *) echo "unknown job: $job" >&2; exit 2 ;;
esac
