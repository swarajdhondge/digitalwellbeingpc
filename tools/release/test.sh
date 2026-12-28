#!/bin/sh
# Test make-key, restore-key and sign with THROWAWAY keychain files in <repo>/tmp/release-test/. The real login keychain is never used:
# every call sets KEYCHAIN. Needs: security, age, openssl, xxd, expect. Prints "PASS n" at the end, or the first failure.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
RUN="$REPO/tmp/release-test/run-$(date +%Y%m%d-%H%M%S)-$$"
mkdir -p "$RUN" || exit 1
N=0
ok() { N=$((N + 1)); echo "ok $N: $1"; }
fail() { echo "FAIL: $1" >&2; exit 1; }

mkkc() { # a new unlocked throwaway keychain file, never in the search list
    security create-keychain -p testpw "$1" >/dev/null || fail "create keychain $1"
    security set-keychain-settings "$1" >/dev/null
    security unlock-keychain -p testpw "$1" >/dev/null || fail "unlock keychain $1"
}
KC1="$RUN/one.keychain-db"; KC2="$RUN/two.keychain-db"
mkkc "$KC1"; mkkc "$KC2"
age-keygen -o "$RUN/age-id.txt" >/dev/null 2>&1 || fail "age-keygen"
RECIP="$(age-keygen -y "$RUN/age-id.txt")"

# 1. make-key prints only the public key, writes an encrypted backup, fills the keychain.
KEYCHAIN="$KC1" BACKUP_RECIPIENT="$RECIP" sh "$HERE/make-key" "$RUN/backup.age" >"$RUN/out.txt" 2>"$RUN/err.txt" || { cat "$RUN/err.txt" >&2; fail "make-key"; }
PUB="$(cat "$RUN/out.txt")"
case "$PUB" in *[!0-9a-f]*) fail "the output is not one public key: $PUB" ;; esac
[ "${#PUB}" -eq 64 ] || fail "the public key is not 64 hex digits"
[ "$(wc -l < "$RUN/out.txt" | tr -d ' ')" = 1 ] || fail "make-key printed more than the public key"
ok "make-key prints one public key of 64 hex digits"
SEED="$(age -d -i "$RUN/age-id.txt" "$RUN/backup.age" | sed -n 's/^seed=//p')"
[ "${#SEED}" -eq 64 ] || fail "the backup holds no seed"
grep -q "$SEED" "$RUN/out.txt" "$RUN/err.txt" && fail "the seed is in the output of make-key"
grep -q "$SEED" "$RUN/backup.age" && fail "the seed is in the backup in plain text"
head -1 "$RUN/backup.age" | grep -q "BEGIN AGE ENCRYPTED FILE" || fail "the backup is not an age file"
ok "the backup is encrypted, holds the seed, and no output shows the seed"
[ "$(security find-generic-password -a pulse-release -s pulse-release-signing-key -w "$KC1")" = "$SEED" ] || fail "the keychain item is not the seed of the backup"
ok "the keychain item and the backup hold the same key"
[ "$(printf '302e020100300506032b657004220420%s' "$SEED" | xxd -r -p | openssl pkey -inform DER -pubout -outform DER | tail -c 32 | xxd -p -c 64)" = "$PUB" ] || fail "the public key is not the key of the seed"
ok "the public key is the public key of the seed (checked again here)"
KEYCHAIN="$KC1" BACKUP_RECIPIENT="$RECIP" sh "$HERE/make-key" "$RUN/backup2.age" >/dev/null 2>&1 && fail "a second make-key was not refused"
[ ! -e "$RUN/backup2.age" ] || fail "the refused make-key wrote a backup"
KEYCHAIN="$KC2" BACKUP_RECIPIENT="$RECIP" sh "$HERE/make-key" "$RUN/backup.age" >/dev/null 2>&1 && fail "make-key overwrote a backup"
ok "make-key refuses a second key and an existing backup"

# 2. sign makes a 64 byte signature that verifies, and every change breaks it.
head -c 100000 /dev/urandom > "$RUN/release.bin"
KEYCHAIN="$KC1" sh "$HERE/sign" "$RUN/release.bin" 3.0.1 >"$RUN/sign-out.txt" 2>"$RUN/sign-err.txt" || { cat "$RUN/sign-err.txt" >&2; fail "sign"; }
[ "$(wc -c < "$RUN/release.bin.sig" | tr -d ' ')" = 64 ] || fail "the signature is not 64 bytes"
grep -q "$SEED" "$RUN/sign-out.txt" "$RUN/sign-err.txt" && fail "the seed is in the output of sign"
{ printf '302a300506032b6570032100'; printf '%s' "$PUB"; } | xxd -r -p | openssl pkey -pubin -inform DER -outform PEM > "$RUN/pub.pem"
{ printf '3.0.1\n'; cat "$RUN/release.bin"; } > "$RUN/msg-good"
{ printf '3.0.2\n'; cat "$RUN/release.bin"; } > "$RUN/msg-version"
{ printf '3.0.1\n'; cat "$RUN/release.bin"; printf 'x'; } > "$RUN/msg-file"
openssl pkeyutl -verify -rawin -pubin -inkey "$RUN/pub.pem" -in "$RUN/msg-good" -sigfile "$RUN/release.bin.sig" >/dev/null || fail "the signature does not verify with the public key"
ok "sign: the signature verifies with the public key from make-key"
openssl pkeyutl -verify -rawin -pubin -inkey "$RUN/pub.pem" -in "$RUN/msg-version" -sigfile "$RUN/release.bin.sig" >/dev/null 2>&1 && fail "another version verified"
openssl pkeyutl -verify -rawin -pubin -inkey "$RUN/pub.pem" -in "$RUN/msg-file" -sigfile "$RUN/release.bin.sig" >/dev/null 2>&1 && fail "a changed file verified"
ok "sign: another version and a changed file do not verify"
KEYCHAIN="$KC1" sh "$HERE/sign" "$RUN/release.bin" 3.0.1 >/dev/null 2>&1 && fail "sign overwrote a signature"
KEYCHAIN="$KC1" PULSE_UPDATE_PUBKEY="$(printf '%064d' 0)" sh "$HERE/sign" "$RUN/release.bin" 3.0.1 "$RUN/other.sig" >/dev/null 2>&1 && fail "sign signed with a key that is not PULSE_UPDATE_PUBKEY"
KEYCHAIN="$KC1" PULSE_UPDATE_PUBKEY="$PUB" sh "$HERE/sign" "$RUN/release.bin" 3.0.1 "$RUN/other.sig" >/dev/null 2>&1 || fail "sign refused the right PULSE_UPDATE_PUBKEY"
cmp -s "$RUN/other.sig" "$RUN/release.bin.sig" || fail "Ed25519 is deterministic: the second signature must be equal"
KEYCHAIN="$KC2" sh "$HERE/sign" "$RUN/release.bin" 3.0.1 "$RUN/none.sig" >/dev/null 2>&1 && fail "sign worked with an empty keychain"
ok "sign: refuses an existing signature, a wrong PULSE_UPDATE_PUBKEY and an empty keychain; same input gives the same signature"

