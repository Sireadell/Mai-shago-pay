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
# The same code must be what the Stellar Registry published under each name.
REG=deployments/registry-testnet.json
if [ -f "$REG" ] && stellar registry --help >/dev/null 2>&1; then
  for name in $(jq -r '.contracts | keys[]' "$DEP"); do
    reg=$(jq -r --arg n "$name" '.wasm[$n].registry_name // empty' "$REG")
    [ -n "$reg" ] || continue
    ver=$(jq -r --arg n "$name" '.wasm[$n].version // .version' "$REG")
    published=$(STELLAR_NETWORK=testnet stellar registry fetch-hash "$reg" --version "$ver" 2>/dev/null || echo none)
    live=$(sha256sum "$work/$name.deployed.wasm" | cut -d' ' -f1)
    if [ "$published" = "$live" ]; then
      echo "REGISTRY MATCH  $reg@$ver  $published"
    else
      echo "REGISTRY DIFFER $reg@$ver  published $published  live $live"; fail=1
    fi
  done
else
  echo "(no Stellar Registry check: no $REG or no registry plugin)"
fi
exit $fail
