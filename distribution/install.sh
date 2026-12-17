#!/bin/sh
set -eu

BIN="herdr"
STABLE_MANIFEST_URL="https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/distribution/latest.json"
PREVIEW_MANIFEST_URL="https://raw.githubusercontent.com/MBanucu/herdr/refs/heads/master/distribution/preview.json"
INSTALL_DIR="${HERDR_INSTALL_DIR:-}"

CHANNEL="${HERDR_CHANNEL:-}"
CHANNEL_FROM_ARG=""
CHANNEL_ARG_SET=0

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --channel)
                [ "$#" -ge 2 ] || err "--channel requires a value: stable or preview"
                CHANNEL_FROM_ARG="$2"
                CHANNEL_ARG_SET=1
                shift 2
                ;;
            --channel=*)
                CHANNEL_FROM_ARG="${1#--channel=}"
                CHANNEL_ARG_SET=1
                shift
                ;;
            *)
                err "unknown argument: $1"
                ;;
        esac
    done

    if [ "$CHANNEL_ARG_SET" -eq 1 ]; then
        [ -n "$CHANNEL_FROM_ARG" ] || err "--channel requires a value: stable or preview"
        if [ -n "$CHANNEL" ] && [ "$CHANNEL" != "$CHANNEL_FROM_ARG" ]; then
            err "conflicting channels: HERDR_CHANNEL=${CHANNEL} and --channel ${CHANNEL_FROM_ARG}"
        fi
        CHANNEL="$CHANNEL_FROM_ARG"
    fi
    if [ -z "$CHANNEL" ]; then
        CHANNEL="stable"
    fi
    case "$CHANNEL" in
        stable|preview) ;;
        *) err "invalid channel: ${CHANNEL} (use stable or preview)" ;;
    esac
}

main() {
    parse_args "$@"

    echo ""
    echo "      ,ww"
    echo "     wWWWWWWW_)  herdr installer"
    echo "     \`WWWWWW'    github.com/MBanucu/herdr"
    echo "      II  II"
    echo ""

    # detect platform
    OS="$(uname -s)"
    case "$OS" in
        Linux)  os="linux" ;;
        Darwin) os="macos" ;;
        *)      err "unsupported OS: $OS" ;;
    esac

    if [ "$OS" = "Linux" ] && [ "$(uname -o 2>/dev/null || true)" = "Android" ]; then
        os="termux"
    fi

    ARCH="$(uname -m)"
    case "$ARCH" in
        x86_64|amd64)   arch="x86_64" ;;
        aarch64|arm64)  arch="aarch64" ;;
        *)              err "unsupported architecture: $ARCH" ;;
    esac

    if [ "$os" = "termux" ] && [ "$arch" != "aarch64" ]; then
        err "unsupported Termux architecture: $ARCH (only aarch64 is available)"
    fi

    if [ -z "$INSTALL_DIR" ]; then
        if [ "$os" = "termux" ]; then
            INSTALL_DIR="${PREFIX:-/data/data/com.termux/files/usr}/bin"
        else
            INSTALL_DIR="$HOME/.local/bin"
        fi
    fi

    log "detected ${os}/${arch}"

    # check dependencies
    need curl
    need awk

    TARGET="${os}-${arch}"
    case "$TARGET" in
        linux-x86_64|linux-aarch64|termux-aarch64) ;;
        *) err "unsupported release target: ${TARGET} (fork releases publish only linux-x86_64, linux-aarch64, termux-aarch64, windows-x86_64)" ;;
    esac

    case "$CHANNEL" in
        stable)  DEFAULT_MANIFEST_URL="$STABLE_MANIFEST_URL" ;;
        preview) DEFAULT_MANIFEST_URL="$PREVIEW_MANIFEST_URL" ;;
    esac
    # HERDR_MANIFEST_URL is a transport/test override only. It never selects or
    # changes the update channel.
    MANIFEST_URL="${HERDR_MANIFEST_URL:-$DEFAULT_MANIFEST_URL}"

    log "fetching ${CHANNEL} release manifest..."
    MANIFEST="$(curl -fsSL --retry 3 --connect-timeout 10 --max-time 20 "$MANIFEST_URL")" \
        || err "can't reach ${MANIFEST_URL}. Please try again later; GitHub might be down. Who let the sheeps out? baaa."

    # Parse the canonical manifests without jq/python. Only top-level "assets",
    # top-level "sha256", and top-level identity fields are read; nested
    # builds.*.assets entries are skipped.
    PARSED="$(printf '%s\n' "$MANIFEST" | awk '
