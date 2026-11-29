#!/usr/bin/env bash
# Shared fail-closed actionlint entrypoint for PR/main and hosted governance.
# Upstream v1.7.12 can deadlock on oversized run blocks (rhysd/actionlint#702);
# check each workflow independently, and never treat timeout as success.
set -euo pipefail

archive="${RUNNER_TEMP:?}/actionlint_1.7.12_linux_amd64.tar.gz"
install_dir="${RUNNER_TEMP:?}/actionlint-1.7.12"
curl --fail --location --silent --show-error \
  --connect-timeout 10 --max-time 60 --retry 1 --retry-delay 2 \
  --output "$archive" \
  https://github.com/rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_amd64.tar.gz
echo "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8  $archive" | sha256sum --check
mkdir -p "$install_dir"
tar --extract --gzip --file "$archive" --directory "$install_dir" --no-same-owner --no-same-permissions

checked=0
while IFS= read -r -d '' workflow; do
  echo "actionlint: checking $workflow"
  if timeout --signal=TERM --kill-after=5s 30s "$install_dir/actionlint" -no-color "$workflow"; then
    echo "actionlint: PASS $workflow"
  else
    status=$?
    echo "actionlint: FAILED or timed out for $workflow (exit $status)" >&2
    exit "$status"
  fi
  checked=$((checked + 1))
done < <(find .github/workflows -maxdepth 1 -type f \( -name '*.yml' -o -name '*.yaml' \) -print0 | sort -z)
test "$checked" -gt 0
echo "actionlint: checked $checked workflow files"
