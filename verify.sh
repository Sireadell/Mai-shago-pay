#!/usr/bin/env bash
# Check that the contracts live on Stellar testnet are exactly this repo's code.
# Builds the commit that was deployed, fetches each deployed contract's wasm
# from testnet and compares SHA-256 hashes. Needs Rust (rustup picks 1.100.1
# from rust-toolchain.toml), the wasm32v1-none target and Stellar CLI 30.
set -euo pipefail
cd "$(dirname "$0")"
DEP=deployments/testnet.json
commit=$(jq -r .commit "$DEP")
work=$(mktemp -d)
echo "Deployed commit: $commit"
git worktree add -q --detach "$work" "$commit"
trap 'git worktree remove --force "$work"' EXIT
( cd "$work" && cp "$OLDPWD/rust-toolchain.toml" . && stellar contract build >/dev/null )
fail=0
for name in $(jq -r '.contracts | keys[]' "$DEP"); do
  id=$(jq -r ".contracts.$name.contract_id" "$DEP")
  recorded=$(jq -r ".contracts.$name.wasm_hash" "$DEP")
  built=$(sha256sum "$work/target/wasm32v1-none/release/$name.wasm" | cut -d' ' -f1)
  stellar contract fetch --id "$id" --network testnet -o "$work/$name.deployed.wasm" >/dev/null
  live=$(sha256sum "$work/$name.deployed.wasm" | cut -d' ' -f1)
  if [ "$built" = "$live" ] && [ "$live" = "$recorded" ]; then
    echo "MATCH  $name  $live"
  else
    echo "DIFFER $name  built $built  live $live  recorded $recorded"; fail=1
  fi
done
exit $fail