function parse_string(   c, out, esc) {
    skip_ws()
    if (substr(S, P, 1) != "\"") { MIN = 1; return "" }
    P++
    out = ""
    while (P <= N) {
        c = substr(S, P, 1)
        P++
        if (c == "\"") return out
        if (c == "\\") {
            if (P > N) { MIN = 1; return "" }
            esc = substr(S, P, 1)
            P++
            if (esc == "\"") out = out "\""
            else if (esc == "\\") out = out "\\"
            else if (esc == "/") out = out "/"
            else if (esc == "n") out = out "\n"
            else if (esc == "r") out = out "\r"
            else if (esc == "t") out = out "\t"
            else if (esc == "b") out = out "\b"
            else if (esc == "f") out = out "\f"
            else if (esc == "u") {
                if (P + 3 > N) { MIN = 1; return "" }
                P += 4
                out = out "?"
            } else out = out esc
        } else out = out c
    }
    MIN = 1
    return ""
}
function skip_ws() {
    while (P <= N) {
        c = substr(S, P, 1)
        if (c == " " || c == "\n" || c == "\r" || c == "\t") P++
        else break
    }
}
function skip_value(   c) {
    if (MIN) return
    skip_ws()
    c = substr(S, P, 1)
    if (c == "\"") { parse_string(); return }
    if (c == "{") {
        P++
        skip_ws()
        if (substr(S, P, 1) == "}") { P++; return }
        while (!MIN) {
            parse_string()
            skip_ws()
            if (substr(S, P, 1) != ":") { MIN = 1; return }
            P++
            skip_value()
            if (MIN) return
            skip_ws()
            c = substr(S, P, 1)
            if (c == ",") { P++; continue }
            if (c == "}") { P++; return }
            MIN = 1
            return
        }
        return
    }
    if (c == "[") {
        P++
        skip_ws()
        if (substr(S, P, 1) == "]") { P++; return }
        while (!MIN) {
            skip_value()
            if (MIN) return
            skip_ws()
            c = substr(S, P, 1)
            if (c == ",") { P++; continue }
            if (c == "]") { P++; return }
            MIN = 1
            return
        }
        return
    }
    if (c == "") { MIN = 1; return }
    parse_scalar()
}
function parse_scalar(   c, start) {
    skip_ws()
    c = substr(S, P, 1)
    if (c == "\"") return parse_string()
    start = P
    while (P <= N) {
        c = substr(S, P, 1)
        if (c == "," || c == "}" || c == "]" || c == " " || c == "\n" || c == "\r" || c == "\t") break
        P++
    }
    if (P == start) { MIN = 1; return "" }
    return substr(S, start, P - start)
}
function parse_asset_object(target,   key, c) {
    P++
    skip_ws()
    if (substr(S, P, 1) == "}") { P++; return }
    while (!MIN) {
        key = parse_string()
        if (MIN) return
        skip_ws()
        if (substr(S, P, 1) != ":") { MIN = 1; return }
        P++
        skip_ws()
        if (key == "url") asset_url[target] = parse_scalar()
        else if (key == "sha256") asset_sha256[target] = parse_scalar()
        else if (key == "format") asset_format[target] = parse_scalar()
        else skip_value()
        if (MIN) return
        skip_ws()
        c = substr(S, P, 1)
        if (c == ",") P++
        else if (c == "}") { P++; return }
        else { MIN = 1; return }
    }
}
function parse_assets(   target, c) {
    skip_ws()
    if (substr(S, P, 1) != "{") { MIN = 1; return }
    P++
    skip_ws()
    if (substr(S, P, 1) == "}") { P++; return }
    while (!MIN) {
        target = parse_string()
        if (MIN) return
        skip_ws()
        if (substr(S, P, 1) != ":") { MIN = 1; return }
        P++
        skip_ws()
        c = substr(S, P, 1)
        if (c == "\"") {
            asset_schema[target] = "string"
            asset_url[target] = parse_string()
        } else if (c == "{") {
            asset_schema[target] = "object"
            parse_asset_object(target)
        } else {
            asset_schema[target] = "other"
            skip_value()
        }
        if (MIN) return
        skip_ws()
        c = substr(S, P, 1)
        if (c == ",") P++
        else if (c == "}") { P++; return }
        else { MIN = 1; return }
    }
}
function parse_sha_map(   target, c) {
    skip_ws()
    if (substr(S, P, 1) != "{") { MIN = 1; return }
    P++
    skip_ws()
    if (substr(S, P, 1) == "}") { P++; return }
    while (!MIN) {
        target = parse_string()
        if (MIN) return
        skip_ws()
        if (substr(S, P, 1) != ":") { MIN = 1; return }
        P++
        skip_ws()
        if (substr(S, P, 1) == "\"") sha_map[target] = parse_string()
        else { sha_map[target] = "<non-string>"; skip_value() }
        if (MIN) return
        skip_ws()
        c = substr(S, P, 1)
        if (c == ",") P++
        else if (c == "}") { P++; return }
        else { MIN = 1; return }
    }
}
{ if (NR == 1) S = $0; else S = S "\n" $0 }
END {
    N = length(S)
    P = 1
    MIN = 0
    skip_ws()
    if (substr(S, P, 1) != "{") MIN = 1
    else {
        P++
        skip_ws()
        if (substr(S, P, 1) == "}") {
            P++
        } else {
            while (!MIN) {
                key = parse_string()
                if (MIN) break
                skip_ws()
                if (substr(S, P, 1) != ":") { MIN = 1; break }
                P++
                skip_ws()
                if (key == "assets") parse_assets()
                else if (key == "sha256") parse_sha_map()
                else if (key == "channel") manifest_channel = parse_scalar()
                else if (key == "version") manifest_version = parse_scalar()
                else if (key == "base_version") manifest_base_version = parse_scalar()
                else if (key == "build_id") manifest_build_id = parse_scalar()
                else skip_value()
                if (MIN) break
                skip_ws()
                c = substr(S, P, 1)
                if (c == ",") P++
                else if (c == "}") { P++; break }
                else { MIN = 1; break }
            }
        }
        skip_ws()
        if (P <= N) MIN = 1
    }
    if (MIN) exit 1
    print "scalar|channel|" manifest_channel
    print "scalar|version|" manifest_version
    print "scalar|base_version|" manifest_base_version
    print "scalar|build_id|" manifest_build_id
    for (t in asset_schema) {
        print "schema|" t "|" asset_schema[t]
        print "url|" t "|" asset_url[t]
        print "sha256|" t "|" asset_sha256[t]
        print "format|" t "|" asset_format[t]
    }
    for (t in sha_map) print "top_sha256|" t "|" sha_map[t]
}')" || err "release manifest is not valid JSON"

    MANIFEST_CHANNEL=""
    MANIFEST_VERSION=""
    MANIFEST_BASE_VERSION=""
    MANIFEST_BUILD_ID=""
    ASSET_SCHEMA=""
    ASSET_URL=""
    ASSET_SHA256=""
    ASSET_FORMAT=""
    STABLE_SHA256=""
    while IFS='|' read -r kind key value; do
        case "$kind" in
            scalar)
                case "$key" in
                    channel) MANIFEST_CHANNEL="$value" ;;
                    version) MANIFEST_VERSION="$value" ;;
                    base_version) MANIFEST_BASE_VERSION="$value" ;;
                    build_id) MANIFEST_BUILD_ID="$value" ;;
                esac
                ;;
            schema)
                if [ "$key" = "$TARGET" ]; then ASSET_SCHEMA="$value"; fi
                ;;
            url)
                if [ "$key" = "$TARGET" ]; then ASSET_URL="$value"; fi
                ;;
            sha256)
                if [ "$key" = "$TARGET" ]; then ASSET_SHA256="$value"; fi
                ;;
            format)
                if [ "$key" = "$TARGET" ]; then ASSET_FORMAT="$value"; fi
                ;;
            top_sha256)
                if [ "$key" = "$TARGET" ]; then STABLE_SHA256="$value"; fi
                ;;
        esac
    done <<EOF
