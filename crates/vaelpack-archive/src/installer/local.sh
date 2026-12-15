
local_self_test() {
    host_platform
    umask 077
    download_stage=$(mktemp -d -- "${TMPDIR:-/tmp}/vpack.XXXXXXXXXX")
    local expected=$download_stage/bin/sample error
    if [[ "$host_os" = windows ]]; then
        expected=$(cygpath -u -- "$expected")
    fi
    bin_dir= prefix=$download_stage bin_name=sample
    resolve_destination unused
    [[ "$dest" = "$expected" ]] || die 'destination resolution self-test failed'
    check_destination
    [[ ! -e "$bin_dir" ]] || die 'destination self-test wrote to bin directory'
    error=$( (bin_name=../escape; resolve_destination unused) 2>&1) &&
        die 'invalid executable name self-test failed'
    [[ "$error" = 'invalid executable name' ]] || die "$error"
    mkdir -- "$download_stage/real"
    if [[ "$host_os" = windows ]]; then
        # Git Bash ln may silently copy; a junction is an actual reparse point.
        MSYS2_ARG_CONV_EXCL='*' cmd.exe /d /c mklink /J \
            "$(cygpath -w -- "$bin_dir")" "$(cygpath -w -- "$download_stage/real")" >/dev/null
    else
        ln -s -- real "$bin_dir"
    fi
    error=$( (check_destination) 2>&1) && die 'bin-directory symlink self-test failed'
    [[ "$error" = 'bin directory or its parent is a symlink' ]] || die "$error"
    printf 'Self-test passed (destination, executable name and symlinks)\n'
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --help|-h) printf 'Usage: install.sh %s\n' "$install_options"; exit 0 ;;
        *) parse_install_option "$@" || die "unknown option: $1"; shift "$consumed" ;;
    esac
done
if [[ "$self" = 1 ]]; then
    [[ "$check" = 0 ]] || die 'use either --check or --self-test'
    local_self_test
    exit 0
fi
host_platform
resolve_destination "$payload"
if [[ "$check" = 1 ]]; then printf 'Install %s to %s\n' "$payload" "$dest"; exit 0; fi
case "$0" in
    */*) script_dir=${0%/*}; [ -n "$script_dir" ] || script_dir=/ ;;
    *) script_dir=. ;;
esac
force=1
install_payload "$script_dir/$payload"
