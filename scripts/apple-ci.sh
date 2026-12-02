#!/bin/bash
# Apple jobs of the CI (macos, ios, store-apple). They run on the Mac, not on GitHub:
#   scripts/apple-ci.sh [sha]
# Works in its own checkout, ~/LazyMail-ci (cloned on first use), detached at the sha
# (default: HEAD of the checkout this script sits in). The checkout is cleaned before and
# after, except its target/, which stays so the Rust build is incremental. Build products
# and DerivedData go in a temp folder that is removed at the end. Uses the simulator named
# Alazy (created if missing) and shuts down only that one. One run at a time, through
# ~/apple-ci.lock. Prints one result line per job. Exit 0 all passed, 3 passed with
# something not run (the macOS UI test without the console), 1 a failure, 2 setup problem.

REPO_URL=https://github.com/aytutuna/LazyMail.git
SRC=$HOME/LazyMail-ci
SIM=Alazy

if [ -z "$APPLE_CI_LOCKED" ]; then
  sha=${1:-$(git -C "$(dirname "$0")" rev-parse HEAD)} || exit 2
  export APPLE_CI_LOCKED=1
  exec lockf -k "$HOME/apple-ci.lock" caffeinate -i bash "$0" "$sha"
fi

main() {
  sha=$1
  export CARGO_HOME=$HOME/tools/rust/cargo RUSTUP_HOME=$HOME/tools/rust/rustup
  cmake=$(find "$HOME/tools/cmake-dl" -name cmake -type f -path '*/bin/*' 2>/dev/null | head -1)
  xcodegen=$(find "$HOME/tools" -maxdepth 4 -name xcodegen -type f -perm -u+x 2>/dev/null | head -1)
  export PATH=$CARGO_HOME/bin:$(dirname "${cmake:-/nonexistent}"):$(dirname "${xcodegen:-/nonexistent}"):$PATH
  [ -n "$xcodegen" ] && [ -n "$cmake" ] || { echo "apple-ci: xcodegen or cmake missing under ~/tools"; exit 2; }
  rustc -V
  xcodegen --version
  xcodebuild -version
  [ "$(xcodegen --version | grep -o '[0-9][0-9.]*' | head -1)" = 2.46.0 ] || { echo "apple-ci: XcodeGen 2.46.0 is required"; exit 2; }
  installed=$(rustup target list --installed)
  for t in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-apple-darwin x86_64-apple-darwin; do
    echo "$installed" | grep -qx "$t" || { echo "apple-ci: rust target $t is not installed"; exit 2; }
  done

  if [ ! -d "$SRC/.git" ]; then git clone -q "$REPO_URL" "$SRC" || exit 2; fi
  cd "$SRC" || exit 2
  git fetch -q origin '+refs/heads/*:refs/remotes/origin/*' || exit 2
  # forced: a run stopped half way can leave tracked files changed (Cargo.lock)
  git checkout -qf --detach "$sha" || exit 2
  git clean -fdxq -e target
  echo "apple-ci: $(git rev-parse --short HEAD) on $(sw_vers -productVersion), $(xcodebuild -version | head -1)"

  work=$(mktemp -d "${TMPDIR:-/tmp}/apple-ci.XXXXXX")
  cleanup() {
    [ -n "$sim_udid" ] && xcrun simctl shutdown "$sim_udid" 2>/dev/null
    rm -rf "$work"
    cd "$SRC" && git clean -fdxq -e target   # keeps target/ so the next run is incremental
  }
  trap cleanup EXIT

  version=$(grep -m1 '^version' Cargo.toml | cut -d '"' -f 2)
  # build-core.sh expects the checkout's own target/, which survives the cleaning
  unset CARGO_TARGET_DIR
  results=()

  step() { # step <name> <command...>: records the first failing step of the job
    local name=$1; shift
    echo "=== $job: $name"
    "$@" || { echo "=== $job: $name FAILED"; failed=$name; return 1; }
  }
  core_built=
  build_core() {
    [ -n "$core_built" ] && return "$([ "$core_built" = ok ] && echo 0 || echo 1)"
    if apple/build-core.sh; then core_built=ok; else core_built=bad; return 1; fi
  }
  run_job() { # run_job <name> <function>
    job=$1 failed= skipped=
    if ! "$2"; then
      results+=("$job: failed ($failed)"); any_failed=1
    elif [ -n "$skipped" ]; then
      results+=("$job: passed except $skipped"); any_notrun=1
    else
      results+=("$job: passed")
    fi
  }

  macos() {
    step "build the core" build_core || return 1
    step "write the project" xcodegen generate --spec apple/project.yml || return 1
    step "test the AI crate's memory probe" cargo test -p lazymail-ai --no-default-features -- memory || return 1
    step "build the Mac tests" xcodebuild build-for-testing \
      -project apple/LazyMail.xcodeproj -scheme LazyMail -destination "platform=macOS" \
      -derivedDataPath "$work/dd-macos" CORE_VERSION="$version" CODE_SIGN_IDENTITY=- || return 1
    # the UI test needs the console session of aytutuna
    console=$(stat -f %Su /dev/console)
    if [ "$console" != aytutuna ]; then
      skipped="UI test not run: console is $console"
      return 0
    fi
    step "test on the Mac" xcodebuild test-without-building \
      -project apple/LazyMail.xcodeproj -scheme LazyMail -destination "platform=macOS" \
      -derivedDataPath "$work/dd-macos" -resultBundlePath "$work/macos.xcresult" \
      CORE_VERSION="$version" CODE_SIGN_IDENTITY=- 2>&1 | tee "$work/macos-test.log"
    if [ "${PIPESTATUS[0]}" -ne 0 ]; then
      # every UI test log mentions accessibility, so look for the setup errors only, and
      # only when no test case got to run
      if ! grep -qE "Test Case .* (passed|failed)" "$work/macos-test.log" &&
        grep -qiE 'failed to initialize for UI testing|timed out while enabling automation mode|not authorized to send Apple events|kAXErrorServerNotFound' "$work/macos-test.log"; then
        # automation cannot be granted over SSH: not a failure of the app
        failed= skipped="UI test not run: automation cannot be granted over SSH"
        return 0
      fi
      echo "=== $job: test on the Mac FAILED"; failed="test on the Mac"; return 1
    fi
  }

  ios() {
    step "pick the simulators" pick_sims || return 1
    # a cold boot takes minutes, let it run while the core builds
    xcrun simctl boot "$sim_udid" 2>/dev/null
    step "build the core" build_core || return 1
    step "cross-build the network crates" cross_build_ios || return 1
    step "write the project" xcodegen generate --spec apple/project.yml || return 1
    step "build for the iPad" xcodebuild build \
      -project apple/LazyMail.xcodeproj -scheme LazyMail \
      -destination "platform=iOS Simulator,id=$ipad_udid" \
      -derivedDataPath "$work/dd-ipad" CODE_SIGNING_ALLOWED=NO || return 1
    step "boot the iPhone simulator" xcrun simctl bootstatus "$sim_udid" -b || return 1
    step "test on the iPhone" xcodebuild test \
      -project apple/LazyMail.xcodeproj -scheme LazyMail \
      -destination "platform=iOS Simulator,id=$sim_udid" \
      -derivedDataPath "$work/dd-ios" -resultBundlePath "$work/ios.xcresult" \
      CORE_VERSION="$version" CODE_SIGNING_ALLOWED=NO || return 1
  }

  store_apple() {
    step "test the store" cargo test -p lazymail-store || return 1
    for t in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
      step "build the store for $t" cargo build -p lazymail-store --target $t || return 1
    done
  }

  sim_udid= ipad_udid=
  pick_sims() {
    local devices rt_id rt_ver type
    # newest iOS runtime, an iPhone 17 on it (any iPhone if there is none), and the device "Alazy"
    rt_ver=$(xcrun simctl list runtimes available | sed -n 's/^iOS \([0-9.]*\) .*/\1/p' | sort -V | tail -1)
    [ -n "$rt_ver" ] || { echo "no iOS simulator runtime"; return 1; }
    rt_id=com.apple.CoreSimulator.SimRuntime.iOS-${rt_ver//./-}
    devices=$(xcrun simctl list devices available)
    sim_udid=$(echo "$devices" | sed -n "s/^ *$SIM (\([0-9A-F-]*\)).*/\1/p" | head -1)
    if [ -z "$sim_udid" ]; then
      type=$(xcrun simctl list devicetypes | sed -n 's/^iPhone 17 (\(.*\))$/\1/p' | head -1)
      [ -n "$type" ] || type=$(xcrun simctl list devicetypes | sed -n 's/^iPhone.* (\(com\.apple\.[^)]*\))$/\1/p' | tail -1)
      [ -n "$type" ] || { echo "no iPhone device type"; return 1; }
      sim_udid=$(xcrun simctl create "$SIM" "$type" "$rt_id") || return 1
      devices=$(xcrun simctl list devices available)
    fi
    ipad_udid=$(echo "$devices" | awk -v v="$rt_ver" '$0 ~ "^-- iOS " v " --" {on=1; next} /^--/ {on=0} on && /^ *iPad/ {print}' |
      sed -n 's/^ *iPad.* (\([0-9A-F-]*\)) .*/\1/p' | head -1)
    [ -n "$ipad_udid" ] || { echo "no iPad simulator on iOS $rt_ver"; return 1; }
  }
  cross_build_ios() {
    cargo build -p lazymail-accounts -p lazymail-smtp -p lazymail-graph --target aarch64-apple-ios &&
      cargo build -p lazymail-accounts -p lazymail-smtp -p lazymail-graph --target aarch64-apple-ios-sim
  }

  any_failed= any_notrun=
  run_job macos macos
  run_job ios ios
  run_job store-apple store_apple

  echo
  printf '%s\n' "${results[@]}"
  [ -z "$any_failed" ] || return 1
  [ -z "$any_notrun" ] || return 3
  return 0
}

main "$@"
exit $?