$PARSED
EOF

    if [ "$CHANNEL" = "stable" ]; then
        if [ -z "$MANIFEST_CHANNEL" ]; then
            err "no fork stable release is published yet; release manifest has no stable channel marker. Use HERDR_CHANNEL=preview (or --channel preview) to install the preview channel"
        fi
        if [ "$MANIFEST_CHANNEL" != "stable" ]; then
            err "release manifest channel '${MANIFEST_CHANNEL}' does not match selected channel 'stable'"
        fi
    elif [ -n "$MANIFEST_CHANNEL" ] && [ "$MANIFEST_CHANNEL" != "preview" ]; then
        err "release manifest channel '${MANIFEST_CHANNEL}' does not match selected channel 'preview'"
    fi

    if [ -z "$ASSET_SCHEMA" ] && [ -z "$ASSET_URL" ]; then
        err "release manifest does not include a binary for ${TARGET}"
    fi

    URL=""
    SHA256=""
    VERSION=""
    if [ "$CHANNEL" = "preview" ]; then
        if [ "$ASSET_SCHEMA" != "object" ]; then
            err "release manifest schema does not match preview channel: expected assets.${TARGET} object with url and sha256"
        fi
        if [ -z "$MANIFEST_BASE_VERSION" ] || [ -z "$MANIFEST_BUILD_ID" ]; then
            err "release manifest schema does not match preview channel: missing base_version or build_id"
        fi
        URL="$ASSET_URL"
        SHA256="$ASSET_SHA256"
        VERSION="${MANIFEST_BASE_VERSION}-preview.${MANIFEST_BUILD_ID}"
        if [ -z "$URL" ]; then
            err "release manifest does not include a binary for ${TARGET}"
        fi
    else
        if [ "$ASSET_SCHEMA" != "string" ]; then
            err "release manifest schema does not match stable channel: expected flat asset URLs and top-level sha256"
        fi
        if [ -n "$MANIFEST_BASE_VERSION" ] || [ -n "$MANIFEST_BUILD_ID" ]; then
            err "release manifest schema does not match stable channel"
        fi
        if [ -z "$MANIFEST_VERSION" ]; then
            err "release manifest schema does not match stable channel: missing version"
        fi
        URL="$ASSET_URL"
        SHA256="$STABLE_SHA256"
        VERSION="$MANIFEST_VERSION"
        if [ -z "$URL" ]; then
            err "release manifest does not include a binary for ${TARGET}"
        fi
    fi

    case "$TARGET" in
        linux-x86_64)   EXPECTED_ASSET_NAME="herdr-linux-x86_64" ;;
        linux-aarch64)  EXPECTED_ASSET_NAME="herdr-linux-aarch64" ;;
        termux-aarch64) EXPECTED_ASSET_NAME="herdr-termux-aarch64" ;;
        windows-x86_64) EXPECTED_ASSET_NAME="herdr-windows-x86_64.zip" ;;
        *) err "unsupported release target: ${TARGET}" ;;
    esac
    if [ "$CHANNEL" = "preview" ]; then
        EXPECTED_TAG="preview-${MANIFEST_BUILD_ID}"
    else
        EXPECTED_TAG="v${MANIFEST_VERSION}"
    fi
    EXPECTED_URL="https://github.com/MBanucu/herdr/releases/download/${EXPECTED_TAG}/${EXPECTED_ASSET_NAME}"
    if [ "$URL" != "$EXPECTED_URL" ]; then
        err "release manifest asset URL for ${TARGET} must be a fork release URL for ${EXPECTED_TAG}: expected ${EXPECTED_URL}, got ${URL}"
    fi

    if [ "${#SHA256}" -ne 64 ]; then
        err "release manifest does not include a valid SHA-256 checksum for ${TARGET}"
    fi
    if ! printf '%s\n' "$SHA256" | awk '/[^0-9A-Fa-f]/ { exit 1 }'; then
        err "release manifest does not include a valid SHA-256 checksum for ${TARGET}"
    fi
    SHA256="$(printf '%s\n' "$SHA256" | awk '{ print tolower($0) }')"

    if command -v sha256sum >/dev/null 2>&1; then
        SHA256_TOOL="sha256sum"
    elif command -v shasum >/dev/null 2>&1; then
        SHA256_TOOL="shasum"
    elif command -v openssl >/dev/null 2>&1; then
        SHA256_TOOL="openssl"
    else
        err "SHA-256 verification requires sha256sum, shasum, or openssl"
    fi

    if [ -n "$VERSION" ]; then
        log "downloading v${VERSION}..."
    else
        log "downloading latest release..."
    fi
    TMP="$(mktemp -d)"
    trap 'rm -rf "$TMP"' EXIT

    if ! curl -fsSL --retry 3 --connect-timeout 10 --max-time 120 "$URL" -o "${TMP}/${BIN}"; then
        err "download failed from ${URL}"
    fi

    case "$SHA256_TOOL" in
        sha256sum) ACTUAL_SHA256="$(sha256sum < "${TMP}/${BIN}" | awk '{ print $1 }')" ;;
        shasum)    ACTUAL_SHA256="$(shasum -a 256 < "${TMP}/${BIN}" | awk '{ print $1 }')" ;;
        openssl)   ACTUAL_SHA256="$(openssl dgst -sha256 < "${TMP}/${BIN}" | awk '{ print $NF }')" ;;
    esac
    if [ "$ACTUAL_SHA256" != "$SHA256" ]; then
        err "downloaded Herdr checksum did not match"
    fi

    # install
    mkdir -p "$INSTALL_DIR"
    mv "${TMP}/${BIN}" "${INSTALL_DIR}/${BIN}"
    chmod +x "${INSTALL_DIR}/${BIN}"

    log "installed ${BIN} to ${INSTALL_DIR}/${BIN}"

    # check PATH
    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*) ;;
        *)
            echo ""
            warn "${INSTALL_DIR} is not in your PATH"
            echo "  add it to your shell config:"
            echo ""
            echo "    export PATH=\"${INSTALL_DIR}:\$PATH\""
            echo ""
            ;;
    esac

    # verify
    if command -v "$BIN" >/dev/null 2>&1; then
        echo ""
        log "ready. run 'herdr' to get started."
    fi

    echo ""
}

log()  { printf '  \033[32m>\033[0m %s\n' "$1"; }
warn() { printf '  \033[33m!\033[0m %s\n' "$1"; }
err()  { printf '  \033[31m✗\033[0m %s\n' "$1" >&2; exit 1; }

need() {
    if ! command -v "$1" >/dev/null 2>&1; then
        err "requires '$1' — install it first, or download a binary manually from https://github.com/MBanucu/herdr/releases"
    fi
}

main "$@"
