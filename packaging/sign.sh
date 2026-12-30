#!/bin/sh
# Signs an installer for "Update available" in the app, which only opens installers signed with this
# key. This has nothing to do with Windows code signing. The release job in
# .github/workflows/build.yml runs it. Needs OpenSSL 3, and the private key as one line of base64 in
# UPDATE_SIGNING_KEY.
#
# Usage: packaging/sign.sh Plugin-Manager-1.2.3-Windows-Setup.exe     adds a file ending in .exe.sig
#
# This makes a new pair of keys, and also works on Unraid. The first line is the private key. The public
# key is the second line without its first 16 characters:
#   k=$(openssl genpkey -algorithm ed25519 -outform DER | base64 -w0); echo "$k"
#   echo "$k" | base64 -d | openssl pkey -inform DER -pubout -outform DER | base64
#
# crates/core/src/update.rs has the public key and checks the signature.
set -eu
wanted=$(sed -n 's/^const KEY: &str = "\(.*\)";$/\1/p' "$(dirname "$0")/../crates/core/src/update.rs")
wanted=${UPDATE_KEY:-$wanted}
[ -n "$wanted" ] || { echo "There's no public key in crates/core/src/update.rs" >&2; exit 1; }
[ -n "${UPDATE_SIGNING_KEY:-}" ] || { echo "UPDATE_SIGNING_KEY is missing. On GitHub it's a repository secret." >&2; exit 1; }
file=$1
version=$(basename "$file" | sed -n 's/^Plugin-Manager-\([0-9.]*\)-Windows-Setup\.exe$/\1/p')
[ -n "$version" ] || { echo "Not named like an installer: $file" >&2; exit 1; }
umask 077
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
printf %s "$UPDATE_SIGNING_KEY" | base64 -d > "$work/key" 2> /dev/null &&
  openssl pkey -inform DER -in "$work/key" -noout 2> /dev/null ||
  { echo "UPDATE_SIGNING_KEY is not a private key in base64" >&2; exit 1; }

# The app would refuse everything signed with another key, so notice that here.
public=$(openssl pkey -inform DER -in "$work/key" -pubout -outform DER | tail -c 32 | base64)
[ "$public" = "$wanted" ] || { echo "UPDATE_SIGNING_KEY doesn't belong to the public key in crates/core/src/update.rs" >&2; exit 1; }

digest=$(sha256sum "$file" | cut -d ' ' -f 1)
printf 'Plugin Manager update\n%s\n%s\n' "$version" "$digest" > "$work/message"
openssl pkeyutl -sign -rawin -keyform DER -inkey "$work/key" -in "$work/message" -out "$work/signature"
umask 022
base64 -w0 "$work/signature" > "$file.sig"
echo "Signed $(basename "$file") for version $version"
