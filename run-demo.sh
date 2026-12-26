#!/usr/bin/env sh
# Runs the whole Mai Shago Pay demo on Stellar testnet with fresh throwaway keys.
# Needs Node 20 or newer. No Rust, no wallet, no XLM of your own.
set -e
cd "$(dirname "$0")/demo"
npm ci --silent
node run.mjs
node proof.mjs
echo
echo "PASS: every step and attack ran as expected on Stellar testnet. The proof is in PROOF.md."
