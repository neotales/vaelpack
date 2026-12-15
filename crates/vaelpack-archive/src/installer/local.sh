
while [[ $# -gt 0 ]]; do
    case "$1" in
        --help|-h) printf 'Usage: install.sh %s\n' "$install_options"; exit 0 ;;
        *) parse_install_option "$@" || die "unknown option: $1"; shift "$consumed" ;;
    esac
done
host_platform
resolve_destination "$payload"
if [[ "$check" = 1 ]]; then printf 'Install %s to %s\n' "$payload" "$dest"; exit 0; fi
case "$0" in
    */*) script_dir=${0%/*}; [ -n "$script_dir" ] || script_dir=/ ;;
    *) script_dir=. ;;
esac
force=1
install_payload "$script_dir/$payload"
