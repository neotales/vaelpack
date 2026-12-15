
export LC_ALL=C

asset_name() {
    [[ $# = 1 && ${#1} -le 240 && "$1" =~ ^[a-zA-Z0-9][a-zA-Z0-9._+-]*$ && "$1" != *. ]]
}

validate_base() {
    local pattern='^https://[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)*(:([0-9]{1,5}))?(/[a-zA-Z0-9._~+/-]*)?$'
    [[ ${#1} -le 2048 && "$1" =~ $pattern ]] || die 'invalid HTTPS base URL'
    local port=${BASH_REMATCH[3]}
    if [[ -n "$port" ]] && (( 10#$port < 1 || 10#$port > 65535 )); then die 'invalid HTTPS port'; fi
    case "$1/" in */./*|*/../*) die 'invalid HTTPS base path' ;; esac
}

latest_url() {
    case "$base" in
        */releases/download) printf '%s/latest/download/%s\n' "${base%/download}" "$LatestFile" ;;
        *) printf '%s/%s\n' "$base" "$LatestFile" ;;
    esac
}

download() {
    local code
    code=$(curl -q --globoff --proto '=https' --proto-redir '=https' \
        --location --max-redirs 5 --fail --silent --show-error \
        --connect-timeout 10 --max-time 180 --max-filesize "$3" \
        --output "$2" --write-out '%{http_code}' -- "$1") || die 'download failed'
    [[ "$code" = 200 && -s "$2" ]] || die 'download failed'
    [[ $(wc -c < "$2") -le "$3" ]] || die 'download exceeds size limit'
}

new_stage() {
    umask 077
    download_stage=$(mktemp -d -- "${TMPDIR:-/tmp}/vpack.XXXXXXXXXX")
    # Also limit writes when curl receives no Content-Length.
    unset POSIXLY_CORRECT
    set +o posix
    case "$(uname -s)" in
        MINGW*|MSYS*|CYGWIN*) ;;
        *) ulimit -f 524352 ;;
    esac
}

hash_file() {
    local hash
    if command -v sha256sum >/dev/null 2>&1; then
        hash=$(sha256sum < "$1") || return 1
    else
        hash=$(shasum -a 256 < "$1") || return 1
    fi
    printf '%s\n' "${hash%% *}"
}

verify_digest() {
    local actual
    actual=$(hash_file "$1") || die 'cannot compute SHA-256'
    [[ "$actual" = "$2" ]] || die 'SHA-256 mismatch'
}

manifest_digest() {
    local row digest= pattern='^([a-fA-F0-9]{64}) [ *](.+)$'
    while IFS= read -r row || [[ -n "$row" ]]; do
        row=${row%$'\r'}
        if [[ "$row" =~ $pattern && "${BASH_REMATCH[2]}" = "$archive_name" ]]; then
            [[ -z "$digest" ]] || die 'duplicate archive digest'
            digest=${BASH_REMATCH[1]}
        fi
    done < "$download_stage/sums"
    [[ -n "$digest" ]] || die 'archive digest not found'
    printf '%s' "$digest" | tr 'A-F' 'a-f'
}

safe_entry() {
    # Only portable path components; this also rejects escaped listing output, drive
    # letters, backslashes, control bytes, and Windows alternate data streams.
    local path=$1 pattern='^[a-zA-Z0-9._+-]+(/[a-zA-Z0-9._+-]+)*/?$'
    while [[ "$path" = ./* ]]; do path=${path#./}; done
    [[ -n "$path" || "$1" = ./ ]] || return 1
    [[ "$1" = ./ || "$path" =~ $pattern ]] || return 1
    case "/$path/" in */../*|*/./*) return 1 ;; esac
}

archive_tool() {
    local system_root=${SYSTEMROOT:-${SystemRoot:-}}
    tool=tar
    if [[ "$ext" = zip ]]; then
        if command -v bsdtar >/dev/null 2>&1; then tool=bsdtar
        elif [[ "$(tar --version)" = bsdtar* ]]; then tool=tar
        elif [[ "$host_os" = windows && -n "$system_root" ]]; then
            tool="$(cygpath -u -- "$system_root")/System32/tar.exe"
            [[ -x "$tool" ]] || die 'ZIP releases require bsdtar (or Windows system tar)'
        else
            die 'ZIP releases require bsdtar (or Windows system tar)'
        fi
    fi
}

list_archive() {
    local flag=$1 out=$2 pipe_status=0
    "$tool" "$flag" archive | head -c 4194305 > "$out" || pipe_status=$?
    if [[ $(wc -c < "$out") -gt 4194304 ]]; then
        rm -f -- names types
        die 'archive listing exceeds size limit'
    fi
    [[ "$pipe_status" = 0 ]] || { rm -f -- names types; die 'cannot list archive'; }
}

select_member() {
    local entry detail count=0 member=
    list_archive -tPf names
    list_archive -tvPf types
    while IFS= read -r entry; do
        IFS= read -r detail <&3 || die 'inconsistent archive listings'
        if [[ "$host_os" = windows ]]; then
            entry=${entry%$'\r'}
            detail=${detail%$'\r'}
        fi
        safe_entry "$entry" || die 'unsafe archive path (possible traversal)'
        case "$detail" in *' link to '*|*' -> '*) die 'archive contains a link' ;; esac
        case "$detail" in
            d*) ;;
            -*)
                if [[ "${entry##*/}" = "$archive_bin" ]]; then
                    [[ -z "$member" ]] || die 'ambiguous archive executable'
                    member=$entry
                fi ;;
            h*|l*) die 'archive contains a link' ;;
            *) die 'archive contains a link or special entry' ;;
        esac
        count=$((count + 1))
        [[ "$count" -le 10000 ]] || die 'too many archive entries'
    done < names 3< types
    [[ "$count" = "$(wc -l < types | tr -d '[:space:]')" ]] || die 'inconsistent archive listings'
    [[ -n "$member" ]] || die 'executable not found in archive'
    printf '%s\n' "$member"
}

extract_payload() (
    cd -- "$download_stage"
    local member
    member=$(select_member) || exit 1
    # Stream only the chosen regular file, never extract archive-controlled paths.
    # Cap decompressed output portably (head/wc work on Linux, macOS, and
    # Windows Git Bash, unlike ulimit -f): check size BEFORE pipe_status,
    # because head closing the pipe early makes tar exit via SIGPIPE.
    local pipe_status=0
    "$tool" -xOPf archive -- "$member" | head -c 134217729 > payload || pipe_status=$?
    if [[ $(wc -c < payload) -gt 134217728 ]]; then
        rm -f -- payload
        die 'executable exceeds size limit'
    fi
    [[ "$pipe_status" = 0 ]] || { rm -f -- payload; die 'cannot extract executable'; }
    [[ -s payload ]] || { rm -f -- payload; die 'empty archive executable'; }
)

extract_verified_payload() {
    verify_digest "$download_stage/archive" "$1" || exit 1
    archive_tool
    extract_payload
}

test_tar_rejection() {
    local digest error
    printf '%b' "$1" > "$download_stage/archive"
    digest=$(hash_file "$download_stage/archive") || die 'cannot hash archive fixture'
    if error=$( (extract_verified_payload "$digest") 2>&1); then
        die "archive self-test expected rejection: $2"
    fi
    [[ "$error" = *"$2"* && ! -e "$download_stage/payload" ]] || die "archive self-test failed: $error"
}

has_zip_tar_tool() {
    local system_root=${SYSTEMROOT:-${SystemRoot:-}}
    if command -v bsdtar >/dev/null 2>&1; then return 0; fi
    if [[ "$(tar --version 2>/dev/null)" = bsdtar* ]]; then return 0; fi
    if [[ "$host_os" = windows && -n "$system_root" ]]; then
        local win_tar
        win_tar="$(cygpath -u -- "$system_root" 2>/dev/null)/System32/tar.exe"
        [[ -x "$win_tar" ]] && return 0
    fi
    return 1
}

test_zip_archive() {
    local digest error
    printf '%b' "$1" > "$download_stage/archive"
    digest=$(hash_file "$download_stage/archive") || die 'cannot hash archive fixture'
    rm -f -- "$download_stage/payload"
    if error=$( (ext=zip; archive_bin=sample; extract_verified_payload "0000000000000000000000000000000000000000000000000000000000000000") 2>&1); then
        die 'ZIP checksum self-test failed'
    fi
    [[ "$error" = 'SHA-256 mismatch' && ! -e "$download_stage/payload" ]] || die 'ZIP checksum self-test failed'
    if error=$( (ext=zip; archive_bin=sample; extract_verified_payload "$digest") 2>&1); then
        # Success: only valid when no rejection is expected.
        if [[ -n "$2" ]]; then
            die "archive self-test expected rejection: $2"
        fi
    else
        if [[ -n "$2" ]]; then
            [[ "$error" = *"$2"* && ! -e "$download_stage/payload" ]] || die "archive self-test failed: $error"
        else
            die "archive self-test failed: $error"
        fi
    fi
    if [[ -z "$2" ]]; then
        verify_digest "$download_stage/payload" '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824'
        rm -- "$download_stage/payload"
    fi
}

self_test() {
    new_stage
    local digest=2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824
    local archive_digest error zip_host host_os
    case "$(uname -s)" in
        Linux) host_os=linux ;;
        Darwin) host_os=macos ;;
        MINGW*|MSYS*|CYGWIN*) host_os=windows ;;
        *) host_os=other ;;
    esac
    ext=tar.gz archive_bin=sample
    printf '%b' "$TestTarGood" > "$download_stage/archive"
    if error=$( (extract_verified_payload "wrong") 2>&1); then die 'checksum self-test failed'; fi
    [[ "$error" = 'SHA-256 mismatch' && ! -e "$download_stage/payload" ]] || die 'checksum self-test failed'
    archive_digest=$(hash_file "$download_stage/archive") || die 'cannot hash archive fixture'
    extract_verified_payload "$archive_digest"
    verify_digest "$download_stage/payload" "$digest"
    rm -- "$download_stage/payload"
    test_tar_rejection "$TestTarTraversal" 'unsafe archive path'
    test_tar_rejection "$TestTarAbsolute" 'unsafe archive path'
    test_tar_rejection "$TestTarLink" 'archive contains a link'
    test_tar_rejection "$TestTarHardlink" 'archive contains a link'
    zip_host=$host_os
    if has_zip_tar_tool; then
        test_zip_archive "$TestZipGood" ''
        test_zip_archive "$TestZipTraversal" 'unsafe archive path'
        test_zip_archive "$TestZipAbsolute" 'unsafe archive path'
        test_zip_archive "$TestZipLink" 'archive contains a link'
        printf 'Self-test passed (SHA-256, tar, and ZIP archive paths)\n'
    elif [[ "$zip_host" = windows ]]; then
        die 'ZIP archive self-test requires bsdtar (or Windows system tar)'
    else
        # Fail closed on the real path, then report the skipped capability honestly.
        printf '%b' "$TestZipGood" > "$download_stage/archive"
        local zip_digest zip_error
        zip_digest=$(hash_file "$download_stage/archive") || die 'cannot hash archive fixture'
        rm -f -- "$download_stage/payload"
        if zip_error=$( (ext=zip; archive_bin=sample; extract_verified_payload "$zip_digest") 2>&1); then
            die "archive self-test failed: ZIP extraction unexpectedly succeeded without bsdtar"
        fi
        [[ "$zip_error" = *'ZIP releases require bsdtar'* && ! -e "$download_stage/payload" ]] || die "archive self-test failed: $zip_error"
        printf 'Self-test passed (SHA-256 and tar archive paths; ZIP self-test skipped: bsdtar unavailable)\n'
    fi
}

