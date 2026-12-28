# Shared parts of the release key scripts (card). Sourced by make-key, restore-key and sign. macOS only.
#
# The release key is one Ed25519 key. Its private part is the 32 byte seed that `pulse-update` (src/sign.rs) and `pulse-sign` use. The
# seed lives as 64 hex digits in ONE item of a Keychain (the login keychain by default) and in one encrypted offline backup file.
# It never goes on GitHub, in CI or in any cloud. A script never prints the seed and never writes it to a file in plain text: it
# passes it through pipes, and `security -i` reads the add command from the standard input, so the seed is in no argument list.
#
# KEYCHAIN   (optional) the keychain file to use. Not set: the login keychain. The tests set a throwaway file.
SERVICE="pulse-release-signing-key"
ACCOUNT="pulse-release"

need() {
    command -v "$1" >/dev/null 2>&1 || { echo "error: $1 is not installed on this Mac" >&2; exit 1; }
}

# The seed (64 hex digits) from the keychain, on the standard output. Fails when there is no item.
keychain_seed() {
    if [ -n "${KEYCHAIN:-}" ]; then
        security find-generic-password -a "$ACCOUNT" -s "$SERVICE" -w "$KEYCHAIN" 2>/dev/null
    else
        security find-generic-password -a "$ACCOUNT" -s "$SERVICE" -w 2>/dev/null
    fi
}

keychain_has_key() {
    if [ -n "${KEYCHAIN:-}" ]; then
        security find-generic-password -a "$ACCOUNT" -s "$SERVICE" "$KEYCHAIN" >/dev/null 2>&1
    else
        security find-generic-password -a "$ACCOUNT" -s "$SERVICE" >/dev/null 2>&1
    fi
}

# Put a seed in the keychain. The command goes through `security -i` on the standard input: no argument list holds the seed.
keychain_store() {
    seed="$1"
    kc=""
    [ -n "${KEYCHAIN:-}" ] && kc=" \"$KEYCHAIN\""
    printf 'add-generic-password -a "%s" -s "%s" -l "Pulse release signing key" -w "%s"%s\n' "$ACCOUNT" "$SERVICE" "$seed" "$kc" | security -i >/dev/null
}

is_seed() {
    case "$1" in
        *[!0-9a-f]*) return 1 ;;
    esac
    [ "${#1}" -eq 64 ]
}

# A seed (64 hex digits, as an argument of this shell function only) to a private key in PEM, on the standard output.
# 302e020100300506032b657004220420 is the fixed start of an Ed25519 key in PKCS#8; the 32 bytes of the seed follow.
seed_pem() {
    { printf '302e020100300506032b657004220420'; printf '%s' "$1"; } | xxd -r -p | openssl pkey -inform DER -outform PEM
}

# The public key (64 hex digits) of a seed.
seed_public() {
    seed_pem "$1" | openssl pkey -pubout -outform DER | tail -c 32 | xxd -p -c 64
}
