#!/usr/bin/env bash
# Checks the core library for the exports only the test fixture build has: the demo mailbox, the
# demo settings state and the call that points the AI engines at a test server. A release build
# must have none of them.
#   core/check-fixture.sh <liblazymail_core.so> none|present
set -eu
lib=$1
expect=$2
exports=$(nm -D --defined-only "$lib")
# A library that exports nothing at all would pass the check for the wrong reason.
grep -q 'uniffi_lazymail_core_fn_method_core_folders' <<<"$exports" || { echo "$lib exports no core calls"; exit 1; }
status=0
for name in seed_demo_mailbox set_ai_address_override set_demo_settings_state join_demo_settings_of; do
    if grep -q "uniffi_lazymail_core_fn_method_core_$name\$" <<<"$exports"; then has=present; else has=none; fi
    echo "$name: $has"
    [ "$has" = "$expect" ] || status=1
done
exit $status