version= arch= os= base= self=0
libc_set=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --help|-h)
            printf 'Usage: install.sh %s\n%s\n' "$install_options" \
                '  [--version VERSION] [--arch ARCH] [--os OS] [--libc LIBC] [--base-url HTTPS_URL] [--force]'
            exit 0 ;;
        --force) force=1; shift ;;
        --version) arg_value "$@"; version=$2; shift 2 ;;
        --arch) arg_value "$@"; arch=$2; shift 2 ;;
        --os) arg_value "$@"; os=$2; shift 2 ;;
        --libc)
            [[ $# -ge 2 && "$2" != --* ]] || die 'missing value for --libc'
            libc=$2; libc_set=1; shift 2 ;;
        --base-url) arg_value "$@"; base=$2; shift 2 ;;
        *) parse_install_option "$@" || die "unknown option: $1"; shift "$consumed" ;;
    esac
done
if [[ "$self" = 1 ]]; then
    [[ "$check" = 0 ]] || die 'use either --check or --self-test'
    self_test
    exit 0
fi
host_platform
read_app_env BASE_URL
base=${base:-${REPLY:-$ReleaseBase}}
validate_base "$base"
while [[ "$base" = */ ]]; do base=${base%/}; done
read_app_env OS
os=${os:-${REPLY:-$host_os}}
case "$os" in
    linux|macos) ext=tar.gz ;;
    windows) ext=zip ;;
    *) die 'unsupported release OS' ;;