# 3. restore-key puts the backup in an empty keychain; it signs the same; it refuses when a key is there.
KEYCHAIN="$KC2" AGE_IDENTITY="$RUN/age-id.txt" sh "$HERE/restore-key" "$RUN/backup.age" >"$RUN/restore-out.txt" 2>/dev/null || fail "restore-key"
[ "$(cat "$RUN/restore-out.txt")" = "$PUB" ] || fail "restore-key printed another public key"
KEYCHAIN="$KC2" sh "$HERE/sign" "$RUN/release.bin" 3.0.1 "$RUN/restored.sig" >/dev/null 2>&1 || fail "sign with the restored key"
cmp -s "$RUN/restored.sig" "$RUN/release.bin.sig" || fail "the restored key signs another signature"
KEYCHAIN="$KC2" AGE_IDENTITY="$RUN/age-id.txt" sh "$HERE/restore-key" "$RUN/backup.age" >/dev/null 2>&1 && fail "restore-key overwrote a key"
ok "restore-key: the restored key signs the same signature and is not overwritten"

# 4. the passphrase path (the real one): age asks on the terminal; expect plays the person who types it twice.
if command -v expect >/dev/null 2>&1; then
    KC3="$RUN/three.keychain-db"; mkkc "$KC3"
    cat > "$RUN/pass.exp" <<'EXP'
set timeout 60
spawn sh $env(MAKE_KEY) $env(BACKUP_OUT)
expect -re {assphrase.*:} { send "correct horse battery staple 7\r" }
expect -re {onfirm.*:} { send "correct horse battery staple 7\r" }
expect eof
catch wait result
exit [lindex $result 3]
EXP
    MAKE_KEY="$HERE/make-key" BACKUP_OUT="$RUN/pass-backup.age" KEYCHAIN="$KC3" expect "$RUN/pass.exp" >"$RUN/pass-out.txt" 2>&1 || { cat "$RUN/pass-out.txt" >&2; fail "make-key with a typed passphrase"; }
    grep -q "BEGIN AGE ENCRYPTED FILE" "$RUN/pass-backup.age" || fail "the passphrase backup is not an age file"
    grep -q "correct horse" "$RUN/pass-backup.age" && fail "the passphrase is in the backup"
    PSEED="$(security find-generic-password -a pulse-release -s pulse-release-signing-key -w "$KC3")"
    grep -q "$PSEED" "$RUN/pass-out.txt" && fail "the seed was shown on the terminal"
    ok "make-key with a typed passphrase: age asked twice, the backup is encrypted, the seed was not shown"
else
    echo "skipped: no expect, the typed passphrase path is not tested"
fi
# make-system-feed: the tar, its signature and the feed JSON (the SHA-256 and the name in it are the file's)
mkdir -p "$RUN/sysfeed"
KEYCHAIN="$KC1" sh "$HERE/make-system-feed" syswin 3.0.1 "$RUN/release.bin" "$RUN/sysfeed" >/dev/null 2>&1 || fail "make-system-feed"
SF="$RUN/sysfeed/DigitalWellbeingPC-3.0.1-syswin-full.tar"
[ -f "$SF" ] && [ "$(wc -c < "$SF.sig" | tr -d ' ')" = 64 ] || fail "make-system-feed: the package or its 64 byte signature is missing"
grep -q "\"SHA256\":\"$(shasum -a 256 "$SF" | cut -d' ' -f1)\"" "$RUN/sysfeed/releases.syswin.json" || fail "make-system-feed: the feed has not the SHA-256 of the package"
grep -q '"FileName":"DigitalWellbeingPC-3.0.1-syswin-full.tar"' "$RUN/sysfeed/releases.syswin.json" || fail "make-system-feed: the feed has not the file name"
KEYCHAIN="$KC1" sh "$HERE/make-system-feed" syswin 3.0.1 "$RUN/release.bin" "$RUN/sysfeed" >/dev/null 2>&1 && fail "make-system-feed overwrote a release"
KEYCHAIN="$KC1" sh "$HERE/make-system-feed" win 3.0.1 "$RUN/release.bin" "$RUN/sysfeed" >/dev/null 2>&1 && fail "make-system-feed took a bad channel"
ok "make-system-feed writes the tar, a good signature and the feed, and overwrites nothing"
echo "PASS $N (work folder: $RUN)"
