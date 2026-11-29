# Code signing shared by bundle.sh and make-dmg.sh (sourced, not run).
#
# Signs with the first "Developer ID Application" identity in the keychain,
# with the hardened runtime and a secure timestamp, as notarization needs.
# WOI_SIGN_IDENTITY overrides the choice ("-" forces an ad-hoc signature).
# With no Developer ID on this Mac, it falls back to ad-hoc signing, which
# runs locally but makes macOS block downloaded copies.

if [ -z "${WOI_SIGN_IDENTITY:-}" ]; then
    WOI_SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(Developer ID Application: .*\)"$/\1/p' | head -1)"
    WOI_SIGN_IDENTITY="${WOI_SIGN_IDENTITY:--}"
fi

# sign_code <path>: one bundle or file (nested code must already be signed)
sign_code() {
    if [ "$WOI_SIGN_IDENTITY" = "-" ]; then
        codesign --force --sign - --timestamp=none "$1"
    else
        codesign --force --sign "$WOI_SIGN_IDENTITY" --options runtime --timestamp \
            --entitlements "$ROOT/scripts/woi.entitlements" "$1"
    fi
    codesign --verify --strict "$1"
}

signing_summary() {
    if [ "$WOI_SIGN_IDENTITY" = "-" ]; then
        echo "ad-hoc signature (no Developer ID Application certificate in the keychain)"
    else
        echo "signed by $WOI_SIGN_IDENTITY"
    fi
}