esac
read_app_env ARCH
arch=${arch:-${ARCH:-$REPLY}}
if [[ -z "$arch" ]]; then arch=$(uname -m); fi
case "$arch" in
    x86_64|x64|amd64|AMD64|X64) arch=amd64 ;;
    aarch64|arm64|ARM64) arch=arm64 ;;
    i686|i386|x86|386|amd32|X86) arch=amd32 ;;
    armv7l|armv7|armhf|arm32|arm|ARM) arch=arm32 ;;
    *) die 'unsupported release architecture' ;;
esac
if [[ "$libc_set" = 0 ]]; then
    libc_key=${app}_LIBC
    libc=${!libc_key-$LinuxLibc}
fi
case "$libc" in glibc|musl|'') ;; *) die 'unsupported release libc' ;; esac
if [[ "$os" != linux ]]; then libc=; fi
suffix=${libc:+-$libc}
target=$os-$arch$suffix
if [[ -n "$ReleaseTargets" && " $ReleaseTargets " != *" $target "* ]]; then die "unsupported release target: $target"; fi
archive_bin=$ArchiveBin
if [[ "$os" = windows && "$AutoExe" = 1 && "$archive_bin" != *.[Ee][Xx][Ee] ]]; then archive_bin=$archive_bin.exe; fi
resolve_destination "$archive_bin"
read_app_env VERSION
version=${version:-${REPLY:-$ReleaseVersion}}

