
die() { printf '%s\n' "$*" >&2; exit 1; }

read_app_env() {
    local key="${app}_$1"
    REPLY=${!key-}
}

host_platform() {
    case "$(uname -s)" in
        Linux) host_os=linux ;;
        Darwin) host_os=macos ;;
        MINGW*|MSYS*|CYGWIN*) host_os=windows ;;
        *) die 'unsupported host OS' ;;
    esac
}

safe_bin_name() {
    local stem=${1%%.*}
    [[ "$1" =~ ^[a-zA-Z0-9._-]+$ && "$1" != . && "$1" != .. ]] || return 1
    [[ "$host_os" = windows ]] || return 0
    [[ "$1" != *. ]] || return 1
    case "$stem" in
        [Cc][Oo][Nn]|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|[Cc][Oo][Mm][0-9]|[Ll][Pp][Tt][0-9]) return 1 ;;
    esac
}

resolve_destination() {
    local default_name=$1
    if [[ -z "$bin_dir" ]]; then
        if [[ -n "$prefix" ]]; then
            bin_dir=$prefix
            bin_dir=${bin_dir%/}/bin
        elif [[ "$system" = 1 ]]; then
            read_app_env SYSTEM_BIN_DIR
            if [[ -n "$REPLY" ]]; then
                bin_dir=$REPLY
            elif [[ "$host_os" = windows ]]; then
                bin_dir=${PROGRAMFILES:-${ProgramFiles:-}}
                [[ -n "$bin_dir" ]] || die 'ProgramFiles is not set'
                bin_dir=$bin_dir/bin
            else
                bin_dir=/usr/local/bin
            fi
        else
            read_app_env INSTALL_DIR
            bin_dir=${REPLY:-${XDG_BIN_HOME:-}}
            if [[ -z "$bin_dir" ]]; then
                if [[ "$host_os" = windows && -n "${LOCALAPPDATA:-}" ]]; then
                    bin_dir=$LOCALAPPDATA/Programs/bin
                else
                    [[ -n "${HOME:-}" ]] || die 'HOME is not set'
                    if [[ "$host_os" = windows ]]; then
                        bin_dir=$HOME/AppData/Local/Programs/bin
                    else
                        bin_dir=$HOME/.local/bin
                    fi
                fi
            fi
        fi
    fi
    if [[ "$host_os" = windows ]]; then
        # The sentinel preserves any trailing newlines during command substitution.
        bin_dir=$(cygpath -u -- "$bin_dir" && printf '.') || die 'invalid bin directory'
        bin_dir=${bin_dir%$'\n.'}
    fi
    while [[ "$bin_dir" = */ && "$bin_dir" != / ]]; do bin_dir=${bin_dir%/}; done
    [[ "$bin_dir" = /* ]] || bin_dir=./$bin_dir
    read_app_env BIN_NAME
    bin_name=${bin_name:-${REPLY:-$default_name}}
    safe_bin_name "$bin_name" || die 'invalid executable name'
    dest=${bin_dir%/}/$bin_name
}

check_destination() {
    local dir=$bin_dir link first=1
    # Do not let a trailing dot or a parent component disguise the bin directory.
    case "$dir/" in */../*) die 'bin path contains a parent component' ;; esac
    while [[ "$dir" = */. ]]; do
        dir=${dir%/.}
        while [[ "$dir" = */ && "$dir" != / ]]; do dir=${dir%/}; done
    done
    while [[ -n "$dir" ]]; do
        if [[ -L "$dir" ]]; then
            case "$first:$host_os:$dir" in
                0:macos:/tmp|0:macos:/var|0:macos:/etc)
                    link=$(readlink "$dir" && printf '.') || die 'cannot read macOS system symlink'
                    link=${link%$'\n.'}
                    [[ "$link" = "private$dir" || "$link" = "/private$dir" ]] ||
                        die 'unexpected macOS system symlink target' ;;
                *) die 'bin directory or its parent is a symlink' ;;
            esac
        fi
        [[ ! -e "$dir" || -d "$dir" ]] || die 'bin path is not a directory'
        first=0
        [[ "$dir" = */* ]] || break
        dir=${dir%/*}
        while [[ "$dir" = */ && "$dir" != / ]]; do dir=${dir%/}; done
    done
    [[ ! -L "$dest" ]] || die 'destination is a symlink'
    [[ ! -e "$dest" || -f "$dest" ]] || die 'destination is not a regular file'
    [[ "$force" = 1 || ! -e "$dest" ]] || die 'destination exists (use --force to replace)'
}

cleanup() {
    if [[ -n "${install_stage:-}" ]]; then rm -rf -- "$install_stage"; fi
    if [[ -n "${download_stage:-}" ]]; then rm -rf -- "$download_stage"; fi
}

install_payload() {
    # The destination and its parents must not be concurrently modified by untrusted users.
    check_destination
    mkdir -p -- "$bin_dir"
    install_stage=$(mktemp -d -- "${bin_dir%/}/.vpack.XXXXXXXXXX")
    install -m 755 -- "$1" "$install_stage/payload"
    check_destination
    if [[ "$force" = 1 ]]; then
        mv -f -- "$install_stage/payload" "$dest"
    else
        # -n is available on GNU and BSD mv; detect a skipped move as well as failure.
        mv -n -- "$install_stage/payload" "$dest"
        [[ ! -e "$install_stage/payload" ]] || die 'destination already exists'
    fi
    printf 'Installed %s\n' "$dest"
}

install_options='[PREFIX | --prefix DIR] [--install-dir DIR | --bin-dir DIR]
  [--system | --global] [--bin-name NAME] [--check | --dry-run | --self-test]'
bin_dir= prefix= bin_name= system=0 check=0 force=0 self=0
install_stage= download_stage=
arg_value() { [[ $# -ge 2 && -n "$2" && "$2" != --* ]] || die "missing value for $1"; }
parse_install_option() {
    consumed=1
    case "$1" in
        --install-dir|--bin-dir) arg_value "$@"; bin_dir=$2; consumed=2 ;;
        --prefix) arg_value "$@"; prefix=$2; consumed=2 ;;
        --bin-name) arg_value "$@"; bin_name=$2; consumed=2 ;;
        --system|--global) system=1 ;;
        --check|--dry-run) check=1 ;;
        --self-test) self=1 ;;
        --) [[ $# = 2 && -z "$prefix" && -n "$2" ]] || die 'expected one positional prefix'; prefix=$2; consumed=2 ;;
        -*) return 1 ;;
        *) [[ -z "$prefix" && -n "$1" ]] || die 'unexpected positional prefix'; prefix=$1 ;;
    esac
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