resolve_archive() {
    archive_name=${ArchiveTemplate//\{name\}/$ReleaseName}
    archive_name=${archive_name//\{version\}/$version}
    archive_name=${archive_name//\{os\}/$os}
    archive_name=${archive_name//\{arch\}/$arch}
    archive_name=${archive_name//\{libc\}/$libc}
    archive_name=${archive_name//\{libc_suffix\}/$suffix}
    archive_name=${archive_name//\{ext\}/$ext}
    asset_name "$archive_name" || die 'invalid archive filename'
}

if [[ "$version" != latest ]]; then
    version=${version#v}
    asset_name "$version" || die 'invalid release version'
fi
if [[ "$check" = 1 ]]; then
    resolve_archive
    if [[ "$version" = latest ]]; then
        printf 'Version lookup: %s (offline; latest unresolved)\n' "$(latest_url)"
    fi
    printf 'Target: %s\nArchive: %s/v%s/%s\nDestination: %s\n' "$target" "$base" "$version" "$archive_name" "$dest"
    exit 0
fi
check_destination
new_stage
if [[ "$version" = latest ]]; then
    download "$(latest_url)" "$download_stage/latest" 1024
    version=
    {
        IFS= read -r version || [[ -n "$version" ]] || die 'empty latest version'
        extra=
        if IFS= read -r extra || [[ -n "$extra" ]]; then die 'invalid latest version file'; fi
    } < "$download_stage/latest"
    version=${version%$'\r'}
    version=${version#v}
    asset_name "$version" && [[ "$version" != latest ]] || die 'invalid latest version'
fi
resolve_archive
release_url=$base/v$version
download "$release_url/$ChecksumsFile" "$download_stage/sums" 1048576
expected=$(manifest_digest)
download "$release_url/$archive_name" "$download_stage/archive" 268435456
extract_verified_payload "$expected"
install_payload "$download_stage/payload"
